use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{find_first_descendant_text, run_ts_extractor, TsExtractCtx};

#[derive(Debug, Default, Clone, Copy)]
pub struct ProtoExtractor;

impl ProtoExtractor {
    pub const ID: &'static str = "extractor.ast.proto";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for ProtoExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["proto".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["proto"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_proto::LANGUAGE.into();
        run_ts_extractor(
            &lang,
            "protobuf",
            Self::ID,
            Self::VERSION,
            input,
            visit_proto,
        )
    }
}

fn visit_proto(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "message" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id =
                    ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Message, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "enum" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Enum, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "service" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id =
                    ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Service, node, None);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "rpc" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let _ = ctx.add_symbol(owner_id, scope, name, NodeKind::Rpc, node, None);
                return;
            }
        }
        "import" => {
            if let Some(path) = find_first_descendant_text(node, "string", ctx.source()) {
                ctx.add_ref(owner_id, path, EdgeKind::Imports, node);
            }
            return;
        }
        _ => {}
    }
    ctx.walk_children(node, owner_id, scope, visit_proto);
}
