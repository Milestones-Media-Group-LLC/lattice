//! Benign and adversarial fixtures for the bounded AST layer (`ast-core`).
//! Adversarial limits mirror AgentKit's `MAX_AST_DEPTH` / `MAX_AST_VISITED` contract.
#![cfg(feature = "ast-core")]
// Helpers are shared by per-language fixtures; with `ast-core` alone no grammar is compiled.
#![cfg_attr(not(feature = "lang-rust"), allow(dead_code, unused_imports))]

use lattice_extract::ast::{
    parse, parse_with_limit, walk, walk_tree, AstError, Lang, WalkLimits, WalkStats, MAX_AST_DEPTH,
    MAX_AST_VISITED, MAX_PARSE_BYTES,
};

fn walk_count(lang: Lang, src: &str) -> Result<WalkStats, AstError> {
    let tree = parse(lang, src.as_bytes())?;
    walk_tree(&tree, WalkLimits::DEFAULT, |_, _| Ok::<(), AstError>(()))
}

#[test]
fn defaults_match_agentkit_contract() {
    assert_eq!(MAX_AST_DEPTH, 256);
    assert_eq!(MAX_AST_VISITED, 32768);
    assert_eq!(WalkLimits::default(), WalkLimits::DEFAULT);
    assert_eq!(WalkLimits::DEFAULT.max_depth, MAX_AST_DEPTH);
    assert_eq!(WalkLimits::DEFAULT.max_visited, MAX_AST_VISITED);
}

#[test]
fn lang_table_is_consistent() {
    for &lang in Lang::ALL {
        assert!(!lang.name().is_empty());
        for ext in lang.extensions() {
            assert_eq!(Lang::from_extension(ext), Some(lang), "{ext}");
        }
    }
    assert_eq!(Lang::from_extension("definitely-not-a-language"), None);
}

#[test]
fn every_enabled_grammar_loads_and_parses_empty_input() {
    for &lang in Lang::ALL {
        let tree = parse(lang, b"").unwrap();
        assert!(!tree.root_node().has_error(), "{}", lang.name());
    }
}

#[test]
fn oversized_input_is_rejected_before_parsing() {
    for &lang in Lang::ALL {
        assert_eq!(
            parse_with_limit(lang, b"abcd", 3).unwrap_err(),
            AstError::InputTooLarge { len: 4, max: 3 }
        );
        let big = vec![b' '; MAX_PARSE_BYTES + 1];
        assert_eq!(
            parse(lang, &big).unwrap_err(),
            AstError::InputTooLarge {
                len: MAX_PARSE_BYTES + 1,
                max: MAX_PARSE_BYTES
            }
        );
    }
}

#[derive(Debug, PartialEq)]
enum VisitorError {
    Ast(AstError),
    Stop,
}

impl From<AstError> for VisitorError {
    fn from(e: AstError) -> Self {
        Self::Ast(e)
    }
}

#[cfg(feature = "lang-rust")]
mod rust {
    use super::*;

    #[test]
    fn benign_rust_walk_is_deterministic_preorder() {
        let src = "fn a() {}\nstruct B;\n";
        let tree = parse(Lang::Rust, src.as_bytes()).unwrap();
        assert!(!tree.root_node().has_error());
        let mut kinds = Vec::new();
        let stats = walk_tree(&tree, WalkLimits::DEFAULT, |node, depth| {
            if node.is_named() {
                kinds.push((depth, node.kind()));
            }
            Ok::<(), AstError>(())
        })
        .unwrap();
        assert_eq!(kinds[0], (0, "source_file"));
        assert!(kinds.contains(&(1, "function_item")));
        assert!(kinds.contains(&(1, "struct_item")));
        assert!(stats.visited >= kinds.len());
        let again = walk_count(Lang::Rust, src).unwrap();
        assert_eq!(again, stats);
    }

    #[test]
    fn adversarial_deep_nesting_fails_closed_with_depth_limit() {
        let nest = 400;
        let src = format!(
            "fn f() {{ let x = {}1{}; }}",
            "(".repeat(nest),
            ")".repeat(nest)
        );
        assert_eq!(
            walk_count(Lang::Rust, &src),
            Err(AstError::DepthLimit { max: MAX_AST_DEPTH })
        );
    }

    #[test]
    fn adversarial_visit_cap_exhaustion_fails_closed() {
        let src = format!("fn f() {{ {} }}", "let a = 1;".repeat(8000));
        assert!(src.len() < MAX_PARSE_BYTES);
        assert_eq!(
            walk_count(Lang::Rust, &src),
            Err(AstError::VisitLimit {
                max: MAX_AST_VISITED
            })
        );
    }

    #[test]
    fn limits_are_inclusive_at_the_boundary() {
        let tree = parse(Lang::Rust, b"fn a() {}").unwrap();
        let full = walk_tree(&tree, WalkLimits::DEFAULT, |_, _| Ok::<(), AstError>(())).unwrap();
        let exact = WalkLimits {
            max_depth: full.max_depth,
            max_visited: full.visited,
        };
        assert_eq!(
            walk_tree(&tree, exact, |_, _| Ok::<(), AstError>(())).unwrap(),
            full
        );
        let shallow = WalkLimits {
            max_depth: full.max_depth - 1,
            ..exact
        };
        assert_eq!(
            walk_tree(&tree, shallow, |_, _| Ok::<(), AstError>(())),
            Err(AstError::DepthLimit {
                max: full.max_depth - 1
            })
        );
        let few = WalkLimits {
            max_visited: full.visited - 1,
            ..exact
        };
        assert_eq!(
            walk_tree(&tree, few, |_, _| Ok::<(), AstError>(())),
            Err(AstError::VisitLimit {
                max: full.visited - 1
            })
        );
    }

    #[test]
    fn visitor_errors_abort_and_subtree_walks_stay_in_scope() {
        let tree = parse(Lang::Rust, b"fn a() { b(); }\nfn c() {}").unwrap();
        let mut seen = 0;
        let res = walk_tree(&tree, WalkLimits::DEFAULT, |_, _| {
            seen += 1;
            if seen == 3 {
                Err(VisitorError::Stop)
            } else {
                Ok(())
            }
        });
        assert_eq!(res, Err(VisitorError::Stop));
        assert_eq!(seen, 3);

        let first_fn = tree.root_node().named_child(0).unwrap();
        assert_eq!(first_fn.kind(), "function_item");
        let mut kinds = Vec::new();
        walk(first_fn, WalkLimits::DEFAULT, |n, d| {
            kinds.push((d, n.kind()));
            Ok::<(), VisitorError>(())
        })
        .unwrap();
        assert_eq!(kinds[0], (0, "function_item"));
        // The second function is a sibling of the walk root and must not be visited.
        assert_eq!(
            kinds.iter().filter(|(_, k)| *k == "function_item").count(),
            1
        );
    }

    #[test]
    fn syntax_errors_parse_but_are_flagged() {
        let tree = parse(Lang::Rust, b"fn ( {").unwrap();
        assert!(tree.root_node().has_error());
    }

    #[test]
    fn rust_extractor_fails_closed_on_deep_nesting() {
        use lattice_core::{FileExtractor, FileInput};
        use lattice_extract::extractors::rust::RustExtractor;

        let src = format!("fn f(){{{}1{}}}", "(".repeat(300), ")".repeat(300));
        let input = FileInput {
            rel_path: "deep.rs",
            content_hash: "h",
            bytes: src.as_bytes(),
        };
        let err = RustExtractor.extract(&input).unwrap_err();
        assert!(
            err.to_string().contains("AST depth limit"),
            "unexpected error: {err}"
        );
    }
}

#[cfg(feature = "lang-python")]
#[test]
fn benign_python_parses() {
    let tree = parse(Lang::Python, b"import os\ndef f():\n    return 1\n").unwrap();
    assert!(!tree.root_node().has_error());
    assert_eq!(tree.root_node().kind(), "module");
    assert!(walk_count(Lang::Python, "x = 1\n").unwrap().visited > 1);
}

#[cfg(feature = "lang-python")]
#[test]
fn adversarial_python_deep_nesting_fails_closed() {
    let src = format!("x = {}1{}\n", "[".repeat(400), "]".repeat(400));
    assert_eq!(
        walk_count(Lang::Python, &src),
        Err(AstError::DepthLimit { max: MAX_AST_DEPTH })
    );
}

#[cfg(feature = "lang-js-ts")]
#[test]
fn benign_js_ts_tsx_parse() {
    for (lang, src, root) in [
        (
            Lang::JavaScript,
            "import x from 'y';\nfunction f() {}\n",
            "program",
        ),
        (
            Lang::TypeScript,
            "export function f(a: number): number { return a; }\n",
            "program",
        ),
        (
            Lang::Tsx,
            "export const A = () => <div>hi</div>;\n",
            "program",
        ),
    ] {
        let tree = parse(lang, src.as_bytes()).unwrap();
        assert!(!tree.root_node().has_error(), "{}", lang.name());
        assert_eq!(tree.root_node().kind(), root);
        assert!(walk_count(lang, src).unwrap().visited > 1);
    }
}

#[cfg(feature = "lang-js-ts")]
#[test]
fn adversarial_typescript_visit_cap_fails_closed() {
    let src = "let a = 1;\n".repeat(8000);
    assert_eq!(
        walk_count(Lang::TypeScript, &src),
        Err(AstError::VisitLimit {
            max: MAX_AST_VISITED
        })
    );
}

#[cfg(feature = "lang-go")]
#[test]
fn benign_go_parses() {
    let src = "package main\nfunc main() {}\n";
    let tree = parse(Lang::Go, src.as_bytes()).unwrap();
    assert!(!tree.root_node().has_error());
    assert!(walk_count(Lang::Go, src).unwrap().visited > 1);
}

#[cfg(feature = "lang-dart")]
#[test]
fn benign_dart_parses() {
    let src = "void main() { print('hi'); }\n";
    let tree = parse(Lang::Dart, src.as_bytes()).unwrap();
    assert!(!tree.root_node().has_error());
    assert!(walk_count(Lang::Dart, src).unwrap().visited > 1);
}

#[cfg(feature = "lang-proto")]
#[test]
fn benign_proto_parses() {
    let src = "syntax = \"proto3\";\nmessage A { string b = 1; }\n";
    let tree = parse(Lang::Proto, src.as_bytes()).unwrap();
    assert!(!tree.root_node().has_error());
    assert!(walk_count(Lang::Proto, src).unwrap().visited > 1);
}

#[cfg(feature = "lang-html")]
mod html {
    use super::*;

    #[test]
    fn benign_html_and_svg_parse_and_walk_deterministically() {
        let html = "<!DOCTYPE html><html><body><h1 id=\"t\">Hi</h1></body></html>";
        let svg = "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>";
        for src in [html, svg] {
            let tree = parse(Lang::Html, src.as_bytes()).unwrap();
            assert!(!tree.root_node().has_error());
            assert_eq!(tree.root_node().kind(), "document");
            let first = walk_count(Lang::Html, src).unwrap();
            let second = walk_count(Lang::Html, src).unwrap();
            assert_eq!(first, second);
            assert!(first.visited > 1);
        }
    }

    #[test]
    fn adversarial_html_deep_nesting_fails_closed() {
        let src = format!(
            "{}<span>x</span>{}",
            "<div>".repeat(400),
            "</div>".repeat(400)
        );
        assert_eq!(
            walk_count(Lang::Html, &src),
            Err(AstError::DepthLimit { max: MAX_AST_DEPTH })
        );

        use lattice_core::{FileExtractor, FileInput};
        use lattice_extract::extractors::html::HtmlExtractor;

        let input = FileInput {
            rel_path: "deep.html",
            content_hash: "h",
            bytes: src.as_bytes(),
        };
        let err = HtmlExtractor.extract(&input).unwrap_err();
        assert!(
            err.to_string().contains("AST depth limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn adversarial_html_visit_cap_fails_closed() {
        let src = "<p>a</p>".repeat(8000);
        assert!(src.len() < MAX_PARSE_BYTES);
        assert_eq!(
            walk_count(Lang::Html, &src),
            Err(AstError::VisitLimit {
                max: MAX_AST_VISITED
            })
        );
    }
}

#[cfg(feature = "lang-css")]
mod css {
    use super::*;

    #[test]
    fn benign_css_parses_and_walks_deterministically() {
        let src = "@import \"./tokens.css\"; :root { --bg: #0b1020; } .card { color: var(--bg); }";
        let tree = parse(Lang::Css, src.as_bytes()).unwrap();
        assert!(!tree.root_node().has_error());
        assert_eq!(tree.root_node().kind(), "stylesheet");
        let first = walk_count(Lang::Css, src).unwrap();
        let second = walk_count(Lang::Css, src).unwrap();
        assert_eq!(first, second);
        assert!(first.visited > 1);
    }

    #[test]
    fn adversarial_css_deep_nesting_fails_closed() {
        let src = format!("{}color: red;{}", ".a { ".repeat(350), " }".repeat(350));
        assert_eq!(
            walk_count(Lang::Css, &src),
            Err(AstError::DepthLimit { max: MAX_AST_DEPTH })
        );

        use lattice_core::{FileExtractor, FileInput};
        use lattice_extract::extractors::css::CssExtractor;

        let input = FileInput {
            rel_path: "deep.css",
            content_hash: "h",
            bytes: src.as_bytes(),
        };
        let err = CssExtractor.extract(&input).unwrap_err();
        assert!(
            err.to_string().contains("AST depth limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn adversarial_css_visit_cap_fails_closed() {
        let src = ".a { color: red; }\n".repeat(4000);
        assert!(src.len() < MAX_PARSE_BYTES);
        assert_eq!(
            walk_count(Lang::Css, &src),
            Err(AstError::VisitLimit {
                max: MAX_AST_VISITED
            })
        );
    }
}
