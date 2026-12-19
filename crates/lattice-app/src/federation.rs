use anyhow::{bail, Context, Result};
use lattice_core::{
    normalize_rel, safe_io, ExportOptions, ExtractionCache, FileExtraction, ServiceDiagnostic,
};
use lattice_extract::{extract_corpus_with, ExtractorRegistry};
use lattice_graph::{GraphPipeline, PipelinePreset};
use lattice_report::ExporterRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".lattice",
    ".scratch",
    "bin",
    ".dart_tool",
    "build",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoTarget {
    pub name: String,
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct FederationRequest {
    pub repos: Vec<RepoTarget>,
    pub out_dir: PathBuf,
    pub use_cache: bool,
    pub preset: PipelinePreset,
    pub formats: Vec<String>,
    pub html: bool,
}

impl Default for FederationRequest {
    fn default() -> Self {
        Self {
            repos: Vec::new(),
            out_dir: PathBuf::from(".lattice"),
            use_cache: true,
            preset: PipelinePreset::Federated,
            formats: vec!["json".to_string(), "markdown".to_string()],
            html: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoBuildStats {
    pub name: String,
    pub files: usize,
    pub nodes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FederationOutcome {
    pub repos: Vec<RepoBuildStats>,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub diagnostics_count: usize,
    pub written_files: Vec<PathBuf>,
}

/// Recursively discover subrepositories containing a `.gitrepo` file under `monorepo_root`,
/// skipping build/vendor directories and stopping recursion once a subrepo is found.
pub fn discover_monorepo_subrepos(monorepo_root: &Path) -> Result<Vec<RepoTarget>> {
    if !monorepo_root.is_dir() {
        bail!(
            "monorepo root '{}' does not exist or is not a directory",
            monorepo_root.display()
        );
    }
    let mut repos = Vec::new();
    discover_recursive(monorepo_root, monorepo_root, true, &mut repos)?;
    repos.sort();
    repos.dedup();
    Ok(repos)
}

/// Parse an explicit `name=path` repo target; relative paths resolve against `base`.
/// A bare `path` uses the normalized path itself as the repo name.
pub fn parse_repo_spec(spec: &str, base: &Path) -> Result<RepoTarget> {
    let (name, path) = match spec.split_once('=') {
        Some((n, p)) => (n.trim().to_string(), p.trim()),
        None => (normalize_rel(spec.trim()), spec.trim()),
    };
    if name.is_empty() || path.is_empty() {
        bail!("invalid repo spec '{spec}', expected name=path");
    }
    let p = PathBuf::from(path);
    let root = if p.is_absolute() { p } else { base.join(p) };
    Ok(RepoTarget { name, root })
}

fn discover_recursive(
    monorepo_root: &Path,
    dir: &Path,
    is_root: bool,
    out: &mut Vec<RepoTarget>,
) -> Result<()> {
    if !is_root && dir.join(".gitrepo").is_file() {
        let rel = dir.strip_prefix(monorepo_root).with_context(|| {
            format!(
                "failed to compute path relative to {}",
                monorepo_root.display()
            )
        })?;
        let name = normalize_rel(&rel.to_string_lossy());
        if !name.is_empty() {
            out.push(RepoTarget {
                name,
                root: dir.to_path_buf(),
            });
            return Ok(());
        }
    }

    let mut children = Vec::new();
    let entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory '{}'", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if SKIP_DIRS.contains(&name_str.as_ref()) {
            continue;
        }
        children.push(entry.path());
    }
    children.sort();

    for child in children {
        discover_recursive(monorepo_root, &child, false, out)?;
    }

    Ok(())
}

/// Extract multiple repositories using a shared cache at `out_dir/cache.json`, prefix every
/// extraction's paths/IDs with `<repo.name>/`, tag `Node.meta["repo"]`, run `GraphPipeline`,
/// and export all selected formats into `out_dir`.
pub fn run_federated_build(
    extractors: &ExtractorRegistry,
    exporters: &ExporterRegistry,
    req: &FederationRequest,
) -> Result<FederationOutcome> {
    let mut repos: Vec<RepoTarget> = req
        .repos
        .iter()
        .map(|r| {
            let clean_name = normalize_rel(&r.name).trim_matches('/').to_string();
            RepoTarget {
                name: clean_name,
                root: r.root.canonicalize().unwrap_or_else(|_| r.root.clone()),
            }
        })
        .collect();
    for repo in &repos {
        if repo.name.is_empty() {
            bail!("federated repo target name must not be empty");
        }
    }
    repos.sort();
    repos.dedup();

    let cache_path = req.out_dir.join("cache.json");
    let loaded_shared_cache = req.use_cache.then(|| ExtractionCache::load(&cache_path));
    let mut next_shared_cache = ExtractionCache::new();

    let mut all_extractions: Vec<FileExtraction> = Vec::new();
    let mut all_diagnostics: Vec<ServiceDiagnostic> = Vec::new();
    let mut repo_stats: Vec<RepoBuildStats> = Vec::with_capacity(repos.len());
    let mut total_cache_hits = 0usize;
    let mut total_parsed_files = 0usize;

    for repo in &repos {
        let repo_cache = loaded_shared_cache
            .as_ref()
            .map(|shared| slice_cache_for_repo(shared, &repo.name));

        let corpus = extract_corpus_with(&repo.root, repo_cache.as_ref(), extractors)
            .with_context(|| {
                format!(
                    "failed to extract repository '{}' at '{}'",
                    repo.name,
                    repo.root.display()
                )
            })?;

        total_cache_hits += corpus.cache_hits;
        total_parsed_files += corpus.parsed_files;

        for (rel_key, cached_ext) in corpus.updated_cache.files {
            let shared_key = prefix_rel_path(&repo.name, &rel_key);
            next_shared_cache.files.insert(shared_key, cached_ext);
        }

        let mut unique_repo_nodes: BTreeSet<String> = BTreeSet::new();
        let file_count = corpus.extractions.len();
        for mut ext in corpus.extractions {
            prefix_extraction(&repo.name, &mut ext);
            for node in &ext.nodes {
                unique_repo_nodes.insert(node.id.clone());
            }
            all_extractions.push(ext);
        }

        for mut diag in corpus.diagnostics {
            if let Some(sf) = diag.source_file {
                diag.source_file = Some(prefix_rel_path(&repo.name, &sf));
            }
            all_diagnostics.push(diag);
        }

        repo_stats.push(RepoBuildStats {
            name: repo.name.clone(),
            files: file_count,
            nodes: unique_repo_nodes.len(),
        });
    }

    let pipeline = GraphPipeline::preset(req.preset);
    let snap = pipeline.build_with_diagnostics("federated", &all_extractions, all_diagnostics);

    let mut selected_formats = BTreeSet::new();
    selected_formats.insert("json".to_string());
    selected_formats.insert("markdown".to_string());
    if req.html {
        selected_formats.insert("html".to_string());
    }
    for fmt in &req.formats {
        let trimmed = fmt.trim();
        if !trimmed.is_empty() {
            selected_formats.insert(trimmed.to_string());
        }
    }

    safe_io::ensure_safe_dir(&req.out_dir)?;

    let opts = ExportOptions::default();
    let mut written_files = Vec::new();
    for fmt in &selected_formats {
        let bundle = exporters.export(fmt, &snap, &opts)?;
        let mut paths = ExporterRegistry::write_bundle(&bundle, &req.out_dir)?;
        written_files.append(&mut paths);
    }
    written_files.sort();
    written_files.dedup();

    next_shared_cache.save(&cache_path)?;

    Ok(FederationOutcome {
        repos: repo_stats,
        total_nodes: snap.stats.total_nodes,
        total_edges: snap.stats.total_edges,
        cache_hits: total_cache_hits,
        parsed_files: total_parsed_files,
        diagnostics_count: snap.diagnostics.len(),
        written_files,
    })
}

fn slice_cache_for_repo(shared: &ExtractionCache, repo_name: &str) -> ExtractionCache {
    let mut slice = ExtractionCache::new();
    let prefix = format!("{repo_name}/");
    for (key, ext) in &shared.files {
        if let Some(stripped) = key.strip_prefix(&prefix) {
            slice.files.insert(stripped.to_string(), ext.clone());
        }
    }
    slice
}

fn prefix_rel_path(repo_name: &str, rel_path: &str) -> String {
    let norm = normalize_rel(rel_path);
    if norm.is_empty() {
        repo_name.to_string()
    } else {
        format!("{repo_name}/{norm}")
    }
}

fn prefix_node_id(repo_name: &str, id: &str) -> String {
    if let Some(rest) = id.strip_prefix("file:") {
        format!("file:{}", prefix_rel_path(repo_name, rest))
    } else if let Some(rest) = id.strip_prefix("sym:") {
        format!("sym:{}", prefix_rel_path(repo_name, rest))
    } else {
        format!("{repo_name}/{id}")
    }
}

fn prefix_extraction(repo_name: &str, ext: &mut FileExtraction) {
    ext.source_file = prefix_rel_path(repo_name, &ext.source_file);
    for node in &mut ext.nodes {
        node.id = prefix_node_id(repo_name, &node.id);
        node.source_file = prefix_rel_path(repo_name, &node.source_file);
        if let Some(pkg_root) = node
            .meta
            .get("package_root")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        {
            node.meta.insert(
                "package_root".to_string(),
                serde_json::json!(prefix_rel_path(repo_name, &pkg_root)),
            );
        }
        if let Some(manifest_path) = node
            .meta
            .get("manifest_path")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        {
            node.meta.insert(
                "manifest_path".to_string(),
                serde_json::json!(prefix_rel_path(repo_name, &manifest_path)),
            );
        }
        node.meta
            .insert("repo".to_string(), serde_json::json!(repo_name));
    }
    for edge in &mut ext.edges {
        edge.source = prefix_node_id(repo_name, &edge.source);
        edge.target = prefix_node_id(repo_name, &edge.target);
        edge.source_file = prefix_rel_path(repo_name, &edge.source_file);
    }
    for pref in &mut ext.pending_refs {
        pref.from_id = prefix_node_id(repo_name, &pref.from_id);
        pref.source_file = prefix_rel_path(repo_name, &pref.source_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::GraphSnapshot;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn discovers_sorted_subrepos_skipping_ignored_and_nested() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let repo_b = root.join("services/beta");
        let repo_a = root.join("apps/alpha");
        let nested_in_a = repo_a.join("packages/inner");
        let skipped_git = root.join(".git/hooks");
        let skipped_target = root.join("target/debug");

        fs::create_dir_all(&repo_b).unwrap();
        fs::create_dir_all(&nested_in_a).unwrap();
        fs::create_dir_all(&skipped_git).unwrap();
        fs::create_dir_all(&skipped_target).unwrap();

        fs::write(repo_b.join(".gitrepo"), "remote = beta\n").unwrap();
        fs::write(repo_a.join(".gitrepo"), "remote = alpha\n").unwrap();
        fs::write(nested_in_a.join(".gitrepo"), "remote = inner\n").unwrap();
        fs::write(skipped_git.join(".gitrepo"), "remote = ignored\n").unwrap();
        fs::write(skipped_target.join(".gitrepo"), "remote = ignored\n").unwrap();

        let discovered = discover_monorepo_subrepos(root).unwrap();
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].name, "apps/alpha");
        assert_eq!(discovered[0].root, repo_a);
        assert_eq!(discovered[1].name, "services/beta");
        assert_eq!(discovered[1].root, repo_b);
    }

    #[test]
    fn federated_build_prefixes_ids_sets_repo_meta_and_reuses_cache() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let repo_a = root.join("apps/alpha");
        let repo_b = root.join("services/beta");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();

        fs::write(repo_a.join(".gitrepo"), "remote = alpha\n").unwrap();
        fs::write(repo_b.join(".gitrepo"), "remote = beta\n").unwrap();

        fs::write(
            repo_a.join("README.md"),
            "# Alpha\nCalls [Beta API](services/beta/README.md).\n",
        )
        .unwrap();
        fs::write(repo_b.join("README.md"), "# Beta\n## Endpoints\n").unwrap();

        let repos = discover_monorepo_subrepos(root).unwrap();
        assert_eq!(repos.len(), 2);

        let out_dir = root.join(".lattice-federated");
        let req = FederationRequest {
            repos,
            out_dir: out_dir.clone(),
            use_cache: true,
            preset: PipelinePreset::Federated,
            formats: vec!["json".to_string(), "markdown".to_string()],
            html: true,
        };

        let extractors = ExtractorRegistry::default_builtin();
        let exporters = ExporterRegistry::default_builtin();

        let outcome = run_federated_build(&extractors, &exporters, &req).unwrap();
        assert_eq!(outcome.repos.len(), 2);
        assert_eq!(outcome.repos[0].name, "apps/alpha");
        assert_eq!(outcome.repos[1].name, "services/beta");
        assert_eq!(outcome.parsed_files, 2);
        assert_eq!(outcome.cache_hits, 0);
        assert_eq!(outcome.diagnostics_count, 0);
        assert!(outcome.total_nodes >= 5);
        assert!(outcome.total_edges >= 3);
        assert!(out_dir.join("graph.json").is_file());
        assert!(out_dir.join("GRAPH_REPORT.md").is_file());
        assert!(out_dir.join("graph.html").is_file());
        assert!(out_dir.join("cache.json").is_file());

        let snap = GraphSnapshot::load_json(&out_dir.join("graph.json")).unwrap();
        let alpha_nodes: Vec<_> = snap
            .nodes
            .iter()
            .filter(|n| n.meta.get("repo") == Some(&json!("apps/alpha")))
            .collect();
        let beta_nodes: Vec<_> = snap
            .nodes
            .iter()
            .filter(|n| n.meta.get("repo") == Some(&json!("services/beta")))
            .collect();

        assert!(!alpha_nodes.is_empty());
        assert!(!beta_nodes.is_empty());
        assert_eq!(alpha_nodes.len() + beta_nodes.len(), snap.nodes.len());

        for n in &alpha_nodes {
            assert!(
                n.id.starts_with("file:apps/alpha/") || n.id.starts_with("sym:apps/alpha/"),
                "unexpected alpha id: {}",
                n.id
            );
            assert!(n.source_file.starts_with("apps/alpha/"));
        }
        for n in &beta_nodes {
            assert!(
                n.id.starts_with("file:services/beta/") || n.id.starts_with("sym:services/beta/"),
                "unexpected beta id: {}",
                n.id
            );
            assert!(n.source_file.starts_with("services/beta/"));
        }

        // Cross-repo link from alpha README heading to beta README document should resolve.
        assert!(snap.links.iter().any(|e| {
            e.source.starts_with("sym:apps/alpha/") && e.target == "file:services/beta/README.md"
        }));

        // Second build should hit the shared cache 100%.
        let outcome2 = run_federated_build(&extractors, &exporters, &req).unwrap();
        assert_eq!(outcome2.cache_hits, 2);
        assert_eq!(outcome2.parsed_files, 0);
    }

    #[cfg(unix)]
    #[test]
    fn federated_build_skips_source_symlinks_and_rejects_output_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let outside = dir.path().join("outside");
        let repo_a = dir.path().join("repo_a");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&repo_a).unwrap();

        fs::write(outside.join("canary.yaml"), "CANARY_MARKER_KEY: secret\n").unwrap();
        fs::write(outside.join("target.txt"), "ORIGINAL_FED_CANARY\n").unwrap();
        fs::write(repo_a.join("lib.rs"), "pub fn fed_ok() {}\n").unwrap();
        symlink(outside.join("canary.yaml"), repo_a.join("link.yaml")).unwrap();

        let extractors = ExtractorRegistry::default_builtin();
        let exporters = ExporterRegistry::default_builtin();

        // 1. Symlinked output file fails cleanly without overwriting external target.
        let poisoned_out = dir.path().join("poisoned_out");
        fs::create_dir_all(&poisoned_out).unwrap();
        symlink(outside.join("target.txt"), poisoned_out.join("graph.json")).unwrap();
        let err = run_federated_build(
            &extractors,
            &exporters,
            &FederationRequest {
                repos: vec![RepoTarget {
                    name: "repo_a".to_string(),
                    root: repo_a.clone(),
                }],
                out_dir: poisoned_out,
                ..FederationRequest::default()
            },
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(outside.join("target.txt")).unwrap(),
            "ORIGINAL_FED_CANARY\n"
        );

        // 2. Clean output dir succeeds while skipping link.yaml.
        let clean_out = dir.path().join("clean_out");
        let outcome = run_federated_build(
            &extractors,
            &exporters,
            &FederationRequest {
                repos: vec![RepoTarget {
                    name: "repo_a".to_string(),
                    root: repo_a,
                }],
                out_dir: clean_out.clone(),
                ..FederationRequest::default()
            },
        )
        .unwrap();
        assert_eq!(outcome.repos.len(), 1);
        let graph_raw = fs::read_to_string(clean_out.join("graph.json")).unwrap();
        assert!(!graph_raw.contains("CANARY_MARKER_KEY"));
        assert!(graph_raw.contains("fed_ok"));
    }
}
