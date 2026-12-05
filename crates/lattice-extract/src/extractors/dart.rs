use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{
    find_first_descendant_text, first_child_of_kind_text, last_ident, run_ts_extractor,
    TsExtractCtx,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct DartExtractor;

impl DartExtractor {
    pub const ID: &'static str = "extractor.ast.dart";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for DartExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["dart".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["dart"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_dart::LANGUAGE.into();
        run_ts_extractor(&lang, "dart", Self::ID, Self::VERSION, input, visit_dart)
    }
}

fn visit_dart(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "class_declaration"
        | "class_definition"
        | "mixin_declaration"
        | "extension_declaration"
        | "extension_type_declaration" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| ctx.text(n))
                .filter(|s| !s.is_empty())
                .or_else(|| first_child_of_kind_text(node, "identifier", ctx.source()))
                .or_else(|| first_child_of_kind_text(node, "type_identifier", ctx.source()));
            if let Some(name) = name {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                // Extract superclass / interfaces inside class header
                let mut c = node.walk();
                for child in node.named_children(&mut c) {
                    if child.kind() == "superclass" {
                        if let Some(sup) =
                            find_first_descendant_text(child, "type_identifier", ctx.source())
                                .or_else(|| {
                                    find_first_descendant_text(child, "identifier", ctx.source())
                                })
                        {
                            ctx.add_ref(&id, sup, EdgeKind::Inherits, child);
                        }
                    } else if child.kind() == "interfaces" {
                        let mut ic = child.walk();
                        for t in child.named_children(&mut ic) {
                            let iface = last_ident(&ctx.text(t));
                            ctx.add_ref(&id, iface, EdgeKind::Implements, t);
                        }
                    }
                }
                ctx.walk_children(node, &id, Some(&name), visit_dart);
                return;
            }
        }
        "enum_declaration" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| ctx.text(n))
                .filter(|s| !s.is_empty())
                .or_else(|| first_child_of_kind_text(node, "identifier", ctx.source()));
            if let Some(name) = name {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Enum, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_dart);
                return;
            }
        }
        "function_signature" | "method_signature" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| ctx.text(n))
                .filter(|s| !s.is_empty())
                .or_else(|| first_child_of_kind_text(node, "identifier", ctx.source()));
            if let Some(name) = name {
                let kind = if scope.is_some() || node.kind() == "method_signature" {
                    NodeKind::Method
                } else {
                    NodeKind::Function
                };
                let _ = ctx.add_symbol(owner_id, scope, name, kind, node, None);
                return;
            }
        }
        "import_or_export" => {
            if let Some(uri) = find_first_descendant_text(node, "string_literal", ctx.source()) {
                ctx.add_ref(owner_id, uri, EdgeKind::Imports, node);
            }
            return;
        }
        "unconditional_assignable_selector" | "selector" => {
            let raw = ctx.text(node);
            if raw.contains('(') {
                let head = raw.split('(').next().unwrap_or("");
                let callee = last_ident(head);
                ctx.add_ref(owner_id, callee, EdgeKind::Calls, node);
            }
        }
        _ => {}
    }
    ctx.walk_children(node, owner_id, scope, visit_dart);
}
