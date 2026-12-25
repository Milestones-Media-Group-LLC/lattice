//! Profile-driven declaration, import, catch, branch, and call-target extractors for
//! [`super::generic::GenericFallbackStrategy`].

use super::generic_lexer::count_balanced_params;
use lattice_core::{BlockDelimiterStyle, LanguageProfile, NodeKind};

const KEYWORD_NOISE: &[&str] = &[
    "if",
    "else",
    "for",
    "while",
    "switch",
    "match",
    "case",
    "return",
    "throw",
    "catch",
    "try",
    "new",
    "sizeof",
    "typeof",
    "await",
    "yield",
    "import",
    "from",
    "using",
    "include",
    "require",
    "print",
    "println",
    "printf",
    "assert",
    "len",
    "str",
    "int",
    "float",
    "bool",
    "true",
    "false",
    "null",
    "nil",
    "none",
    "self",
    "this",
    "super",
    "class",
    "struct",
    "enum",
    "interface",
    "trait",
    "func",
    "function",
    "fun",
    "def",
    "fn",
    "pub",
    "public",
    "private",
    "protected",
    "static",
    "final",
    "override",
    "async",
    "const",
    "var",
    "val",
    "let",
    "end",
    "echo",
    "local",
    "then",
    "fi",
    "done",
    "esac",
    "set",
    "export",
    "source",
    "begin",
    "rescue",
    "do",
    "in",
    "foreach",
    "until",
    "unless",
    "elif",
    "elsif",
    "when",
    "guard",
    "defer",
    "errdefer",
    "static_cast",
    "dynamic_cast",
    "reinterpret_cast",
    "const_cast",
    "decltype",
];

const DECL_MODIFIERS: &[&str] = &[
    "pub",
    "public",
    "private",
    "protected",
    "internal",
    "export",
    "default",
    "abstract",
    "sealed",
    "final",
    "open",
    "data",
    "case",
    "static",
    "const",
    "readonly",
    "partial",
    "unsafe",
    "async",
    "extern",
    "inline",
    "virtual",
    "override",
    "typedef",
    "declare",
    "create",
];

const TYPE_KEYWORDS: &[(&str, NodeKind)] = &[
    ("class", NodeKind::Class),
    ("object", NodeKind::Class),
    ("record", NodeKind::Class),
    ("struct", NodeKind::Struct),
    ("table", NodeKind::Struct),
    ("enum", NodeKind::Enum),
    ("interface", NodeKind::Interface),
    ("protocol", NodeKind::Interface),
    ("trait", NodeKind::Trait),
    ("mixin", NodeKind::Trait),
    ("module", NodeKind::Module),
    ("namespace", NodeKind::Module),
];

const DEFAULT_FN_KEYWORDS: &[&str] = &["fn", "fun", "func", "function", "def", "defp", "sub"];

const BRANCH_TOKENS: &[&str] = &[
    "if ", "if(", "elif ", "elsif ", "else if", "for ", "for(", "while ", "while(", "case ",
    "when ", "catch ", "catch(", "except ", "rescue ", "&&", "||", "?",
];

const NON_METHOD_STARTERS: &[&str] = &[
    "if", "else", "for", "foreach", "while", "switch", "catch", "return", "throw", "new", "case",
    "delete", "using", "import", "#",
];

/// Result of inspecting a line for a function/method declaration header.
pub(crate) struct FnHeader {
    pub name: String,
    pub paren_complete: bool,
    pub params: u32,
}

fn valid_ident(raw: &str) -> Option<String> {
    let name: String = raw
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let ok_start = name
        .as_bytes()
        .first()
        .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_');
    (ok_start && !KEYWORD_NOISE.contains(&name.as_str())).then_some(name)
}

fn is_decl_modifier(tok: &str) -> bool {
    let base = tok.split('(').next().unwrap_or(tok).to_ascii_lowercase();
    DECL_MODIFIERS.contains(&base.as_str())
}

fn skip_modifiers(tokens: &[&str]) -> usize {
    tokens.iter().take_while(|&&t| is_decl_modifier(t)).count()
}

pub(crate) fn extract_import_target(
    raw_trimmed: &str,
    profile: &LanguageProfile,
) -> Option<String> {
    let defaults = [
        "import ",
        "use ",
        "using ",
        "require ",
        "#include ",
        "source ",
        "include ",
    ];
    let prefixes: Vec<&str> = if profile.import_prefixes.is_empty() {
        defaults.to_vec()
    } else {
        profile.import_prefixes.iter().map(String::as_str).collect()
    };
    for prefix in prefixes {
        let Some(rest) = raw_trimmed.strip_prefix(prefix) else {
            continue;
        };
        let clean = rest
            .trim()
            .trim_end_matches([';', ')'])
            .trim_matches(['"', '\'', '<', '>']);
        let target = clean.split_whitespace().next().unwrap_or("");
        if !target.is_empty() {
            return Some(target.to_string());
        }
    }
    None
}

pub(crate) fn extract_type_decl(
    code: &str,
    profile: &LanguageProfile,
) -> Option<(NodeKind, String)> {
    let tokens: Vec<&str> = code.split_whitespace().collect();
    let idx = skip_modifiers(&tokens);
    let kw = tokens.get(idx)?.to_ascii_lowercase();
    if code.contains('(') && !matches!(kw.as_str(), "record" | "class" | "table") {
        return None;
    }
    let kind = TYPE_KEYWORDS
        .iter()
        .find_map(|&(k, nk)| (k == kw.as_str()).then_some(nk))?;
    if !profile.type_keywords.is_empty() && !profile.type_keywords.iter().any(|k| k == &kw) {
        return None;
    }
    let name = tokens.get(idx + 1).and_then(|raw| valid_ident(raw))?;
    Some((kind, name))
}

pub(crate) fn extract_fn_decl(code: &str, profile: &LanguageProfile) -> Option<FnHeader> {
    let tokens: Vec<&str> = code.split_whitespace().collect();
    if let Some(hdr) = extract_keyword_fn_decl(&tokens, code, profile) {
        return Some(hdr);
    }
    extract_return_type_fn_decl(&tokens, code, profile)
}

fn extract_keyword_fn_decl(
    tokens: &[&str],
    code: &str,
    profile: &LanguageProfile,
) -> Option<FnHeader> {
    let fn_kws: Vec<&str> = if profile.fn_keywords.is_empty() {
        DEFAULT_FN_KEYWORDS.to_vec()
    } else {
        profile.fn_keywords.iter().map(String::as_str).collect()
    };
    let idx = skip_modifiers(tokens);
    let tok = *tokens.get(idx)?;
    if !fn_kws.contains(&tok) {
        return None;
    }
    let raw_name = tokens.get(idx + 1)?;
    let name = valid_ident(raw_name.split(['<', '(']).next().unwrap_or(raw_name))?;
    let (paren_complete, params) = count_balanced_params(code);
    Some(FnHeader {
        name,
        paren_complete,
        params,
    })
}

fn extract_return_type_fn_decl(
    tokens: &[&str],
    code: &str,
    profile: &LanguageProfile,
) -> Option<FnHeader> {
    if !profile.fn_keywords.is_empty()
        || !code.contains('(')
        || code.starts_with('#')
        || code.contains('=')
    {
        return None;
    }
    let first = tokens.first().copied().unwrap_or("");
    if NON_METHOD_STARTERS.contains(&first) {
        return None;
    }
    if !(code.ends_with('{') || code.ends_with('(') || code.ends_with(',')) {
        return None;
    }
    let before = code.split('(').next().unwrap_or("").trim();
    let parts: Vec<&str> = before.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let tail = parts[parts.len() - 1];
    let raw_cand = tail
        .rsplit("::")
        .next()
        .unwrap_or(tail)
        .trim_start_matches(['*', '&']);
    let name = valid_ident(raw_cand)?;
    let (paren_complete, params) = count_balanced_params(code);
    Some(FnHeader {
        name,
        paren_complete,
        params,
    })
}

pub(crate) fn count_line_branches(code: &str) -> u32 {
    BRANCH_TOKENS
        .iter()
        .filter(|&&tok| code.contains(tok))
        .count() as u32
}

pub(crate) fn is_catch_header(code: &str, profile: &LanguageProfile) -> bool {
    let defaults = ["catch", "except", "rescue"];
    let kws: Vec<&str> = if profile.catch_keywords.is_empty() {
        defaults.to_vec()
    } else {
        profile.catch_keywords.iter().map(String::as_str).collect()
    };
    kws.iter().any(|kw| {
        code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|tok| tok == *kw)
    })
}

fn ident_before_paren(code: &str, paren_idx: usize) -> Option<&str> {
    let bytes = code.as_bytes();
    let mut start = paren_idx;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    let ident = &code[start..paren_idx];
    let ok =
        ident.len() > 1 && !ident.as_bytes()[0].is_ascii_digit() && !KEYWORD_NOISE.contains(&ident);
    ok.then_some(ident)
}

pub(crate) fn extract_call_targets(code: &str, profile: &LanguageProfile) -> Vec<String> {
    let mut out: Vec<String> = code
        .as_bytes()
        .iter()
        .enumerate()
        .filter(|&(idx, &b)| b == b'(' && idx > 0)
        .filter_map(|(idx, _)| ident_before_paren(code, idx).map(str::to_string))
        .collect();
    if BlockDelimiterStyle::try_from(profile.block_style).ok() == Some(BlockDelimiterStyle::ShellFi)
    {
        extract_shell_calls(code, &mut out);
    }
    out
}

fn extract_shell_calls(code: &str, out: &mut Vec<String>) {
    let mut rest = code;
    while let Some(pos) = rest.find("$(") {
        let after = &rest[pos + 2..];
        if !after.starts_with('(') {
            if let Some(cmd) = after.split_whitespace().next().and_then(valid_ident) {
                out.push(cmd);
            }
        }
        rest = after;
    }
    let first = code.split_whitespace().next().unwrap_or("");
    if !code.contains('=') && !first.starts_with(['[', '$']) {
        if let Some(cmd) = valid_ident(first) {
            out.push(cmd);
        }
    }
}
