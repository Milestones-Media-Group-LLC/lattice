use anyhow::{anyhow, Result};
use lattice_core::{
    file_node_id, normalize_rel, symbol_node_id, Confidence, Edge, EdgeKind, FileExtraction, Node,
    NodeKind, PendingRef,
};
use std::path::Path;
use tree_sitter::{Language, Node as TsNode, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLanguage {
    Rust,
    Dart,
    Go,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Protobuf,
}

impl CodeLanguage {
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "rs" => Some(Self::Rust),
            "dart" => Some(Self::Dart),
            "go" => Some(Self::Go),
            "py" => Some(Self::Python),
            "ts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "proto" => Some(Self::Protobuf),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Dart => "dart",
            Self::Go => "go",
            Self::Python => "python",
            Self::TypeScript | Self::Tsx => "typescript",
            Self::JavaScript => "javascript",
            Self::Protobuf => "protobuf",
        }
    }

    fn ts_language(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Dart => tree_sitter_dart::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Protobuf => tree_sitter_proto::LANGUAGE.into(),
        }
    }
}

/// Deterministic AST extractor backed by native `tree-sitter` grammars.
pub fn extract_code(
    lang: CodeLanguage,
    rel_path: &str,
    content_hash: String,
    source: &str,
) -> Result<FileExtraction> {
    let mut parser = Parser::new();
    parser.set_language(&lang.ts_language()).map_err(|e| {
        anyhow!(
            "failed to load tree-sitter grammar for {}: {e}",
            lang.as_str()
        )
    })?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("tree-sitter failed to parse {rel_path}"))?;

    let norm = normalize_rel(rel_path);
    let file_id = file_node_id(&norm);
    let file_label = Path::new(&norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&norm)
        .to_string();

    let mut ctx = ExtractCtx {
        lang,
        rel_path: norm.clone(),
        source: source.as_bytes(),
        nodes: vec![Node {
            id: file_id.clone(),
            label: file_label,
            kind: NodeKind::File,
            language: lang.as_str().to_string(),
            source_file: norm.clone(),
            line: 1,
            end_line: Some(source.lines().count().max(1)),
            community: None,
            signature: None,
        }],
        edges: Vec::new(),
        pending_refs: Vec::new(),
    };

    ctx.walk(tree.root_node(), &file_id, None);

    Ok(FileExtraction {
        source_file: norm,
        language: lang.as_str().to_string(),
        content_hash,
        nodes: ctx.nodes,
        edges: ctx.edges,
        pending_refs: ctx.pending_refs,
    })
}

struct ExtractCtx<'a> {
    lang: CodeLanguage,
    rel_path: String,
    source: &'a [u8],
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    pending_refs: Vec<PendingRef>,
}

impl<'a> ExtractCtx<'a> {
    fn text(&self, node: TsNode<'_>) -> String {
        node.utf8_text(self.source).unwrap_or("").trim().to_string()
    }

    fn line(node: TsNode<'_>) -> usize {
        node.start_position().row + 1
    }

    fn end_line(node: TsNode<'_>) -> usize {
        node.end_position().row + 1
    }

    fn add_symbol(
        &mut self,
        owner_id: &str,
        scope: Option<&str>,
        name: String,
        kind: NodeKind,
        node: TsNode<'_>,
        signature: Option<String>,
    ) -> String {
        let line = Self::line(node);
        let id = symbol_node_id(&self.rel_path, scope, &name, line);
        self.nodes.push(Node {
            id: id.clone(),
            label: name,
            kind,
            language: self.lang.as_str().to_string(),
            source_file: self.rel_path.clone(),
            line,
            end_line: Some(Self::end_line(node)),
            community: None,
            signature,
        });
        self.edges.push(Edge {
            source: owner_id.to_string(),
            target: id.clone(),
            relation: EdgeKind::Contains,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: self.rel_path.clone(),
            line,
        });
        id
    }

    fn add_ref(&mut self, from_id: &str, target: String, relation: EdgeKind, node: TsNode<'_>) {
        let clean = target
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ';');
        if clean.is_empty() || is_noise_callee(clean) {
            return;
        }
        self.pending_refs.push(PendingRef {
            from_id: from_id.to_string(),
            target_name: clean.to_string(),
            relation,
            source_file: self.rel_path.clone(),
            line: Self::line(node),
        });
    }

    fn walk(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match self.lang {
            CodeLanguage::Rust => self.visit_rust(node, owner_id, scope),
            CodeLanguage::Dart => self.visit_dart(node, owner_id, scope),
            CodeLanguage::Go => self.visit_go(node, owner_id, scope),
            CodeLanguage::Python => self.visit_python(node, owner_id, scope),
            CodeLanguage::TypeScript | CodeLanguage::Tsx | CodeLanguage::JavaScript => {
                self.visit_js_ts(node, owner_id, scope)
            }
            CodeLanguage::Protobuf => self.visit_proto(node, owner_id, scope),
        }
    }

    fn walk_children(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.walk(child, owner_id, scope);
        }
    }

    fn visit_rust(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "struct_item" | "enum_item" | "trait_item" | "mod_item" => {
                let kind = match node.kind() {
                    "struct_item" => NodeKind::Struct,
                    "enum_item" => NodeKind::Enum,
                    "trait_item" => NodeKind::Trait,
                    _ => NodeKind::Module,
                };
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id = self.add_symbol(owner_id, scope, name.clone(), kind, node, None);
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "impl_item" => {
                let type_name = node
                    .child_by_field_name("type")
                    .map(|n| last_ident(&self.text(n)));
                let trait_name = node
                    .child_by_field_name("trait")
                    .map(|n| last_ident(&self.text(n)));
                if let (Some(t_name), Some(tr_name)) = (&type_name, &trait_name) {
                    self.add_ref(owner_id, tr_name.clone(), EdgeKind::Implements, node);
                    self.add_ref(owner_id, t_name.clone(), EdgeKind::References, node);
                }
                self.walk_children(node, owner_id, type_name.as_deref().or(scope));
                return;
            }
            "function_item" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let kind = if scope.is_some() {
                        NodeKind::Method
                    } else {
                        NodeKind::Function
                    };
                    let id = self.add_symbol(owner_id, scope, name, kind, node, None);
                    self.walk_children(node, &id, scope);
                    return;
                }
            }
            "use_declaration" => {
                let raw = self.text(node);
                for target in extract_rust_imports(&raw) {
                    self.add_ref(owner_id, target, EdgeKind::Imports, node);
                }
                return;
            }
            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function") {
                    let callee = last_ident(&self.text(func));
                    self.add_ref(owner_id, callee, EdgeKind::Calls, node);
                }
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }

    fn visit_go(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "type_spec" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let kind = match node.child_by_field_name("type").map(|t| t.kind()) {
                        Some("interface_type") => NodeKind::Interface,
                        _ => NodeKind::Struct,
                    };
                    let id = self.add_symbol(owner_id, scope, name.clone(), kind, node, None);
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "function_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id = self.add_symbol(owner_id, scope, name, NodeKind::Function, node, None);
                    self.walk_children(node, &id, scope);
                    return;
                }
            }
            "method_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let recv = node
                        .child_by_field_name("receiver")
                        .map(|r| last_ident(&self.text(r)));
                    let name = self.text(name_node);
                    let id = self.add_symbol(
                        owner_id,
                        recv.as_deref().or(scope),
                        name,
                        NodeKind::Method,
                        node,
                        None,
                    );
                    self.walk_children(node, &id, recv.as_deref().or(scope));
                    return;
                }
            }
            "import_spec" => {
                if let Some(path_node) = node.child_by_field_name("path") {
                    self.add_ref(owner_id, self.text(path_node), EdgeKind::Imports, node);
                }
                return;
            }
            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function") {
                    let callee = last_ident(&self.text(func));
                    self.add_ref(owner_id, callee, EdgeKind::Calls, node);
                }
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }

    fn visit_python(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "class_definition" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id =
                        self.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                    if let Some(supers) = node.child_by_field_name("superclasses") {
                        let mut c = supers.walk();
                        for sup in supers.named_children(&mut c) {
                            let base = last_ident(&self.text(sup));
                            self.add_ref(&id, base, EdgeKind::Inherits, sup);
                        }
                    }
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "function_definition" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let kind = if scope.is_some() {
                        NodeKind::Method
                    } else {
                        NodeKind::Function
                    };
                    let id = self.add_symbol(owner_id, scope, name, kind, node, None);
                    self.walk_children(node, &id, scope);
                    return;
                }
            }
            "import_statement" | "import_from_statement" => {
                let raw = self.text(node);
                for target in extract_python_imports(&raw) {
                    self.add_ref(owner_id, target, EdgeKind::Imports, node);
                }
                return;
            }
            "call" => {
                if let Some(func) = node.child_by_field_name("function") {
                    let callee = last_ident(&self.text(func));
                    self.add_ref(owner_id, callee, EdgeKind::Calls, node);
                }
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }

    fn visit_js_ts(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id =
                        self.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "interface_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id = self.add_symbol(
                        owner_id,
                        scope,
                        name.clone(),
                        NodeKind::Interface,
                        node,
                        None,
                    );
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "function_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id = self.add_symbol(owner_id, scope, name, NodeKind::Function, node, None);
                    self.walk_children(node, &id, scope);
                    return;
                }
            }
            "method_definition" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = self.text(name_node);
                    let id = self.add_symbol(owner_id, scope, name, NodeKind::Method, node, None);
                    self.walk_children(node, &id, scope);
                    return;
                }
            }
            "import_statement" => {
                if let Some(src) = node.child_by_field_name("source") {
                    self.add_ref(owner_id, self.text(src), EdgeKind::Imports, node);
                }
                return;
            }
            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function") {
                    let callee = last_ident(&self.text(func));
                    self.add_ref(owner_id, callee, EdgeKind::Calls, node);
                }
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }

    fn visit_dart(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "class_declaration"
            | "class_definition"
            | "mixin_declaration"
            | "extension_declaration"
            | "extension_type_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| self.text(n))
                    .filter(|s| !s.is_empty())
                    .or_else(|| first_child_of_kind_text(node, "identifier", self.source))
                    .or_else(|| first_child_of_kind_text(node, "type_identifier", self.source));
                if let Some(name) = name {
                    let id =
                        self.add_symbol(owner_id, scope, name.clone(), NodeKind::Class, node, None);
                    // Extract superclass / interfaces inside class header
                    let mut c = node.walk();
                    for child in node.named_children(&mut c) {
                        if child.kind() == "superclass" {
                            if let Some(sup) =
                                find_first_descendant_text(child, "type_identifier", self.source)
                                    .or_else(|| {
                                        find_first_descendant_text(child, "identifier", self.source)
                                    })
                            {
                                self.add_ref(&id, sup, EdgeKind::Inherits, child);
                            }
                        } else if child.kind() == "interfaces" {
                            let mut ic = child.walk();
                            for t in child.named_children(&mut ic) {
                                let iface = last_ident(&self.text(t));
                                self.add_ref(&id, iface, EdgeKind::Implements, t);
                            }
                        }
                    }
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "enum_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| self.text(n))
                    .filter(|s| !s.is_empty())
                    .or_else(|| first_child_of_kind_text(node, "identifier", self.source));
                if let Some(name) = name {
                    let id =
                        self.add_symbol(owner_id, scope, name.clone(), NodeKind::Enum, node, None);
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "function_signature" | "method_signature" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| self.text(n))
                    .filter(|s| !s.is_empty())
                    .or_else(|| first_child_of_kind_text(node, "identifier", self.source));
                if let Some(name) = name {
                    let kind = if scope.is_some() || node.kind() == "method_signature" {
                        NodeKind::Method
                    } else {
                        NodeKind::Function
                    };
                    let _ = self.add_symbol(owner_id, scope, name, kind, node, None);
                    return;
                }
            }
            "import_or_export" => {
                if let Some(uri) = find_first_descendant_text(node, "string_literal", self.source) {
                    self.add_ref(owner_id, uri, EdgeKind::Imports, node);
                }
                return;
            }
            "unconditional_assignable_selector" | "selector" => {
                let raw = self.text(node);
                if raw.contains('(') {
                    let head = raw.split('(').next().unwrap_or("");
                    let callee = last_ident(head);
                    self.add_ref(owner_id, callee, EdgeKind::Calls, node);
                }
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }

    fn visit_proto(&mut self, node: TsNode<'_>, owner_id: &str, scope: Option<&str>) {
        match node.kind() {
            "message" => {
                if let Some(name) = find_first_descendant_text(node, "identifier", self.source) {
                    let id = self.add_symbol(
                        owner_id,
                        scope,
                        name.clone(),
                        NodeKind::Message,
                        node,
                        None,
                    );
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "enum" => {
                if let Some(name) = find_first_descendant_text(node, "identifier", self.source) {
                    let id =
                        self.add_symbol(owner_id, scope, name.clone(), NodeKind::Enum, node, None);
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "service" => {
                if let Some(name) = find_first_descendant_text(node, "identifier", self.source) {
                    let id = self.add_symbol(
                        owner_id,
                        scope,
                        name.clone(),
                        NodeKind::Service,
                        node,
                        None,
                    );
                    self.walk_children(node, &id, Some(&name));
                    return;
                }
            }
            "rpc" => {
                if let Some(name) = find_first_descendant_text(node, "identifier", self.source) {
                    let _ = self.add_symbol(owner_id, scope, name, NodeKind::Rpc, node, None);
                    return;
                }
            }
            "import" => {
                if let Some(path) = find_first_descendant_text(node, "string", self.source) {
                    self.add_ref(owner_id, path, EdgeKind::Imports, node);
                }
                return;
            }
            _ => {}
        }
        self.walk_children(node, owner_id, scope);
    }
}

fn first_child_of_kind_text(node: TsNode<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == kind {
            let t = child.utf8_text(source).unwrap_or("").trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn find_first_descendant_text(node: TsNode<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == kind {
            let t = child.utf8_text(source).unwrap_or("").trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
        if let Some(found) = find_first_descendant_text(child, kind, source) {
            return Some(found);
        }
    }
    None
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

fn last_ident(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
    // Strip generics `<...>`
    let no_gen = trimmed.split('<').next().unwrap_or(trimmed);
    no_gen
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

fn is_noise_callee(name: &str) -> bool {
    matches!(
        name,
        "len"
            | "clone"
            | "to_string"
            | "into"
            | "from"
            | "unwrap"
            | "expect"
            | "ok"
            | "err"
            | "some"
            | "none"
            | "push"
            | "insert"
            | "get"
            | "iter"
            | "collect"
            | "map"
            | "filter"
            | "trim"
            | "split"
            | "format"
            | "println"
            | "eprintln"
            | "print"
            | "log"
            | "str"
            | "int"
            | "list"
            | "dict"
            | "set"
            | "range"
            | "append"
            | "join"
    )
}
