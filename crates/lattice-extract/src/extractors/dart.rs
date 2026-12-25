use lattice_core::{EdgeKind, NodeKind};
use tree_sitter::Node as TsNode;

use super::support::{
    find_first_descendant_text, first_child_of_kind_text, last_ident, LanguageSpec, TsExtractCtx,
};

fn dart_spec() -> LanguageSpec {
    LanguageSpec {
        id: DartExtractor::ID,
        version: DartExtractor::VERSION,
        language: "dart",
        complexity_lang: "dart",
        extensions: &["dart"],
        grammar: || tree_sitter_dart::LANGUAGE.into(),
        visit: visit_dart,
    }
}

crate::impl_ts_extractor!(DartExtractor, dart_spec, "extractor.ast.dart", "0.1.0");

fn node_decl_name(ctx: &TsExtractCtx<'_>, node: TsNode<'_>, with_type_id: bool) -> Option<String> {
    node.child_by_field_name("name")
        .map(|n| ctx.text(n))
        .filter(|s| !s.is_empty())
        .or_else(|| first_child_of_kind_text(node, "identifier", ctx.source()))
        .or_else(|| {
            with_type_id
                .then(|| first_child_of_kind_text(node, "type_identifier", ctx.source()))
                .flatten()
        })
}

fn record_class_heritage(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, class_id: &str) {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == "superclass" {
            let sup = find_first_descendant_text(child, "type_identifier", ctx.source())
                .or_else(|| find_first_descendant_text(child, "identifier", ctx.source()));
            if let Some(s) = sup {
                ctx.add_ref(class_id, s, EdgeKind::Inherits, child);
            }
        } else if child.kind() == "interfaces" {
            let mut ic = child.walk();
            for t in child.named_children(&mut ic) {
                ctx.add_ref(class_id, last_ident(&ctx.text(t)), EdgeKind::Implements, t);
            }
        }
    }
}

fn record_dart_call(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str) {
    let callee = if node.kind() == "call_expression" {
        node.child_by_field_name("function")
            .or_else(|| node.named_child(0))
            .map(|f| last_ident(&ctx.text(f)))
            .unwrap_or_default()
    } else {
        let raw = ctx.text(node);
        if !raw.contains('(') {
            return;
        }
        last_ident(raw.split('(').next().unwrap_or("").trim())
    };
    if !callee.is_empty() {
        ctx.add_ref(owner_id, callee, EdgeKind::Calls, node);
    }
}

fn visit_dart_type(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
    kind: NodeKind,
) -> bool {
    let Some(name) = node_decl_name(ctx, node, kind == NodeKind::Class) else {
        return false;
    };
    let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node);
    if kind == NodeKind::Class {
        record_class_heritage(ctx, node, &id);
    }
    ctx.walk_children(node, &id, Some(&name), visit_dart);
    true
}

fn visit_dart_fn(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
) -> bool {
    let Some(name) = node_decl_name(ctx, node, false) else {
        return false;
    };
    let kind = if scope.is_some() || node.kind() == "method_signature" {
        NodeKind::Method
    } else {
        NodeKind::Function
    };
    let _ = ctx.add_symbol(owner_id, scope, name, kind, node);
    true
}

fn visit_dart(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    let handled = match node.kind() {
        "class_declaration"
        | "class_definition"
        | "mixin_declaration"
        | "extension_declaration"
        | "extension_type_declaration" => {
            visit_dart_type(ctx, node, owner_id, scope, NodeKind::Class)
        }
        "enum_declaration" => visit_dart_type(ctx, node, owner_id, scope, NodeKind::Enum),
        "function_signature" | "method_signature" => visit_dart_fn(ctx, node, owner_id, scope),
        "import_or_export" => {
            if let Some(uri) = find_first_descendant_text(node, "string_literal", ctx.source()) {
                ctx.add_ref(owner_id, uri, EdgeKind::Imports, node);
            }
            true
        }
        "call_expression" | "unconditional_assignable_selector" | "selector" => {
            record_dart_call(ctx, node, owner_id);
            false
        }
        _ => false,
    };
    if !handled {
        ctx.walk_children(node, owner_id, scope, visit_dart);
    }
}
