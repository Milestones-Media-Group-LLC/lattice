use anyhow::Result;
use lattice_core::{
    EdgeKind, FileExtraction, FileExtractor, FileInput, NodeKind, ServiceDescriptor, ServiceKind,
};
use tree_sitter::Node as TsNode;

use super::path_has_extension;
use super::support::{last_ident, run_ts_extractor, TsExtractCtx};

#[derive(Debug, Default, Clone, Copy)]
pub struct PythonExtractor;

impl PythonExtractor {
    pub const ID: &'static str = "extractor.ast.python";
    pub const VERSION: &'static str = "0.1.0";
}

impl FileExtractor for PythonExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::Extractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["py".to_string()],
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        path_has_extension(rel_path, &["py"])
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let lang = tree_sitter_python::LANGUAGE.into();
        run_ts_extractor(
            &lang,
            "python",
            Self::ID,
            Self::VERSION,
            input,
            visit_python,
        )
    }
}

fn visit_python(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "class_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                if let Some(supers) = node.child_by_field_name("superclasses") {
                    let mut c = supers.walk();
                    for sup in supers.named_children(&mut c) {
                        let base = last_ident(&ctx.text(sup));
                        ctx.add_ref(&id, base, EdgeKind::Inherits, sup);
                    }
                }
                ctx.walk_children(node, &id, Some(&name), visit_python);
                return;
            }
        }
        "function_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let kind = if scope.is_some() {
                    NodeKind::Method
                } else {
                    NodeKind::Function
                };
                let id = ctx.add_symbol(owner_id, scope, name, kind, node, None);
                ctx.walk_children(node, &id, scope, visit_python);
                return;
            }
        }
        "import_statement" | "import_from_statement" => {
            let raw = ctx.text(node);
            for target in extract_python_imports(&raw) {
                ctx.add_ref(owner_id, target, EdgeKind::Imports, node);
            }
            return;
        }
        "call" => {
            if let Some(func) = node.child_by_field_name("function") {
                let callee = last_ident(&ctx.text(func));
                ctx.add_ref(owner_id, callee, EdgeKind::Calls, node);
            }
        }
        _ => {}
    }
    ctx.walk_children(node, owner_id, scope, visit_python);
}

fn extract_python_imports(stmt: &str) -> Vec<String> {
    let trimmed = stmt.trim();
    if let Some(rest) = trimmed.strip_prefix("from ") {
        if let Some((module, imports)) = rest.split_once(" import ") {
            let mut out = vec![module.trim().to_string()];
            for part in imports.trim_matches(|c| c == '(' || c == ')').split(',') {
                let sym = part.trim().split(" as ").next().unwrap_or("").trim();
                if !sym.is_empty() && sym != "*" {
                    out.push(sym.to_string());
                }
            }
            return out;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("import ") {
        return rest
            .split(',')
            .map(|p| {
                p.trim()
                    .split(" as ")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .collect();
    }
    Vec::new()
}
