use anyhow::{Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction,
    FileExtractor, FileInput, Node, NodeKind, PendingRef, ServiceDescriptor, ServiceKind,
};
use std::collections::{BTreeMap, BTreeSet};

use super::{file_stem_or_name, path_has_extension};

#[derive(Debug, Default, Clone, Copy)]
pub struct YamlExtractor;

impl YamlExtractor {
    pub const ID: &'static str = "extractor.docs.yaml";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for YamlExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["yaml".to_string(), "yml".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["yaml", "yml"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let source = std::str::from_utf8(input.bytes)
            .with_context(|| format!("non-UTF-8 YAML file {}", input.rel_path))?;

        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(source)
            .with_context(|| format!("invalid YAML in {}", input.rel_path))?;

        let norm = normalize_rel(input.rel_path);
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
            meta: BTreeMap::new(),
        }];
        let mut edges = Vec::new();
        let mut pending_refs = Vec::new();

        if let serde_yaml_ng::Value::Mapping(map) = parsed {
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
                        meta: BTreeMap::new(),
                    });
                    edges.push(Edge {
                        source: file_id.clone(),
                        target: k_id.clone(),
                        relation: EdgeKind::Contains,
                        confidence: Confidence::Extracted,
                        confidence_score: 1.0,
                        source_file: norm.clone(),
                        line: i + 1,
                        meta: BTreeMap::new(),
                    });
                    collect_yaml_path_refs(v, &k_id, &norm, &mut pending_refs);
                }
            }
        }

        Ok(FileExtraction {
            source_file: norm,
            language: "yaml".to_string(),
            content_hash: input.content_hash.to_string(),
            extractor_id: Self::ID.to_string(),
            extractor_version: Self::VERSION.to_string(),
            nodes,
            edges,
            pending_refs,
        })
    }
}

fn collect_yaml_path_refs(
    value: &serde_yaml_ng::Value,
    from_id: &str,
    source_file: &str,
    out: &mut Vec<PendingRef>,
) {
    let mut seen = BTreeSet::new();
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

fn collect_yaml_strings(value: &serde_yaml_ng::Value, f: &mut impl FnMut(&str)) {
    match value {
        serde_yaml_ng::Value::String(s) => f(s),
        serde_yaml_ng::Value::Sequence(seq) => {
            for item in seq {
                collect_yaml_strings(item, f);
            }
        }
        serde_yaml_ng::Value::Mapping(map) => {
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
