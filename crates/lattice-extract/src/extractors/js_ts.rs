use lattice_core::{EdgeKind, NodeKind};
use tree_sitter::Node as TsNode;

use super::support::{last_ident, LanguageSpec, TsExtractCtx};

fn ts_spec() -> LanguageSpec {
    LanguageSpec {
        id: TypeScriptExtractor::ID,
        version: TypeScriptExtractor::VERSION,
        language: "typescript",
        complexity_lang: "typescript",
        extensions: &["ts", "mts", "cts"],
        grammar: || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        visit: visit_js_ts,
    }
}

fn tsx_spec() -> LanguageSpec {
    LanguageSpec {
        id: TsxExtractor::ID,
        version: TsxExtractor::VERSION,
        language: "typescript",
        complexity_lang: "tsx",
        extensions: &["tsx"],
        grammar: || tree_sitter_typescript::LANGUAGE_TSX.into(),
        visit: visit_js_ts,
    }
}

fn js_spec() -> LanguageSpec {
    LanguageSpec {
        id: JavaScriptExtractor::ID,
        version: JavaScriptExtractor::VERSION,
        language: "javascript",
        complexity_lang: "javascript",
        extensions: &["js", "jsx", "mjs", "cjs"],
        grammar: || tree_sitter_javascript::LANGUAGE.into(),
        visit: visit_js_ts,
    }
}

crate::impl_ts_extractor!(TypeScriptExtractor, ts_spec, "extractor.ast.ts", "0.1.0");
crate::impl_ts_extractor!(TsxExtractor, tsx_spec, "extractor.ast.tsx", "0.1.0");
crate::impl_ts_extractor!(JavaScriptExtractor, js_spec, "extractor.ast.js", "0.1.0");

fn visit_js_ts(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "class_declaration" | "abstract_class_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node);
                ctx.walk_children(node, &id, Some(&name), visit_js_ts);
                return;
            }
        }
        "interface_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Interface, node);
                ctx.walk_children(node, &id, Some(&name), visit_js_ts);
                return;
            }
        }
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Function, node);
                ctx.walk_children(node, &id, scope, visit_js_ts);
                return;
            }
        }
        "method_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Method, node);
                ctx.walk_children(node, &id, scope, visit_js_ts);
                return;
            }
        }
        "import_statement" => {
            if let Some(src) = node.child_by_field_name("source") {
                ctx.add_ref(owner_id, ctx.text(src), EdgeKind::Imports, node);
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
    ctx.walk_children(node, owner_id, scope, visit_js_ts);
}
