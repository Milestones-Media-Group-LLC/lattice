//! Canonical Tree-sitter AST complexity collector emitting privacy-preserving
//! [`FileComplexityMetrics`] for any built-in AST language.

use crate::ast::{self, AstError, Lang, WalkLimits};
use crate::extractors::complexity_helpers::{
    body_stats, count_parameters, has_banner_divider, has_dart_override_annotation,
    has_test_attribute, is_branch_node, is_control_node, is_fn_node, is_single_method_abstraction,
    is_swallowed_catch, line_prefix_is_whitespace, node_text,
};
use lattice_core::{AdapterRuntime, CallableMetrics, FileComplexityMetrics};
use std::collections::BTreeSet;
use tree_sitter::{Node as TsNode, Tree};

struct ActiveFn {
    depth: usize,
    end_byte: usize,
    line: u32,
    span_lines: u32,
    params: u32,
    body_nonblank_lines: u32,
    stmt_count: u32,
    branch_complexity: u32,
    max_control_nesting: u32,
    control_depths: Vec<(usize, usize)>,
    call_count: u32,
    is_concrete: bool,
    in_trait_or_interface: bool,
    in_test: bool,
}

impl ActiveFn {
    fn pop_finished_control(&mut self, depth: usize, start_byte: usize) {
        while let Some(&(cd, c_end)) = self.control_depths.last() {
            if depth <= cd || start_byte >= c_end {
                self.control_depths.pop();
            } else {
                break;
            }
        }
    }

    fn into_metrics(self) -> CallableMetrics {
        CallableMetrics {
            line: self.line,
            span_lines: self.span_lines,
            params: self.params,
            body_nonblank_lines: self.body_nonblank_lines,
            stmt_count: self.stmt_count,
            branch_complexity: self.branch_complexity,
            max_control_nesting: self.max_control_nesting,
            call_count: self.call_count,
            is_concrete: self.is_concrete,
            in_trait_or_interface: self.in_trait_or_interface,
            in_test: self.in_test,
        }
    }
}

struct WalkAccum<'a> {
    lang: &'a str,
    bytes: &'a [u8],
    src_lines: Vec<&'a str>,
    comment_rows: BTreeSet<usize>,
    banner_lines: Vec<u32>,
    empty_catch_lines: Vec<u32>,
    single_method_lines: Vec<u32>,
    callables: Vec<CallableMetrics>,
    imports_count: u32,
    unwrap_count: u32,
    unwrap_first_line: u32,
    fn_stack: Vec<ActiveFn>,
    test_scopes: Vec<(usize, usize)>,
    trait_scopes: Vec<(usize, usize)>,
}

fn pop_expired_scopes(scopes: &mut Vec<(usize, usize)>, depth: usize, start_byte: usize) {
    while let Some(&(d, end)) = scopes.last() {
        if depth <= d || start_byte >= end {
            scopes.pop();
        } else {
            break;
        }
    }
}

impl<'a> WalkAccum<'a> {
    fn new(lang: &'a str, bytes: &'a [u8], src: &'a str) -> Self {
        let src_lines = if src.is_empty() {
            Vec::new()
        } else {
            src.split('\n').collect()
        };
        Self {
            lang,
            bytes,
            src_lines,
            comment_rows: BTreeSet::new(),
            banner_lines: Vec::new(),
            empty_catch_lines: Vec::new(),
            single_method_lines: Vec::new(),
            callables: Vec::new(),
            imports_count: 0,
            unwrap_count: 0,
            unwrap_first_line: 0,
            fn_stack: Vec::new(),
            test_scopes: Vec::new(),
            trait_scopes: Vec::new(),
        }
    }

    fn flush_finished_scopes(&mut self, depth: usize, start_byte: usize) {
        pop_expired_scopes(&mut self.test_scopes, depth, start_byte);
        pop_expired_scopes(&mut self.trait_scopes, depth, start_byte);
        while let Some(top) = self.fn_stack.last() {
            if depth <= top.depth || start_byte >= top.end_byte {
                if let Some(popped) = self.fn_stack.pop() {
                    self.callables.push(popped.into_metrics());
                }
            } else {
                break;
            }
        }
        if let Some(active) = self.fn_stack.last_mut() {
            active.pop_finished_control(depth, start_byte);
        }
    }

    fn record_comment(&mut self, node: TsNode<'_>, line: u32) {
        let start_row = node.start_position().row;
        let start_col = node.start_position().column;
        let end_row = node.end_position().row;
        if line_prefix_is_whitespace(&self.src_lines, start_row, start_col) {
            for r in start_row..=end_row {
                if self.src_lines.get(r).is_some_and(|l| !l.trim().is_empty()) {
                    self.comment_rows.insert(r);
                }
            }
        }
        if has_banner_divider(node_text(node, self.bytes)) {
            self.banner_lines.push(line);
        }
    }

    fn record_rust_unwrap(&mut self, node: TsNode<'_>, line: u32) {
        if self.lang != "rust" || !self.test_scopes.is_empty() || node.kind() != "call_expression" {
            return;
        }
        let Some(func) = node.child_by_field_name("function") else {
            return;
        };
        if func.kind() != "field_expression" {
            return;
        }
        let Some(field) = func.child_by_field_name("field") else {
            return;
        };
        if matches!(node_text(field, self.bytes).trim(), "unwrap" | "expect") {
            self.unwrap_count += 1;
            if self.unwrap_first_line == 0 {
                self.unwrap_first_line = line;
            }
        }
    }

    fn push_callable(&mut self, node: TsNode<'_>, depth: usize, line: u32) {
        let dart_body = if self.lang == "dart" {
            node.next_named_sibling()
                .filter(|s| s.kind() == "function_body")
        } else {
            None
        };
        let end_row = dart_body.map_or_else(|| node.end_position().row, |b| b.end_position().row);
        let fn_end_byte = dart_body.map_or(node.end_byte(), |b| b.end_byte());
        let fn_depth = if dart_body.is_some() {
            depth.saturating_sub(1)
        } else {
            depth
        };
        let span_lines = u32::try_from(end_row.saturating_sub(node.start_position().row) + 1)
            .unwrap_or(u32::MAX);
        let params = u32::try_from(count_parameters(node)).unwrap_or(u32::MAX);
        let (body_lines, stmts, is_concrete) = body_stats(self.lang, node, self.bytes);
        let in_trait_or_interface = !self.trait_scopes.is_empty()
            || (self.lang == "dart" && has_dart_override_annotation(node, self.bytes));
        self.fn_stack.push(ActiveFn {
            depth: fn_depth,
            end_byte: fn_end_byte,
            line,
            span_lines,
            params,
            body_nonblank_lines: u32::try_from(body_lines).unwrap_or(u32::MAX),
            stmt_count: u32::try_from(stmts).unwrap_or(u32::MAX),
            branch_complexity: 1,
            max_control_nesting: 0,
            control_depths: Vec::new(),
            call_count: 0,
            is_concrete,
            in_trait_or_interface,
            in_test: !self.test_scopes.is_empty(),
        });
    }

    fn record_scopes(&mut self, node: TsNode<'_>, depth: usize) {
        let kind = node.kind();
        let end_byte = node.end_byte();
        if self.lang == "rust" && has_test_attribute(node, self.bytes) {
            self.test_scopes.push((depth, end_byte));
        }
        let rust_trait = self.lang == "rust"
            && (kind == "trait_item"
                || (kind == "impl_item" && node.child_by_field_name("trait").is_some()));
        let ts_iface = matches!(self.lang, "typescript" | "tsx") && kind == "interface_declaration";
        if rust_trait || ts_iface {
            self.trait_scopes.push((depth, end_byte));
        }
    }

    fn update_active_fn(&mut self, node: TsNode<'_>, depth: usize) {
        let Some(active) = self.fn_stack.last_mut() else {
            return;
        };
        if matches!(
            node.kind(),
            "call_expression" | "call" | "macro_invocation" | "argument_part"
        ) {
            active.call_count += 1;
        }
        if is_control_node(node) {
            active.control_depths.push((depth, node.end_byte()));
            let cur = u32::try_from(active.control_depths.len()).unwrap_or(u32::MAX);
            active.max_control_nesting = active.max_control_nesting.max(cur);
        }
        if is_branch_node(node, self.bytes) {
            active.branch_complexity += 1;
        }
    }

    fn visit(&mut self, node: TsNode<'_>, depth: usize) {
        let kind = node.kind();
        let line = u32::try_from(node.start_position().row + 1).unwrap_or(u32::MAX);
        self.flush_finished_scopes(depth, node.start_byte());
        self.record_scopes(node, depth);
        if matches!(kind, "line_comment" | "block_comment" | "comment") {
            self.record_comment(node, line);
            return;
        }
        if matches!(
            kind,
            "use_declaration"
                | "import_statement"
                | "import_from_statement"
                | "import_spec"
                | "import_or_export"
        ) {
            self.imports_count += 1;
        }
        if is_single_method_abstraction(self.lang, node) {
            self.single_method_lines.push(line);
        }
        if is_swallowed_catch(self.lang, node, self.bytes) {
            self.empty_catch_lines.push(line);
        }
        self.record_rust_unwrap(node, line);
        if is_fn_node(self.lang, node) {
            self.push_callable(node, depth, line);
        } else {
            self.update_active_fn(node, depth);
        }
    }
}

/// Collects privacy-preserving numeric complexity metrics from an already-parsed Tree-sitter AST.
pub fn collect_tree_complexity(
    lang_name: &str,
    tree: &Tree,
    bytes: &[u8],
) -> Result<FileComplexityMetrics, AstError> {
    let src = std::str::from_utf8(bytes).unwrap_or("");
    let mut acc = WalkAccum::new(lang_name, bytes, src);
    let walk_stats = ast::walk_tree(tree, WalkLimits::DEFAULT, |node, depth| {
        acc.visit(node, depth);
        Ok::<(), AstError>(())
    })?;
    while let Some(popped) = acc.fn_stack.pop() {
        acc.callables.push(popped.into_metrics());
    }
    let total_lines = acc.src_lines.len();
    let blank_lines = acc.src_lines.iter().filter(|l| l.trim().is_empty()).count();
    let comment_lines = acc.comment_rows.len();
    let code_lines = total_lines.saturating_sub(blank_lines + comment_lines);
    Ok(FileComplexityMetrics {
        language: lang_name.to_string(),
        mode: AdapterRuntime::BuiltinAst as i32,
        has_syntax_errors: tree.root_node().has_error(),
        total_lines: u32::try_from(total_lines).unwrap_or(u32::MAX),
        code_lines: u32::try_from(code_lines).unwrap_or(u32::MAX),
        blank_lines: u32::try_from(blank_lines).unwrap_or(u32::MAX),
        comment_lines: u32::try_from(comment_lines).unwrap_or(u32::MAX),
        ast_nodes: u32::try_from(walk_stats.visited).unwrap_or(u32::MAX),
        max_ast_depth: u32::try_from(walk_stats.max_depth).unwrap_or(u32::MAX),
        imports_count: acc.imports_count,
        unwrap_or_panic_count: acc.unwrap_count,
        unwrap_first_line: acc.unwrap_first_line,
        banner_comment_lines: acc.banner_lines,
        empty_catch_lines: acc.empty_catch_lines,
        single_method_interface_lines: acc.single_method_lines,
        callables: acc.callables,
    })
}

/// Convenience entry point keyed by [`Lang`].
pub fn collect_ast_complexity(
    lang: Lang,
    tree: &Tree,
    bytes: &[u8],
) -> Result<FileComplexityMetrics, AstError> {
    collect_tree_complexity(lang.name(), tree, bytes)
}
