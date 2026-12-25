//! Self-contained CSS Tier-1 AST language package (`lattice-lang-css`).
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguageFingerprint, LanguagePackage, NodeKind};
use lattice_ts_spine::{
    clean_local_web_ref, collapse_whitespace_truncated, tree_sitter::Node as TsNode, LanguageSpec,
    TsExtractCtx,
};
use std::sync::Arc;

pub const FINGERPRINT_TEXTPROTO: &str = include_str!("../fingerprint.textproto");

pub fn language() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_css::LANGUAGE.into()
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CssLanguagePackage;

impl LanguagePackage for CssLanguagePackage {
    fn language(&self) -> &'static str {
        "css"
    }
    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        LanguageFingerprint::from_textproto(FINGERPRINT_TEXTPROTO).ok()
    }
    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![Arc::new(CssExtractor)]
    }
}

fn css_spec() -> LanguageSpec {
    LanguageSpec {
        id: CssExtractor::ID,
        version: CssExtractor::VERSION,
        language: "css",
        complexity_lang: "css",
        extensions: &["css"],
        grammar: language,
        visit: visit_css,
    }
}

lattice_ts_spine::impl_ts_extractor!(CssExtractor, css_spec, "extractor.ast.css", "0.1.0");

fn unquote_css_string(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(trimmed)
}

fn direct_child_by_kind<'a>(node: TsNode<'a>, kind: &str) -> Option<TsNode<'a>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|&child| child.kind() == kind);
    found
}

fn extract_call_first_arg(call: TsNode<'_>, source: &[u8]) -> Option<String> {
    let args = direct_child_by_kind(call, "arguments")?;
    let mut cursor = args.walk();
    for child in args.named_children(&mut cursor) {
        match child.kind() {
            "string_value" => {
                if let Ok(text) = child.utf8_text(source) {
                    return Some(unquote_css_string(text).trim().to_string());
                }
            }
            "plain_value" => {
                if let Ok(text) = child.utf8_text(source) {
                    return Some(text.trim().to_string());
                }
            }
            _ => {}
        }
    }
    let raw = args.utf8_text(source).ok()?.trim();
    let inner = raw
        .strip_prefix('(')
        .unwrap_or(raw)
        .strip_suffix(')')
        .unwrap_or(raw);
    let first = inner.split(',').next().unwrap_or(inner).trim();
    let unquoted = unquote_css_string(first).trim();
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_string())
    }
}

fn extract_url_from_call(call: TsNode<'_>, source: &[u8]) -> Option<String> {
    let fn_node = direct_child_by_kind(call, "function_name")?;
    let fn_name = fn_node.utf8_text(source).ok()?.trim();
    if !fn_name.eq_ignore_ascii_case("url") {
        return None;
    }
    let args = direct_child_by_kind(call, "arguments")?;
    if let Some(str_node) = direct_child_by_kind(args, "string_value") {
        if let Ok(text) = str_node.utf8_text(source) {
            let trimmed = unquote_css_string(text).trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let raw = args.utf8_text(source).ok()?.trim();
    let inner = raw
        .strip_prefix('(')
        .unwrap_or(raw)
        .strip_suffix(')')
        .unwrap_or(raw);
    let trimmed = unquote_css_string(inner).trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_import_target(node: TsNode<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "string_value" => {
                if let Ok(text) = child.utf8_text(source) {
                    return clean_local_web_ref(unquote_css_string(text));
                }
            }
            "call_expression" => {
                if let Some(raw) = extract_url_from_call(child, source) {
                    return clean_local_web_ref(&raw);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_declaration_value(decl: TsNode<'_>, source: &[u8]) -> Option<String> {
    let raw = decl.utf8_text(source).ok()?;
    let (_, rest) = raw.split_once(':')?;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let collapsed = collapse_whitespace_truncated(trimmed, 120);
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

fn extract_layer_name(at_rule: TsNode<'_>, source: &[u8]) -> Option<String> {
    let kw = direct_child_by_kind(at_rule, "at_keyword")?;
    if !kw
        .utf8_text(source)
        .ok()?
        .trim()
        .eq_ignore_ascii_case("@layer")
    {
        return None;
    }
    direct_child_by_kind(at_rule, "block")?;
    let mut cursor = at_rule.walk();
    for child in at_rule.named_children(&mut cursor) {
        match child.kind() {
            "at_keyword" | "block" | "comment" | "js_comment" => continue,
            _ => {
                let text = collapse_whitespace_truncated(child.utf8_text(source).ok()?, 120);
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn visit_css(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "import_statement" => {
            if let Some(target) = extract_import_target(node, ctx.source()) {
                ctx.add_ref(owner_id, target, EdgeKind::Imports, node);
            }
            return;
        }
        "keyframes_statement" => {
            if let Some(name_node) = direct_child_by_kind(node, "keyframes_name") {
                let name = ctx.text(name_node);
                if !name.is_empty() {
                    let kf_id =
                        ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Module, node);
                    ctx.attach_signature(Some("@keyframes".to_string()));
                    ctx.walk_children(node, &kf_id, Some(&name), visit_css);
                    return;
                }
            }
        }
        "at_rule" => {
            if let Some(layer_name) = extract_layer_name(node, ctx.source()) {
                let layer_id =
                    ctx.add_symbol(owner_id, scope, layer_name.clone(), NodeKind::Module, node);
                ctx.attach_signature(Some("@layer".to_string()));
                ctx.walk_children(node, &layer_id, Some(&layer_name), visit_css);
                return;
            }
        }
        "rule_set" => {
            if let Some(sel_node) = direct_child_by_kind(node, "selectors") {
                let selector = collapse_whitespace_truncated(&ctx.text(sel_node), 120);
                if !selector.is_empty() {
                    let rule_id =
                        ctx.add_symbol(owner_id, scope, selector.clone(), NodeKind::Class, node);
                    ctx.walk_children(node, &rule_id, Some(&selector), visit_css);
                    return;
                }
            }
        }
        "declaration" => {
            if let Some(prop_node) = direct_child_by_kind(node, "property_name") {
                let prop_name = ctx.text(prop_node);
                if prop_name.starts_with("--") {
                    let value_sig = extract_declaration_value(node, ctx.source());
                    let prop_id =
                        ctx.add_symbol(owner_id, scope, prop_name, NodeKind::ConfigKey, node);
                    ctx.attach_signature(value_sig);
                    ctx.walk_children(node, &prop_id, scope, visit_css);
                    return;
                }
            }
        }
        "call_expression" => {
            if let Some(raw_url) = extract_url_from_call(node, ctx.source()) {
                if let Some(target) = clean_local_web_ref(&raw_url) {
                    ctx.add_ref(owner_id, target, EdgeKind::References, node);
                }
            } else if let Some(fn_node) = direct_child_by_kind(node, "function_name") {
                let fn_name = ctx.text(fn_node);
                if fn_name.eq_ignore_ascii_case("var") {
                    if let Some(first_arg) = extract_call_first_arg(node, ctx.source()) {
                        let token = first_arg.split(',').next().unwrap_or(&first_arg).trim();
                        if token.starts_with("--") {
                            ctx.add_ref(owner_id, token.to_string(), EdgeKind::References, node);
                        }
                    }
                }
            }
        }
        _ => {}
    }

    ctx.walk_children(node, owner_id, scope, visit_css);
}
