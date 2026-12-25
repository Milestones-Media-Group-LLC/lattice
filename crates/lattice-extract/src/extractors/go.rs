use lattice_core::{EdgeKind, NodeKind};
use tree_sitter::Node as TsNode;

use super::support::{last_ident, LanguageSpec, TsExtractCtx};

fn go_spec() -> LanguageSpec {
    LanguageSpec {
        id: GoExtractor::ID,
        version: GoExtractor::VERSION,
        language: "go",
        complexity_lang: "go",
        extensions: &["go"],
        grammar: || tree_sitter_go::LANGUAGE.into(),
        visit: visit_go,
    }
}

crate::impl_ts_extractor!(GoExtractor, go_spec, "extractor.ast.go", "0.1.0");

fn visit_go(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "type_spec" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let kind = match node.child_by_field_name("type").map(|t| t.kind()) {
                    Some("interface_type") => NodeKind::Interface,
                    _ => NodeKind::Struct,
                };
                let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node);
                ctx.walk_children(node, &id, Some(&name), visit_go);
                return;
            }
        }
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Function, node);
                ctx.walk_children(node, &id, scope, visit_go);
                return;
            }
        }
        "method_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let recv = node
                    .child_by_field_name("receiver")
                    .map(|r| last_ident(&ctx.text(r)));
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(
                    owner_id,
                    recv.as_deref().or(scope),
                    name,
                    NodeKind::Method,
                    node,
                );
                ctx.walk_children(node, &id, recv.as_deref().or(scope), visit_go);
                return;
            }
        }
        "import_spec" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                ctx.add_ref(owner_id, ctx.text(path_node), EdgeKind::Imports, node);
            }
            return;
        }
        "call_expression" => {
            if let Some(func) = node.child_by_field_name("function") {
                let callee = last_ident(&ctx.text(func));
                ctx.add_ref(owner_id, callee, EdgeKind::Calls, node);
            }
        }
        _ => {}
    }
    ctx.walk_children(node, owner_id, scope, visit_go);
}
