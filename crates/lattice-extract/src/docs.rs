use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction, Node,
    NodeKind, PendingRef,
};
use std::collections::HashSet;
use std::path::Path;

/// Extract structure and cross-file references from Markdown documents.
pub fn extract_markdown(rel_path: &str, content_hash: String, source: &str) -> FileExtraction {
    let norm = normalize_rel(rel_path);
    let doc_id = file_node_id(&norm);
    let mut nodes = vec![Node {
        id: doc_id.clone(),
        label: file_stem_or_name(&norm),
        kind: NodeKind::Document,
        language: "markdown".to_string(),
        source_file: norm.clone(),
        line: 1,
        end_line: Some(source.lines().count().max(1)),
        community: None,
        signature: None,
    }];
    let mut edges = Vec::new();
    let mut pending_refs = Vec::new();

    let mut in_fence = false;
    let mut current_owner = doc_id.clone();
    let parent_dir = Path::new(&norm).parent().unwrap_or_else(|| Path::new(""));

    for (idx, line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        // Headings (#, ##, ###)
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|&c| c == '#').count();
            if (1..=3).contains(&level) {
                let title = trimmed[level..].trim().trim_end_matches('#').trim();
                if !title.is_empty() {
                    let h_id = symbol_node_id(&norm, None, title, line_no);
                    nodes.push(Node {
                        id: h_id.clone(),
                        label: title.to_string(),
                        kind: NodeKind::Heading,
                        language: "markdown".to_string(),
                        source_file: norm.clone(),
                        line: line_no,
                        end_line: None,
                        community: None,
                        signature: Some(format!("h{level}")),
                    });
                    edges.push(Edge {
                        source: doc_id.clone(),
                        target: h_id.clone(),
                        relation: EdgeKind::Contains,
                        confidence: Confidence::Extracted,
                        confidence_score: 1.0,
                        source_file: norm.clone(),
                        line: line_no,
                    });
                    current_owner = h_id;
                }
            }
        }

        // Relative Markdown links -> Documents / References edges
        for link in extract_relative_md_links(line) {
            let resolved = normalize_relative_join(parent_dir, &link);
            if !resolved.is_empty() {
                pending_refs.push(PendingRef {
                    from_id: current_owner.clone(),
                    target_name: resolved,
                    relation: EdgeKind::Documents,
                    source_file: norm.clone(),
                    line: line_no,
                });
            }
        }
    }

    FileExtraction {
        source_file: norm,
        language: "markdown".to_string(),
        content_hash,
        nodes,
        edges,
        pending_refs,
    }
}

/// Extract top-level keys and repository path references from YAML files.
pub fn extract_yaml(rel_path: &str, content_hash: String, source: &str) -> FileExtraction {
    let norm = normalize_rel(rel_path);
    let file_id = file_node_id(&norm);
    let mut nodes = vec![Node {
        id: file_id.clone(),
        label: file_stem_or_name(&norm),
        kind: NodeKind::File,
        language: "yaml".to_string(),
        source_file: norm.clone(),
        line: 1,
        end_line: Some(source.lines().count().max(1)),
        community: None,
        signature: None,
    }];
    let mut edges = Vec::new();
    let mut pending_refs = Vec::new();

    if let Ok(serde_yaml::Value::Mapping(map)) = serde_yaml::from_str::<serde_yaml::Value>(source) {
        for (i, (k, v)) in map.iter().enumerate() {
            if let Some(key_str) = k.as_str() {
                let k_id = symbol_node_id(&norm, None, key_str, i + 1);
                nodes.push(Node {
                    id: k_id.clone(),
                    label: key_str.to_string(),
                    kind: NodeKind::ConfigKey,
                    language: "yaml".to_string(),
                    source_file: norm.clone(),
                    line: i + 1,
                    end_line: None,
                    community: None,
                    signature: None,
                });
                edges.push(Edge {
                    source: file_id.clone(),
                    target: k_id.clone(),
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: norm.clone(),
                    line: i + 1,
                });
                collect_yaml_path_refs(v, &k_id, &norm, &mut pending_refs);
            }
        }
    }

    FileExtraction {
        source_file: norm,
        language: "yaml".to_string(),
        content_hash,
        nodes,
        edges,
        pending_refs,
    }
}

/// Extract top-level keys from JSON config files.
pub fn extract_json(rel_path: &str, content_hash: String, source: &str) -> FileExtraction {
    let norm = normalize_rel(rel_path);
    let file_id = file_node_id(&norm);
    let mut nodes = vec![Node {
        id: file_id.clone(),
        label: file_stem_or_name(&norm),
        kind: NodeKind::File,
        language: "json".to_string(),
        source_file: norm.clone(),
        line: 1,
        end_line: Some(source.lines().count().max(1)),
        community: None,
        signature: None,
    }];
    let mut edges = Vec::new();

    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(source) {
        for (i, key) in map.keys().take(40).enumerate() {
            let k_id = symbol_node_id(&norm, None, key, i + 1);
            nodes.push(Node {
                id: k_id.clone(),
                label: key.clone(),
                kind: NodeKind::ConfigKey,
                language: "json".to_string(),
                source_file: norm.clone(),
                line: i + 1,
                end_line: None,
                community: None,
                signature: None,
            });
            edges.push(Edge {
                source: file_id.clone(),
                target: k_id,
                relation: EdgeKind::Contains,
                confidence: Confidence::Extracted,
                confidence_score: 1.0,
                source_file: norm.clone(),
                line: i + 1,
            });
        }
    }

    FileExtraction {
        source_file: norm,
        language: "json".to_string(),
        content_hash,
        nodes,
        edges,
        pending_refs: Vec::new(),
    }
}

fn collect_yaml_path_refs(
    value: &serde_yaml::Value,
    from_id: &str,
    source_file: &str,
    out: &mut Vec<PendingRef>,
) {
    let mut seen = HashSet::new();
    collect_yaml_strings(value, &mut |s| {
        if looks_like_repo_path(s) && seen.insert(s.to_string()) {
            out.push(PendingRef {
                from_id: from_id.to_string(),
                target_name: normalize_rel(s),
                relation: EdgeKind::References,
                source_file: source_file.to_string(),
                line: 1,
            });
        }
    });
}

fn collect_yaml_strings(value: &serde_yaml::Value, f: &mut impl FnMut(&str)) {
    match value {
        serde_yaml::Value::String(s) => f(s),
        serde_yaml::Value::Sequence(seq) => {
            for item in seq {
                collect_yaml_strings(item, f);
            }
        }
        serde_yaml::Value::Mapping(map) => {
            for (_, v) in map {
                collect_yaml_strings(v, f);
            }
        }
        _ => {}
    }
}

fn looks_like_repo_path(s: &str) -> bool {
    if s.contains("://") || s.starts_with("git@") || s.contains(' ') || s.len() > 160 {
        return false;
    }
    let exts = [
        ".rs", ".dart", ".go", ".py", ".proto", ".ts", ".tsx", ".js", ".md", ".yaml", ".yml",
        ".toml", ".json", ".sql",
    ];
    exts.iter().any(|ext| s.ends_with(ext))
}

fn extract_relative_md_links(line: &str) -> Vec<String> {
    let mut links = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            let start = i + 2;
            let mut end = start;
            let mut depth = 1usize;
            while end < bytes.len() {
                match bytes[end] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                end += 1;
            }
            if depth == 0 && end > start {
                let raw = line[start..end].trim();
                let target = raw
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(|c| c == '<' || c == '>');
                if !target.is_empty()
                    && !target.starts_with('#')
                    && !target.contains("://")
                    && !target.starts_with("mailto:")
                    && !target.starts_with("git@")
                {
                    let clean = target
                        .split('#')
                        .next()
                        .unwrap_or(target)
                        .split('?')
                        .next()
                        .unwrap_or(target);
                    if !clean.is_empty() {
                        links.push(clean.to_string());
                    }
                }
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    links
}

fn normalize_relative_join(base: &Path, target: &str) -> String {
    let mut stack: Vec<String> = base
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other.to_string()),
        }
    }
    stack.join("/")
}

fn file_stem_or_name(norm: &str) -> String {
    Path::new(norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(norm)
        .to_string()
}
