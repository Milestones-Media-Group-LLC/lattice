use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{last_ident, run_ts_extractor, TsExtractCtx};

#[derive(Debug, Default, Clone, Copy)]
pub struct GoExtractor;

impl GoExtractor {
    pub const ID: &'static str = "extractor.ast.go";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for GoExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["go".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["go"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_go::LANGUAGE.into();
        run_ts_extractor(&lang, "go", Self::ID, Self::VERSION, input, visit_go)
    }
}

fn visit_go(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "type_spec" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let kind = match node.child_by_field_name("type").map(|t| t.kind()) {
                    Some("interface_type") => NodeKind::Interface,
                    _ => NodeKind::Struct,
                };
                let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_go);
                return;
            }
        }
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Function, node, None);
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
                    None,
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
