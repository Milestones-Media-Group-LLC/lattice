use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{last_ident, run_ts_extractor, TsExtractCtx};

#[derive(Debug, Default, Clone, Copy)]
pub struct RustExtractor;

impl RustExtractor {
    pub const ID: &'static str = "extractor.ast.rust";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for RustExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["rs".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["rs"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_rust::LANGUAGE.into();
        run_ts_extractor(&lang, "rust", Self::ID, Self::VERSION, input, visit_rust)
    }
}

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
                let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node, None);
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
                let id = ctx.add_symbol(owner_id, scope, name, kind, node, None);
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
    // Extract leaf identifiers from `use crate::foo::{Bar, Baz};` or `use std::fs;`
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
