//! Self-contained Rust Tier-1 AST language package (`lattice-lang-rust`).
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguageFingerprint, LanguagePackage, NodeKind};
use lattice_ts_spine::{last_ident, tree_sitter::Node as TsNode, LanguageSpec, TsExtractCtx};
use std::sync::Arc;

/// Canonical `.textproto` fingerprint embedded in this language package.
pub const FINGERPRINT_TEXTPROTO: &str = include_str!("../fingerprint.textproto");

/// Compiled Tree-sitter grammar for Rust.
pub fn language() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_rust::LANGUAGE.into()
}

/// Self-contained Rust [`LanguagePackage`] package descriptor.
#[derive(Debug, Default, Clone, Copy)]
pub struct RustLanguagePackage;

impl LanguagePackage for RustLanguagePackage {
    fn language(&self) -> &'static str {
        "rust"
    }

    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        LanguageFingerprint::from_textproto(FINGERPRINT_TEXTPROTO).ok()
    }

    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![Arc::new(RustExtractor)]
    }
}

fn rust_spec() -> LanguageSpec {
    LanguageSpec {
        id: RustExtractor::ID,
        version: RustExtractor::VERSION,
        language: "rust",
        complexity_lang: "rust",
        extensions: &["rs"],
        grammar: language,
        visit: visit_rust,
    }
}

lattice_ts_spine::impl_ts_extractor!(RustExtractor, rust_spec, "extractor.ast.rust", "0.1.0");

fn visit_rust(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "struct_item" | "enum_item" | "trait_item" | "mod_item" => {
            let kind = match node.kind() {
                "struct_item" => NodeKind::Struct,
                "enum_item" => NodeKind::Enum,
                "trait_item" => NodeKind::Trait,
                _ => NodeKind::Module,
            };
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node);
                ctx.walk_children(node, &id, Some(&name), visit_rust);
                return;
            }
        }
        "impl_item" => {
            let type_name = node
                .child_by_field_name("type")
                .map(|n| last_ident(&ctx.text(n)));
            let trait_name = node
                .child_by_field_name("trait")
                .map(|n| last_ident(&ctx.text(n)));
            if let (Some(t_name), Some(tr_name)) = (&type_name, &trait_name) {
                ctx.add_ref(owner_id, tr_name.clone(), EdgeKind::Implements, node);
                ctx.add_ref(owner_id, t_name.clone(), EdgeKind::References, node);
            }
            ctx.walk_children(node, owner_id, type_name.as_deref().or(scope), visit_rust);
            return;
        }
        "function_item" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let kind = if scope.is_some() {
                    NodeKind::Method
                } else {
                    NodeKind::Function
                };
                let id = ctx.add_symbol(owner_id, scope, name, kind, node);
                ctx.walk_children(node, &id, scope, visit_rust);
                return;
            }
        }
        "use_declaration" => {
            let raw = ctx.text(node);
            for target in extract_rust_imports(&raw) {
                ctx.add_ref(owner_id, target, EdgeKind::Imports, node);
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
    ctx.walk_children(node, owner_id, scope, visit_rust);
}

fn extract_rust_imports(stmt: &str) -> Vec<String> {
    let body = stmt
        .trim()
        .trim_start_matches("pub ")
        .trim_start_matches("use ")
        .trim_end_matches(';')
        .trim();
    if body.is_empty() {
        return Vec::new();
    }
    if let (Some(open), Some(close)) = (body.find('{'), body.rfind('}')) {
        let prefix = body[..open].trim_end_matches("::");
        let inner = &body[open + 1..close];
        let mut out = Vec::new();
        for part in inner.split(',') {
            let p = part.trim().split(" as ").next().unwrap_or("").trim();
            if p == "self" || p == "*" || p.is_empty() {
                if !prefix.is_empty() {
                    out.push(last_ident(prefix));
                }
            } else {
                out.push(last_ident(p));
            }
        }
        out
    } else {
        let base = body.split(" as ").next().unwrap_or(body).trim();
        vec![last_ident(base)]
    }
}
