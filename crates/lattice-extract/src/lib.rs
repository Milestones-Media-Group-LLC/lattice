pub mod ast;
pub mod docs;

use anyhow::Result;
use ignore::WalkBuilder;
use lattice_core::{normalize_rel, sha256_hex, ExtractionCache, FileExtraction};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB guard for generated/minified blobs

#[derive(Debug, Clone)]
pub struct CorpusExtraction {
    pub extractions: Vec<FileExtraction>,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub updated_cache: ExtractionCache,
}

/// Walk `root` honoring `.gitignore`, skip build/vendor directories, and extract all supported
/// code, Protobuf, Markdown, YAML, and JSON files in parallel via `rayon`.
pub fn extract_corpus(root: &Path, cache: Option<&ExtractionCache>) -> Result<CorpusExtraction> {
    let discovered = collect_files(root);

    let results: Vec<(FileExtraction, bool)> = discovered
        .par_iter()
        .filter_map(|abs_path| {
            let meta = fs::metadata(abs_path).ok()?;
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                return None;
            }
            let rel = abs_path.strip_prefix(root).ok()?;
            let rel_str = normalize_rel(&rel.to_string_lossy());
            let bytes = fs::read(abs_path).ok()?;
            let hash = sha256_hex(&bytes);

            if let Some(c) = cache {
                if let Some(cached) = c.files.get(&rel_str) {
                    if cached.content_hash == hash {
                        return Some((cached.clone(), true));
                    }
                }
            }

            let source = String::from_utf8(bytes).ok()?;
            let extracted = extract_one(&rel_str, hash, &source)?;
            Some((extracted, false))
        })
        .collect();

    let mut extractions = Vec::with_capacity(results.len());
    let mut updated_cache = ExtractionCache::new();
    let mut cache_hits = 0usize;
    let mut parsed_files = 0usize;

    for (ext, was_hit) in results {
        if was_hit {
            cache_hits += 1;
        } else {
            parsed_files += 1;
        }
        updated_cache
            .files
            .insert(ext.source_file.clone(), ext.clone());
        extractions.push(ext);
    }

    extractions.sort_by(|a, b| a.source_file.cmp(&b.source_file));

    Ok(CorpusExtraction {
        extractions,
        cache_hits,
        parsed_files,
        updated_cache,
    })
}

pub fn collect_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_str().unwrap_or("");
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                return !matches!(
                    name,
                    ".git"
                        | "target"
                        | "node_modules"
                        | ".dart_tool"
                        | "build"
                        | ".venv"
                        | "__pycache__"
                        | ".lattice"
                        | "graphify-out"
                        | ".scratch"
                        | ".task"
                );
            }
            true
        })
        .build();

    for entry in walker.flatten() {
        let path = entry.path();
        if path.is_file() && is_supported_path(path) {
            files.push(path.to_path_buf());
        }
    }
    files.sort();
    files
}

fn is_supported_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    ast::CodeLanguage::from_extension(ext).is_some()
        || matches!(ext, "md" | "yaml" | "yml" | "json")
}

fn extract_one(rel_path: &str, hash: String, source: &str) -> Option<FileExtraction> {
    let ext = Path::new(rel_path).extension().and_then(|s| s.to_str())?;
    if let Some(lang) = ast::CodeLanguage::from_extension(ext) {
        return ast::extract_code(lang, rel_path, hash, source).ok();
    }
    match ext {
        "md" => Some(docs::extract_markdown(rel_path, hash, source)),
        "yaml" | "yml" => Some(docs::extract_yaml(rel_path, hash, source)),
        "json" => Some(docs::extract_json(rel_path, hash, source)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::NodeKind;
    use tempfile::tempdir;

    #[test]
    fn extracts_polyglot_corpus_and_uses_sha256_cache() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        fs::write(
            root.join("engine.rs"),
            "use crate::store::Store;\npub struct Engine;\nimpl Engine { pub fn run(&self) { helper(); } }\nfn helper() {}\n",
        )
        .unwrap();
        fs::write(
            root.join("service.proto"),
            "syntax = \"proto3\";\nmessage Ping {}\nservice Health { rpc Check(Ping) returns (Ping); }\n",
        )
        .unwrap();
        fs::write(
            root.join("widget.dart"),
            "import 'package:flutter/widgets.dart';\nclass DemoWidget extends StatelessWidget { void build() {} }\n",
        )
        .unwrap();
        fs::write(
            root.join("README.md"),
            "# Overview\nSee [engine](engine.rs).\n",
        )
        .unwrap();

        let pass1 = extract_corpus(root, None).unwrap();
        assert_eq!(pass1.parsed_files, 4);
        assert_eq!(pass1.cache_hits, 0);

        let all_kinds: Vec<NodeKind> = pass1
            .extractions
            .iter()
            .flat_map(|e| e.nodes.iter().map(|n| n.kind))
            .collect();
        assert!(all_kinds.contains(&NodeKind::Struct));
        assert!(all_kinds.contains(&NodeKind::Message));
        assert!(all_kinds.contains(&NodeKind::Service));
        assert!(all_kinds.contains(&NodeKind::Class));
        assert!(all_kinds.contains(&NodeKind::Document));

        // Second pass hits cache 100%
        let pass2 = extract_corpus(root, Some(&pass1.updated_cache)).unwrap();
        assert_eq!(pass2.cache_hits, 4);
        assert_eq!(pass2.parsed_files, 0);
    }
}
