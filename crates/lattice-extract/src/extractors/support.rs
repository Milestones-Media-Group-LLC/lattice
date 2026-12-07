use anyhow::{anyhow, Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction,
    FileInput, Node, NodeKind, PendingRef,
};
use std::collections::BTreeMap;
use std::path::Path;
use tree_sitter::{Language, Node as TsNode, Parser};

pub struct TsExtractCtx<'a> {
    language: String,
    rel_path: String,
    source: &'a [u8],
    depth: usize,
    depth_exceeded: bool,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub pending_refs: Vec<PendingRef>,
}

impl<'a> TsExtractCtx<'a> {
    pub fn source(&self) -> &'a [u8] {
        self.source
    }

    pub fn text(&self, node: TsNode<'_>) -> String {
        node.utf8_text(self.source).unwrap_or("").trim().to_string()
    }

    pub fn line(node: TsNode<'_>) -> usize {
        node.start_position().row + 1
    }

    pub fn end_line(node: TsNode<'_>) -> usize {
        node.end_position().row + 1
    }

    pub fn add_symbol(
        &mut self,
        owner_id: &str,
        scope: Option<&str>,
        name: String,
        kind: NodeKind,
        node: TsNode<'_>,
        signature: Option<String>,
    ) -> String {
        let line = Self::line(node);
        let id = symbol_node_id(&self.rel_path, scope, &name, line);
        self.nodes.push(Node {
            id: id.clone(),
            label: name,
            kind,
            language: self.language.clone(),
            source_file: self.rel_path.clone(),
            line,
            end_line: Some(Self::end_line(node)),
            community: None,
            signature,
            meta: BTreeMap::new(),
        });
        self.edges.push(Edge {
            source: owner_id.to_string(),
            target: id.clone(),
            relation: EdgeKind::Contains,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: self.rel_path.clone(),
            line,
            meta: BTreeMap::new(),
        });
        id
    }

    pub fn add_ref(&mut self, from_id: &str, target: String, relation: EdgeKind, node: TsNode<'_>) {
        let clean = target
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ';');
        if clean.is_empty() || is_noise_callee(clean) {
            return;
        }
        self.pending_refs.push(PendingRef {
            from_id: from_id.to_string(),
            target_name: clean.to_string(),
            relation,
            source_file: self.rel_path.clone(),
            line: Self::line(node),
        });
    }

    pub fn walk_children(
        &mut self,
        node: TsNode<'_>,
        owner_id: &str,
        scope: Option<&str>,
        visit: fn(&mut TsExtractCtx<'_>, TsNode<'_>, &str, Option<&str>),
    ) {
        if self.depth_exceeded || self.depth >= crate::ast::MAX_AST_DEPTH {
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

pub fn run_ts_extractor(
    ts_language: &Language,
    language_name: &str,
    extractor_id: &str,
    extractor_version: &str,
    input: &FileInput<'_>,
    visit: fn(&mut TsExtractCtx<'_>, TsNode<'_>, &str, Option<&str>),
) -> Result<FileExtraction> {
    let source = std::str::from_utf8(input.bytes)
        .with_context(|| format!("non-UTF-8 source file {}", input.rel_path))?;

    let mut parser = Parser::new();
    parser
        .set_language(ts_language)
        .map_err(|e| anyhow!("failed to load tree-sitter grammar for {language_name}: {e}"))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("tree-sitter failed to parse {}", input.rel_path))?;

    let norm = normalize_rel(input.rel_path);
    let file_id = file_node_id(&norm);
    let file_label = Path::new(&norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&norm)
        .to_string();

    let mut ctx = TsExtractCtx {
        language: language_name.to_string(),
        rel_path: norm.clone(),
        source: source.as_bytes(),
        depth: 0,
        depth_exceeded: false,
        nodes: vec![Node {
            id: file_id.clone(),
            label: file_label,
            kind: NodeKind::File,
            language: language_name.to_string(),
            source_file: norm.clone(),
            line: 1,
            end_line: Some(source.lines().count().max(1)),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        }],
        edges: Vec::new(),
        pending_refs: Vec::new(),
    };

    visit(&mut ctx, tree.root_node(), &file_id, None);

    if ctx.depth_exceeded {
        return Err(anyhow!(
            "AST depth limit ({}) exceeded in {}",
            crate::ast::MAX_AST_DEPTH,
            input.rel_path
        ));
    }

    Ok(FileExtraction {
        source_file: norm,
        language: language_name.to_string(),
        content_hash: input.content_hash.to_string(),
        extractor_id: extractor_id.to_string(),
        extractor_version: extractor_version.to_string(),
        nodes: ctx.nodes,
        edges: ctx.edges,
        pending_refs: ctx.pending_refs,
    })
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
    // Strip generics `<...>`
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

#[cfg(any(feature = "lang-html", feature = "lang-css"))]
pub(crate) fn clean_local_web_ref(raw: &str) -> Option<String> {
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
    if no_query.is_empty() {
        None
    } else {
        Some(no_query.to_string())
    }
}

#[cfg(any(feature = "lang-html", feature = "lang-css"))]
pub(crate) fn collapse_whitespace_truncated(raw: &str, max_chars: usize) -> String {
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
