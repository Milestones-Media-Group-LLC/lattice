//! Bounded Tree-sitter parsing and iterative AST walking for library consumers.
//!
//! Ported from AgentKit's bounded walker (`MAX_AST_DEPTH = 256`, `MAX_AST_VISITED = 32768`).
//! Invariants:
//! - Inputs larger than the byte cap are rejected before parsing.
//! - The walk is iterative (a `TreeCursor`), so adversarially deep inputs cannot overflow
//!   the native stack.
//! - Exceeding the depth or visit cap returns a typed [`AstError`]; the walk never reports
//!   partial success. Consumers must discard anything they accumulated when `walk` fails.
//! - No I/O, no subprocesses and no unsafe code.
//!
//! [`tree_sitter`] is re-exported so consumers link exactly one Tree-sitter version.
pub use tree_sitter;

use tree_sitter::{Node, Parser, Tree};

/// Default byte cap applied by [`parse`].
pub const MAX_PARSE_BYTES: usize = 1024 * 1024;
/// Default maximum AST depth visited by [`walk`] (root is depth 0).
pub const MAX_AST_DEPTH: usize = 256;
/// Default maximum number of AST nodes visited by [`walk`].
pub const MAX_AST_VISITED: usize = 32768;

/// Grammars compiled into this build. Variants are gated by `lang-*` features.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Lang {
    #[cfg(feature = "lang-rust")]
    Rust,
    #[cfg(feature = "lang-python")]
    Python,
    #[cfg(feature = "lang-js-ts")]
    JavaScript,
    #[cfg(feature = "lang-js-ts")]
    TypeScript,
    #[cfg(feature = "lang-js-ts")]
    Tsx,
    #[cfg(feature = "lang-go")]
    Go,
    #[cfg(feature = "lang-dart")]
    Dart,
    #[cfg(feature = "lang-proto")]
    Proto,
    #[cfg(feature = "lang-html")]
    Html,
    #[cfg(feature = "lang-css")]
    Css,
}

impl Lang {
    /// Every language enabled in this build, in declaration order.
    pub const ALL: &'static [Lang] = &[
        #[cfg(feature = "lang-rust")]
        Lang::Rust,
        #[cfg(feature = "lang-python")]
        Lang::Python,
        #[cfg(feature = "lang-js-ts")]
        Lang::JavaScript,
        #[cfg(feature = "lang-js-ts")]
        Lang::TypeScript,
        #[cfg(feature = "lang-js-ts")]
        Lang::Tsx,
        #[cfg(feature = "lang-go")]
        Lang::Go,
        #[cfg(feature = "lang-dart")]
        Lang::Dart,
        #[cfg(feature = "lang-proto")]
        Lang::Proto,
        #[cfg(feature = "lang-html")]
        Lang::Html,
        #[cfg(feature = "lang-css")]
        Lang::Css,
    ];

    /// Stable lowercase identifier.
    pub fn name(self) -> &'static str {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => "rust",
            #[cfg(feature = "lang-python")]
            Lang::Python => "python",
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => "javascript",
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => "typescript",
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => "tsx",
            #[cfg(feature = "lang-go")]
            Lang::Go => "go",
            #[cfg(feature = "lang-dart")]
            Lang::Dart => "dart",
            #[cfg(feature = "lang-proto")]
            Lang::Proto => "proto",
            #[cfg(feature = "lang-html")]
            Lang::Html => "html",
            #[cfg(feature = "lang-css")]
            Lang::Css => "css",
        }
    }

    /// Map a file extension (without the dot) to an enabled language.
    pub fn from_extension(ext: &str) -> Option<Lang> {
        Self::ALL
            .iter()
            .copied()
            .find(|lang| lang.extensions().contains(&ext))
    }

    /// File extensions (without the dot) handled by this language.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => &["rs"],
            #[cfg(feature = "lang-python")]
            Lang::Python => &["py", "pyi"],
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => &["js", "jsx", "mjs", "cjs"],
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => &["ts", "mts", "cts"],
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => &["tsx"],
            #[cfg(feature = "lang-go")]
            Lang::Go => &["go"],
            #[cfg(feature = "lang-dart")]
            Lang::Dart => &["dart"],
            #[cfg(feature = "lang-proto")]
            Lang::Proto => &["proto"],
            #[cfg(feature = "lang-html")]
            Lang::Html => &["html", "htm", "svg"],
            #[cfg(feature = "lang-css")]
            Lang::Css => &["css"],
        }
    }

    /// The compiled Tree-sitter grammar.
    pub fn language(self) -> tree_sitter::Language {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            #[cfg(feature = "lang-python")]
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            #[cfg(feature = "lang-go")]
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            #[cfg(feature = "lang-dart")]
            Lang::Dart => tree_sitter_dart::LANGUAGE.into(),
            #[cfg(feature = "lang-proto")]
            Lang::Proto => tree_sitter_proto::LANGUAGE.into(),
            #[cfg(feature = "lang-html")]
            Lang::Html => tree_sitter_html::LANGUAGE.into(),
            #[cfg(feature = "lang-css")]
            Lang::Css => tree_sitter_css::LANGUAGE.into(),
        }
    }
}

/// Typed AST failure. Limit variants mean no result is produced, not a partial one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AstError {
    /// Source exceeded the byte cap; parsing was not attempted.
    InputTooLarge { len: usize, max: usize },
    /// The grammar could not be loaded (ABI mismatch).
    Grammar,
    /// Tree-sitter returned no tree.
    ParseFailed,
    /// The walk reached a node deeper than `max`.
    DepthLimit { max: usize },
    /// The walk would visit more than `max` nodes.
    VisitLimit { max: usize },
}

impl std::fmt::Display for AstError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InputTooLarge { len, max } => {
                write!(f, "AST input of {len} bytes exceeds the {max}-byte cap")
            }
            Self::Grammar => f.write_str("Tree-sitter grammar initialization failed"),
            Self::ParseFailed => f.write_str("Tree-sitter parse failed"),
            Self::DepthLimit { max } => write!(f, "AST depth limit of {max} exceeded"),
            Self::VisitLimit { max } => write!(f, "AST visit limit of {max} nodes exceeded"),
        }
    }
}

impl std::error::Error for AstError {}

/// Parse `source` with the default [`MAX_PARSE_BYTES`] cap.
///
/// Syntax errors do not fail the parse; inspect `tree.root_node().has_error()`.
pub fn parse(lang: Lang, source: &[u8]) -> Result<Tree, AstError> {
    parse_with_limit(lang, source, MAX_PARSE_BYTES)
}

/// Parse `source`, rejecting inputs longer than `max_bytes` before touching the parser.
pub fn parse_with_limit(lang: Lang, source: &[u8], max_bytes: usize) -> Result<Tree, AstError> {
    if source.len() > max_bytes {
        return Err(AstError::InputTooLarge {
            len: source.len(),
            max: max_bytes,
        });
    }
    let mut parser = Parser::new();
    parser
        .set_language(&lang.language())
        .map_err(|_| AstError::Grammar)?;
    parser.parse(source, None).ok_or(AstError::ParseFailed)
}

/// Depth and visit caps for [`walk`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WalkLimits {
    pub max_depth: usize,
    pub max_visited: usize,
}

impl WalkLimits {
    /// AgentKit-compatible defaults: [`MAX_AST_DEPTH`] and [`MAX_AST_VISITED`].
    pub const DEFAULT: Self = Self {
        max_depth: MAX_AST_DEPTH,
        max_visited: MAX_AST_VISITED,
    };
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Summary of a completed walk.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WalkStats {
    pub visited: usize,
    pub max_depth: usize,
}

/// Iterative pre-order walk of `root` and its descendants (named and anonymous nodes).
///
/// `visit` receives each node and its depth relative to `root` (root = 0). Before a node is
/// visited the walk checks `visited > max_visited || depth > max_depth` and fails with
/// [`AstError::VisitLimit`] or [`AstError::DepthLimit`]. Visitor errors abort the walk.
/// On any error the caller must discard state accumulated by `visit`.
pub fn walk<'tree, E, F>(
    root: Node<'tree>,
    limits: WalkLimits,
    mut visit: F,
) -> Result<WalkStats, E>
where
    E: From<AstError>,
    F: FnMut(Node<'tree>, usize) -> Result<(), E>,
{
    let mut cursor = root.walk();
    let mut depth = 0usize;
    let mut stats = WalkStats::default();
    loop {
        stats.visited += 1;
        if stats.visited > limits.max_visited {
            return Err(AstError::VisitLimit {
                max: limits.max_visited,
            }
            .into());
        }
        if depth > limits.max_depth {
            return Err(AstError::DepthLimit {
                max: limits.max_depth,
            }
            .into());
        }
        stats.max_depth = stats.max_depth.max(depth);
        visit(cursor.node(), depth)?;

        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(stats);
            }
            depth = depth.saturating_sub(1);
        }
    }
}

/// [`walk`] over the whole tree.
pub fn walk_tree<'tree, E, F>(
    tree: &'tree Tree,
    limits: WalkLimits,
    visit: F,
) -> Result<WalkStats, E>
where
    E: From<AstError>,
    F: FnMut(Node<'tree>, usize) -> Result<(), E>,
{
    walk(tree.root_node(), limits, visit)
}
