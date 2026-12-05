//! Git commit history corpus extractor (`git` churn + co-change coupling).
//!
//! Shells out to `git log` for repository history (zero extra Cargo dependencies) and enriches
//! known file nodes with commit frequency/recency metadata plus Jaccard-weighted co-change edges.

use anyhow::{Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, validate_provenance, Confidence, CorpusExtractor, Edge, EdgeKind,
    FileExtraction, Node, NodeKind, ServiceDescriptor, ServiceKind,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use super::file_stem_or_name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHistoryConfig {
    pub max_commits: usize,
    pub min_co_changes: usize,
    pub max_files_per_commit: usize,
}

impl Default for GitHistoryConfig {
    fn default() -> Self {
        Self {
            max_commits: 200,
            min_co_changes: 2,
            max_files_per_commit: 25,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct GitHistoryCorpusExtractor {
    pub config: GitHistoryConfig,
}

impl GitHistoryCorpusExtractor {
    pub const ID: &'static str = "extractor.corpus.git";
    pub const VERSION: &'static str = "0.1.0";

    pub fn with_config(config: GitHistoryConfig) -> Self {
        Self { config }
    }
}

impl CorpusExtractor for GitHistoryCorpusExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::CorpusExtractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 60,
            capabilities: vec![
                "git".to_string(),
                "churn".to_string(),
                "co_change".to_string(),
            ],
        }
    }

    fn extract_corpus(&self, root: &Path, base: &[FileExtraction]) -> Result<Vec<FileExtraction>> {
        if base.is_empty() || self.config.max_commits == 0 || !root.exists() {
            return Ok(Vec::new());
        }

        let max_commits = self.config.max_commits.to_string();
        let output = match Command::new("git")
            .arg("-C")
            .arg(root)
            .arg("-c")
            .arg("core.quotepath=false")
            .arg("log")
            .arg("-n")
            .arg(&max_commits)
            .arg("--relative")
            .arg("--no-renames")
            .arg("--name-only")
            .arg("--pretty=format:LATTICE_COMMIT:%H:%at")
            .arg("--")
            .arg(".")
            .output()
        {
            Ok(out) => out,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to invoke git log in {}", root.display()));
            }
        };

        if !output.status.success() {
            return Ok(Vec::new());
        }

        let log_output = String::from_utf8_lossy(&output.stdout);
        Ok(build_git_extractions_from_log(
            &log_output,
            base,
            &self.config,
        ))
    }
}

struct KnownFile {
    language: String,
    content_hash: String,
    file_node: Option<Node>,
}

fn parse_commit_header(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("LATTICE_COMMIT:")?;
    let (hash, ts_str) = rest.rsplit_once(':')?;
    if hash.trim().is_empty() {
        return None;
    }
    let ts = ts_str.trim().parse::<i64>().ok()?;
    Some(ts.max(0) as u64)
}

fn flush_commit(
    commit: Option<(u64, BTreeSet<String>)>,
    max_files_per_commit: usize,
    commits_by_file: &mut BTreeMap<String, usize>,
    last_ts_by_file: &mut BTreeMap<String, u64>,
    co_changes: &mut BTreeMap<(String, String), usize>,
) {
    let Some((ts, files)) = commit else {
        return;
    };
    if files.is_empty() {
        return;
    }
    for file in &files {
        *commits_by_file.entry(file.clone()).or_insert(0) += 1;
        last_ts_by_file
            .entry(file.clone())
            .and_modify(|cur| *cur = (*cur).max(ts))
            .or_insert(ts);
    }
    if files.len() >= 2 && files.len() <= max_files_per_commit {
        let ordered: Vec<&String> = files.iter().collect();
        for i in 0..ordered.len() {
            for j in (i + 1)..ordered.len() {
                let pair = (ordered[i].clone(), ordered[j].clone());
                *co_changes.entry(pair).or_insert(0) += 1;
            }
        }
    }
}

pub fn build_git_extractions_from_log(
    log_output: &str,
    base: &[FileExtraction],
    config: &GitHistoryConfig,
) -> Vec<FileExtraction> {
    if base.is_empty() || config.max_commits == 0 {
        return Vec::new();
    }

    let mut known_files: BTreeMap<String, KnownFile> = BTreeMap::new();
    for ext in base {
        let sf = normalize_rel(&ext.source_file);
        if sf.trim().is_empty() {
            continue;
        }
        let fid = file_node_id(&sf);
        let found_node = ext.nodes.iter().find(|n| n.id == fid).cloned();
        match known_files.get_mut(&sf) {
            Some(existing) => {
                if existing.language.trim().is_empty() && !ext.language.trim().is_empty() {
                    existing.language = ext.language.clone();
                }
                if existing.content_hash.trim().is_empty() && !ext.content_hash.trim().is_empty() {
                    existing.content_hash = ext.content_hash.clone();
                }
                if existing.file_node.is_none() {
                    existing.file_node = found_node;
                }
            }
            None => {
                known_files.insert(
                    sf,
                    KnownFile {
                        language: ext.language.clone(),
                        content_hash: ext.content_hash.clone(),
                        file_node: found_node,
                    },
                );
            }
        }
    }

    if known_files.is_empty() {
        return Vec::new();
    }

    let mut commits_by_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut last_ts_by_file: BTreeMap<String, u64> = BTreeMap::new();
    let mut co_changes: BTreeMap<(String, String), usize> = BTreeMap::new();

    let mut commits_seen: usize = 0;
    let mut current: Option<(u64, BTreeSet<String>)> = None;

    for raw_line in log_output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(ts) = parse_commit_header(line) {
            flush_commit(
                current.take(),
                config.max_files_per_commit,
                &mut commits_by_file,
                &mut last_ts_by_file,
                &mut co_changes,
            );
            if commits_seen >= config.max_commits {
                break;
            }
            commits_seen += 1;
            current = Some((ts, BTreeSet::new()));
        } else if let Some((_, ref mut files)) = current {
            let norm = normalize_rel(line);
            if known_files.contains_key(&norm) {
                files.insert(norm);
            }
        }
    }
    flush_commit(
        current.take(),
        config.max_files_per_commit,
        &mut commits_by_file,
        &mut last_ts_by_file,
        &mut co_changes,
    );

    let mut edges_by_file: BTreeMap<String, Vec<Edge>> = BTreeMap::new();
    for ((a, b), co) in co_changes {
        if co < config.min_co_changes {
            continue;
        }
        let commits_a = *commits_by_file.get(&a).unwrap_or(&0);
        let commits_b = *commits_by_file.get(&b).unwrap_or(&0);
        let union = (commits_a + commits_b).saturating_sub(co).max(1);
        let score = (co as f32 / union as f32).clamp(0.30, 0.95);

        let mut meta = BTreeMap::new();
        meta.insert("kind".to_string(), json!("git_co_change"));
        meta.insert("co_change_commits".to_string(), json!(co));
        meta.insert("jaccard".to_string(), json!(score));

        let edge = Edge {
            source: file_node_id(&a),
            target: file_node_id(&b),
            relation: EdgeKind::References,
            confidence: Confidence::Inferred,
            confidence_score: score,
            source_file: a.clone(),
            line: 1,
            meta,
        };
        if validate_provenance(&edge).is_ok() {
            edges_by_file.entry(a).or_default().push(edge);
        }
    }

    let mut out = Vec::with_capacity(commits_by_file.len());
    for (sf, commits) in commits_by_file {
        if commits == 0 {
            continue;
        }
        let Some(info) = known_files.get(&sf) else {
            continue;
        };
        let last_ts = *last_ts_by_file.get(&sf).unwrap_or(&0);

        let mut node = match &info.file_node {
            Some(existing) => existing.clone(),
            None => Node {
                id: file_node_id(&sf),
                label: file_stem_or_name(&sf),
                kind: NodeKind::File,
                language: info.language.clone(),
                source_file: sf.clone(),
                line: 1,
                end_line: None,
                community: None,
                signature: None,
                meta: BTreeMap::new(),
            },
        };
        node.id = file_node_id(&sf);
        node.source_file = sf.clone();
        node.meta
            .insert("git_commits".to_string(), json!(commits as u64));
        node.meta
            .insert("git_last_commit_ts".to_string(), json!(last_ts));

        let mut edges = edges_by_file.remove(&sf).unwrap_or_default();
        edges.sort_by(|x, y| {
            x.line
                .cmp(&y.line)
                .then_with(|| x.source.cmp(&y.source))
                .then_with(|| x.target.cmp(&y.target))
                .then_with(|| x.relation.cmp(&y.relation))
        });

        out.push(FileExtraction {
            source_file: sf,
            language: info.language.clone(),
            content_hash: info.content_hash.clone(),
            extractor_id: GitHistoryCorpusExtractor::ID.to_string(),
            extractor_version: GitHistoryCorpusExtractor::VERSION.to_string(),
            nodes: vec![node],
            edges,
            pending_refs: Vec::new(),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn base_file(path: &str, lang: &str, kind: NodeKind) -> FileExtraction {
        let norm = normalize_rel(path);
        FileExtraction {
            source_file: norm.clone(),
            language: lang.to_string(),
            content_hash: format!("hash:{norm}"),
            extractor_id: "extractor.test".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes: vec![Node {
                id: file_node_id(&norm),
                label: file_stem_or_name(&norm),
                kind,
                language: lang.to_string(),
                source_file: norm,
                line: 1,
                end_line: Some(10),
                community: None,
                signature: None,
                meta: BTreeMap::new(),
            }],
            edges: Vec::new(),
            pending_refs: Vec::new(),
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git command should execute");
        assert!(
            out.status.success(),
            "git {:?} failed: stdout={}, stderr={}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn descriptor_and_default_config_match_contract() {
        let cfg = GitHistoryConfig::default();
        assert_eq!(cfg.max_commits, 200);
        assert_eq!(cfg.min_co_changes, 2);
        assert_eq!(cfg.max_files_per_commit, 25);

        let ext = GitHistoryCorpusExtractor::default();
        assert_eq!(ext.config, cfg);
        let desc = ext.descriptor();
        assert_eq!(desc.id, "extractor.corpus.git");
        assert_eq!(desc.version, "0.1.0");
        assert_eq!(desc.kind, ServiceKind::CorpusExtractor);
        assert_eq!(desc.contract_req, "^1.0");
        assert_eq!(desc.priority, 60);
        assert_eq!(desc.capabilities, vec!["git", "churn", "co_change"]);

        let custom = GitHistoryCorpusExtractor::with_config(GitHistoryConfig {
            max_commits: 50,
            min_co_changes: 3,
            max_files_per_commit: 10,
        });
        assert_eq!(custom.config.max_commits, 50);
    }

    #[test]
    fn build_git_extractions_from_log_computes_churn_co_change_and_filters_mega_commits() {
        let mut a = base_file("src/a.rs", "rust", NodeKind::File);
        a.nodes[0].meta.insert("repo".to_string(), json!("core"));
        let b = base_file("src/b.rs", "rust", NodeKind::File);
        let mut c = base_file("src/c.rs", "rust", NodeKind::File);
        c.nodes.clear(); // verify fallback file node creation when base lacks a file node
        let md = base_file("README.md", "markdown", NodeKind::Document);
        let unused = base_file("src/unused.rs", "rust", NodeKind::File);
        let base = vec![a, b, c, md, unused];

        // Commit 1 (ts 100): a, b, unknown -> co-change (a, b)
        // Commit 2 (ts 300): ./src/a.rs, b, README.md (blank line after header) -> co-changes
        // Commit 3 (ts 200): 4 files (> max_files_per_commit=3) -> churn only, no co-change
        let log = "\
LATTICE_COMMIT:c1:1700000100
src/a.rs
src/b.rs
untracked/ignored.rs

LATTICE_COMMIT:c2:1700000300

./src/a.rs
src/b.rs
README.md

LATTICE_COMMIT:c3:1700000200
src/a.rs
src/b.rs
src/c.rs
README.md
";
        let cfg = GitHistoryConfig {
            max_commits: 10,
            min_co_changes: 2,
            max_files_per_commit: 3,
        };
        let out = build_git_extractions_from_log(log, &base, &cfg);

        // Permutation invariance check
        let mut rev = base.clone();
        rev.reverse();
        let out_rev = build_git_extractions_from_log(log, &rev, &cfg);
        assert_eq!(format!("{out:?}"), format!("{out_rev:?}"));

        let files: Vec<&str> = out.iter().map(|e| e.source_file.as_str()).collect();
        assert_eq!(files, vec!["README.md", "src/a.rs", "src/b.rs", "src/c.rs"]);

        let md_ext = &out[0];
        assert_eq!(md_ext.nodes[0].kind, NodeKind::Document);
        assert_eq!(md_ext.nodes[0].meta["git_commits"], 2);
        assert_eq!(md_ext.nodes[0].meta["git_last_commit_ts"], 1700000300);
        assert!(md_ext.edges.is_empty());

        let a_ext = &out[1];
        assert_eq!(a_ext.content_hash, "hash:src/a.rs");
        assert_eq!(a_ext.nodes[0].meta["repo"], "core");
        assert_eq!(a_ext.nodes[0].meta["git_commits"], 3);
        assert_eq!(a_ext.nodes[0].meta["git_last_commit_ts"], 1700000300);
        assert_eq!(a_ext.edges.len(), 1);
        let edge = &a_ext.edges[0];
        validate_provenance(edge).unwrap();
        assert_eq!(edge.source, file_node_id("src/a.rs"));
        assert_eq!(edge.target, file_node_id("src/b.rs"));
        assert_eq!(edge.relation, EdgeKind::References);
        assert_eq!(edge.confidence, Confidence::Inferred);
        assert!((edge.confidence_score - 0.5).abs() < 1e-6);
        assert_eq!(edge.meta["kind"], "git_co_change");
        assert_eq!(edge.meta["co_change_commits"], 2);

        let c_ext = &out[3];
        assert_eq!(c_ext.nodes[0].id, file_node_id("src/c.rs"));
        assert_eq!(c_ext.nodes[0].label, "c.rs");
        assert_eq!(c_ext.nodes[0].kind, NodeKind::File);
        assert_eq!(c_ext.nodes[0].meta["git_commits"], 1);
        assert_eq!(c_ext.nodes[0].meta["git_last_commit_ts"], 1700000200);

        // max_commits limit excludes c3
        let capped_cfg = GitHistoryConfig {
            max_commits: 2,
            ..cfg
        };
        let capped = build_git_extractions_from_log(log, &base, &capped_cfg);
        assert!(!capped.iter().any(|e| e.source_file == "src/c.rs"));
        let capped_a = capped.iter().find(|e| e.source_file == "src/a.rs").unwrap();
        // commits_a=2, commits_b=2, co=2 -> raw Jaccard 1.0 clamped to 0.95
        assert!((capped_a.edges[0].confidence_score - 0.95).abs() < 1e-6);
    }

    #[test]
    fn non_git_and_unborn_git_tempdir_return_empty() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("a.rs"), "pub fn a() {}\n").unwrap();
        let base = vec![base_file("a.rs", "rust", NodeKind::File)];

        let ext = GitHistoryCorpusExtractor::default();
        assert!(ext.extract_corpus(dir.path(), &base).unwrap().is_empty());

        run_git(dir.path(), &["init"]);
        assert!(ext.extract_corpus(dir.path(), &base).unwrap().is_empty());
    }

    #[test]
    fn real_git_repo_three_commits_produces_churn_and_co_change_edge() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        run_git(root, &["init"]);
        run_git(root, &["config", "user.name", "Lattice Test"]);
        run_git(root, &["config", "user.email", "test@lattice.local"]);
        run_git(root, &["config", "commit.gpgsign", "false"]);

        fs::write(root.join("a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(root.join("b.rs"), "pub fn b() {}\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-m", "commit 1"]);

        fs::write(root.join("a.rs"), "pub fn a() { /* v2 */ }\n").unwrap();
        fs::write(root.join("b.rs"), "pub fn b() { /* v2 */ }\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-m", "commit 2"]);

        fs::write(root.join("a.rs"), "pub fn a() { /* v3 */ }\n").unwrap();
        fs::write(root.join("c.rs"), "pub fn c() {}\n").unwrap();
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-m", "commit 3"]);

        let base = vec![
            base_file("a.rs", "rust", NodeKind::File),
            base_file("b.rs", "rust", NodeKind::File),
            base_file("c.rs", "rust", NodeKind::File),
        ];

        let out = GitHistoryCorpusExtractor::default()
            .extract_corpus(root, &base)
            .unwrap();
        assert_eq!(out.len(), 3);

        let ext_a = out.iter().find(|e| e.source_file == "a.rs").unwrap();
        let ext_b = out.iter().find(|e| e.source_file == "b.rs").unwrap();
        let ext_c = out.iter().find(|e| e.source_file == "c.rs").unwrap();

        assert_eq!(ext_a.nodes[0].meta["git_commits"], 3);
        assert!(ext_a.nodes[0].meta["git_last_commit_ts"].as_u64().unwrap() > 0);
        assert_eq!(ext_b.nodes[0].meta["git_commits"], 2);
        assert_eq!(ext_c.nodes[0].meta["git_commits"], 1);

        assert_eq!(ext_a.edges.len(), 1);
        let edge = &ext_a.edges[0];
        validate_provenance(edge).unwrap();
        assert_eq!(edge.source, file_node_id("a.rs"));
        assert_eq!(edge.target, file_node_id("b.rs"));
        assert_eq!(edge.meta["kind"], "git_co_change");
        assert_eq!(edge.meta["co_change_commits"], 2);
    }
}
