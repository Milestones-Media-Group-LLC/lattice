//! Shared Tree-sitter Strategy (`TreeSitterStrategy` + `LanguageSpec`) running on [`AnalysisSpine`].

use crate::ast_walk::MAX_AST_DEPTH;
use crate::complexity::collect_tree_complexity;
use crate::unknown_edges::scan_unknown_edges;
use anyhow::{anyhow, Result};
use lattice_core::{
    AdapterCapability, AdapterManifest, AdapterRuntime, AnalysisBuilder, EdgeKind, NodeKind,
    SpineInput, SymbolSpec, SyntaxStrategy, ADAPTER_MANIFEST_SCHEMA_VERSION,
};
use std::path::Path;
use tree_sitter::{Language, Node as TsNode, Parser};

/// Return `true` when `rel_path` ends with one of `exts` (exact extension match without dot).
pub fn path_has_extension(rel_path: &str, exts: &[&str]) -> bool {
    let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
        return false;
    };
    exts.contains(&ext)
}

/// Declarative specification for a built-in Tier 1 Tree-sitter language strategy.
#[derive(Clone, Copy)]
pub struct LanguageSpec {
    pub id: &'static str,
    pub version: &'static str,
    pub language: &'static str,
    pub complexity_lang: &'static str,
    pub extensions: &'static [&'static str],
    pub grammar: fn() -> Language,
    pub visit: fn(&mut TsExtractCtx<'_>, TsNode<'_>, &str, Option<&str>),
}

/// Strategy Pattern implementation shared by every built-in Tree-sitter language extractor.
///
/// Parses each file **once**, populating graph nodes/edges/pending_refs, conservative
/// `unknown_edges`, and (when requested) privacy-preserving `FileComplexityMetrics`.
#[derive(Clone, Copy)]
pub struct TreeSitterStrategy {
    pub spec: LanguageSpec,
}

impl TreeSitterStrategy {
    pub const fn new(spec: LanguageSpec) -> Self {
        Self { spec }
    }
}

impl SyntaxStrategy for TreeSitterStrategy {
    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
            id: self.spec.id.to_string(),
            version: self.spec.version.to_string(),
            contract_req: "^1.0".to_string(),
            runtime: AdapterRuntime::BuiltinAst as i32,
            priority: 10,
            capabilities: vec![
                AdapterCapability::Graph as i32,
                AdapterCapability::Complexity as i32,
            ],
            extensions: self
                .spec
                .extensions
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            languages: vec![self.spec.language.to_string()],
            command: String::new(),
            args: Vec::new(),
            pass_env: Vec::new(),
            timeout_ms: 0,
            max_output_bytes: 0,
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, self.spec.extensions)
    }

    fn analyze_into(
        &self,
        input: &SpineInput<'_>,
        out: &mut AnalysisBuilder,
        requested: &[AdapterCapability],
    ) -> Result<()> {
        let mut parser = Parser::new();
        let grammar = (self.spec.grammar)();
        parser.set_language(&grammar).map_err(|e| {
            anyhow!(
                "failed to load tree-sitter grammar for {}: {e}",
                self.spec.language
            )
        })?;
        let tree = parser
            .parse(input.source, None)
            .ok_or_else(|| anyhow!("tree-sitter failed to parse {}", input.rel_path))?;

        out.set_language(self.spec.language);
        let want_graph = requested.is_empty() || requested.contains(&AdapterCapability::Graph);
        if want_graph {
            let file_id = input.file_id.clone();
            let mut ctx = TsExtractCtx {
                source: input.bytes,
                depth: 0,
                depth_exceeded: false,
                out,
            };
            (self.spec.visit)(&mut ctx, tree.root_node(), &file_id, None);
            if ctx.depth_exceeded {
                return Err(anyhow!(
                    "AST depth limit ({MAX_AST_DEPTH}) exceeded in {}",
                    input.rel_path
                ));
            }
            scan_unknown_edges(self.spec.complexity_lang, input.source, out);
        }

        if requested.contains(&AdapterCapability::Complexity) {
            let metrics = collect_tree_complexity(self.spec.complexity_lang, &tree, input.bytes)
                .map_err(anyhow::Error::from)?;
            out.complexity = Some(metrics);
        }
        Ok(())
    }
}

/// Declares a public unit extractor struct backed by [`TreeSitterStrategy`] and [`SpineAdapter`].
#[macro_export]
macro_rules! impl_ts_extractor {
    ($struct_name:ident, $spec_fn:ident, $id:expr, $version:expr) => {
        #[derive(Debug, Default, Clone, Copy)]
        pub struct $struct_name;

        impl $struct_name {
            pub const ID: &'static str = $id;
            pub const VERSION: &'static str = $version;

            pub fn strategy() -> $crate::TreeSitterStrategy {
                $crate::TreeSitterStrategy::new($spec_fn())
            }
        }

        impl lattice_core::FileExtractor for $struct_name {
            fn descriptor(&self) -> lattice_core::ServiceDescriptor {
                lattice_core::SpineAdapter::new(Self::strategy()).descriptor()
            }

            fn runtime(&self) -> lattice_core::AdapterRuntime {
                lattice_core::AdapterRuntime::BuiltinAst
            }

            fn capabilities(&self) -> Vec<lattice_core::AdapterCapability> {
                vec![
                    lattice_core::AdapterCapability::Graph,
                    lattice_core::AdapterCapability::Complexity,
                ]
            }

            fn matches(&self, rel_path: &str) -> bool {
                lattice_core::SpineAdapter::new(Self::strategy()).matches(rel_path)
            }

            fn extract(
                &self,
                input: &lattice_core::FileInput<'_>,
            ) -> anyhow::Result<lattice_core::FileExtraction> {
                lattice_core::SpineAdapter::new(Self::strategy()).extract(input)
            }

            fn analyze(
                &self,
                input: &lattice_core::FileInput<'_>,
                requested: &[lattice_core::AdapterCapability],
            ) -> anyhow::Result<lattice_core::FileAnalysis> {
                lattice_core::SpineAdapter::new(Self::strategy()).analyze(input, requested)
            }
        }
    };
}

pub struct TsExtractCtx<'a> {
    source: &'a [u8],
    depth: usize,
    depth_exceeded: bool,
    out: &'a mut AnalysisBuilder,
}

impl<'a> TsExtractCtx<'a> {
    pub fn source(&self) -> &'a [u8] {
        self.source
    }

    pub fn text(&self, node: TsNode<'_>) -> String {
        node.utf8_text(self.source).unwrap_or("").trim().to_string()
    }

    pub fn add_symbol(
        &mut self,
        owner_id: &str,
        scope: Option<&str>,
        name: String,
        kind: NodeKind,
        node: TsNode<'_>,
    ) -> String {
        self.out.add_symbol(
            owner_id,
            SymbolSpec {
                scope,
                name,
                kind,
                line: node.start_position().row + 1,
                end_line: Some(node.end_position().row + 1),
                signature: None,
            },
        )
    }

    pub fn attach_signature(&mut self, signature: Option<String>) {
        if let Some(last) = self.out.nodes.last_mut() {
            last.signature = signature;
        }
    }

    pub fn add_ref(&mut self, from_id: &str, target: String, relation: EdgeKind, node: TsNode<'_>) {
        let clean = target
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ';');
        if clean.is_empty() || is_noise_callee(clean) {
            return;
        }
        self.out
            .add_ref(from_id, clean, relation, node.start_position().row + 1);
    }

    pub fn walk_children(
        &mut self,
        node: TsNode<'_>,
        owner_id: &str,
        scope: Option<&str>,
        visit: fn(&mut TsExtractCtx<'_>, TsNode<'_>, &str, Option<&str>),
    ) {
        if self.depth_exceeded || self.depth >= MAX_AST_DEPTH {
            self.depth_exceeded = true;
            return;
        }
        self.depth += 1;
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if self.depth_exceeded {
                break;
            }
            visit(self, child, owner_id, scope);
        }
        self.depth = self.depth.saturating_sub(1);
    }
}

pub fn first_child_of_kind_text(node: TsNode<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == kind {
            let t = child.utf8_text(source).unwrap_or("").trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub fn find_first_descendant_text(node: TsNode<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == kind {
            let t = child.utf8_text(source).unwrap_or("").trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        if let Some(found) = find_first_descendant_text(child, kind, source) {
            return Some(found);
        }
    }
    None
}

pub fn last_ident(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
    let no_gen = trimmed.split('<').next().unwrap_or(trimmed);
    no_gen
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn is_noise_callee(name: &str) -> bool {
    matches!(
        name,
        "len"
            | "clone"
            | "to_string"
            | "into"
            | "from"
            | "unwrap"
            | "expect"
            | "ok"
            | "err"
            | "some"
            | "none"
            | "push"
            | "insert"
            | "get"
            | "iter"
            | "collect"
            | "map"
            | "filter"
            | "trim"
            | "split"
            | "format"
            | "println"
            | "eprintln"
            | "print"
            | "log"
            | "str"
            | "int"
            | "list"
            | "dict"
            | "set"
            | "range"
            | "append"
            | "join"
    )
}

pub fn clean_local_web_ref(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == ';')
        .trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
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
        if trimmed.len() >= prefix.len()
            && trimmed.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            return None;
        }
    }
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag).trim();
    (!no_query.is_empty()).then(|| no_query.to_string())
}

pub fn collapse_whitespace_truncated(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut in_ws = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                if count + 1 >= max_chars {
                    break;
                }
                out.push(' ');
                count += 1;
                in_ws = true;
            }
        } else {
            if count >= max_chars {
                break;
            }
            out.push(ch);
            count += 1;
            in_ws = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}
