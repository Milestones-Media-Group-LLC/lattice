//! Self-contained Python Tier-1 AST language package (`lattice-lang-python`).
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguageFingerprint, LanguagePackage, NodeKind};
use lattice_ts_spine::{last_ident, tree_sitter::Node as TsNode, LanguageSpec, TsExtractCtx};
use std::sync::Arc;

/// Canonical `.textproto` fingerprint embedded in this language package.
pub const FINGERPRINT_TEXTPROTO: &str = include_str!("../fingerprint.textproto");

/// Compiled Tree-sitter grammar for Python.
pub fn language() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_python::LANGUAGE.into()
}

/// Self-contained Python [`LanguagePackage`] package descriptor.
#[derive(Debug, Default, Clone, Copy)]
pub struct PythonLanguagePackage;

impl LanguagePackage for PythonLanguagePackage {
    fn language(&self) -> &'static str {
        "python"
    }

    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        LanguageFingerprint::from_textproto(FINGERPRINT_TEXTPROTO).ok()
    }

    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![Arc::new(PythonExtractor)]
    }
}

fn python_spec() -> LanguageSpec {
    LanguageSpec {
        id: PythonExtractor::ID,
        version: PythonExtractor::VERSION,
        language: "python",
        complexity_lang: "python",
        extensions: &["py", "pyi"],
        grammar: language,
        visit: visit_python,
    }
}

lattice_ts_spine::impl_ts_extractor!(
    PythonExtractor,
    python_spec,
    "extractor.ast.python",
    "0.1.0"
);

fn visit_python(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    match node.kind() {
        "class_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = ctx.text(name_node);
                let id = ctx.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node);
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
                let id = ctx.add_symbol(owner_id, scope, name, kind, node);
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
