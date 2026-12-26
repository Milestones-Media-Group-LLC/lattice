//! Shared bounded Tree-sitter parsing, iterative AST walking, complexity collection,
//! conservative unknown-edge scanning, and [`TreeSitterStrategy`] spine used by every
//! self-contained `languages/lattice-lang-*` language package crate.
//!
//! Depends strictly on `lattice-core` + `tree-sitter` with zero language-grammar coupling.
#![forbid(unsafe_code)]

pub mod ast_walk;
pub mod complexity;
mod complexity_helpers;
pub mod support;
pub mod unknown_edges;

pub use ast_walk::{
    parse_with_grammar, parse_with_grammar_limit, walk, walk_tree, AstError, WalkLimits, WalkStats,
    MAX_AST_DEPTH, MAX_AST_VISITED, MAX_PARSE_BYTES,
};
pub use complexity::collect_tree_complexity;
pub use support::{
    clean_local_web_ref, collapse_whitespace_truncated, find_first_descendant_text,
    first_child_of_kind_text, is_noise_callee, last_ident, path_has_extension, LanguageSpec,
    TreeSitterStrategy, TsExtractCtx,
};
pub use tree_sitter;
pub use unknown_edges::scan_unknown_edges;
