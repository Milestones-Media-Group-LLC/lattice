//! Helper predicates and node inspectors for AST complexity collection.

use tree_sitter::Node as TsNode;

pub(crate) fn node_text<'a>(node: TsNode<'_>, bytes: &'a [u8]) -> &'a str {
    let range = node.byte_range();
    let end = range.end.min(bytes.len());
    let start = range.start.min(end);
    std::str::from_utf8(&bytes[start..end]).unwrap_or("")
}

pub(crate) fn has_test_attribute(node: TsNode<'_>, bytes: &[u8]) -> bool {
    let mut prev = node.prev_named_sibling();
    while let Some(p) = prev {
        if matches!(p.kind(), "line_comment" | "block_comment" | "comment") {
            prev = p.prev_named_sibling();
            continue;
        }
        if p.kind() != "attribute_item" {
            break;
        }
        let txt = node_text(p, bytes);
        if txt.contains("cfg(test)") || txt.contains("test]") {
            return true;
        }
        prev = p.prev_named_sibling();
    }
    false
}

fn prev_has_dart_override(start: TsNode<'_>, bytes: &[u8]) -> bool {
    let mut prev = start.prev_named_sibling();
    while let Some(p) = prev {
        if matches!(
            p.kind(),
            "comment" | "documentation_comment" | "line_comment" | "block_comment"
        ) {
            prev = p.prev_named_sibling();
            continue;
        }
        if p.kind() != "annotation" {
            break;
        }
        if node_text(p, bytes).contains("override") {
            return true;
        }
        prev = p.prev_named_sibling();
    }
    false
}

pub(crate) fn has_dart_override_annotation(node: TsNode<'_>, bytes: &[u8]) -> bool {
    prev_has_dart_override(node, bytes)
        || node
            .parent()
            .filter(|p| p.kind() == "method_signature")
            .is_some_and(|p| prev_has_dart_override(p, bytes))
}

pub(crate) fn has_banner_divider(comment_text: &str) -> bool {
    for line in comment_text.split('\n') {
        let mut run = 0usize;
        let mut prev: Option<char> = None;
        for ch in line.chars() {
            let divider = matches!(ch, '=' | '-' | '#' | '~' | '*');
            if divider && Some(ch) == prev {
                run += 1;
                if run >= 8 {
                    return true;
                }
            } else if divider {
                prev = Some(ch);
                run = 1;
            } else {
                prev = None;
                run = 0;
            }
        }
    }
    false
}

pub(crate) fn line_prefix_is_whitespace(lines: &[&str], row: usize, col: usize) -> bool {
    let Some(line) = lines.get(row) else {
        return false;
    };
    let clamped = col.min(line.len());
    line.as_bytes()[..clamped]
        .iter()
        .all(|b| b.is_ascii_whitespace())
}

pub(crate) fn count_parameters(fn_node: TsNode<'_>) -> usize {
    let sig_node = resolve_signature_node(fn_node);
    let Some(pnode) = find_params_node(sig_node) else {
        return 0;
    };
    let mut count = 0usize;
    let mut cursor = pnode.walk();
    for child in pnode.named_children(&mut cursor) {
        let k = child.kind();
        if k == "optional_formal_parameters" {
            let mut oc = child.walk();
            count += child
                .named_children(&mut oc)
                .filter(|opt| opt.kind() == "formal_parameter")
                .count();
        } else if !matches!(
            k,
            "self_parameter" | "comment" | "line_comment" | "block_comment"
        ) {
            count += 1;
        }
    }
    count
}

fn resolve_signature_node(fn_node: TsNode<'_>) -> TsNode<'_> {
    if fn_node.kind() != "method_signature" {
        return fn_node;
    }
    let mut c = fn_node.walk();
    let found = fn_node
        .named_children(&mut c)
        .find(|ch| {
            matches!(
                ch.kind(),
                "function_signature"
                    | "constructor_signature"
                    | "factory_constructor_signature"
                    | "operator_signature"
                    | "setter_signature"
            )
        })
        .unwrap_or(fn_node);
    found
}

fn find_params_node(sig_node: TsNode<'_>) -> Option<TsNode<'_>> {
    sig_node
        .child_by_field_name("parameters")
        .filter(|p| p.kind() != "type_parameters")
        .or_else(|| sig_node.child_by_field_name("formal_parameters"))
        .or_else(|| {
            let mut c = sig_node.walk();
            let found = sig_node
                .named_children(&mut c)
                .find(|ch| matches!(ch.kind(), "formal_parameter_list" | "parameter_list"));
            found
        })
}

fn count_nonblank_body_lines(lang: &str, stats_txt: &str) -> usize {
    let brace_lang = matches!(
        lang,
        "rust" | "go" | "dart" | "javascript" | "typescript" | "tsx"
    );
    let inner = if brace_lang {
        stats_txt
            .trim()
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .unwrap_or(stats_txt)
    } else {
        stats_txt
    };
    inner
        .split('\n')
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("//")
                && !l.starts_with('#')
                && !l.starts_with("/*")
                && !l.starts_with('*')
                && !l.starts_with("*/")
        })
        .count()
}

pub(crate) fn body_stats(lang: &str, fn_node: TsNode<'_>, bytes: &[u8]) -> (usize, usize, bool) {
    let body = if lang == "dart" {
        fn_node
            .next_named_sibling()
            .filter(|s| s.kind() == "function_body")
            .or_else(|| fn_node.child_by_field_name("body"))
    } else {
        fn_node.child_by_field_name("body")
    };
    let Some(body) = body else {
        return (0, 0, false);
    };
    let dart_block = if lang == "dart" && body.kind() == "function_body" {
        let mut c = body.walk();
        let found = body.named_children(&mut c).find(|ch| ch.kind() == "block");
        found
    } else {
        None
    };
    let is_dart_arrow = lang == "dart"
        && (node_text(body, bytes).trim_start().starts_with("=>") || dart_block.is_none());
    let stats_node = dart_block.unwrap_or(body);
    let is_block = matches!(
        stats_node.kind(),
        "block" | "statement_block" | "function_body"
    );
    let mut cursor = stats_node.walk();
    let stmts = stats_node
        .named_children(&mut cursor)
        .filter(|c| {
            !matches!(
                c.kind(),
                "comment" | "line_comment" | "block_comment" | "documentation_comment"
            )
        })
        .count();
    let body_lines = count_nonblank_body_lines(lang, node_text(stats_node, bytes));
    (
        body_lines,
        stmts,
        (is_block || lang == "python") && !is_dart_arrow,
    )
}

pub(crate) fn is_single_method_abstraction(lang: &str, node: TsNode<'_>) -> bool {
    let (body_kind_ok, method_kinds, comment_kinds): (bool, &[&str], &[&str]) = match lang {
        "rust" if node.kind() == "trait_item" => (
            true,
            &["function_signature_item", "function_item"],
            &["comment", "line_comment", "block_comment"],
        ),
        "typescript" | "tsx" if node.kind() == "interface_declaration" => {
            (true, &["method_signature", "call_signature"], &["comment"])
        }
        _ => (false, &[], &[]),
    };
    if !body_kind_ok {
        return false;
    }
    let Some(body) = node.child_by_field_name("body") else {
        return false;
    };
    let mut methods = 0usize;
    let mut others = 0usize;
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        let k = child.kind();
        if method_kinds.contains(&k) {
            methods += 1;
        } else if !comment_kinds.contains(&k) {
            others += 1;
        }
    }
    methods == 1 && others == 0
}

pub(crate) fn is_swallowed_catch(lang: &str, node: TsNode<'_>, bytes: &[u8]) -> bool {
    let kind = node.kind();
    if lang == "python" && kind == "except_clause" {
        let mut wc = node.walk();
        let Some(block) = node.children(&mut wc).find(|c| c.kind() == "block") else {
            return false;
        };
        let mut cursor = block.walk();
        let stmts: Vec<_> = block
            .named_children(&mut cursor)
            .filter(|c| c.kind() != "comment")
            .collect();
        return stmts.len() == 1
            && (stmts[0].kind() == "pass_statement"
                || (stmts[0].kind() == "expression_statement"
                    && node_text(stmts[0], bytes).trim() == "..."));
    }
    let block = if matches!(lang, "javascript" | "typescript" | "tsx") && kind == "catch_clause" {
        node.child_by_field_name("body")
    } else if lang == "dart" && kind == "catch_clause" {
        node.next_named_sibling().filter(|s| s.kind() == "block")
    } else {
        None
    };
    let Some(block) = block else {
        return false;
    };
    let mut cursor = block.walk();
    block
        .named_children(&mut cursor)
        .filter(|c| !matches!(c.kind(), "comment" | "documentation_comment"))
        .count()
        == 0
}

fn is_dart_fn_node(node: TsNode<'_>) -> bool {
    let kind = node.kind();
    kind == "method_signature"
        || (matches!(
            kind,
            "function_signature" | "getter_signature" | "setter_signature"
        ) && !node
            .parent()
            .is_some_and(|p| p.kind() == "method_signature"))
}

fn is_js_fn_node(node: TsNode<'_>) -> bool {
    let kind = node.kind();
    matches!(kind, "function_declaration" | "method_definition")
        || (kind == "arrow_function"
            && (node
                .end_position()
                .row
                .saturating_sub(node.start_position().row)
                >= 3
                || node
                    .parent()
                    .is_some_and(|p| p.kind() == "variable_declarator")))
}

pub(crate) fn is_fn_node(lang: &str, node: TsNode<'_>) -> bool {
    let kind = node.kind();
    match lang {
        "rust" => kind == "function_item",
        "go" => matches!(kind, "function_declaration" | "method_declaration"),
        "dart" => is_dart_fn_node(node),
        "python" => kind == "function_definition",
        "javascript" | "typescript" | "tsx" => is_js_fn_node(node),
        _ => false,
    }
}

pub(crate) fn is_control_node(node: TsNode<'_>) -> bool {
    let is_else_if = node.parent().is_some_and(|p| p.kind() == "else_clause");
    !is_else_if
        && matches!(
            node.kind(),
            "if_expression"
                | "if_statement"
                | "match_expression"
                | "switch_statement"
                | "expression_switch_statement"
                | "type_switch_statement"
                | "select_statement"
                | "for_expression"
                | "for_statement"
                | "for_in_statement"
                | "while_expression"
                | "while_statement"
                | "do_statement"
                | "loop_expression"
                | "try_statement"
                | "with_statement"
        )
}

pub(crate) fn is_branch_node(node: TsNode<'_>, bytes: &[u8]) -> bool {
    let kind = node.kind();
    matches!(
        kind,
        "if_expression"
            | "if_statement"
            | "elif_clause"
            | "match_arm"
            | "switch_case"
            | "switch_statement_case"
            | "switch_expression_case"
            | "expression_case"
            | "type_case"
            | "communication_case"
            | "for_expression"
            | "for_statement"
            | "for_in_statement"
            | "while_expression"
            | "while_statement"
            | "do_statement"
            | "loop_expression"
            | "catch_clause"
            | "except_clause"
            | "ternary_expression"
            | "conditional_expression"
            | "logical_and_expression"
            | "logical_or_expression"
    ) || (matches!(kind, "binary_expression" | "boolean_operator")
        && matches!(
            node.child_by_field_name("operator")
                .map(|o| node_text(o, bytes)),
            Some("&&" | "||" | "and" | "or")
        ))
}
