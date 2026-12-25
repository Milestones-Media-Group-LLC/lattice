//! Rock-solid core test suite for `lattice-ts-spine`:
//! - Bounded parsing & iterative AST walking (`InputTooLarge`, `DepthLimit`, `VisitLimit`)
//! - Line-accounting conservation, banners, swallowed catches, single-method traits, unwraps
//! - Conservative `scan_unknown_edges` detection across languages
//! - Support helpers (`last_ident`, `clean_local_web_ref`, `collapse_whitespace_truncated`,
//!   `path_has_extension`, `is_noise_callee`) and `TreeSitterStrategy` / `SpineAdapter` laws.

use lattice_core::{
    AdapterCapability, AdapterRuntime, AnalysisBuilder, Confidence, EdgeKind, FileExtractor,
    FileInput, NodeKind, SpineAdapter,
};
use lattice_ts_spine::{
    clean_local_web_ref, collapse_whitespace_truncated, collect_tree_complexity, is_noise_callee,
    last_ident, parse_with_grammar, parse_with_grammar_limit, path_has_extension,
    scan_unknown_edges, walk_tree, AstError, LanguageSpec, TreeSitterStrategy, WalkLimits,
};

#[test]
fn bounded_parser_enforces_byte_cap_fail_closed() {
    let rust: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    let payload = "fn main() {}\n".repeat(10);
    let err = parse_with_grammar_limit(&rust, payload.as_bytes(), 32).unwrap_err();
    assert_eq!(
        err,
        AstError::InputTooLarge {
            len: payload.len(),
            max: 32
        }
    );
    let ok = parse_with_grammar_limit(&rust, b"fn a() {}", 64).expect("under cap");
    assert!(!ok.root_node().has_error());
}

#[test]
fn iterative_walker_enforces_visit_and_depth_caps_deterministically() {
    let rust: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    let deep = format!(
        "fn deep() -> i32 {{ {}1{} }}",
        "(".repeat(40),
        ")".repeat(40)
    );
    let tree = parse_with_grammar(&rust, deep.as_bytes()).expect("parse deep");

    let depth_err = walk_tree(
        &tree,
        WalkLimits {
            max_depth: 10,
            max_visited: 10_000,
        },
        |_, _| Ok::<(), AstError>(()),
    )
    .unwrap_err();
    assert_eq!(depth_err, AstError::DepthLimit { max: 10 });

    let visit_err = walk_tree(
        &tree,
        WalkLimits {
            max_depth: 256,
            max_visited: 5,
        },
        |_, _| Ok::<(), AstError>(()),
    )
    .unwrap_err();
    assert_eq!(visit_err, AstError::VisitLimit { max: 5 });

    let stats = walk_tree(&tree, WalkLimits::DEFAULT, |_, _| Ok::<(), AstError>(()))
        .expect("default limits pass");
    assert!(stats.visited > 40);
    assert!(stats.max_depth >= 40);
}

#[test]
fn complexity_collector_enforces_line_conservation_and_rust_signals() {
    let rust: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    let src = r#"// ========================
// Module header comment
use std::collections::BTreeMap;

trait SingleMethod {
    fn only_one(&self) -> usize;
}

fn compute(a: i32, b: i32, c: i32) -> i32 {
    let v = Some(a).unwrap();
    if v > b && b > c {
        for i in 0..3 {
            if i == 2 {
                return v + i;
            }
        }
    }
    0
}

#[test]
fn ignored_unwrap_in_test() {
    let _ = Some(1).unwrap();
}
"#;
    let tree = parse_with_grammar(&rust, src.as_bytes()).expect("parse rust");
    let m = collect_tree_complexity("rust", &tree, src.as_bytes()).expect("complexity");

    assert_eq!(m.language, "rust");
    assert!(!m.has_syntax_errors);
    assert_eq!(
        m.code_lines + m.blank_lines + m.comment_lines,
        m.total_lines,
        "line-accounting conservation law violated"
    );
    assert_eq!(m.imports_count, 1);
    assert_eq!(m.unwrap_or_panic_count, 1, "test unwrap must be ignored");
    assert!(!m.banner_comment_lines.is_empty());
    assert_eq!(m.single_method_interface_lines.len(), 1);
    let compute = m
        .callables
        .iter()
        .find(|c| c.params == 3)
        .expect("compute callable");
    assert!(compute.branch_complexity >= 4);
    assert!(compute.max_control_nesting >= 3);
    assert!(!compute.in_test);
    assert!(m.callables.iter().any(|c| c.in_test));
}

#[test]
fn complexity_collector_detects_swallowed_catches_across_python_ts_and_dart() {
    let py: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    let py_src = "def f():\n    try:\n        work()\n    except Exception:\n        pass\n";
    let py_m = collect_tree_complexity(
        "python",
        &parse_with_grammar(&py, py_src.as_bytes()).unwrap(),
        py_src.as_bytes(),
    )
    .unwrap();
    assert_eq!(py_m.empty_catch_lines.len(), 1);
    assert_eq!(
        py_m.code_lines + py_m.blank_lines + py_m.comment_lines,
        py_m.total_lines
    );

    let ts: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
    let ts_src = "function f() { try { work(); } catch (e) { /* empty */ } }\n";
    let ts_m = collect_tree_complexity(
        "typescript",
        &parse_with_grammar(&ts, ts_src.as_bytes()).unwrap(),
        ts_src.as_bytes(),
    )
    .unwrap();
    assert_eq!(ts_m.empty_catch_lines.len(), 1);

    let dart: tree_sitter::Language = tree_sitter_dart::LANGUAGE.into();
    let dart_src = "/// Doc comment\nimport 'a.dart';\npart 'a.g.dart';\nvoid f() { try { work(); } catch (e) {} }\n";
    let dart_m = collect_tree_complexity(
        "dart",
        &parse_with_grammar(&dart, dart_src.as_bytes()).unwrap(),
        dart_src.as_bytes(),
    )
    .unwrap();
    assert_eq!(dart_m.empty_catch_lines.len(), 1);
    assert_eq!(
        dart_m.imports_count, 2,
        "must count import + part directive"
    );
    assert_eq!(
        dart_m.comment_lines, 1,
        "must count Dart /// documentation_comment"
    );
    assert_eq!(
        dart_m.code_lines + dart_m.blank_lines + dart_m.comment_lines,
        dart_m.total_lines
    );
}

#[test]
fn unknown_edge_scanner_flags_dynamic_constructs_and_ignores_comments() {
    let cases = [
        (
            "rust",
            "use foo::*;\n// transmute ignored\nlet x = std::mem::transmute(a);\n",
            &["glob_import", "unsafe_transmute"][..],
        ),
        (
            "dart",
            "import 'a.dart' if (dart.library.io) 'b.dart';\nFunction.apply(fn, []);\n",
            &["dynamic_import", "dynamic_dispatch"][..],
        ),
        (
            "go",
            "//go:generate mockgen\nlet _ = reflect.ValueOf(x)\n",
            &["code_generation", "reflection"][..],
        ),
        (
            "python",
            "import importlib\ngetattr(obj, name)\n",
            &["dynamic_import", "reflection"][..],
        ),
        (
            "typescript",
            "const mod = await import(dyn);\neval(code);\n",
            &["dynamic_import", "dynamic_eval"][..],
        ),
        (
            "proto",
            "google.protobuf.Any payload = 1;\n",
            &["dynamic_any"][..],
        ),
    ];
    for (lang, src, expected_kinds) in cases {
        let mut builder = AnalysisBuilder {
            language: lang.to_string(),
            rel_path: "test.src".to_string(),
            file_id: "file:test.src".to_string(),
            nodes: Vec::new(),
            edges: Vec::new(),
            pending_refs: Vec::new(),
            unknown_edges: Vec::new(),
            complexity: None,
        };
        scan_unknown_edges(lang, src, &mut builder);
        let kinds: Vec<&str> = builder
            .unknown_edges
            .iter()
            .map(|u| u.kind.as_str())
            .collect();
        for exp in expected_kinds {
            assert!(
                kinds.contains(exp),
                "{lang}: expected unknown edge '{exp}', got {kinds:?}"
            );
        }
    }
}

#[test]
fn support_helpers_and_spine_adapter_enforce_invariants() {
    assert!(path_has_extension("src/lib.rs", &["rs"]));
    assert!(!path_has_extension("src/lib.py", &["rs"]));
    assert!(!path_has_extension("Makefile", &["rs"]));

    assert_eq!(last_ident("foo::bar::Baz<T>"), "Baz");
    assert_eq!(last_ident("this.service.run()"), "run");
    assert!(is_noise_callee("clone"));
    assert!(!is_noise_callee("processOrder"));

    assert_eq!(
        clean_local_web_ref("./app.css?v=1#top").as_deref(),
        Some("./app.css")
    );
    assert_eq!(clean_local_web_ref("https://example.com/a.css"), None);
    assert_eq!(clean_local_web_ref("data:image/png;base64,abc"), None);
    assert_eq!(clean_local_web_ref("#anchor"), None);
    assert_eq!(
        collapse_whitespace_truncated("  hello   world \n test ", 11),
        "hello world"
    );

    fn visit_demo(
        ctx: &mut lattice_ts_spine::TsExtractCtx<'_>,
        node: tree_sitter::Node<'_>,
        owner_id: &str,
        scope: Option<&str>,
    ) {
        if node.kind() == "function_item" {
            if let Some(n) = node.child_by_field_name("name") {
                let id = ctx.add_symbol(owner_id, scope, ctx.text(n), NodeKind::Function, node);
                ctx.add_ref(&id, "helper".into(), EdgeKind::Calls, node);
            }
        }
        ctx.walk_children(node, owner_id, scope, visit_demo);
    }

    let spec = LanguageSpec {
        id: "extractor.test.rust",
        version: "0.1.0",
        language: "rust",
        complexity_lang: "rust",
        extensions: &["rs"],
        grammar: || tree_sitter_rust::LANGUAGE.into(),
        visit: visit_demo,
    };
    let adapter = SpineAdapter::new(TreeSitterStrategy::new(spec));
    let input = FileInput {
        rel_path: "src/demo.rs",
        content_hash: "h1",
        bytes: b"fn demo() {}\n",
    };
    let analysis = adapter
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze via spine");
    assert_eq!(analysis.mode, AdapterRuntime::BuiltinAst);
    assert!(analysis.complexity.is_some());
    assert!(analysis.extraction.nodes.iter().any(|n| n.label == "demo"));
    assert!(analysis
        .extraction
        .edges
        .iter()
        .all(|e| e.confidence == Confidence::Extracted));
}
