use anyhow::{Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction,
    FileExtractor, FileInput, Node, NodeKind, PendingRef, ServiceDescriptor, ServiceKind,
};
use std::collections::BTreeMap;
use std::path::Path;

use super::{file_stem_or_name, path_has_extension};

#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownExtractor;

impl MarkdownExtractor {
    pub const ID: &'static str = "extractor.docs.markdown";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for MarkdownExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["md".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["md"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let source = std::str::from_utf8(input.bytes)
            .with_context(|| format!("non-UTF-8 markdown file {}", input.rel_path))?;

        let norm = normalize_rel(input.rel_path);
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
            meta: BTreeMap::new(),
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
                            meta: BTreeMap::new(),
                        });
                        edges.push(Edge {
                            source: doc_id.clone(),
                            target: h_id.clone(),
                            relation: EdgeKind::Contains,
                            confidence: Confidence::Extracted,
                            confidence_score: 1.0,
                            source_file: norm.clone(),
                            line: line_no,
                            meta: BTreeMap::new(),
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

        Ok(FileExtraction {
            source_file: norm,
            language: "markdown".to_string(),
            content_hash: input.content_hash.to_string(),
            extractor_id: Self::ID.to_string(),
            extractor_version: Self::VERSION.to_string(),
            nodes,
            edges,
            pending_refs,
        })
    }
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
