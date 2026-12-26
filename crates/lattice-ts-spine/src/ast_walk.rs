//! Grammar-agnostic bounded Tree-sitter parsing and iterative AST walking.

use tree_sitter::{Language, Node, Parser, Tree};

/// Default byte cap applied by [`parse_with_grammar`].
pub const MAX_PARSE_BYTES: usize = 1024 * 1024;
/// Default maximum AST depth visited by [`walk`] (root is depth 0).
pub const MAX_AST_DEPTH: usize = 256;
/// Default maximum number of AST nodes visited by [`walk`].
pub const MAX_AST_VISITED: usize = 32768;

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

/// Parse `source` with `grammar` using the default [`MAX_PARSE_BYTES`] cap.
pub fn parse_with_grammar(grammar: &Language, source: &[u8]) -> Result<Tree, AstError> {
    parse_with_grammar_limit(grammar, source, MAX_PARSE_BYTES)
}

/// Parse `source` with `grammar`, rejecting inputs longer than `max_bytes` before parsing.
pub fn parse_with_grammar_limit(
    grammar: &Language,
    source: &[u8],
    max_bytes: usize,
) -> Result<Tree, AstError> {
    if source.len() > max_bytes {
        return Err(AstError::InputTooLarge {
            len: source.len(),
            max: max_bytes,
        });
    }
    let mut parser = Parser::new();
    parser
        .set_language(grammar)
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
