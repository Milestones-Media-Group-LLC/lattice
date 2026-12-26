//! Self-contained HTML/SVG Tier-1 AST language package (`lattice-lang-html`).
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguagePackage, NodeKind};
use lattice_ts_spine::{
    clean_local_web_ref, collapse_whitespace_truncated, tree_sitter::Node as TsNode, LanguageSpec,
    TsExtractCtx,
};
use std::sync::Arc;

pub fn language() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_html::LANGUAGE.into()
}

#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlLanguagePackage;

impl LanguagePackage for HtmlLanguagePackage {
    fn language(&self) -> &'static str {
        "html"
    }
    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![Arc::new(HtmlExtractor)]
    }
}

fn html_spec() -> LanguageSpec {
    LanguageSpec {
        id: HtmlExtractor::ID,
        version: HtmlExtractor::VERSION,
        language: "html",
        complexity_lang: "html",
        extensions: &["html", "htm", "svg"],
        grammar: language,
        visit: visit_html,
    }
}

lattice_ts_spine::impl_ts_extractor!(HtmlExtractor, html_spec, "extractor.ast.html", "0.1.0");

fn has_ext_ci(path: &str, ext: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

fn extract_tag_node(element: TsNode<'_>) -> Option<TsNode<'_>> {
    let mut cursor = element.walk();
    for child in element.named_children(&mut cursor) {
        if matches!(child.kind(), "start_tag" | "self_closing_tag") {
            return Some(child);
        }
    }
    None
}

fn extract_attr_value(attr_node: TsNode<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = attr_node.walk();
    for child in attr_node.named_children(&mut cursor) {
        match child.kind() {
            "attribute_value" => {
                if let Ok(val) = child.utf8_text(source) {
                    return Some(val.trim().to_string());
                }
            }
            "quoted_attribute_value" => {
                let mut inner_cursor = child.walk();
                for inner in child.named_children(&mut inner_cursor) {
                    if inner.kind() == "attribute_value" {
                        if let Ok(val) = inner.utf8_text(source) {
                            return Some(val.trim().to_string());
                        }
                    }
                }
                if let Ok(raw) = child.utf8_text(source) {
                    let s = raw.trim();
                    let unquoted = s
                        .strip_prefix('"')
                        .and_then(|v| v.strip_suffix('"'))
                        .or_else(|| s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                        .unwrap_or(s);
                    return Some(unquoted.trim().to_string());
                }
            }
            _ => {}
        }
    }
    None
}

fn collect_inline_text(node: TsNode<'_>, source: &[u8]) -> String {
    const MAX_INLINE_NODES: usize = 64;
    const MAX_INLINE_DEPTH: usize = 8;
    let mut parts = Vec::new();
    let mut cursor = node.walk();
    let mut visited = 0usize;
    let mut depth = 0usize;

    loop {
        visited += 1;
        if visited > MAX_INLINE_NODES {
            break;
        }
        let cur = cursor.node();
        if matches!(cur.kind(), "text" | "entity") {
            if let Ok(raw) = cur.utf8_text(source) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed);
                }
            }
        }
        if depth < MAX_INLINE_DEPTH
            && !matches!(cur.kind(), "script_element" | "style_element")
            && cursor.goto_first_child()
        {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return collapse_whitespace_truncated(&parts.join(" "), 120);
            }
            depth = depth.saturating_sub(1);
        }
    }

    collapse_whitespace_truncated(&parts.join(" "), 120)
}

fn visit_html(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    if matches!(node.kind(), "element" | "script_element" | "style_element") {
        if let Some(tag) = extract_tag_node(node) {
            let mut tag_lower: Option<String> = None;
            let mut id_attr: Option<String> = None;
            let mut rel_attr: Option<String> = None;
            let mut attrs: Vec<(String, String, TsNode<'_>)> = Vec::new();

            let mut tag_cursor = tag.walk();
            for child in tag.named_children(&mut tag_cursor) {
                match child.kind() {
                    "tag_name" if tag_lower.is_none() => {
                        let t = ctx.text(child).to_ascii_lowercase();
                        if !t.is_empty() {
                            tag_lower = Some(t);
                        }
                    }
                    "attribute" => {
                        let mut attr_name: Option<String> = None;
                        let mut ac = child.walk();
                        for sub in child.named_children(&mut ac) {
                            if sub.kind() == "attribute_name" {
                                let name = ctx.text(sub).to_ascii_lowercase();
                                if !name.is_empty() {
                                    attr_name = Some(name);
                                }
                                break;
                            }
                        }
                        if let Some(name) = attr_name {
                            if let Some(val) = extract_attr_value(child, ctx.source()) {
                                if !val.is_empty() {
                                    if name == "id" && id_attr.is_none() {
                                        id_attr = Some(val.clone());
                                    } else if name == "rel" && rel_attr.is_none() {
                                        rel_attr = Some(val.clone());
                                    }
                                    attrs.push((name, val, child));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if let Some(tag_name) = tag_lower {
                let mut child_owner = owner_id.to_string();
                let mut child_scope = scope.map(str::to_string);

                if let Some(id_val) = id_attr {
                    let mod_id = ctx.add_symbol(
                        &child_owner,
                        child_scope.as_deref(),
                        id_val.clone(),
                        NodeKind::Module,
                        node,
                    );
                    ctx.attach_signature(Some(format!("<{tag_name} id=\"{id_val}\">")));
                    child_owner = mod_id;
                    child_scope = Some(id_val);
                }

                if matches!(
                    tag_name.as_str(),
                    "title" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                ) {
                    let heading = collect_inline_text(node, ctx.source());
                    if !heading.is_empty() {
                        let _ = ctx.add_symbol(
                            &child_owner,
                            child_scope.as_deref(),
                            heading,
                            NodeKind::Heading,
                            node,
                        );
                        ctx.attach_signature(Some(format!("<{tag_name}>")));
                    }
                }

                if tag_name.contains('-') {
                    ctx.add_ref(&child_owner, tag_name.clone(), EdgeKind::References, node);
                }

                for (name, val, attr_node) in attrs {
                    match tag_name.as_str() {
                        "link" if name == "href" => {
                            if let Some(target) = clean_local_web_ref(&val) {
                                let is_import = rel_attr.as_deref().map_or_else(
                                    || {
                                        has_ext_ci(&target, "css")
                                            || has_ext_ci(&target, "js")
                                            || has_ext_ci(&target, "mjs")
                                    },
                                    |rel| {
                                        rel.split_ascii_whitespace().any(|tok| {
                                            tok.eq_ignore_ascii_case("stylesheet")
                                                || tok.eq_ignore_ascii_case("modulepreload")
                                                || tok.eq_ignore_ascii_case("preload")
                                        })
                                    },
                                );
                                let relation = if is_import {
                                    EdgeKind::Imports
                                } else {
                                    EdgeKind::References
                                };
                                ctx.add_ref(&child_owner, target, relation, attr_node);
                            }
                        }
                        "script" if name == "src" => {
                            if let Some(target) = clean_local_web_ref(&val) {
                                ctx.add_ref(&child_owner, target, EdgeKind::Imports, attr_node);
                            }
                        }
                        "a" | "img" | "source" | "iframe" | "object" | "use"
                            if matches!(name.as_str(), "href" | "src" | "data" | "xlink:href") =>
                        {
                            if let Some(target) = clean_local_web_ref(&val) {
                                ctx.add_ref(&child_owner, target, EdgeKind::References, attr_node);
                            }
                        }
                        _ => {}
                    }
                }

                ctx.walk_children(node, &child_owner, child_scope.as_deref(), visit_html);
                return;
            }
        }
    }

    ctx.walk_children(node, owner_id, scope, visit_html);
}
