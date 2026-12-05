use crate::index::GraphIndex;
use crate::resolvers::{RefResolver, ResolvedRef};
use lattice_core::{
    normalize_rel, Confidence, EdgeKind, Node, PendingRef, ServiceDescriptor, ServiceKind,
    GRAPH_SCHEMA_VERSION,
};

/// Manifest-backed cross-package and cross-repo reference resolver for Cargo, Dart, Go, and Proto.
#[derive(Debug, Default, Clone, Copy)]
pub struct ManifestRefResolver;

impl RefResolver for ManifestRefResolver {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.resolver.manifest".to_string(),
            kind: ServiceKind::Resolver,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 25,
            capabilities: vec![
                "manifest".to_string(),
                "cargo".to_string(),
                "dart".to_string(),
                "go".to_string(),
                "proto".to_string(),
                "cross_repo".to_string(),
            ],
        }
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        if !matches!(pref.relation, EdgeKind::Imports) {
            return None;
        }
        let raw_target = pref.target_name.trim();
        if raw_target.is_empty() {
            return None;
        }

        let resolved = if let Some(rest) = raw_target.strip_prefix("manifest:") {
            resolve_manifest_pending_ref(pref, rest, idx)
        } else {
            let lang = idx.node(&pref.from_id)?.language.to_ascii_lowercase();
            match lang.as_str() {
                "dart" => resolve_dart_source_import(pref, idx),
                "rust" => resolve_rust_source_import(pref, idx),
                "go" => resolve_go_source_import(pref, idx),
                "proto" | "protobuf" => resolve_proto_source_import(pref, idx),
                _ => None,
            }
        }?;

        if resolved.target_id == pref.from_id {
            return None;
        }
        Some(resolved)
    }
}

fn normalize_pkg_key(ecosystem: &str, name: &str) -> String {
    match ecosystem.trim().to_ascii_lowercase().as_str() {
        "cargo" => name.trim().to_ascii_lowercase().replace('-', "_"),
        "dart" => name.trim().to_ascii_lowercase(),
        "go" | "proto" => name
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim()
            .to_string(),
        _ => name.trim().to_ascii_lowercase(),
    }
}

fn package_root_of(idx: &GraphIndex, pkg_node_id: &str) -> String {
    idx.node(pkg_node_id)
        .and_then(|n| n.meta.get("package_root"))
        .and_then(|v| v.as_str())
        .map(normalize_rel)
        .unwrap_or_default()
}

fn join_root_rel(root: &str, rel: &str) -> String {
    let r = normalize_rel(root);
    let r = r.trim_end_matches('/');
    let sub = normalize_rel(rel);
    let sub = sub.trim_start_matches('/');
    match (r.is_empty(), sub.is_empty()) {
        (true, true) => String::new(),
        (true, false) => sub.to_string(),
        (false, true) => r.to_string(),
        (false, false) => format!("{r}/{sub}"),
    }
}

fn resolve_relative_path(source_file: &str, rel_target: &str) -> String {
    let norm_src = normalize_rel(source_file);
    let mut parts: Vec<&str> = match norm_src.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.split('/').collect(),
        _ => Vec::new(),
    };
    let norm_target = normalize_rel(rel_target);
    for seg in norm_target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn unique_suffix_match(idx: &GraphIndex, suffix: &str) -> Option<String> {
    let norm = normalize_rel(suffix);
    if norm.is_empty() {
        return None;
    }
    let slash_suffix = format!("/{norm}");
    let mut matches: Vec<&str> = idx
        .file_id_by_path
        .iter()
        .filter(|(p, _)| *p == &norm || p.ends_with(&slash_suffix))
        .map(|(_, id)| id.as_str())
        .collect();
    matches.sort_unstable();
    matches.dedup();
    if matches.len() == 1 {
        Some(matches[0].to_string())
    } else {
        None
    }
}

fn resolve_manifest_pending_ref(
    pref: &PendingRef,
    rest: &str,
    idx: &GraphIndex,
) -> Option<ResolvedRef> {
    let (eco_raw, target_raw) = rest.split_once(':')?;
    let eco = eco_raw.trim().to_ascii_lowercase();
    let target = target_raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim();
    if eco.is_empty() || target.is_empty() {
        return None;
    }

    if eco == "proto" && target.ends_with(".proto") {
        let resolved = if target.starts_with("./") || target.starts_with("../") {
            resolve_relative_path(&pref.source_file, target)
        } else {
            normalize_rel(target)
        };
        if let Some(fid) = idx.file_id(&resolved) {
            if fid != pref.from_id {
                return Some(ResolvedRef {
                    target_id: fid.to_string(),
                    confidence: Confidence::Extracted,
                    score: 0.96,
                    resolver: "manifest",
                });
            }
        }
        if let Some(fid) = unique_suffix_match(idx, &resolved) {
            if fid != pref.from_id {
                return Some(ResolvedRef {
                    target_id: fid,
                    confidence: Confidence::Extracted,
                    score: 0.96,
                    resolver: "manifest",
                });
            }
        }
        return None;
    }

    let norm_target = normalize_pkg_key(&eco, target);
    let key = format!("{eco}:{norm_target}");
    let targets = idx.package_targets(&key)?;
    if targets.len() == 1 && targets[0] != pref.from_id {
        return Some(ResolvedRef {
            target_id: targets[0].clone(),
            confidence: Confidence::Extracted,
            score: 0.98,
            resolver: "manifest",
        });
    }
    None
}

fn clean_dart_import(raw: &str) -> String {
    let mut s = raw.trim();
    for kw in ["import ", "export ", "part "] {
        if let Some(rest) = s.strip_prefix(kw) {
            s = rest.trim_start();
            break;
        }
    }
    s = s.trim_end_matches(';').trim();
    if let Some(quoted) = extract_leading_quoted(s) {
        return quoted;
    }
    s.trim_matches(|c| c == '\'' || c == '"').trim().to_string()
}

fn extract_leading_quoted(s: &str) -> Option<String> {
    let first = s.chars().next()?;
    if first != '\'' && first != '"' {
        return None;
    }
    let rest = &s[1..];
    let end = rest.find(first)?;
    Some(rest[..end].trim().to_string())
}

fn resolve_dart_source_import(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let cleaned = clean_dart_import(&pref.target_name);
    let rest = cleaned.strip_prefix("package:")?;
    let (pkg, rel_raw) = rest.split_once('/')?;
    let pkg_norm = normalize_pkg_key("dart", pkg);
    let rel = normalize_rel(rel_raw);
    if pkg_norm.is_empty() || rel.is_empty() {
        return None;
    }

    let key = format!("dart:{pkg_norm}");
    let targets = idx.package_targets(&key)?;
    if targets.len() != 1 {
        return None;
    }
    let pkg_node_id = &targets[0];
    let pkg_root = package_root_of(idx, pkg_node_id);

    let lib_cand = join_root_rel(&pkg_root, &format!("lib/{rel}"));
    if let Some(fid) = idx.file_id(&lib_cand) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "manifest",
            });
        }
    }

    let root_cand = join_root_rel(&pkg_root, &rel);
    if let Some(fid) = idx.file_id(&root_cand) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid.to_string(),
                confidence: Confidence::Extracted,
                score: 0.94,
                resolver: "manifest",
            });
        }
    }

    if !pkg_root.is_empty() {
        if let Some(fid) = unique_suffix_match(idx, &lib_cand) {
            if fid != pref.from_id {
                return Some(ResolvedRef {
                    target_id: fid,
                    confidence: Confidence::Inferred,
                    score: 0.90,
                    resolver: "manifest",
                });
            }
        }
    }
    if let Some(fid) = unique_suffix_match(idx, &format!("lib/{rel}")) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid,
                confidence: Confidence::Inferred,
                score: 0.90,
                resolver: "manifest",
            });
        }
    }
    if let Some(fid) = unique_suffix_match(idx, &rel) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid,
                confidence: Confidence::Inferred,
                score: 0.90,
                resolver: "manifest",
            });
        }
    }

    if pkg_node_id != &pref.from_id {
        return Some(ResolvedRef {
            target_id: pkg_node_id.clone(),
            confidence: Confidence::Inferred,
            score: 0.88,
            resolver: "manifest",
        });
    }
    None
}

fn resolve_rust_source_import(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let mut s = pref.target_name.trim();
    for prefix in ["pub(crate) ", "pub(super) ", "pub(self) ", "pub "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            break;
        }
    }
    if let Some(rest) = s.strip_prefix("use ") {
        s = rest.trim_start();
    } else if let Some(rest) = s.strip_prefix("extern crate ") {
        s = rest.trim_start();
    }
    s = s.trim_end_matches(';').trim();
    if !s.contains('{') {
        if let Some((before_as, _)) = s.split_once(" as ") {
            s = before_as.trim();
        }
    }
    s = s.trim_end_matches("::*").trim_end_matches("::").trim();
    s = s.trim_start_matches("::").trim();
    if s.is_empty() {
        return None;
    }

    let mut segs_iter = s.split("::");
    let first = segs_iter.next()?.trim();
    if first.is_empty() || first.starts_with('{') || first.contains(char::is_whitespace) {
        return None;
    }
    if matches!(first, "crate" | "self" | "super" | "std" | "core" | "alloc") {
        return None;
    }

    let crate_norm = normalize_pkg_key("cargo", first);
    let key = format!("cargo:{crate_norm}");
    let targets = idx.package_targets(&key)?;
    if targets.len() != 1 {
        return None;
    }
    let pkg_node_id = &targets[0];
    let pkg_root = package_root_of(idx, pkg_node_id);

    let mut subpath: Vec<&str> = Vec::new();
    for seg in segs_iter {
        let seg = seg.trim();
        if seg.is_empty() || seg == "*" || seg.starts_with('{') {
            break;
        }
        let clean = seg.split(" as ").next().unwrap_or(seg).trim();
        if clean.is_empty() || clean.contains('{') {
            break;
        }
        subpath.push(clean);
    }

    if let Some(hit) = match_rust_subpath(idx, &pkg_root, &subpath, &pref.from_id, 0.96) {
        return Some(hit);
    }
    if subpath.len() > 1 {
        if let Some(hit) = match_rust_subpath(
            idx,
            &pkg_root,
            &subpath[..subpath.len() - 1],
            &pref.from_id,
            0.95,
        ) {
            return Some(hit);
        }
    }

    let lib_cand = join_root_rel(&pkg_root, "src/lib.rs");
    if let Some(fid) = idx.file_id(&lib_cand) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid.to_string(),
                confidence: Confidence::Extracted,
                score: 0.94,
                resolver: "manifest",
            });
        }
    }

    if pkg_node_id != &pref.from_id {
        return Some(ResolvedRef {
            target_id: pkg_node_id.clone(),
            confidence: Confidence::Extracted,
            score: 0.94,
            resolver: "manifest",
        });
    }
    None
}

fn match_rust_subpath(
    idx: &GraphIndex,
    pkg_root: &str,
    subpath: &[&str],
    from_id: &str,
    score: f32,
) -> Option<ResolvedRef> {
    if subpath.is_empty() {
        return None;
    }
    let joined = subpath.join("/");
    for cand in [
        join_root_rel(pkg_root, &format!("src/{joined}.rs")),
        join_root_rel(pkg_root, &format!("src/{joined}/mod.rs")),
    ] {
        if let Some(fid) = idx.file_id(&cand) {
            if fid != from_id {
                return Some(ResolvedRef {
                    target_id: fid.to_string(),
                    confidence: Confidence::Extracted,
                    score,
                    resolver: "manifest",
                });
            }
        }
    }
    None
}

fn clean_go_import(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("import ") {
        s = rest.trim_start();
    }
    s = s.trim_end_matches(';').trim();
    if let Some(start) = s.find('"') {
        let rest = &s[start + 1..];
        if let Some(end) = rest.find('"') {
            return rest[..end].trim().to_string();
        }
    }
    if let Some(start) = s.find('`') {
        let rest = &s[start + 1..];
        if let Some(end) = rest.find('`') {
            return rest[..end].trim().to_string();
        }
    }
    s.trim_matches(|c| c == '"' || c == '`' || c == '\'')
        .trim()
        .to_string()
}

fn resolve_go_source_import(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let import_path = clean_go_import(&pref.target_name);
    if import_path.is_empty() || import_path.starts_with("./") || import_path.starts_with("../") {
        return None;
    }

    let mut best_len = 0usize;
    let mut best_matches: Vec<(&Node, &str)> = Vec::new();
    for node in idx.package_nodes() {
        let is_go = node.meta.get("package_ecosystem").and_then(|v| v.as_str()) == Some("go");
        if !is_go {
            continue;
        }
        let mod_path = node
            .meta
            .get("package_name")
            .and_then(|v| v.as_str())
            .unwrap_or(&node.label)
            .trim();
        if mod_path.is_empty() {
            continue;
        }
        let prefix_match = import_path == mod_path
            || (import_path.len() > mod_path.len()
                && import_path.starts_with(mod_path)
                && import_path.as_bytes()[mod_path.len()] == b'/');
        if !prefix_match {
            continue;
        }
        if mod_path.len() > best_len {
            best_len = mod_path.len();
            best_matches.clear();
            best_matches.push((node, mod_path));
        } else if mod_path.len() == best_len {
            best_matches.push((node, mod_path));
        }
    }

    if best_matches.len() != 1 {
        return None;
    }

    let (pkg_node, mod_path) = best_matches[0];
    let subpkg = import_path
        .strip_prefix(mod_path)
        .unwrap_or("")
        .trim_start_matches('/');
    let pkg_root = pkg_node
        .meta
        .get("package_root")
        .and_then(|v| v.as_str())
        .map(normalize_rel)
        .unwrap_or_default();
    let target_dir = join_root_rel(&pkg_root, subpkg);

    let mut dir_files: Vec<(&str, &str)> = idx
        .file_id_by_path
        .iter()
        .filter_map(|(path, id)| {
            if id == &pref.from_id || !path.ends_with(".go") || path.ends_with("_test.go") {
                return None;
            }
            let (dir, file) = match path.rsplit_once('/') {
                Some((d, f)) => (d, f),
                None => ("", path.as_str()),
            };
            if dir == target_dir.as_str() {
                Some((file, id.as_str()))
            } else {
                None
            }
        })
        .collect();
    dir_files.sort_unstable();
    dir_files.dedup();

    if !dir_files.is_empty() {
        let preferred_name = subpkg
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| format!("{s}.go"));
        let chosen = preferred_name
            .as_deref()
            .and_then(|pname| {
                dir_files
                    .iter()
                    .find(|(file, _)| *file == pname)
                    .map(|(_, id)| *id)
            })
            .unwrap_or(dir_files[0].1);
        return Some(ResolvedRef {
            target_id: chosen.to_string(),
            confidence: Confidence::Extracted,
            score: 0.95,
            resolver: "manifest",
        });
    }

    if pkg_node.id != pref.from_id {
        return Some(ResolvedRef {
            target_id: pkg_node.id.clone(),
            confidence: Confidence::Extracted,
            score: 0.95,
            resolver: "manifest",
        });
    }
    None
}

fn clean_proto_import(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("import ") {
        s = rest.trim_start();
    }
    if let Some(rest) = s
        .strip_prefix("public ")
        .or_else(|| s.strip_prefix("weak "))
    {
        s = rest.trim_start();
    }
    s = s.trim_end_matches(';').trim();
    s.trim_matches(|c| c == '"' || c == '\'').trim().to_string()
}

fn resolve_proto_source_import(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let cleaned = clean_proto_import(&pref.target_name);
    if cleaned.is_empty() {
        return None;
    }
    let resolved = if cleaned.starts_with("./") || cleaned.starts_with("../") {
        resolve_relative_path(&pref.source_file, &cleaned)
    } else {
        normalize_rel(&cleaned)
    };
    if let Some(fid) = idx.file_id(&resolved) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid.to_string(),
                confidence: Confidence::Extracted,
                score: 0.95,
                resolver: "manifest",
            });
        }
    }
    if let Some(fid) = unique_suffix_match(idx, &resolved) {
        if fid != pref.from_id {
            return Some(ResolvedRef {
                target_id: fid,
                confidence: Confidence::Extracted,
                score: 0.95,
                resolver: "manifest",
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{file_node_id, symbol_node_id, FileExtraction, NodeKind};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn file_node(path: &str, lang: &str) -> Node {
        Node {
            id: file_node_id(path),
            label: path.rsplit('/').next().unwrap_or(path).to_string(),
            kind: NodeKind::File,
            language: lang.to_string(),
            source_file: path.to_string(),
            line: 1,
            end_line: Some(10),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        }
    }

    fn pkg_node(
        manifest_path: &str,
        eco: &str,
        pkg_name: &str,
        pkg_name_norm: &str,
        pkg_root: &str,
        line: usize,
    ) -> Node {
        let mut meta = BTreeMap::new();
        meta.insert("package_ecosystem".to_string(), json!(eco));
        meta.insert("package_name".to_string(), json!(pkg_name));
        meta.insert("package_name_norm".to_string(), json!(pkg_name_norm));
        meta.insert("package_root".to_string(), json!(pkg_root));
        meta.insert("manifest_path".to_string(), json!(manifest_path));
        Node {
            id: symbol_node_id(manifest_path, None, &format!("pkg:{eco}:{pkg_name}"), line),
            label: pkg_name.to_string(),
            kind: NodeKind::Module,
            language: eco.to_string(),
            source_file: manifest_path.to_string(),
            line,
            end_line: None,
            community: None,
            signature: None,
            meta,
        }
    }

    fn ext(path: &str, lang: &str, nodes: Vec<Node>) -> FileExtraction {
        FileExtraction {
            source_file: path.to_string(),
            language: lang.to_string(),
            content_hash: "h".to_string(),
            extractor_id: "test".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes,
            edges: Vec::new(),
            pending_refs: Vec::new(),
        }
    }

    #[test]
    fn descriptor_and_basic_guards() {
        let desc = ManifestRefResolver.descriptor();
        assert_eq!(desc.id, "graph.resolver.manifest");
        assert_eq!(desc.kind, ServiceKind::Resolver);
        assert_eq!(desc.priority, 25);
        assert!(desc.capabilities.contains(&"cross_repo".to_string()));

        let core_pkg = pkg_node(
            "crates/lattice-core/Cargo.toml",
            "cargo",
            "lattice-core",
            "lattice_core",
            "crates/lattice-core",
            2,
        );
        let idx = GraphIndex::build(&[ext(
            "crates/lattice-core/Cargo.toml",
            "cargo",
            vec![
                file_node("crates/lattice-core/Cargo.toml", "cargo"),
                core_pkg.clone(),
            ],
        )]);

        // Non-Imports edges are ignored.
        assert!(ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: "file:crates/app/Cargo.toml".into(),
                    target_name: "manifest:cargo:lattice_core".into(),
                    relation: EdgeKind::Calls,
                    source_file: "crates/app/Cargo.toml".into(),
                    line: 5,
                },
                &idx,
            )
            .is_none());

        // Self-reference is skipped.
        assert!(ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: core_pkg.id,
                    target_name: "manifest:cargo:lattice_core".into(),
                    relation: EdgeKind::Imports,
                    source_file: "crates/lattice-core/Cargo.toml".into(),
                    line: 5,
                },
                &idx,
            )
            .is_none());
    }

    #[test]
    fn resolves_manifest_and_source_imports_across_ecosystems() {
        let cargo_core = pkg_node(
            "repo_a/crates/lattice-core/Cargo.toml",
            "cargo",
            "lattice-core",
            "lattice_core",
            "repo_a/crates/lattice-core",
            2,
        );
        let cargo_app = pkg_node(
            "repo_b/Cargo.toml",
            "cargo",
            "demo-app",
            "demo_app",
            "repo_b",
            2,
        );
        let cargo_leaf_only = pkg_node(
            "repo_c/Cargo.toml",
            "cargo",
            "leaf-only",
            "leaf_only",
            "repo_c",
            2,
        );

        let dart_core = pkg_node(
            "flutter_mfe/packages/core_pkg/pubspec.yaml",
            "dart",
            "mfe_core",
            "mfe_core",
            "flutter_mfe/packages/core_pkg",
            1,
        );
        let dart_app = pkg_node(
            "flutter_mfe/apps/host/pubspec.yaml",
            "dart",
            "host_app",
            "host_app",
            "flutter_mfe/apps/host",
            1,
        );
        let dart_manifest_only = pkg_node(
            "flutter_mfe/packages/empty_pkg/pubspec.yaml",
            "dart",
            "empty_pkg",
            "empty_pkg",
            "flutter_mfe/packages/empty_pkg",
            1,
        );

        let go_mod = pkg_node(
            "rivet/go/go.mod",
            "go",
            "github.com/Milestones-Media-Group-LLC/rivet/go",
            "github.com/Milestones-Media-Group-LLC/rivet/go",
            "rivet/go",
            1,
        );
        let go_sub_mod = pkg_node(
            "rivet/go/cmd/cli/go.mod",
            "go",
            "github.com/Milestones-Media-Group-LLC/rivet/go/cmd/cli",
            "github.com/Milestones-Media-Group-LLC/rivet/go/cmd/cli",
            "rivet/go/cmd/cli",
            1,
        );

        let proto_pkg = pkg_node(
            "protos/rivet/v1/common.proto",
            "proto",
            "rivet.v1",
            "rivet.v1",
            "protos/rivet/v1",
            2,
        );

        let idx = GraphIndex::build(&[
            ext(
                "repo_a/crates/lattice-core/Cargo.toml",
                "cargo",
                vec![
                    file_node("repo_a/crates/lattice-core/Cargo.toml", "cargo"),
                    cargo_core.clone(),
                ],
            ),
            ext(
                "repo_a/crates/lattice-core/src/lib.rs",
                "rust",
                vec![file_node("repo_a/crates/lattice-core/src/lib.rs", "rust")],
            ),
            ext(
                "repo_a/crates/lattice-core/src/service.rs",
                "rust",
                vec![file_node(
                    "repo_a/crates/lattice-core/src/service.rs",
                    "rust",
                )],
            ),
            ext(
                "repo_b/Cargo.toml",
                "cargo",
                vec![file_node("repo_b/Cargo.toml", "cargo"), cargo_app.clone()],
            ),
            ext(
                "repo_b/src/main.rs",
                "rust",
                vec![file_node("repo_b/src/main.rs", "rust")],
            ),
            ext(
                "repo_c/Cargo.toml",
                "cargo",
                vec![
                    file_node("repo_c/Cargo.toml", "cargo"),
                    cargo_leaf_only.clone(),
                ],
            ),
            ext(
                "flutter_mfe/packages/core_pkg/pubspec.yaml",
                "dart",
                vec![
                    file_node("flutter_mfe/packages/core_pkg/pubspec.yaml", "dart"),
                    dart_core.clone(),
                ],
            ),
            ext(
                "flutter_mfe/packages/core_pkg/lib/src/bus.dart",
                "dart",
                vec![file_node(
                    "flutter_mfe/packages/core_pkg/lib/src/bus.dart",
                    "dart",
                )],
            ),
            ext(
                "flutter_mfe/apps/host/pubspec.yaml",
                "dart",
                vec![
                    file_node("flutter_mfe/apps/host/pubspec.yaml", "dart"),
                    dart_app.clone(),
                ],
            ),
            ext(
                "flutter_mfe/apps/host/lib/main.dart",
                "dart",
                vec![file_node("flutter_mfe/apps/host/lib/main.dart", "dart")],
            ),
            ext(
                "flutter_mfe/packages/empty_pkg/pubspec.yaml",
                "dart",
                vec![
                    file_node("flutter_mfe/packages/empty_pkg/pubspec.yaml", "dart"),
                    dart_manifest_only.clone(),
                ],
            ),
            ext(
                "rivet/go/go.mod",
                "go",
                vec![file_node("rivet/go/go.mod", "go"), go_mod.clone()],
            ),
            ext(
                "rivet/go/internal/auth/auth.go",
                "go",
                vec![file_node("rivet/go/internal/auth/auth.go", "go")],
            ),
            ext(
                "rivet/go/internal/auth/token.go",
                "go",
                vec![file_node("rivet/go/internal/auth/token.go", "go")],
            ),
            ext(
                "rivet/go/cmd/cli/go.mod",
                "go",
                vec![
                    file_node("rivet/go/cmd/cli/go.mod", "go"),
                    go_sub_mod.clone(),
                ],
            ),
            ext(
                "rivet/go/cmd/server/main.go",
                "go",
                vec![file_node("rivet/go/cmd/server/main.go", "go")],
            ),
            ext(
                "protos/rivet/v1/common.proto",
                "protobuf",
                vec![
                    file_node("protos/rivet/v1/common.proto", "protobuf"),
                    proto_pkg.clone(),
                ],
            ),
            ext(
                "rivet/proto/service.proto",
                "protobuf",
                vec![file_node("rivet/proto/service.proto", "protobuf")],
            ),
        ]);

        // 1. manifest:<eco>:<target>
        let cargo_manifest_edge = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: cargo_app.id.clone(),
                    target_name: "manifest:cargo:lattice_core".into(),
                    relation: EdgeKind::Imports,
                    source_file: "repo_b/Cargo.toml".into(),
                    line: 5,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(cargo_manifest_edge.target_id, cargo_core.id);
        assert_eq!(cargo_manifest_edge.confidence, Confidence::Extracted);
        assert_eq!(cargo_manifest_edge.score, 0.98);
        assert_eq!(cargo_manifest_edge.resolver, "manifest");

        let dart_manifest_edge = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: dart_app.id,
                    target_name: "manifest:dart:mfe_core".into(),
                    relation: EdgeKind::Imports,
                    source_file: "flutter_mfe/apps/host/pubspec.yaml".into(),
                    line: 4,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(dart_manifest_edge.target_id, dart_core.id);
        assert_eq!(dart_manifest_edge.score, 0.98);

        let proto_manifest_file = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("rivet/proto/service.proto"),
                    target_name: "manifest:proto:rivet/v1/common.proto".into(),
                    relation: EdgeKind::Imports,
                    source_file: "rivet/proto/service.proto".into(),
                    line: 3,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            proto_manifest_file.target_id,
            file_node_id("protos/rivet/v1/common.proto")
        );
        assert_eq!(proto_manifest_file.score, 0.96);

        let proto_manifest_pkg = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("rivet/proto/service.proto"),
                    target_name: "manifest:proto:rivet.v1".into(),
                    relation: EdgeKind::Imports,
                    source_file: "rivet/proto/service.proto".into(),
                    line: 4,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(proto_manifest_pkg.target_id, proto_pkg.id);
        assert_eq!(proto_manifest_pkg.score, 0.98);

        // 2. Dart source import (dir name `core_pkg` != package name `mfe_core`)
        let dart_src = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("flutter_mfe/apps/host/lib/main.dart"),
                    target_name: "'package:mfe_core/src/bus.dart'".into(),
                    relation: EdgeKind::Imports,
                    source_file: "flutter_mfe/apps/host/lib/main.dart".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            dart_src.target_id,
            file_node_id("flutter_mfe/packages/core_pkg/lib/src/bus.dart")
        );
        assert_eq!(dart_src.confidence, Confidence::Extracted);
        assert_eq!(dart_src.score, 0.96);

        let dart_pkg_fallback = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("flutter_mfe/apps/host/lib/main.dart"),
                    target_name: "import 'package:empty_pkg/missing.dart';".into(),
                    relation: EdgeKind::Imports,
                    source_file: "flutter_mfe/apps/host/lib/main.dart".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(dart_pkg_fallback.target_id, dart_manifest_only.id);
        assert_eq!(dart_pkg_fallback.confidence, Confidence::Inferred);
        assert_eq!(dart_pkg_fallback.score, 0.88);

        // 3. Rust source imports
        let rust_sub = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("repo_b/src/main.rs"),
                    target_name: "lattice_core::service::ServiceDescriptor".into(),
                    relation: EdgeKind::Imports,
                    source_file: "repo_b/src/main.rs".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            rust_sub.target_id,
            file_node_id("repo_a/crates/lattice-core/src/service.rs")
        );
        assert_eq!(rust_sub.confidence, Confidence::Extracted);

        let rust_lib = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("repo_b/src/main.rs"),
                    target_name: "use lattice_core::Node;".into(),
                    relation: EdgeKind::Imports,
                    source_file: "repo_b/src/main.rs".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            rust_lib.target_id,
            file_node_id("repo_a/crates/lattice-core/src/lib.rs")
        );

        let rust_pkg_fallback = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("repo_b/src/main.rs"),
                    target_name: "leaf_only::Something".into(),
                    relation: EdgeKind::Imports,
                    source_file: "repo_b/src/main.rs".into(),
                    line: 3,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(rust_pkg_fallback.target_id, cargo_leaf_only.id);
        assert_eq!(rust_pkg_fallback.confidence, Confidence::Extracted);
        assert_eq!(rust_pkg_fallback.score, 0.94);

        // std / crate / super / self must be skipped.
        for skipped in ["std::fs", "crate::util", "super::foo", "self::bar"] {
            assert!(ManifestRefResolver
                .resolve(
                    &PendingRef {
                        from_id: file_node_id("repo_b/src/main.rs"),
                        target_name: skipped.into(),
                        relation: EdgeKind::Imports,
                        source_file: "repo_b/src/main.rs".into(),
                        line: 4,
                    },
                    &idx,
                )
                .is_none());
        }

        // 4. Go source imports (longest prefix match + subpackage file / module node fallback)
        let go_subpkg = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("rivet/go/cmd/server/main.go"),
                    target_name: "\"github.com/Milestones-Media-Group-LLC/rivet/go/internal/auth\""
                        .into(),
                    relation: EdgeKind::Imports,
                    source_file: "rivet/go/cmd/server/main.go".into(),
                    line: 5,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            go_subpkg.target_id,
            file_node_id("rivet/go/internal/auth/auth.go")
        );
        assert_eq!(go_subpkg.confidence, Confidence::Extracted);
        assert_eq!(go_subpkg.score, 0.95);

        let go_longest = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("rivet/go/cmd/server/main.go"),
                    target_name: "\"github.com/Milestones-Media-Group-LLC/rivet/go/cmd/cli/sub\""
                        .into(),
                    relation: EdgeKind::Imports,
                    source_file: "rivet/go/cmd/server/main.go".into(),
                    line: 6,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(go_longest.target_id, go_sub_mod.id);
        assert_eq!(go_longest.confidence, Confidence::Extracted);

        // 5. Proto source import across repos (protobuf language emitted by ProtoExtractor)
        let proto_cross = ManifestRefResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("rivet/proto/service.proto"),
                    target_name: "import public \"rivet/v1/common.proto\";".into(),
                    relation: EdgeKind::Imports,
                    source_file: "rivet/proto/service.proto".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            proto_cross.target_id,
            file_node_id("protos/rivet/v1/common.proto")
        );
        assert_eq!(proto_cross.confidence, Confidence::Extracted);
        assert_eq!(proto_cross.score, 0.95);
    }
}
