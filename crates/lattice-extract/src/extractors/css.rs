use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{
    clean_local_web_ref, collapse_whitespace_truncated, run_ts_extractor, TsExtractCtx,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct CssExtractor;

impl CssExtractor {
    pub const ID: &'static str = "extractor.ast.css";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for CssExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["css".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["css"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_css::LANGUAGE.into();
        run_ts_extractor(&lang, "css", Self::ID, Self::VERSION, input, visit_css)
    }
}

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
    for child in node.named_children(&mut cursor) {
        if child.kind() == kind {
            return Some(child);
        }
    }
    None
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
    if direct_child_by_kind(at_rule, "block").is_none() {
        return None;
    }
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
                    let kf_id = ctx.add_symbol(
                        owner_id,
                        scope,
                        name.clone(),
                        NodeKind::Module,
                        node,
                        Some("@keyframes".to_string()),
                    );
                    ctx.walk_children(node, &kf_id, Some(&name), visit_css);
                    return;
                }
            }
        }
        "at_rule" => {
            if let Some(layer_name) = extract_layer_name(node, ctx.source()) {
                let layer_id = ctx.add_symbol(
                    owner_id,
                    scope,
                    layer_name.clone(),
                    NodeKind::Module,
                    node,
                    Some("@layer".to_string()),
                );
                ctx.walk_children(node, &layer_id, Some(&layer_name), visit_css);
                return;
            }
        }
        "rule_set" => {
            if let Some(sel_node) = direct_child_by_kind(node, "selectors") {
                let selector = collapse_whitespace_truncated(&ctx.text(sel_node), 120);
                if !selector.is_empty() {
                    let rule_id = ctx.add_symbol(
                        owner_id,
                        scope,
                        selector.clone(),
                        NodeKind::Class,
                        node,
                        None,
                    );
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
                    let prop_id = ctx.add_symbol(
                        owner_id,
                        scope,
                        prop_name,
                        NodeKind::ConfigKey,
                        node,
                        value_sig,
                    );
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

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{validate_provenance, Confidence};

    #[test]
    fn css_extractor_parses_imports_tokens_rules_layers_keyframes_and_urls() {
        let src = r#"
@import "./tokens.css?v=1";
@import url("../shared/reset.css");
@import url("https://fonts.example.com/css2");

@layer components {
  :root {
    --surface-base: #0b1020;
    --surface-card: var(--surface-base);
  }

  .card {
    background: var(--surface-card, #111827);
    background-image: url("./grain.png");
    src: url(./font.woff2);
    mask-image: url("data:image/svg+xml;utf8,<svg></svg>");
  }
}

@media (min-width: 768px) {
  .card {
    box-shadow: 0 0 0 var(--surface-base);
  }
}

@keyframes pulse {
  from {
    opacity: var(--pulse-min);
  }
  to {
    opacity: 1;
  }
}
"#;

        let input = FileInput {
            rel_path: "web/styles/app.css",
            content_hash: "c1",
            bytes: src.as_bytes(),
        };
        let ext = CssExtractor.extract(&input).unwrap();
        assert_eq!(ext.language, "css");
        assert_eq!(ext.extractor_id, CssExtractor::ID);
        assert!(CssExtractor.matches("web/styles/app.css"));
        assert!(!CssExtractor.matches("web/index.html"));

        // Imports (string + url()) while ignoring external URL
        assert!(ext
            .pending_refs
            .iter()
            .any(|r| r.target_name == "./tokens.css" && r.relation == EdgeKind::Imports));
        assert!(ext
            .pending_refs
            .iter()
            .any(|r| r.target_name == "../shared/reset.css" && r.relation == EdgeKind::Imports));
        assert!(!ext
            .pending_refs
            .iter()
            .any(|r| r.target_name.contains("fonts.example.com")));
        // Note: @import statements do NOT also emit References.
        assert!(!ext
            .pending_refs
            .iter()
            .any(|r| r.target_name == "./tokens.css" && r.relation == EdgeKind::References));

        // @layer and @keyframes symbols
        assert!(ext.nodes.iter().any(|n| {
            n.kind == NodeKind::Module
                && n.label == "components"
                && n.signature.as_deref() == Some("@layer")
        }));
        let kf = ext
            .nodes
            .iter()
            .find(|n| {
                n.kind == NodeKind::Module
                    && n.label == "pulse"
                    && n.signature.as_deref() == Some("@keyframes")
            })
            .expect("@keyframes pulse node");

        // Token definitions and alias chain (--surface-card -> --surface-base)
        let card_tok = ext
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ConfigKey && n.label == "--surface-card")
            .expect("--surface-card token node");
        assert_eq!(card_tok.signature.as_deref(), Some("var(--surface-base)"));
        assert!(ext.pending_refs.iter().any(|r| {
            r.from_id == card_tok.id
                && r.target_name == "--surface-base"
                && r.relation == EdgeKind::References
        }));

        // Rule selector + var() + url() asset ref (ignoring data: URL)
        let card_rule = ext
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Class && n.label == ".card")
            .expect(".card rule node");
        assert!(ext.pending_refs.iter().any(|r| {
            r.from_id == card_rule.id
                && r.target_name == "--surface-card"
                && r.relation == EdgeKind::References
        }));
        assert!(ext.pending_refs.iter().any(|r| {
            r.from_id == card_rule.id
                && r.target_name == "./grain.png"
                && r.relation == EdgeKind::References
        }));
        assert!(ext.pending_refs.iter().any(|r| {
            r.from_id == card_rule.id
                && r.target_name == "./font.woff2"
                && r.relation == EdgeKind::References
        }));
        assert!(!ext
            .pending_refs
            .iter()
            .any(|r| r.target_name.starts_with("data:")));

        // @keyframes nested var() ref scoped under pulse
        assert!(ext.pending_refs.iter().any(|r| {
            r.from_id == kf.id
                && r.target_name == "--pulse-min"
                && r.relation == EdgeKind::References
        }));

        // @media nested rule extracts var() ref
        let media_card_rules: Vec<_> = ext
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Class && n.label == ".card")
            .collect();
        assert_eq!(media_card_rules.len(), 2);

        for edge in &ext.edges {
            assert_eq!(edge.confidence, Confidence::Extracted);
            validate_provenance(edge).unwrap();
        }

        let again = CssExtractor.extract(&input).unwrap();
        assert_eq!(ext.nodes, again.nodes);
        assert_eq!(ext.edges, again.edges);
        assert_eq!(ext.pending_refs, again.pending_refs);
    }
}
