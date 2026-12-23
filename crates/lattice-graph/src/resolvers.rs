use crate::index::GraphIndex;
use lattice_core::{
    normalize_rel, Confidence, EdgeKind, PendingRef, ServiceDescriptor, ServiceKind,
    GRAPH_SCHEMA_VERSION,
};

/// Result of resolving a [`PendingRef`] to a target node ID with provenance confidence.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRef {
    pub target_id: String,
    pub confidence: Confidence,
    pub score: f32,
    pub resolver: &'static str,
}

/// Pluggable reference-resolution microservice contract.
pub trait RefResolver: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef>;
}

impl<T: RefResolver + ?Sized> RefResolver for Box<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        (**self).descriptor()
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        (**self).resolve(pref, idx)
    }
}

/// Resolves exact SCIP symbol strings via `Node.meta["scip_symbol"]`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ScipRefResolver;

impl RefResolver for ScipRefResolver {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.resolver.scip".to_string(),
            kind: ServiceKind::Resolver,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 10,
            capabilities: vec!["scip".to_string()],
        }
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        let target_id = idx.scip_target(&pref.target_name)?;
        if target_id == pref.from_id {
            return None;
        }
        Some(ResolvedRef {
            target_id: target_id.to_string(),
            confidence: Confidence::Extracted,
            score: 1.0,
            resolver: "scip",
        })
    }
}

/// Language-aware import path resolver for Dart, Rust, JS/TS, Python, Go, and Proto.
#[derive(Debug, Default, Clone, Copy)]
pub struct LangAwareResolver;

impl RefResolver for LangAwareResolver {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.resolver.lang_aware".to_string(),
            kind: ServiceKind::Resolver,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 20,
            capabilities: vec![
                "dart".to_string(),
                "rust".to_string(),
                "javascript".to_string(),
                "typescript".to_string(),
                "python".to_string(),
                "go".to_string(),
                "proto".to_string(),
                "html".to_string(),
                "css".to_string(),
            ],
        }
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        if !matches!(pref.relation, EdgeKind::Imports) {
            return None;
        }
        let lang = idx.node(&pref.from_id)?.language.to_ascii_lowercase();
        let resolved = match lang.as_str() {
            "dart" => resolve_dart(pref, idx),
            "rust" => resolve_rust(pref, idx),
            "javascript" | "typescript" | "tsx" | "jsx" => resolve_js_ts(pref, idx),
            "python" => resolve_python(pref, idx),
            "go" => resolve_go(pref, idx),
            "proto" => resolve_proto(pref, idx),
            "html" | "css" => resolve_web_asset(pref, idx),
            _ => None,
        }?;

        if resolved.target_id == pref.from_id {
            return None;
        }
        Some(resolved)
    }
}

fn clean_import_target(raw: &str) -> &str {
    let s = raw.trim();
    let s = s
        .strip_prefix("import ")
        .or_else(|| s.strip_prefix("export "))
        .or_else(|| s.strip_prefix("part "))
        .unwrap_or(s)
        .trim();
    let s = s.trim_end_matches(';').trim();
    s.trim_matches(|c| c == '\'' || c == '"')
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

fn resolve_exact_or_suffix(
    idx: &GraphIndex,
    cand: &str,
    exact_score: f32,
    suffix_score: f32,
) -> Option<ResolvedRef> {
    if let Some(id) = idx.file_id(cand) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Extracted,
            score: exact_score,
            resolver: "lang_aware",
        });
    }
    if let Some(id) = idx.unique_file_by_suffix(cand) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Inferred,
            score: suffix_score,
            resolver: "lang_aware",
        });
    }
    None
}

fn resolve_dart(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let target = clean_import_target(&pref.target_name);
    if target.is_empty() || target.starts_with("dart:") {
        return None;
    }

    if let Some(rest) = target.strip_prefix("package:") {
        let (pkg, rel) = rest.split_once('/')?;
        let pkg_lib = format!("{pkg}/lib/{rel}");
        if let Some(id) = idx.file_id(&pkg_lib) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
        if let Some(id) = idx.unique_file_by_suffix(&pkg_lib) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
        let lib_rel = format!("lib/{rel}");
        if let Some(id) = idx.file_id(&lib_rel) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
        if let Some(id) = idx.unique_file_by_suffix(&lib_rel) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Inferred,
                score: 0.85,
                resolver: "lang_aware",
            });
        }
        if let Some(id) = idx.unique_file_by_suffix(rel) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Inferred,
                score: 0.85,
                resolver: "lang_aware",
            });
        }
        return None;
    }

    let resolved = resolve_relative_path(&pref.source_file, target);
    resolve_exact_or_suffix(idx, &resolved, 0.96, 0.85)
}

fn resolve_rust_module_candidates(
    idx: &GraphIndex,
    prefix: Option<&str>,
    segs: &[&str],
) -> Option<ResolvedRef> {
    if segs.is_empty() {
        return None;
    }
    let rel = segs.join("/");
    let file_cand = format!("{rel}.rs");
    let mod_cand = format!("{rel}/mod.rs");

    if let Some(base) = prefix {
        let full_file = if base.is_empty() {
            file_cand.clone()
        } else {
            format!("{base}/{file_cand}")
        };
        if let Some(id) = idx.file_id(&full_file) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
        let full_mod = if base.is_empty() {
            mod_cand.clone()
        } else {
            format!("{base}/{mod_cand}")
        };
        if let Some(id) = idx.file_id(&full_mod) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
    }

    if let Some(id) = idx.unique_file_by_suffix(&file_cand) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Inferred,
            score: 0.85,
            resolver: "lang_aware",
        });
    }
    if let Some(id) = idx.unique_file_by_suffix(&mod_cand) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Inferred,
            score: 0.85,
            resolver: "lang_aware",
        });
    }
    None
}

fn resolve_rust(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let raw = pref
        .target_name
        .trim()
        .trim_end_matches(';')
        .trim_end_matches("::*")
        .trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(rest) = raw.strip_prefix("crate::") {
        let norm_src = normalize_rel(&pref.source_file);
        let crate_src = if let Some(pos) = norm_src.find("/src/") {
            Some(&norm_src[..pos + "/src".len()])
        } else if norm_src.starts_with("src/") {
            Some("src")
        } else {
            None
        };
        let segs: Vec<&str> = rest.split("::").filter(|s| !s.is_empty()).collect();
        if let Some(hit) = resolve_rust_module_candidates(idx, crate_src, &segs) {
            return Some(hit);
        }
        if segs.len() > 1 {
            if let Some(mut hit) =
                resolve_rust_module_candidates(idx, crate_src, &segs[..segs.len() - 1])
            {
                hit.confidence = Confidence::Inferred;
                hit.score = 0.85;
                return Some(hit);
            }
        }
        return None;
    }

    if raw.starts_with("super::") || raw.starts_with("self::") {
        let norm_src = normalize_rel(&pref.source_file);
        let (parent_dir, file_name) = norm_src.rsplit_once('/').unwrap_or(("", &norm_src));
        let mut dir_parts: Vec<&str> = if parent_dir.is_empty() {
            Vec::new()
        } else {
            parent_dir.split('/').collect()
        };
        let is_dir_mod = matches!(file_name, "mod.rs" | "lib.rs" | "main.rs");
        let mut used_file_step = !is_dir_mod;

        let segs: Vec<&str> = raw.split("::").filter(|s| !s.is_empty()).collect();
        let mut idx_seg = 0usize;
        if segs.first() == Some(&"self") {
            if !is_dir_mod {
                dir_parts.push(file_name.trim_end_matches(".rs"));
                used_file_step = false;
            }
            idx_seg += 1;
        }
        while idx_seg < segs.len() && segs[idx_seg] == "super" {
            if used_file_step {
                used_file_step = false;
            } else if dir_parts.pop().is_none() {
                return None;
            }
            idx_seg += 1;
        }

        let rem = &segs[idx_seg..];
        let base = dir_parts.join("/");
        if rem.is_empty() {
            let mod_path = if base.is_empty() {
                "mod.rs".to_string()
            } else {
                format!("{base}/mod.rs")
            };
            return resolve_exact_or_suffix(idx, &mod_path, 0.96, 0.85);
        }
        if let Some(hit) = resolve_rust_module_candidates(idx, Some(&base), rem) {
            return Some(hit);
        }
        if rem.len() > 1 {
            if let Some(mut hit) =
                resolve_rust_module_candidates(idx, Some(&base), &rem[..rem.len() - 1])
            {
                hit.confidence = Confidence::Inferred;
                hit.score = 0.85;
                return Some(hit);
            }
        }
    }

    None
}

fn resolve_js_ts(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let target = clean_import_target(&pref.target_name);
    if !(target.starts_with("./") || target.starts_with("../")) {
        return None;
    }
    let resolved = resolve_relative_path(&pref.source_file, target);
    let candidates = [
        resolved.clone(),
        format!("{resolved}.ts"),
        format!("{resolved}.tsx"),
        format!("{resolved}.js"),
        format!("{resolved}.jsx"),
        format!("{resolved}/index.ts"),
        format!("{resolved}/index.tsx"),
        format!("{resolved}/index.js"),
        format!("{resolved}/index.jsx"),
    ];
    for cand in &candidates {
        if let Some(id) = idx.file_id(cand) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Extracted,
                score: 0.96,
                resolver: "lang_aware",
            });
        }
    }
    for cand in &candidates {
        if let Some(id) = idx.unique_file_by_suffix(cand) {
            return Some(ResolvedRef {
                target_id: id.to_string(),
                confidence: Confidence::Inferred,
                score: 0.85,
                resolver: "lang_aware",
            });
        }
    }
    None
}

fn resolve_python(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let target = clean_import_target(&pref.target_name);
    if target.is_empty() {
        return None;
    }

    if target.starts_with('.') {
        let dots = target.bytes().take_while(|&b| b == b'.').count();
        let rest = &target[dots..];
        let norm_src = normalize_rel(&pref.source_file);
        let mut dir_parts: Vec<&str> = match norm_src.rsplit_once('/') {
            Some((dir, _)) if !dir.is_empty() => dir.split('/').collect(),
            _ => Vec::new(),
        };
        for _ in 1..dots {
            dir_parts.pop();
        }
        let mod_rel = rest.replace('.', "/");
        let base = dir_parts.join("/");
        let joined = match (base.is_empty(), mod_rel.is_empty()) {
            (true, true) => "__init__.py".to_string(),
            (false, true) => format!("{base}/__init__.py"),
            (true, false) => mod_rel,
            (false, false) => format!("{base}/{mod_rel}"),
        };
        let cands = if joined.ends_with(".py") {
            vec![joined]
        } else {
            vec![format!("{joined}.py"), format!("{joined}/__init__.py")]
        };
        for cand in &cands {
            if let Some(hit) = resolve_exact_or_suffix(idx, cand, 0.96, 0.85) {
                return Some(hit);
            }
        }
        return None;
    }

    if target.contains('.') || target.contains('/') {
        let mod_path = target.replace('.', "/");
        for cand in [format!("{mod_path}.py"), format!("{mod_path}/__init__.py")] {
            if let Some(hit) = resolve_exact_or_suffix(idx, &cand, 0.96, 0.85) {
                return Some(hit);
            }
        }
        if let Some((parent, _)) = mod_path.rsplit_once('/') {
            for cand in [format!("{parent}.py"), format!("{parent}/__init__.py")] {
                if let Some(id) = idx.unique_file_by_suffix(&cand) {
                    return Some(ResolvedRef {
                        target_id: id.to_string(),
                        confidence: Confidence::Inferred,
                        score: 0.85,
                        resolver: "lang_aware",
                    });
                }
            }
        }
    }

    None
}

fn resolve_go(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let target = clean_import_target(&pref.target_name);
    if target.is_empty() {
        return None;
    }
    if target.starts_with("./") || target.starts_with("../") {
        let resolved = resolve_relative_path(&pref.source_file, target);
        for cand in [resolved.clone(), format!("{resolved}.go")] {
            if let Some(hit) = resolve_exact_or_suffix(idx, &cand, 0.96, 0.85) {
                return Some(hit);
            }
        }
        return None;
    }

    if let Some(id) = idx.unique_file_by_suffix(&format!("{target}.go")) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Inferred,
            score: 0.85,
            resolver: "lang_aware",
        });
    }

    if let Some(id) = idx.unique_go_file_by_dir_suffix(target) {
        return Some(ResolvedRef {
            target_id: id.to_string(),
            confidence: Confidence::Inferred,
            score: 0.85,
            resolver: "lang_aware",
        });
    }
    None
}

fn resolve_proto(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let target = clean_import_target(&pref.target_name);
    if target.is_empty() {
        return None;
    }
    let resolved = if target.starts_with("./") || target.starts_with("../") {
        resolve_relative_path(&pref.source_file, target)
    } else {
        normalize_rel(target)
    };
    resolve_exact_or_suffix(idx, &resolved, 0.96, 0.85)
}

fn strip_url_query_fragment(raw: &str) -> &str {
    let no_frag = raw.split('#').next().unwrap_or(raw);
    no_frag.split('?').next().unwrap_or(no_frag).trim()
}

fn is_external_web_ref(target: &str) -> bool {
    if target.is_empty() || target.starts_with('#') || target.starts_with("//") {
        return true;
    }
    for prefix in [
        "http:",
        "https:",
        "data:",
        "mailto:",
        "tel:",
        "javascript:",
        "blob:",
        "about:",
    ] {
        if target.len() >= prefix.len()
            && target.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            return true;
        }
    }
    false
}

fn resolve_web_asset(pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
    let raw = clean_import_target(&pref.target_name);
    if is_external_web_ref(raw) {
        return None;
    }
    let clean = strip_url_query_fragment(raw);
    if clean.is_empty() {
        return None;
    }
    if let Some(root_rel) = clean.strip_prefix('/') {
        let trimmed = normalize_rel(root_rel);
        if trimmed.is_empty() {
            return None;
        }
        return resolve_exact_or_suffix(idx, &trimmed, 0.92, 0.85);
    }
    let resolved = resolve_relative_path(&pref.source_file, clean);
    resolve_exact_or_suffix(idx, &resolved, 0.96, 0.85)
}

/// Resolves cross-repository references when `Node.meta["repo"]` or `repo:path`/`repo/path`
/// federated prefixes exist.
#[derive(Debug, Default, Clone, Copy)]
pub struct FederatedRepoResolver;

impl RefResolver for FederatedRepoResolver {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.resolver.federated".to_string(),
            kind: ServiceKind::Resolver,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 30,
            capabilities: vec!["federated".to_string(), "cross_repo".to_string()],
        }
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        let target = pref.target_name.trim();
        if target.is_empty() {
            return None;
        }

        // 1. Explicit `repo:path` or `repo::Symbol` federated prefix
        if let Some((repo, rest)) = target.split_once(':') {
            let rest = rest.trim_start_matches(':');
            if !repo.is_empty() && !rest.is_empty() && !repo.contains('/') {
                if let Some(id) = idx.unique_repo_file_by_suffix(repo, rest) {
                    if id != pref.from_id {
                        return Some(ResolvedRef {
                            target_id: id.to_string(),
                            confidence: Confidence::Extracted,
                            score: 0.95,
                            resolver: "federated",
                        });
                    }
                }

                if let Some(cands) = idx.symbol_ids_by_label(rest) {
                    let sym_hits: Vec<&str> = cands
                        .iter()
                        .filter_map(|(id, _)| {
                            let n = idx.node(id)?;
                            if n.meta.get("repo").and_then(|v| v.as_str()) == Some(repo) {
                                Some(id.as_str())
                            } else {
                                None
                            }
                        })
                        .collect();
                    if sym_hits.len() == 1 && sym_hits[0] != pref.from_id {
                        return Some(ResolvedRef {
                            target_id: sym_hits[0].to_string(),
                            confidence: Confidence::Inferred,
                            score: 0.85,
                            resolver: "federated",
                        });
                    }
                }

                if let Some(id) = idx.unique_file_by_suffix(rest) {
                    if id != pref.from_id {
                        return Some(ResolvedRef {
                            target_id: id.to_string(),
                            confidence: Confidence::Inferred,
                            score: 0.82,
                            resolver: "federated",
                        });
                    }
                }
            }
        }

        // 2. When `repo` metadata exists across nodes, resolve `repo/path` or unique cross-repo suffixes.
        if !idx.has_repo_meta {
            return None;
        }

        if let Some((repo, rest)) = target.split_once('/') {
            if let Some(id) = idx.unique_repo_file_by_suffix(repo, rest) {
                if id != pref.from_id {
                    return Some(ResolvedRef {
                        target_id: id.to_string(),
                        confidence: Confidence::Extracted,
                        score: 0.95,
                        resolver: "federated",
                    });
                }
            }
        }

        if target.contains('/') {
            if let Some(id) = idx.unique_file_by_suffix(target) {
                if id != pref.from_id {
                    return Some(ResolvedRef {
                        target_id: id.to_string(),
                        confidence: Confidence::Inferred,
                        score: 0.85,
                        resolver: "federated",
                    });
                }
            }
        }

        None
    }
}

/// Fallback 4-tier heuristic reference resolver preserving baseline behavior.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicResolver;

impl RefResolver for HeuristicResolver {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.resolver.heuristic".to_string(),
            kind: ServiceKind::Resolver,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 100,
            capabilities: vec!["fallback".to_string()],
        }
    }

    fn resolve(&self, pref: &PendingRef, idx: &GraphIndex) -> Option<ResolvedRef> {
        // 1. Exact repository-relative file path match (highest confidence: EXTRACTED)
        if let Some(fid) = idx.file_id(&pref.target_name) {
            if fid != pref.from_id {
                return Some(ResolvedRef {
                    target_id: fid.to_string(),
                    confidence: Confidence::Extracted,
                    score: 1.0,
                    resolver: "heuristic",
                });
            }
        }

        // 2. Suffix path match for relative imports like `foo/bar.proto` or `models/user`
        if pref.target_name.contains('/') {
            if let Some(fid) = idx.unique_file_by_suffix(&pref.target_name) {
                if fid != pref.from_id {
                    return Some(ResolvedRef {
                        target_id: fid.to_string(),
                        confidence: Confidence::Extracted,
                        score: 0.95,
                        resolver: "heuristic",
                    });
                }
            }
        }

        // 3. Exact symbol label match (deterministic sorted candidates)
        if let Some(cands) = idx.symbol_ids_by_label(&pref.target_name) {
            if cands.len() == 1 {
                let target_id = &cands[0].0;
                if target_id != &pref.from_id {
                    let conf = match pref.relation {
                        EdgeKind::Inherits | EdgeKind::Implements => Confidence::Extracted,
                        _ => Confidence::Inferred,
                    };
                    return Some(ResolvedRef {
                        target_id: target_id.clone(),
                        confidence: conf,
                        score: 0.9,
                        resolver: "heuristic",
                    });
                }
            }
            // Prefer same-file symbol when multiple files share a symbol name
            let same_file: Vec<&String> = cands
                .iter()
                .filter(|(id, f)| f == &pref.source_file && id != &pref.from_id)
                .map(|(id, _)| id)
                .collect();
            if same_file.len() == 1 {
                return Some(ResolvedRef {
                    target_id: same_file[0].clone(),
                    confidence: Confidence::Extracted,
                    score: 0.95,
                    resolver: "heuristic",
                });
            }
            // Multiple cross-file candidates: pick deterministic first as AMBIGUOUS (low score)
            if !cands.is_empty() && cands.len() <= 3 {
                if let Some((first_id, _)) = cands.iter().find(|(id, _)| id != &pref.from_id) {
                    return Some(ResolvedRef {
                        target_id: first_id.clone(),
                        confidence: Confidence::Ambiguous,
                        score: 0.45,
                        resolver: "heuristic",
                    });
                }
            }
        }

        // 4. Module/file stem match for imports (e.g., `use crate::backend` -> `backend.rs`)
        if matches!(pref.relation, EdgeKind::Imports) {
            let leaf = pref
                .target_name
                .rsplit(|c| c == '/' || c == '.' || c == ':')
                .find(|s| !s.is_empty())
                .unwrap_or(&pref.target_name);
            if let Some(fids) = idx.file_ids_by_stem(leaf) {
                if fids.len() == 1 && fids[0] != pref.from_id {
                    return Some(ResolvedRef {
                        target_id: fids[0].clone(),
                        confidence: Confidence::Inferred,
                        score: 0.8,
                        resolver: "heuristic",
                    });
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{file_node_id, symbol_node_id, Edge, FileExtraction, Node, NodeKind};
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

    fn ext(path: &str, lang: &str, nodes: Vec<Node>) -> FileExtraction {
        FileExtraction {
            source_file: path.to_string(),
            language: lang.to_string(),
            content_hash: "h".to_string(),
            extractor_id: "test".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes,
            edges: vec![],
            pending_refs: vec![],
        }
    }

    #[test]
    fn scip_resolver_matches_exact_meta_symbol() {
        let mut target_node = Node {
            id: symbol_node_id("src/b.rs", None, "beta", 1),
            label: "beta".to_string(),
            kind: NodeKind::Function,
            language: "rust".to_string(),
            source_file: "src/b.rs".to_string(),
            line: 1,
            end_line: Some(5),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        };
        target_node.meta.insert(
            "scip_symbol".to_string(),
            json!("rust-analyzer cargo pkg 0.1.0 b/beta()."),
        );

        let idx = GraphIndex::build(&[
            ext("src/a.rs", "rust", vec![file_node("src/a.rs", "rust")]),
            ext("src/b.rs", "rust", vec![target_node.clone()]),
        ]);

        let pref = PendingRef {
            from_id: file_node_id("src/a.rs"),
            target_name: "rust-analyzer cargo pkg 0.1.0 b/beta().".to_string(),
            relation: EdgeKind::Calls,
            source_file: "src/a.rs".to_string(),
            line: 3,
        };
        let resolved = ScipRefResolver.resolve(&pref, &idx).unwrap();
        assert_eq!(resolved.target_id, target_node.id);
        assert_eq!(resolved.confidence, Confidence::Extracted);
        assert_eq!(resolved.score, 1.0);
        assert_eq!(resolved.resolver, "scip");
    }

    #[test]
    fn lang_aware_resolver_handles_dart_rust_ts_python_go_proto() {
        let idx = GraphIndex::build(&[
            ext(
                "packages/app/lib/main.dart",
                "dart",
                vec![file_node("packages/app/lib/main.dart", "dart")],
            ),
            ext(
                "packages/app/lib/src/models/user.dart",
                "dart",
                vec![file_node("packages/app/lib/src/models/user.dart", "dart")],
            ),
            ext(
                "crates/core/src/lib.rs",
                "rust",
                vec![file_node("crates/core/src/lib.rs", "rust")],
            ),
            ext(
                "crates/core/src/a/b.rs",
                "rust",
                vec![file_node("crates/core/src/a/b.rs", "rust")],
            ),
            ext(
                "crates/core/src/a/c.rs",
                "rust",
                vec![file_node("crates/core/src/a/c.rs", "rust")],
            ),
            ext(
                "web/src/index.ts",
                "typescript",
                vec![file_node("web/src/index.ts", "typescript")],
            ),
            ext(
                "web/src/util/helpers.ts",
                "typescript",
                vec![file_node("web/src/util/helpers.ts", "typescript")],
            ),
            ext(
                "py/pkg/app.py",
                "python",
                vec![file_node("py/pkg/app.py", "python")],
            ),
            ext(
                "py/pkg/db/conn.py",
                "python",
                vec![file_node("py/pkg/db/conn.py", "python")],
            ),
            ext(
                "proto/v1/user.proto",
                "proto",
                vec![file_node("proto/v1/user.proto", "proto")],
            ),
            ext(
                "proto/v1/service.proto",
                "proto",
                vec![file_node("proto/v1/service.proto", "proto")],
            ),
        ]);

        // Dart relative + package:
        let dart_rel = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("packages/app/lib/main.dart"),
                    target_name: "src/models/user.dart".into(),
                    relation: EdgeKind::Imports,
                    source_file: "packages/app/lib/main.dart".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            dart_rel.target_id,
            file_node_id("packages/app/lib/src/models/user.dart")
        );
        assert_eq!(dart_rel.confidence, Confidence::Extracted);

        let dart_pkg = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("packages/app/lib/main.dart"),
                    target_name: "package:app/src/models/user.dart".into(),
                    relation: EdgeKind::Imports,
                    source_file: "packages/app/lib/main.dart".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(
            dart_pkg.target_id,
            file_node_id("packages/app/lib/src/models/user.dart")
        );
        assert_eq!(dart_pkg.confidence, Confidence::Extracted);

        // Rust crate:: and super::
        let rust_crate = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("crates/core/src/lib.rs"),
                    target_name: "crate::a::b".into(),
                    relation: EdgeKind::Imports,
                    source_file: "crates/core/src/lib.rs".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(rust_crate.target_id, file_node_id("crates/core/src/a/b.rs"));
        assert_eq!(rust_crate.confidence, Confidence::Extracted);

        let rust_super = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("crates/core/src/a/b.rs"),
                    target_name: "super::c".into(),
                    relation: EdgeKind::Imports,
                    source_file: "crates/core/src/a/b.rs".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(rust_super.target_id, file_node_id("crates/core/src/a/c.rs"));

        // TS relative
        let ts_rel = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("web/src/index.ts"),
                    target_name: "./util/helpers".into(),
                    relation: EdgeKind::Imports,
                    source_file: "web/src/index.ts".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(ts_rel.target_id, file_node_id("web/src/util/helpers.ts"));

        // Python dotted
        let py_dotted = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("py/pkg/app.py"),
                    target_name: "pkg.db.conn".into(),
                    relation: EdgeKind::Imports,
                    source_file: "py/pkg/app.py".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(py_dotted.target_id, file_node_id("py/pkg/db/conn.py"));

        // Proto import
        let proto_imp = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("proto/v1/service.proto"),
                    target_name: "./user.proto".into(),
                    relation: EdgeKind::Imports,
                    source_file: "proto/v1/service.proto".into(),
                    line: 1,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(proto_imp.target_id, file_node_id("proto/v1/user.proto"));
    }

    #[test]
    fn federated_resolver_matches_repo_metadata() {
        let mut n_a = file_node("src/lib.rs", "rust");
        n_a.meta.insert("repo".into(), json!("alpha_repo"));
        let mut n_b = file_node("src/api.rs", "rust");
        n_b.meta.insert("repo".into(), json!("beta_repo"));
        n_b.id = "file:beta_repo/src/api.rs".to_string();

        let idx = GraphIndex::build(&[
            ext("src/lib.rs", "rust", vec![n_a.clone()]),
            ext("beta_repo/src/api.rs", "rust", vec![n_b.clone()]),
        ]);

        let resolved = FederatedRepoResolver
            .resolve(
                &PendingRef {
                    from_id: n_a.id,
                    target_name: "beta_repo/src/api.rs".into(),
                    relation: EdgeKind::Imports,
                    source_file: "src/lib.rs".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(resolved.target_id, n_b.id);
        assert_eq!(resolved.resolver, "federated");
    }

    #[test]
    fn lang_aware_resolver_handles_html_and_css_assets_and_var_pipeline() {
        let token_node = Node {
            id: symbol_node_id("web/styles/tokens.css", Some(":root"), "--surface-bg", 2),
            label: "--surface-bg".to_string(),
            kind: NodeKind::ConfigKey,
            language: "css".to_string(),
            source_file: "web/styles/tokens.css".to_string(),
            line: 2,
            end_line: Some(2),
            community: None,
            signature: Some("#0b1020".to_string()),
            meta: BTreeMap::new(),
        };
        let rule_node = Node {
            id: symbol_node_id("web/styles/app.css", None, ".card", 3),
            label: ".card".to_string(),
            kind: NodeKind::Class,
            language: "css".to_string(),
            source_file: "web/styles/app.css".to_string(),
            line: 3,
            end_line: Some(5),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        };

        let html_ext = FileExtraction {
            source_file: "web/index.html".to_string(),
            language: "html".to_string(),
            content_hash: "h1".to_string(),
            extractor_id: "extractor.ast.html".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes: vec![file_node("web/index.html", "html")],
            edges: vec![],
            pending_refs: vec![
                PendingRef {
                    from_id: file_node_id("web/index.html"),
                    target_name: "./styles/app.css?v=1#top".to_string(),
                    relation: EdgeKind::Imports,
                    source_file: "web/index.html".to_string(),
                    line: 4,
                },
                PendingRef {
                    from_id: file_node_id("web/index.html"),
                    target_name: "../shared/main.js".to_string(),
                    relation: EdgeKind::Imports,
                    source_file: "web/index.html".to_string(),
                    line: 8,
                },
                PendingRef {
                    from_id: file_node_id("web/index.html"),
                    target_name: "https://cdn.example.com/lib.js".to_string(),
                    relation: EdgeKind::Imports,
                    source_file: "web/index.html".to_string(),
                    line: 9,
                },
            ],
        };
        let app_css_ext = FileExtraction {
            source_file: "web/styles/app.css".to_string(),
            language: "css".to_string(),
            content_hash: "h2".to_string(),
            extractor_id: "extractor.ast.css".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes: vec![file_node("web/styles/app.css", "css"), rule_node.clone()],
            edges: vec![Edge {
                source: file_node_id("web/styles/app.css"),
                target: rule_node.id.clone(),
                relation: EdgeKind::Contains,
                confidence: Confidence::Extracted,
                confidence_score: 1.0,
                source_file: "web/styles/app.css".to_string(),
                line: 3,
                meta: BTreeMap::new(),
            }],
            pending_refs: vec![
                PendingRef {
                    from_id: file_node_id("web/styles/app.css"),
                    target_name: "./tokens.css".to_string(),
                    relation: EdgeKind::Imports,
                    source_file: "web/styles/app.css".to_string(),
                    line: 1,
                },
                PendingRef {
                    from_id: rule_node.id.clone(),
                    target_name: "--surface-bg".to_string(),
                    relation: EdgeKind::References,
                    source_file: "web/styles/app.css".to_string(),
                    line: 4,
                },
            ],
        };
        let tokens_css_ext = FileExtraction {
            source_file: "web/styles/tokens.css".to_string(),
            language: "css".to_string(),
            content_hash: "h3".to_string(),
            extractor_id: "extractor.ast.css".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes: vec![
                file_node("web/styles/tokens.css", "css"),
                token_node.clone(),
            ],
            edges: vec![Edge {
                source: file_node_id("web/styles/tokens.css"),
                target: token_node.id.clone(),
                relation: EdgeKind::Contains,
                confidence: Confidence::Extracted,
                confidence_score: 1.0,
                source_file: "web/styles/tokens.css".to_string(),
                line: 2,
                meta: BTreeMap::new(),
            }],
            pending_refs: vec![],
        };
        let shared_js_ext = ext(
            "shared/main.js",
            "javascript",
            vec![file_node("shared/main.js", "javascript")],
        );

        let extractions = vec![html_ext, app_css_ext, tokens_css_ext, shared_js_ext];
        let idx = GraphIndex::build(&extractions);

        let html_css = LangAwareResolver
            .resolve(&extractions[0].pending_refs[0], &idx)
            .unwrap();
        assert_eq!(html_css.target_id, file_node_id("web/styles/app.css"));
        assert_eq!(html_css.confidence, Confidence::Extracted);

        let html_js = LangAwareResolver
            .resolve(&extractions[0].pending_refs[1], &idx)
            .unwrap();
        assert_eq!(html_js.target_id, file_node_id("shared/main.js"));
        assert_eq!(html_js.confidence, Confidence::Extracted);

        assert!(LangAwareResolver
            .resolve(&extractions[0].pending_refs[2], &idx)
            .is_none());

        let css_import = LangAwareResolver
            .resolve(&extractions[1].pending_refs[0], &idx)
            .unwrap();
        assert_eq!(css_import.target_id, file_node_id("web/styles/tokens.css"));
        assert_eq!(css_import.confidence, Confidence::Extracted);

        // Root-relative path (`/shared/main.js`) resolves uniquely as well.
        let root_rel = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("web/index.html"),
                    target_name: "/shared/main.js".to_string(),
                    relation: EdgeKind::Imports,
                    source_file: "web/index.html".to_string(),
                    line: 10,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(root_rel.target_id, file_node_id("shared/main.js"));

        // Full GraphPipeline resolves CSS var(--surface-bg) reference across files.
        let snap = crate::build_snapshot(".", &extractions);
        assert!(snap.links.iter().any(|e| {
            e.source == rule_node.id
                && e.target == token_node.id
                && e.relation == EdgeKind::References
        }));
        assert!(snap.links.iter().any(|e| {
            e.source == file_node_id("web/index.html")
                && e.target == file_node_id("web/styles/app.css")
                && e.relation == EdgeKind::Imports
        }));
    }

    #[test]
    fn lang_aware_go_resolves_unique_dir_suffix_and_skips_ambiguous_or_test_files() {
        let idx = GraphIndex::build(&[
            ext(
                "cmd/server/main.go",
                "go",
                vec![file_node("cmd/server/main.go", "go")],
            ),
            ext(
                "internal/auth/auth.go",
                "go",
                vec![file_node("internal/auth/auth.go", "go")],
            ),
            ext(
                "internal/auth/auth_test.go",
                "go",
                vec![file_node("internal/auth/auth_test.go", "go")],
            ),
            ext(
                "internal/store/a.go",
                "go",
                vec![file_node("internal/store/a.go", "go")],
            ),
            ext(
                "internal/store/b.go",
                "go",
                vec![file_node("internal/store/b.go", "go")],
            ),
        ]);

        // Single non-test `.go` file in `internal/auth` resolves via directory suffix.
        let hit = LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("cmd/server/main.go"),
                    target_name: "\"internal/auth\"".into(),
                    relation: EdgeKind::Imports,
                    source_file: "cmd/server/main.go".into(),
                    line: 3,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(hit.target_id, file_node_id("internal/auth/auth.go"));
        assert_eq!(hit.confidence, Confidence::Inferred);

        // Multiple non-test `.go` files in `internal/store` remain ambiguous in LangAwareResolver.
        assert!(LangAwareResolver
            .resolve(
                &PendingRef {
                    from_id: file_node_id("cmd/server/main.go"),
                    target_name: "\"internal/store\"".into(),
                    relation: EdgeKind::Imports,
                    source_file: "cmd/server/main.go".into(),
                    line: 4,
                },
                &idx,
            )
            .is_none());
    }

    #[test]
    fn federated_resolver_handles_repo_colon_and_repo_slash_paths() {
        let mut n_a = file_node("src/lib.rs", "rust");
        n_a.meta.insert("repo".into(), json!("alpha_repo"));
        let mut n_b = file_node("services/api.rs", "rust");
        n_b.meta.insert("repo".into(), json!("beta_repo"));
        n_b.id = "file:beta_repo/services/api.rs".to_string();
        let mut n_dup1 = file_node("a/shared.rs", "rust");
        n_dup1.meta.insert("repo".into(), json!("beta_repo"));
        n_dup1.id = "file:beta_repo/a/shared.rs".to_string();
        let mut n_dup2 = file_node("b/shared.rs", "rust");
        n_dup2.meta.insert("repo".into(), json!("beta_repo"));
        n_dup2.id = "file:beta_repo/b/shared.rs".to_string();

        let idx = GraphIndex::build(&[
            ext("src/lib.rs", "rust", vec![n_a.clone()]),
            ext("beta_repo/services/api.rs", "rust", vec![n_b.clone()]),
            ext("beta_repo/a/shared.rs", "rust", vec![n_dup1]),
            ext("beta_repo/b/shared.rs", "rust", vec![n_dup2]),
        ]);

        // `repo:path` resolves via repo-scoped suffix map.
        let by_colon = FederatedRepoResolver
            .resolve(
                &PendingRef {
                    from_id: n_a.id.clone(),
                    target_name: "beta_repo:services/api.rs".into(),
                    relation: EdgeKind::Imports,
                    source_file: "src/lib.rs".into(),
                    line: 2,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(by_colon.target_id, n_b.id);
        assert_eq!(by_colon.confidence, Confidence::Extracted);
        assert_eq!(by_colon.score, 0.95);

        // `repo/path` resolves via repo-scoped suffix map.
        let by_slash = FederatedRepoResolver
            .resolve(
                &PendingRef {
                    from_id: n_a.id.clone(),
                    target_name: "beta_repo/api.rs".into(),
                    relation: EdgeKind::Imports,
                    source_file: "src/lib.rs".into(),
                    line: 3,
                },
                &idx,
            )
            .unwrap();
        assert_eq!(by_slash.target_id, n_b.id);
        assert_eq!(by_slash.confidence, Confidence::Extracted);

        // Ambiguous suffix inside the same repo does not resolve.
        assert!(FederatedRepoResolver
            .resolve(
                &PendingRef {
                    from_id: n_a.id.clone(),
                    target_name: "beta_repo:shared.rs".into(),
                    relation: EdgeKind::Imports,
                    source_file: "src/lib.rs".into(),
                    line: 4,
                },
                &idx,
            )
            .is_none());

        // Self-edge is excluded.
        assert!(FederatedRepoResolver
            .resolve(
                &PendingRef {
                    from_id: n_b.id,
                    target_name: "beta_repo:services/api.rs".into(),
                    relation: EdgeKind::Imports,
                    source_file: "services/api.rs".into(),
                    line: 1,
                },
                &idx,
            )
            .is_none());
    }

    #[test]
    fn reference_resolution_scales_near_linearly_not_quadratically() {
        use std::time::Instant;

        fn measure_resolution(num_files: usize) -> std::time::Duration {
            let mut exts = Vec::with_capacity(num_files);
            let mut refs = Vec::with_capacity(num_files * 6);
            for i in 0..num_files {
                let dir = i / 20;
                let path = format!("src/mod_{dir}/file_{i}.ts");
                let fid = file_node_id(&path);
                let mut node = file_node(&path, "typescript");
                node.meta.insert("repo".into(), json!("mono"));
                exts.push(ext(&path, "typescript", vec![node]));
                for k in 0..6 {
                    // Mix unresolved relative imports (forces all 9 TS suffix candidates)
                    // and federated-looking slash paths.
                    refs.push(PendingRef {
                        from_id: fid.clone(),
                        target_name: format!("./missing_{i}_{k}"),
                        relation: EdgeKind::Imports,
                        source_file: path.clone(),
                        line: k + 1,
                    });
                }
            }
            let idx = GraphIndex::build(&exts);
            let start = Instant::now();
            for pref in &refs {
                let _ = LangAwareResolver.resolve(pref, &idx);
                let _ = FederatedRepoResolver.resolve(pref, &idx);
                let _ = HeuristicResolver.resolve(pref, &idx);
            }
            start.elapsed()
        }

        // Warm up allocator / caches.
        let _ = measure_resolution(100);
        let t_small = measure_resolution(400);
        let t_large = measure_resolution(1600);

        // 4x files and 4x refs: O(R * F) quadratic would be ~16x; linear O(R) is ~4x.
        // Allow generous CI headroom (< 9x) while reliably catching any O(R * F) regression.
        let ratio = t_large.as_secs_f64() / t_small.as_secs_f64().max(1e-6);
        assert!(
            ratio < 9.0,
            "expected near-linear scaling for 4x input (400 -> 1600 files), got {ratio:.2}x \
             (small={t_small:?}, large={t_large:?})"
        );
    }
}
