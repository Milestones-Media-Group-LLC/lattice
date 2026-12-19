#![forbid(unsafe_code)]

#[cfg(feature = "ast-core")]
pub mod ast;
pub mod extractors;

#[cfg(feature = "ast-core")]
pub use ast::tree_sitter;

#[cfg(feature = "corpus-git")]
pub use extractors::git::{GitHistoryConfig, GitHistoryCorpusExtractor};
#[cfg(feature = "corpus-manifests")]
pub use extractors::manifest::ManifestCorpusExtractor;
#[cfg(feature = "corpus-scip")]
pub use extractors::scip::{decode_scip_index, ScipCorpusExtractor};

use anyhow::{anyhow, Result};
use ignore::WalkBuilder;
use lattice_core::{
    contract_version_satisfies, normalize_rel, safe_io, sha256_hex, validate_provenance,
    CorpusExtractor, ExtractionCache, FileExtraction, FileExtractor, FileInput, ServiceBoundary,
    ServiceDescriptor, ServiceDiagnostic, ServiceKind, GRAPH_SCHEMA_VERSION,
};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB guard for generated/minified blobs

#[derive(Debug, Clone)]
pub struct CorpusExtraction {
    pub extractions: Vec<FileExtraction>,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub updated_cache: ExtractionCache,
    pub diagnostics: Vec<ServiceDiagnostic>,
}

/// Strategy + Factory registry of file-level and corpus-level extractor nano-services.
///
/// Extractors are stored sorted deterministically by `(descriptor.priority, descriptor.id)`
/// so dispatch and descriptor enumeration adhere to `INV-02`.
#[derive(Default, Clone)]
pub struct ExtractorRegistry {
    file: Vec<Arc<dyn FileExtractor>>,
    corpus: Vec<Arc<dyn CorpusExtractor>>,
}

impl fmt::Debug for ExtractorRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractorRegistry")
            .field("descriptors", &self.descriptors())
            .finish()
    }
}

impl ExtractorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a registry populated with all compiled-in feature-gated extractors.
    pub fn default_builtin() -> Self {
        #[allow(unused_mut)]
        let mut reg = Self::new();

        #[cfg(feature = "lang-rust")]
        reg.register_file(Arc::new(extractors::rust::RustExtractor))
            .expect("valid built-in RustExtractor");
        #[cfg(feature = "lang-dart")]
        reg.register_file(Arc::new(extractors::dart::DartExtractor))
            .expect("valid built-in DartExtractor");
        #[cfg(feature = "lang-go")]
        reg.register_file(Arc::new(extractors::go::GoExtractor))
            .expect("valid built-in GoExtractor");
        #[cfg(feature = "lang-python")]
        reg.register_file(Arc::new(extractors::python::PythonExtractor))
            .expect("valid built-in PythonExtractor");
        #[cfg(feature = "lang-js-ts")]
        {
            reg.register_file(Arc::new(extractors::js_ts::TypeScriptExtractor))
                .expect("valid built-in TypeScriptExtractor");
            reg.register_file(Arc::new(extractors::js_ts::TsxExtractor))
                .expect("valid built-in TsxExtractor");
            reg.register_file(Arc::new(extractors::js_ts::JavaScriptExtractor))
                .expect("valid built-in JavaScriptExtractor");
        }
        #[cfg(feature = "lang-proto")]
        reg.register_file(Arc::new(extractors::proto::ProtoExtractor))
            .expect("valid built-in ProtoExtractor");
        #[cfg(feature = "lang-html")]
        reg.register_file(Arc::new(extractors::html::HtmlExtractor))
            .expect("valid built-in HtmlExtractor");
        #[cfg(feature = "lang-css")]
        reg.register_file(Arc::new(extractors::css::CssExtractor))
            .expect("valid built-in CssExtractor");
        #[cfg(feature = "docs-md")]
        reg.register_file(Arc::new(extractors::markdown::MarkdownExtractor))
            .expect("valid built-in MarkdownExtractor");
        #[cfg(feature = "docs-yaml")]
        reg.register_file(Arc::new(extractors::yaml::YamlExtractor))
            .expect("valid built-in YamlExtractor");
        #[cfg(feature = "docs-json")]
        reg.register_file(Arc::new(extractors::json::JsonExtractor))
            .expect("valid built-in JsonExtractor");
        #[cfg(feature = "corpus-scip")]
        reg.register_corpus(Arc::new(extractors::scip::ScipCorpusExtractor::default()))
            .expect("valid built-in ScipCorpusExtractor");
        #[cfg(feature = "corpus-manifests")]
        reg.register_corpus(Arc::new(extractors::manifest::ManifestCorpusExtractor))
            .expect("valid built-in ManifestCorpusExtractor");
        #[cfg(feature = "corpus-git")]
        reg.register_corpus(Arc::new(
            extractors::git::GitHistoryCorpusExtractor::default(),
        ))
        .expect("valid built-in GitHistoryCorpusExtractor");

        reg
    }

    pub fn register_file(&mut self, ext: Arc<dyn FileExtractor>) -> Result<()> {
        let desc = ext.descriptor();
        self.validate_descriptor(&desc, ServiceKind::Extractor)?;
        self.file.push(ext);
        self.file.sort_by(|a, b| {
            let da = a.descriptor();
            let db = b.descriptor();
            da.priority
                .cmp(&db.priority)
                .then_with(|| da.id.cmp(&db.id))
        });
        Ok(())
    }

    pub fn register_corpus(&mut self, ext: Arc<dyn CorpusExtractor>) -> Result<()> {
        let desc = ext.descriptor();
        self.validate_descriptor(&desc, ServiceKind::CorpusExtractor)?;
        self.corpus.push(ext);
        self.corpus.sort_by(|a, b| {
            let da = a.descriptor();
            let db = b.descriptor();
            da.priority
                .cmp(&db.priority)
                .then_with(|| da.id.cmp(&db.id))
        });
        Ok(())
    }

    fn validate_descriptor(
        &self,
        desc: &ServiceDescriptor,
        expected_kind: ServiceKind,
    ) -> Result<()> {
        if desc.id.trim().is_empty() {
            return Err(anyhow!("extractor descriptor id must not be empty"));
        }
        if desc.kind != expected_kind {
            return Err(anyhow!(
                "extractor '{}' declared kind {:?}, expected {:?}",
                desc.id,
                desc.kind,
                expected_kind
            ));
        }
        if !contract_version_satisfies(GRAPH_SCHEMA_VERSION, &desc.contract_req) {
            return Err(anyhow!(
                "extractor '{}' requires schema contract '{}', incompatible with '{}'",
                desc.id,
                desc.contract_req,
                GRAPH_SCHEMA_VERSION
            ));
        }
        if self.file.iter().any(|e| e.descriptor().id == desc.id)
            || self.corpus.iter().any(|e| e.descriptor().id == desc.id)
        {
            return Err(anyhow!("duplicate extractor descriptor id '{}'", desc.id));
        }
        Ok(())
    }

    pub fn descriptors(&self) -> Vec<ServiceDescriptor> {
        let mut out: Vec<ServiceDescriptor> = self
            .file
            .iter()
            .map(|e| e.descriptor())
            .chain(self.corpus.iter().map(|e| e.descriptor()))
            .collect();
        out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn match_file(&self, rel_path: &str) -> Option<&Arc<dyn FileExtractor>> {
        self.file.iter().find(|ext| ext.matches(rel_path))
    }

    pub fn file_extractors(&self) -> &[Arc<dyn FileExtractor>] {
        &self.file
    }

    pub fn corpus_extractors(&self) -> &[Arc<dyn CorpusExtractor>] {
        &self.corpus
    }
}

enum FileOutcome {
    Hit(FileExtraction),
    Parsed(FileExtraction),
    Diagnostic(ServiceDiagnostic),
}

/// Walk `root` honoring `.gitignore`, skip build/vendor directories, and extract all supported
/// files using the default built-in extractor registry in parallel via `rayon`.
pub fn extract_corpus(root: &Path, cache: Option<&ExtractionCache>) -> Result<CorpusExtraction> {
    extract_corpus_with(root, cache, &ExtractorRegistry::default_builtin())
}

/// Walk `root` and extract all files matched by `registry` under `ServiceBoundary` isolation.
pub fn extract_corpus_with(
    root: &Path,
    cache: Option<&ExtractionCache>,
    registry: &ExtractorRegistry,
) -> Result<CorpusExtraction> {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let discovered = collect_files_for(root, registry);

    let outcomes: Vec<FileOutcome> = discovered
        .par_iter()
        .filter_map(|abs_path| {
            let rel = abs_path
                .strip_prefix(root)
                .or_else(|_| abs_path.strip_prefix(&canonical_root))
                .ok()?;
            let rel_str = normalize_rel(&rel.to_string_lossy());
            let extractor = registry.match_file(&rel_str)?;
            let desc = extractor.descriptor();
            let bytes =
                safe_io::read_confined_file(&canonical_root, rel, Some(MAX_FILE_BYTES)).ok()??;
            let hash = sha256_hex(&bytes);

            if let Some(c) = cache {
                if let Some(cached) = c.files.get(&rel_str) {
                    if cached.content_hash == hash
                        && cached.extractor_id == desc.id
                        && cached.extractor_version == desc.version
                    {
                        return Some(FileOutcome::Hit(cached.clone()));
                    }
                }
            }

            let input = FileInput {
                rel_path: &rel_str,
                content_hash: &hash,
                bytes: &bytes,
            };

            let res = ServiceBoundary::run(&desc.id, Some(&rel_str), || {
                let mut ext = extractor.extract(&input)?;
                normalize_and_validate_extraction(&mut ext, &desc, Some((&rel_str, &hash)))?;
                Ok(ext)
            });

            match res {
                Ok(ext) => Some(FileOutcome::Parsed(ext)),
                Err(diag) => Some(FileOutcome::Diagnostic(diag)),
            }
        })
        .collect();

    let mut by_file: BTreeMap<String, FileExtraction> = BTreeMap::new();
    let mut updated_cache = ExtractionCache::new();
    let mut diagnostics = Vec::new();
    let mut cache_hits = 0usize;
    let mut parsed_files = 0usize;

    for outcome in outcomes {
        match outcome {
            FileOutcome::Hit(ext) => {
                cache_hits += 1;
                updated_cache
                    .files
                    .insert(ext.source_file.clone(), ext.clone());
                by_file.insert(ext.source_file.clone(), ext);
            }
            FileOutcome::Parsed(ext) => {
                parsed_files += 1;
                updated_cache
                    .files
                    .insert(ext.source_file.clone(), ext.clone());
                by_file.insert(ext.source_file.clone(), ext);
            }
            FileOutcome::Diagnostic(diag) => {
                diagnostics.push(diag);
            }
        }
    }

    let base_extractions: Vec<FileExtraction> = by_file.values().cloned().collect();
    for corpus_ext in registry.corpus_extractors() {
        let desc = corpus_ext.descriptor();
        let res = ServiceBoundary::run(&desc.id, None, || {
            let mut extra_files = corpus_ext.extract_corpus(root, &base_extractions)?;
            for ext in &mut extra_files {
                normalize_and_validate_extraction(ext, &desc, None)?;
            }
            Ok(extra_files)
        });

        match res {
            Ok(extra_files) => {
                for extra in extra_files {
                    merge_extraction(&mut by_file, extra);
                }
            }
            Err(diag) => diagnostics.push(diag),
        }
    }

    let extractions: Vec<FileExtraction> = by_file.into_values().collect();
    diagnostics.sort();

    Ok(CorpusExtraction {
        extractions,
        cache_hits,
        parsed_files,
        updated_cache,
        diagnostics,
    })
}

fn normalize_and_validate_extraction(
    ext: &mut FileExtraction,
    desc: &ServiceDescriptor,
    fallback: Option<(&str, &str)>,
) -> Result<()> {
    ext.extractor_id = desc.id.clone();
    ext.extractor_version = desc.version.clone();

    if let Some((rel_str, hash)) = fallback {
        if ext.source_file.trim().is_empty() {
            ext.source_file = rel_str.to_string();
        } else {
            ext.source_file = normalize_rel(&ext.source_file);
        }
        if ext.content_hash.trim().is_empty() {
            ext.content_hash = hash.to_string();
        }
    } else {
        ext.source_file = normalize_rel(&ext.source_file);
    }

    for edge in &ext.edges {
        validate_provenance(edge)?;
    }

    sort_extraction_contents(ext);
    Ok(())
}

fn sort_extraction_contents(ext: &mut FileExtraction) {
    ext.nodes
        .sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.id.cmp(&b.id)));
    ext.edges.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.relation.cmp(&b.relation))
    });
    ext.pending_refs.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.from_id.cmp(&b.from_id))
            .then_with(|| a.target_name.cmp(&b.target_name))
            .then_with(|| a.relation.cmp(&b.relation))
    });
}

fn merge_extraction(by_file: &mut BTreeMap<String, FileExtraction>, mut extra: FileExtraction) {
    sort_extraction_contents(&mut extra);
    if let Some(existing) = by_file.get_mut(&extra.source_file) {
        // Same-id nodes keep the first (existing) node but gain meta keys / optional fields it
        // lacks (e.g. `scip_symbol`). Insertion order is deterministic: existing, then extra.
        let mut merged: BTreeMap<String, lattice_core::Node> = BTreeMap::new();
        for node in existing.nodes.drain(..).chain(extra.nodes) {
            match merged.get_mut(&node.id) {
                Some(kept) => {
                    for (k, v) in node.meta {
                        kept.meta.entry(k).or_insert(v);
                    }
                    if kept.end_line.is_none() {
                        kept.end_line = node.end_line;
                    }
                    if kept.signature.is_none() {
                        kept.signature = node.signature;
                    }
                }
                None => {
                    merged.insert(node.id.clone(), node);
                }
            }
        }
        existing.nodes = merged.into_values().collect();
        existing.edges.extend(extra.edges);
        existing.pending_refs.extend(extra.pending_refs);
        sort_extraction_contents(existing);
        existing.edges.dedup_by(|a, b| {
            a.source == b.source
                && a.target == b.target
                && a.relation == b.relation
                && a.line == b.line
                && a.source_file == b.source_file
        });
        existing.pending_refs.dedup();
    } else {
        by_file.insert(extra.source_file.clone(), extra);
    }
}

pub fn collect_files(root: &Path) -> Vec<PathBuf> {
    collect_files_for(root, &ExtractorRegistry::default_builtin())
}

pub fn collect_files_for(root: &Path, registry: &ExtractorRegistry) -> Vec<PathBuf> {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut files = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|entry| {
            if entry.depth() > 0 && entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
                return false;
            }
            let name = entry.file_name().to_str().unwrap_or("");
            if entry.depth() > 0 && entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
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
        if entry.depth() == 0 {
            continue;
        }
        if entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        if !safe_io::is_confined_regular_file(&canonical_root, rel) {
            continue;
        }
        let rel_str = normalize_rel(&rel.to_string_lossy());
        if registry.match_file(&rel_str).is_some() {
            files.push(path.to_path_buf());
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{file_node_id, symbol_node_id, Confidence, Edge, EdgeKind, Node, NodeKind};
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    struct StubExtractor {
        id: &'static str,
        version: String,
        priority: u16,
        ext: &'static str,
        panic_on_bad: bool,
        emit_invalid_edge: bool,
    }

    impl StubExtractor {
        fn new(id: &'static str, version: &str, priority: u16, ext: &'static str) -> Self {
            Self {
                id,
                version: version.to_string(),
                priority,
                ext,
                panic_on_bad: false,
                emit_invalid_edge: false,
            }
        }
    }

    impl FileExtractor for StubExtractor {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor {
                id: self.id.to_string(),
                kind: ServiceKind::Extractor,
                version: self.version.clone(),
                contract_req: "^1.0".to_string(),
                priority: self.priority,
                capabilities: vec![self.ext.to_string()],
            }
        }

        fn matches(&self, rel_path: &str) -> bool {
            Path::new(rel_path).extension().and_then(|s| s.to_str()) == Some(self.ext)
        }

        fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
            if self.panic_on_bad && input.rel_path.starts_with("bad") {
                panic!("boom on {}", input.rel_path);
            }
            let norm = normalize_rel(input.rel_path);
            let file_id = file_node_id(&norm);
            let sym_id = symbol_node_id(&norm, None, "Item", 1);
            let edge_line = if self.emit_invalid_edge { 0 } else { 1 };
            Ok(FileExtraction {
                source_file: norm.clone(),
                language: "stub".to_string(),
                content_hash: input.content_hash.to_string(),
                extractor_id: String::new(),
                extractor_version: String::new(),
                nodes: vec![
                    Node {
                        id: file_id.clone(),
                        label: norm.clone(),
                        kind: NodeKind::File,
                        language: "stub".to_string(),
                        source_file: norm.clone(),
                        line: 1,
                        end_line: Some(1),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                    Node {
                        id: sym_id.clone(),
                        label: "Item".to_string(),
                        kind: NodeKind::Struct,
                        language: "stub".to_string(),
                        source_file: norm.clone(),
                        line: 1,
                        end_line: Some(1),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                ],
                edges: vec![Edge {
                    source: file_id,
                    target: sym_id,
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: norm,
                    line: edge_line,
                    meta: BTreeMap::new(),
                }],
                pending_refs: Vec::new(),
            })
        }
    }

    struct BadContractExtractor;

    impl FileExtractor for BadContractExtractor {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor {
                id: "extractor.future".to_string(),
                kind: ServiceKind::Extractor,
                version: "1.0.0".to_string(),
                contract_req: "^99.0".to_string(),
                priority: 10,
                capabilities: vec!["stub".to_string()],
            }
        }

        fn matches(&self, _rel_path: &str) -> bool {
            false
        }

        fn extract(&self, _input: &FileInput<'_>) -> Result<FileExtraction> {
            unreachable!()
        }
    }

    struct StubCorpusExtractor {
        id: &'static str,
        should_fail: bool,
    }

    impl CorpusExtractor for StubCorpusExtractor {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor {
                id: self.id.to_string(),
                kind: ServiceKind::CorpusExtractor,
                version: "0.1.0".to_string(),
                contract_req: "^1.0".to_string(),
                priority: 20,
                capabilities: vec!["corpus".to_string()],
            }
        }

        fn extract_corpus(
            &self,
            _root: &Path,
            files: &[FileExtraction],
        ) -> Result<Vec<FileExtraction>> {
            if self.should_fail {
                return Err(anyhow!("corpus pass failed"));
            }
            let Some(first) = files.first() else {
                return Ok(Vec::new());
            };
            let synth_id = symbol_node_id(&first.source_file, None, "CorpusLink", 2);
            Ok(vec![FileExtraction {
                source_file: first.source_file.clone(),
                language: first.language.clone(),
                content_hash: first.content_hash.clone(),
                extractor_id: String::new(),
                extractor_version: String::new(),
                nodes: vec![Node {
                    id: synth_id.clone(),
                    label: "CorpusLink".to_string(),
                    kind: NodeKind::Function,
                    language: first.language.clone(),
                    source_file: first.source_file.clone(),
                    line: 2,
                    end_line: Some(2),
                    community: None,
                    signature: None,
                    meta: BTreeMap::new(),
                }],
                edges: vec![Edge {
                    source: file_node_id(&first.source_file),
                    target: synth_id,
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Inferred,
                    confidence_score: 0.8,
                    source_file: first.source_file.clone(),
                    line: 2,
                    meta: BTreeMap::new(),
                }],
                pending_refs: Vec::new(),
            }])
        }
    }

    #[cfg(all(
        feature = "lang-rust",
        feature = "lang-proto",
        feature = "lang-dart",
        feature = "docs-md"
    ))]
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
        assert!(pass1.diagnostics.is_empty());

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
        assert!(pass2.diagnostics.is_empty());
    }

    #[cfg(feature = "lang-rust")]
    #[test]
    fn rust_extractor_extracts_symbols_and_provenance() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("lib.rs"),
            "pub struct Alpha;\nimpl Alpha { pub fn step(&self) {} }\n",
        )
        .unwrap();

        let corpus = extract_corpus(dir.path(), None).unwrap();
        assert_eq!(corpus.parsed_files, 1);
        assert!(corpus.diagnostics.is_empty());
        assert_eq!(corpus.extractions[0].extractor_id, "extractor.ast.rust");
        assert!(corpus.extractions[0]
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::Struct && n.label == "Alpha"));
    }

    #[cfg(feature = "docs-md")]
    #[test]
    fn markdown_extractor_extracts_headings_and_links() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("GUIDE.md"),
            "# Architecture\nSee [core](src/lib.rs).\n",
        )
        .unwrap();

        let corpus = extract_corpus(dir.path(), None).unwrap();
        assert_eq!(corpus.parsed_files, 1);
        assert!(corpus.diagnostics.is_empty());
        assert_eq!(
            corpus.extractions[0].extractor_id,
            "extractor.docs.markdown"
        );
        assert!(corpus.extractions[0]
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::Heading && n.label == "Architecture"));
        assert_eq!(corpus.extractions[0].pending_refs.len(), 1);
    }

    #[cfg(feature = "docs-md")]
    #[test]
    fn markdown_extractor_builds_atx_hierarchy_and_honors_fences() {
        let ext = extractors::markdown::MarkdownExtractor;
        let md = "\
# Top A
## Child B
```rust
# Fake backtick heading
```
~~~~markdown
## Fake tilde heading
~~~
### Still fenced tilde
~~~~
### Deep C
#### Level4
###### Level6
    # Indented four spaces ignored
#nospace ignored
# Sibling D
";
        let input = FileInput {
            rel_path: "DOC.md",
            content_hash: "h",
            bytes: md.as_bytes(),
        };
        let parsed = ext.extract(&input).unwrap();
        let headings: Vec<(&str, &str, &str)> = parsed
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Heading)
            .map(|n| {
                let parent = parsed
                    .edges
                    .iter()
                    .find(|e| e.target == n.id && e.relation == EdgeKind::Contains)
                    .map(|e| e.source.as_str())
                    .unwrap();
                (n.label.as_str(), n.signature.as_deref().unwrap(), parent)
            })
            .collect();

        assert_eq!(headings.len(), 6, "headings: {headings:?}");
        let doc_id = "file:DOC.md";
        let top_a = &parsed.nodes[1].id;
        let child_b = &parsed.nodes[2].id;
        let deep_c = &parsed.nodes[3].id;
        let level_4 = &parsed.nodes[4].id;

        assert_eq!(headings[0], ("Top A", "h1", doc_id));
        assert_eq!(headings[1], ("Child B", "h2", top_a.as_str()));
        assert_eq!(headings[2], ("Deep C", "h3", child_b.as_str()));
        assert_eq!(headings[3], ("Level4", "h4", deep_c.as_str()));
        assert_eq!(headings[4], ("Level6", "h6", level_4.as_str()));
        assert_eq!(headings[5], ("Sibling D", "h1", doc_id));
    }

    #[cfg(feature = "docs-yaml")]
    #[test]
    fn yaml_extractor_errors_on_invalid_yaml_via_diagnostic() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("ok.yaml"), "entry: src/main.rs\n").unwrap();
        fs::write(dir.path().join("bad.yaml"), "key: [unclosed\n").unwrap();

        let corpus = extract_corpus(dir.path(), None).unwrap();
        assert_eq!(corpus.parsed_files, 1);
        assert_eq!(corpus.extractions[0].source_file, "ok.yaml");
        assert_eq!(corpus.diagnostics.len(), 1);
        assert_eq!(
            corpus.diagnostics[0].source_file.as_deref(),
            Some("bad.yaml")
        );
        assert!(!corpus.updated_cache.files.contains_key("bad.yaml"));
    }

    #[cfg(feature = "docs-json")]
    #[test]
    fn json_extractor_errors_on_invalid_json_via_diagnostic() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("ok.json"), "{\"name\": \"lattice\"}\n").unwrap();
        fs::write(dir.path().join("bad.json"), "{not json").unwrap();

        let corpus = extract_corpus(dir.path(), None).unwrap();
        assert_eq!(corpus.parsed_files, 1);
        assert_eq!(corpus.extractions[0].source_file, "ok.json");
        assert_eq!(corpus.diagnostics.len(), 1);
        assert_eq!(
            corpus.diagnostics[0].source_file.as_deref(),
            Some("bad.json")
        );
    }

    #[test]
    fn versioned_cache_invalidates_on_extractor_version_bump() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("sample.stub"), "content").unwrap();

        let mut reg_v1 = ExtractorRegistry::new();
        reg_v1
            .register_file(Arc::new(StubExtractor::new(
                "extractor.test.stub",
                "0.1.0",
                10,
                "stub",
            )))
            .unwrap();

        let pass1 = extract_corpus_with(root, None, &reg_v1).unwrap();
        assert_eq!(pass1.parsed_files, 1);
        assert_eq!(pass1.cache_hits, 0);
        assert_eq!(pass1.extractions[0].extractor_version, "0.1.0");

        let pass2 = extract_corpus_with(root, Some(&pass1.updated_cache), &reg_v1).unwrap();
        assert_eq!(pass2.cache_hits, 1);
        assert_eq!(pass2.parsed_files, 0);

        let mut reg_v2 = ExtractorRegistry::new();
        reg_v2
            .register_file(Arc::new(StubExtractor::new(
                "extractor.test.stub",
                "0.2.0",
                10,
                "stub",
            )))
            .unwrap();

        let pass3 = extract_corpus_with(root, Some(&pass1.updated_cache), &reg_v2).unwrap();
        assert_eq!(pass3.cache_hits, 0);
        assert_eq!(pass3.parsed_files, 1);
        assert_eq!(pass3.extractions[0].extractor_version, "0.2.0");
    }

    #[test]
    fn fault_containment_isolates_panicking_extractor_in_parallel_run() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("bad.stub"), "bad").unwrap();
        fs::write(root.join("good.stub"), "good").unwrap();

        let mut ext = StubExtractor::new("extractor.test.panic", "0.1.0", 10, "stub");
        ext.panic_on_bad = true;

        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(ext)).unwrap();

        let corpus = extract_corpus_with(root, None, &reg).unwrap();
        assert_eq!(corpus.parsed_files, 1);
        assert_eq!(corpus.extractions.len(), 1);
        assert_eq!(corpus.extractions[0].source_file, "good.stub");
        assert!(corpus.updated_cache.files.contains_key("good.stub"));
        assert!(!corpus.updated_cache.files.contains_key("bad.stub"));

        assert_eq!(corpus.diagnostics.len(), 1);
        assert_eq!(corpus.diagnostics[0].service_id, "extractor.test.panic");
        assert_eq!(
            corpus.diagnostics[0].source_file.as_deref(),
            Some("bad.stub")
        );
        assert!(corpus.diagnostics[0].message.contains("boom"));
    }

    #[test]
    fn registry_rejects_duplicates_bad_contracts_and_orders_deterministically() {
        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(StubExtractor::new(
            "extractor.z",
            "0.1.0",
            20,
            "stub",
        )))
        .unwrap();
        reg.register_file(Arc::new(StubExtractor::new(
            "extractor.a",
            "0.1.0",
            10,
            "stub",
        )))
        .unwrap();

        assert!(reg
            .register_file(Arc::new(StubExtractor::new(
                "extractor.a",
                "0.2.0",
                5,
                "stub"
            )))
            .is_err());
        assert!(reg.register_file(Arc::new(BadContractExtractor)).is_err());

        let ids: Vec<String> = reg.descriptors().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["extractor.a", "extractor.z"]);
        assert_eq!(
            reg.match_file("x.stub").unwrap().descriptor().id,
            "extractor.a"
        );
    }

    #[test]
    fn provenance_violation_is_contained_by_service_boundary() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("a.stub"), "hello").unwrap();

        let mut ext = StubExtractor::new("extractor.test.bad_prov", "0.1.0", 10, "stub");
        ext.emit_invalid_edge = true;

        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(ext)).unwrap();

        let corpus = extract_corpus_with(dir.path(), None, &reg).unwrap();
        assert!(corpus.extractions.is_empty());
        assert_eq!(corpus.parsed_files, 0);
        assert_eq!(corpus.diagnostics.len(), 1);
        assert!(corpus.diagnostics[0].message.contains("INV-01"));
    }

    #[test]
    fn corpus_extractor_merges_results_and_isolates_failures() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("a.stub"), "hello").unwrap();

        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(StubExtractor::new(
            "extractor.test.stub",
            "0.1.0",
            10,
            "stub",
        )))
        .unwrap();
        reg.register_corpus(Arc::new(StubCorpusExtractor {
            id: "corpus.ok",
            should_fail: false,
        }))
        .unwrap();
        reg.register_corpus(Arc::new(StubCorpusExtractor {
            id: "corpus.fail",
            should_fail: true,
        }))
        .unwrap();

        let corpus = extract_corpus_with(dir.path(), None, &reg).unwrap();
        assert_eq!(corpus.extractions.len(), 1);
        assert!(corpus.extractions[0]
            .nodes
            .iter()
            .any(|n| n.label == "CorpusLink"));
        assert_eq!(corpus.diagnostics.len(), 1);
        assert_eq!(corpus.diagnostics[0].service_id, "corpus.fail");
    }

    #[cfg(all(unix, feature = "plugin-subprocess"))]
    #[test]
    fn subprocess_extractor_roundtrip_and_provenance_check() {
        use crate::extractors::subprocess::SubprocessExtractor;

        let ok_json = r#"{"source_file":"demo.ext","language":"ext","content_hash":"abc","nodes":[{"id":"file:demo.ext","label":"demo.ext","kind":"file","language":"ext","source_file":"demo.ext","line":1},{"id":"sym:demo.ext::Foo@1","label":"Foo","kind":"struct","language":"ext","source_file":"demo.ext","line":1}],"edges":[{"source":"file:demo.ext","target":"sym:demo.ext::Foo@1","relation":"contains","confidence":"EXTRACTED","confidence_score":1.0,"source_file":"demo.ext","line":1}],"pending_refs":[]}"#;

        let ok_sub = SubprocessExtractor::new(
            "extractor.sub.ok",
            "0.1.0",
            vec![".ext".to_string()],
            "sh",
            vec![
                "-c".to_string(),
                format!("cat >/dev/null; printf '%s\\n' '{ok_json}'"),
            ],
        );
        assert!(ok_sub.matches("dir/demo.ext"));
        let input = FileInput {
            rel_path: "demo.ext",
            content_hash: "abc",
            bytes: b"struct Foo {}",
        };
        let extracted = ok_sub.extract(&input).unwrap();
        assert_eq!(extracted.extractor_id, "extractor.sub.ok");
        assert_eq!(extracted.nodes.len(), 2);

        let bad_json = r#"{"source_file":"demo.ext","language":"ext","content_hash":"abc","nodes":[],"edges":[{"source":"a","target":"b","relation":"calls","confidence":"EXTRACTED","confidence_score":1.0,"source_file":"demo.ext","line":0}],"pending_refs":[]}"#;
        let bad_sub = SubprocessExtractor::new(
            "extractor.sub.bad",
            "0.1.0",
            vec!["ext".to_string()],
            "sh",
            vec![
                "-c".to_string(),
                format!("cat >/dev/null; printf '%s\\n' '{bad_json}'"),
            ],
        );
        let err = bad_sub.extract(&input).unwrap_err();
        assert!(format!("{err:#}").contains("INV-01"));
    }

    #[cfg(unix)]
    #[test]
    fn collect_and_extract_skip_symlinks_escaping_root() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let root = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(root.join("inside.stub"), "inside").unwrap();
        fs::write(outside.join("secret.stub"), "outside_secret").unwrap();
        fs::write(outside.join("canary.stub"), "canary_value").unwrap();
        fs::write(root.join("inside.rs"), "pub fn inside_fn() {}\n").unwrap();
        fs::write(outside.join("secret.rs"), "pub fn leaked_fn() {}\n").unwrap();
        fs::write(outside.join("canary.yaml"), "secret: canary_value\n").unwrap();

        symlink(outside.join("secret.stub"), root.join("linked_secret.stub")).unwrap();
        symlink(outside.join("canary.stub"), root.join("linked_canary.stub")).unwrap();
        symlink(root.join("inside.stub"), root.join("internal_link.stub")).unwrap();
        symlink(outside.join("missing.stub"), root.join("dangling.stub")).unwrap();

        symlink(outside.join("secret.rs"), root.join("linked_secret.rs")).unwrap();
        symlink(outside.join("canary.yaml"), root.join("linked_canary.yaml")).unwrap();
        symlink(root.join("inside.rs"), root.join("internal_link.rs")).unwrap();
        symlink(outside.join("missing.rs"), root.join("dangling.rs")).unwrap();

        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(StubExtractor::new(
            "extractor.test.symlink_guard",
            "0.1.0",
            10,
            "stub",
        )))
        .unwrap();

        let stub_files = collect_files_for(&root, &reg);
        let stub_rels: Vec<String> = stub_files
            .iter()
            .map(|p| normalize_rel(&p.strip_prefix(&root).unwrap().to_string_lossy()))
            .collect();
        assert!(stub_rels.contains(&"inside.stub".to_string()));
        assert!(!stub_rels.contains(&"internal_link.stub".to_string()));
        assert!(!stub_rels.contains(&"linked_secret.stub".to_string()));
        assert!(!stub_rels.contains(&"linked_canary.stub".to_string()));
        assert!(!stub_rels.contains(&"dangling.stub".to_string()));

        let stub_corpus = extract_corpus_with(&root, None, &reg).unwrap();
        let stub_extracted: Vec<&str> = stub_corpus
            .extractions
            .iter()
            .map(|e| e.source_file.as_str())
            .collect();
        assert!(stub_extracted.contains(&"inside.stub"));
        assert!(!stub_extracted.contains(&"internal_link.stub"));
        assert!(!stub_extracted.contains(&"linked_secret.stub"));
        assert!(!stub_extracted.contains(&"linked_canary.stub"));
        assert!(!stub_extracted.contains(&"dangling.stub"));

        let default_files = collect_files(&root);
        let default_rels: Vec<String> = default_files
            .iter()
            .map(|p| normalize_rel(&p.strip_prefix(&root).unwrap().to_string_lossy()))
            .collect();
        if cfg!(feature = "lang-rust") {
            assert!(default_rels.contains(&"inside.rs".to_string()));
        }
        assert!(!default_rels.contains(&"internal_link.rs".to_string()));
        assert!(!default_rels.contains(&"linked_secret.rs".to_string()));
        assert!(!default_rels.contains(&"linked_canary.yaml".to_string()));
        assert!(!default_rels.contains(&"dangling.rs".to_string()));

        let corpus = extract_corpus(&root, None).unwrap();
        let extracted_files: Vec<&str> = corpus
            .extractions
            .iter()
            .map(|e| e.source_file.as_str())
            .collect();
        if cfg!(feature = "lang-rust") {
            assert!(extracted_files.contains(&"inside.rs"));
        }
        assert!(!extracted_files.contains(&"internal_link.rs"));
        assert!(!extracted_files.contains(&"linked_secret.rs"));
        assert!(!extracted_files.contains(&"linked_canary.yaml"));
        assert!(!corpus
            .extractions
            .iter()
            .flat_map(|e| e.nodes.iter())
            .any(|n| n.label == "leaked_fn"));
    }
}
