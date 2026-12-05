use anyhow::{Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction,
    FileExtractor, FileInput, Node, NodeKind, ServiceDescriptor, ServiceKind,
};
use std::collections::BTreeMap;

use super::{file_stem_or_name, path_has_extension};

#[derive(Debug, Default, Clone, Copy)]
pub struct JsonExtractor;

impl JsonExtractor {
    pub const ID: &'static str = "extractor.docs.json";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for JsonExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["json".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["json"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let source = std::str::from_utf8(input.bytes)
            .with_context(|| format!("non-UTF-8 JSON file {}", input.rel_path))?;

        let parsed: serde_json::Value = serde_json::from_str(source)
            .with_context(|| format!("invalid JSON in {}", input.rel_path))?;

        let norm = normalize_rel(input.rel_path);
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
            meta: BTreeMap::new(),
        }];
        let mut edges = Vec::new();

        if let serde_json::Value::Object(map) = parsed {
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
                    meta: BTreeMap::new(),
                });
                edges.push(Edge {
                    source: file_id.clone(),
                    target: k_id,
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: norm.clone(),
                    line: i + 1,
                    meta: BTreeMap::new(),
                });
            }
        }

        Ok(FileExtraction {
            source_file: norm,
            language: "json".to_string(),
            content_hash: input.content_hash.to_string(),
            extractor_id: Self::ID.to_string(),
            extractor_version: Self::VERSION.to_string(),
            nodes,
            edges,
            pending_refs: Vec::new(),
        })
    }
}
