//! Self-contained JavaScript/TypeScript/TSX Tier-1 AST language package (`lattice-lang-js-ts`).
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguageFingerprint, LanguagePackage, NodeKind};
use lattice_ts_spine::{last_ident, tree_sitter::Node as TsNode, LanguageSpec, TsExtractCtx};
use std::sync::Arc;

/// Canonical `.textproto` fingerprint embedded in this language package.
pub const FINGERPRINT_TEXTPROTO: &str = include_str!("../fingerprint.textproto");

/// Compiled Tree-sitter grammar for TypeScript.
pub fn language_typescript() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
}

/// Compiled Tree-sitter grammar for TSX.
pub fn language_tsx() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_typescript::LANGUAGE_TSX.into()
}

/// Compiled Tree-sitter grammar for JavaScript.
pub fn language_javascript() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_javascript::LANGUAGE.into()
}

/// Self-contained JS/TS/TSX [`LanguagePackage`] package descriptor.
#[derive(Debug, Default, Clone, Copy)]
pub struct JsTsLanguagePackage;

impl LanguagePackage for JsTsLanguagePackage {
    fn language(&self) -> &'static str {
        "typescript"
    }

    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        LanguageFingerprint::from_textproto(FINGERPRINT_TEXTPROTO).ok()
    }

    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![
            Arc::new(TypeScriptExtractor),
            Arc::new(TsxExtractor),
            Arc::new(JavaScriptExtractor),
        ]
    }
}

fn ts_spec() -> LanguageSpec {
    LanguageSpec {
        id: TypeScriptExtractor::ID,
        version: TypeScriptExtractor::VERSION,
        language: "typescript",
        complexity_lang: "typescript",
        extensions: &["ts", "mts", "cts"],
        grammar: language_typescript,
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
        grammar: language_tsx,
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
        grammar: language_javascript,
        visit: visit_js_ts,
    }
}

lattice_ts_spine::impl_ts_extractor!(TypeScriptExtractor, ts_spec, "extractor.ast.ts", "0.1.0");
lattice_ts_spine::impl_ts_extractor!(TsxExtractor, tsx_spec, "extractor.ast.tsx", "0.1.0");
lattice_ts_spine::impl_ts_extractor!(JavaScriptExtractor, js_spec, "extractor.ast.js", "0.1.0");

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
