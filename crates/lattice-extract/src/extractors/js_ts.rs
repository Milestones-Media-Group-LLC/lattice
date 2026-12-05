use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{last_ident, run_ts_extractor, TsExtractCtx};

#[derive(Debug, Default, Clone, Copy)]
pub struct TypeScriptExtractor;

impl TypeScriptExtractor {
    pub const ID: &'static str = "extractor.ast.ts";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for TypeScriptExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["ts".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["ts"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        run_ts_extractor(
            &lang,
            "typescript",
            Self::ID,
            Self::VERSION,
            input,
            visit_js_ts,
        )
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TsxExtractor;

impl TsxExtractor {
    pub const ID: &'static str = "extractor.ast.tsx";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for TsxExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["tsx".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["tsx"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_typescript::LANGUAGE_TSX.into();
        run_ts_extractor(
            &lang,
            "typescript",
            Self::ID,
            Self::VERSION,
            input,
            visit_js_ts,
        )
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct JavaScriptExtractor;

impl JavaScriptExtractor {
    pub const ID: &'static str = "extractor.ast.js";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for JavaScriptExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec![
                "js".to_string(),
                "jsx".to_string(),
                "mjs".to_string(),
                "cjs".to_string(),
            ],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["js", "jsx", "mjs", "cjs"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_javascript::LANGUAGE.into();
        run_ts_extractor(
            &lang,
            "javascript",
            Self::ID,
            Self::VERSION,
            input,
            visit_js_ts,
        )
    }
}

fn visit_js_ts(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "class_declaration" | "abstract_class_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_js_ts);
                return;
            }
        }
        "interface_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(
                    owner_id,
                    scope,
                    name.clone(),
                    NodeKind::Interface,
                    node,
                    None,
                );
                ctx.walk_children(node, &id, Some(&name), visit_js_ts);
                return;
            }
        }
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Function, node, None);
                ctx.walk_children(node, &id, scope, visit_js_ts);
                return;
            }
        }
        "method_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name, NodeKind::Method, node, None);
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
