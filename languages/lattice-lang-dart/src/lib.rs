//! Self-contained Dart 3 / Flutter Tier-1 AST language package (`lattice-lang-dart`).
//!
//! Extracts classes, sealed/base/final/mixin classes, enums, extensions, extension types,
//! typedefs, top-level functions, class methods, constructors, factory constructors, getters,
//! setters, `extends`/`with`/`implements`/`on` heritage, `import`/`export`/`part`/`part of`
//! directives, and accurately attributes every call expression to its enclosing callable.
#![forbid(unsafe_code)]

use lattice_core::{EdgeKind, FileExtractor, LanguageFingerprint, LanguagePackage, NodeKind};
use lattice_ts_spine::{
    find_first_descendant_text, first_child_of_kind_text, last_ident, tree_sitter::Node as TsNode,
    LanguageSpec, TsExtractCtx,
};
use std::sync::Arc;

/// Canonical `.textproto` fingerprint embedded in this language package.
pub const FINGERPRINT_TEXTPROTO: &str = include_str!("../fingerprint.textproto");

/// Compiled Tree-sitter grammar for Dart.
pub fn language() -> lattice_ts_spine::tree_sitter::Language {
    tree_sitter_dart::LANGUAGE.into()
}

/// Self-contained Dart [`LanguagePackage`] package descriptor.
#[derive(Debug, Default, Clone, Copy)]
pub struct DartLanguagePackage;

impl LanguagePackage for DartLanguagePackage {
    fn language(&self) -> &'static str {
        "dart"
    }

    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        LanguageFingerprint::from_textproto(FINGERPRINT_TEXTPROTO).ok()
    }

    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>> {
        vec![Arc::new(DartExtractor)]
    }
}

fn dart_spec() -> LanguageSpec {
    LanguageSpec {
        id: DartExtractor::ID,
        version: DartExtractor::VERSION,
        language: "dart",
        complexity_lang: "dart",
        extensions: &["dart"],
        grammar: language,
        visit: visit_dart,
    }
}

lattice_ts_spine::impl_ts_extractor!(DartExtractor, dart_spec, "extractor.ast.dart", "0.2.0");

fn visit_dart(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
    let handled = match node.kind() {
        "class_declaration"
        | "class_definition"
        | "mixin_declaration"
        | "mixin_application_class"
        | "extension_declaration"
        | "extension_type_declaration" => {
            visit_dart_type(ctx, node, owner_id, scope, NodeKind::Class)
        }
        "enum_declaration" => visit_dart_type(ctx, node, owner_id, scope, NodeKind::Enum),
        "type_alias" => visit_dart_typedef(ctx, node, owner_id, scope),
        "function_declaration" | "method_declaration" => {
            visit_callable_decl(ctx, node, owner_id, scope)
        }
        "declaration" => visit_abstract_or_ctor_decl(ctx, node, owner_id, scope),
        "import_or_export" | "part_directive" | "part_of_directive" => {
            record_dart_directive(ctx, node, owner_id);
            true
        }
        "call_expression"
        | "constructor_invocation"
        | "unconditional_assignable_selector"
        | "selector" => {
            record_dart_call(ctx, node, owner_id);
            false
        }
        _ => false,
    };
    if !handled {
        ctx.walk_children(node, owner_id, scope, visit_dart);
    }
}

fn is_callable_signature(kind: &str) -> bool {
    matches!(
        kind,
        "function_signature"
            | "method_signature"
            | "getter_signature"
            | "setter_signature"
            | "operator_signature"
            | "constructor_signature"
            | "constant_constructor_signature"
            | "factory_constructor_signature"
            | "redirecting_factory_constructor_signature"
    )
}

fn visit_callable_decl(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
) -> bool {
    let Some(sig) = node.child_by_field_name("signature").or_else(|| {
        let mut c = node.walk();
        let found = node
            .named_children(&mut c)
            .find(|ch| is_callable_signature(ch.kind()));
        found
    }) else {
        return false;
    };
    let Some(name) = extract_callable_name(ctx, sig, scope) else {
        return false;
    };
    let kind = if scope.is_some() || node.kind() == "method_declaration" {
        NodeKind::Method
    } else {
        NodeKind::Function
    };
    let id = ctx.add_symbol(owner_id, scope, name, kind, node);
    if let Some(body) = node.child_by_field_name("body").or_else(|| {
        let mut c = node.walk();
        let found = node
            .named_children(&mut c)
            .find(|ch| ch.kind() == "function_body");
        found
    }) {
        ctx.walk_children(body, &id, scope, visit_dart);
    }
    true
}

fn visit_abstract_or_ctor_decl(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
) -> bool {
    let mut c = node.walk();
    let sig = node
        .named_children(&mut c)
        .find(|ch| is_callable_signature(ch.kind()));
    let Some(sig_node) = sig else {
        return false;
    };
    let Some(name) = extract_callable_name(ctx, sig_node, scope) else {
        return false;
    };
    let kind = if scope.is_some() {
        NodeKind::Method
    } else {
        NodeKind::Function
    };
    let id = ctx.add_symbol(owner_id, scope, name, kind, node);
    // Walk initializers (e.g., `: assert(...)`, `: super(...)`) under this constructor's ID.
    ctx.walk_children(node, &id, scope, visit_dart);
    true
}

fn extract_callable_name(
    ctx: &TsExtractCtx<'_>,
    node: TsNode<'_>,
    scope: Option<&str>,
) -> Option<String> {
    if node.kind() == "method_signature" {
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            if is_callable_signature(ch.kind()) {
                return extract_callable_name(ctx, ch, scope);
            }
        }
    }
    if matches!(
        node.kind(),
        "constructor_signature"
            | "constant_constructor_signature"
            | "factory_constructor_signature"
            | "redirecting_factory_constructor_signature"
    ) {
        let mut parts = Vec::new();
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            if matches!(ch.kind(), "identifier" | "type_identifier") {
                let t = ctx.text(ch);
                if !t.is_empty() {
                    parts.push(t);
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("."));
        }
        return scope.map(str::to_string);
    }
    node_decl_name(ctx, node, false)
}

fn node_decl_name(ctx: &TsExtractCtx<'_>, node: TsNode<'_>, with_type_id: bool) -> Option<String> {
    node.child_by_field_name("name")
        .map(|n| ctx.text(n))
        .filter(|s| !s.is_empty())
        .or_else(|| first_child_of_kind_text(node, "identifier", ctx.source()))
        .or_else(|| {
            with_type_id
                .then(|| first_child_of_kind_text(node, "type_identifier", ctx.source()))
                .flatten()
        })
}

fn visit_dart_type(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
    kind: NodeKind,
) -> bool {
    let Some(name) = node_decl_name(ctx, node, kind == NodeKind::Class) else {
        return false;
    };
    let id = ctx.add_symbol(owner_id, scope, name.clone(), kind, node);
    if kind == NodeKind::Class {
        record_class_heritage(ctx, node, &id);
    }
    ctx.walk_children(node, &id, Some(&name), visit_dart);
    true
}

fn visit_dart_typedef(
    ctx: &mut TsExtractCtx<'_>,
    node: TsNode<'_>,
    owner_id: &str,
    scope: Option<&str>,
) -> bool {
    let Some(name) = node_decl_name(ctx, node, true) else {
        return false;
    };
    let _ = ctx.add_symbol(owner_id, scope, name, NodeKind::Interface, node);
    true
}

fn record_class_heritage(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, class_id: &str) {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        match child.kind() {
            "superclass" => {
                if let Some(sup) =
                    find_first_descendant_text(child, "type_identifier", ctx.source())
                        .or_else(|| find_first_descendant_text(child, "identifier", ctx.source()))
                {
                    ctx.add_ref(class_id, sup, EdgeKind::Inherits, child);
                }
                record_mixins_clause(ctx, child, class_id);
            }
            "mixins" | "interfaces" => {
                record_type_list_refs(ctx, child, class_id, EdgeKind::Implements);
            }
            "type" if node.kind() == "mixin_declaration" => {
                if let Some(tid) =
                    find_first_descendant_text(child, "type_identifier", ctx.source())
                {
                    ctx.add_ref(class_id, last_ident(&tid), EdgeKind::Inherits, child);
                }
            }
            _ => {}
        }
    }
}

fn record_mixins_clause(ctx: &mut TsExtractCtx<'_>, superclass: TsNode<'_>, class_id: &str) {
    let mut c = superclass.walk();
    for child in superclass.named_children(&mut c) {
        if child.kind() == "mixins" {
            record_type_list_refs(ctx, child, class_id, EdgeKind::Implements);
        }
    }
}

fn record_type_list_refs(
    ctx: &mut TsExtractCtx<'_>,
    clause: TsNode<'_>,
    class_id: &str,
    rel: EdgeKind,
) {
    let mut ic = clause.walk();
    for t in clause.named_children(&mut ic) {
        if let Some(tid) = find_first_descendant_text(t, "type_identifier", ctx.source()) {
            ctx.add_ref(class_id, last_ident(&tid), rel, t);
        } else {
            ctx.add_ref(class_id, last_ident(&ctx.text(t)), rel, t);
        }
    }
}

fn record_dart_directive(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str) {
    if let Some(uri) = find_first_descendant_text(node, "string_literal", ctx.source()) {
        ctx.add_ref(owner_id, uri, EdgeKind::Imports, node);
    } else if let Some(uri) = find_first_descendant_text(node, "uri", ctx.source()) {
        ctx.add_ref(owner_id, uri, EdgeKind::Imports, node);
    }
}

fn record_dart_call(ctx: &mut TsExtractCtx<'_>, node: TsNode<'_>, owner_id: &str) {
    let callee = match node.kind() {
        "call_expression" => node
            .child_by_field_name("function")
            .or_else(|| node.named_child(0))
            .map(|f| last_ident(&ctx.text(f)))
            .unwrap_or_default(),
        "constructor_invocation" => {
            find_first_descendant_text(node, "type_identifier", ctx.source())
                .or_else(|| node.named_child(0).map(|n| last_ident(&ctx.text(n))))
                .unwrap_or_default()
        }
        _ => {
            let raw = ctx.text(node);
            if !raw.contains('(') {
                return;
            }
            last_ident(raw.split('(').next().unwrap_or("").trim())
        }
    };
    if !callee.is_empty() {
        ctx.add_ref(owner_id, callee, EdgeKind::Calls, node);
    }
}
