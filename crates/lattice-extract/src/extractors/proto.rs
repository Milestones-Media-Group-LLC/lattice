use lattice_core::{EdgeKind, NodeKind};
use tree_sitter::Node as TsNode;

use super::support::{find_first_descendant_text, LanguageSpec, TsExtractCtx};

fn proto_spec() -> LanguageSpec {
    LanguageSpec {
        id: ProtoExtractor::ID,
        version: ProtoExtractor::VERSION,
        language: "protobuf",
        complexity_lang: "proto",
        extensions: &["proto"],
        grammar: || tree_sitter_proto::LANGUAGE.into(),
        visit: visit_proto,
    }
}

crate::impl_ts_extractor!(ProtoExtractor, proto_spec, "extractor.ast.proto", "0.1.0");

fn visit_proto(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "message" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Message, node);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "enum" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Enum, node);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "service" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Service, node);
                ctx.walk_children(node, &id, Some(&name), visit_proto);
                return;
            }
        }
        "rpc" => {
            if let Some(name) = find_first_descendant_text(node, "identifier", ctx.source()) {
                let _ = ctx.add_symbol(owner_id, scope, name, NodeKind::Rpc, node);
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
