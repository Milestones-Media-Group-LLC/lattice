//! Lexical line helpers shared by [`super::generic::GenericFallbackStrategy`].

use lattice_core::NodeKind;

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
    ("module", NodeKind::Module),
    ("namespace", NodeKind::Module),
    ("package", NodeKind::Module),
];

const FN_KEYWORDS: &[&str] = &["fn", "fun", "func", "function", "def", "defp", "sub"];

const BRANCH_TOKENS: &[&str] = &[
    "if ", "if(", "elif ", "else if", "for ", "for(", "while ", "while(", "case ", "when ",
    "catch ", "catch(", "except ", "&&", "||", "?",
];

pub(crate) fn is_comment_or_block(trimmed: &str, in_block: &mut bool) -> bool {
    if *in_block {
        if trimmed.contains("*/") {
            *in_block = false;
        }
        return true;
    }
    if trimmed.starts_with("/*") {
        if !trimmed.contains("*/") {
            *in_block = true;
        }
        return true;
    }
    trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("--")
        || trimmed.starts_with("<!--")
}

pub(crate) fn has_banner_divider(line: &str) -> bool {
    let mut run = 0usize;
    let mut prev: Option<char> = None;
    for ch in line.chars() {
        let div = matches!(ch, '=' | '-' | '#' | '~' | '*');
        if div && Some(ch) == prev {
            run += 1;
            if run >= 8 {
                return true;
            }
        } else if div {
            prev = Some(ch);
            run = 1;
        } else {
            prev = None;
            run = 0;
        }
    }
    false
}

pub(crate) fn is_empty_catch_line(trimmed: &str) -> bool {
    (trimmed.contains("catch") || trimmed.contains("rescue"))
        && (trimmed.contains("{}") || trimmed.contains("{ }"))
}

pub(crate) fn extract_import_target(trimmed: &str) -> Option<String> {
    for prefix in [
        "import ",
        "using ",
        "require ",
        "require(",
        "#include ",
        "source ",
        "include ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let clean = rest
                .trim()
                .trim_end_matches(';')
                .trim_end_matches(')')
                .trim_matches(['"', '\'', '<', '>']);
            let target = clean.split_whitespace().next().unwrap_or("");
            if !target.is_empty() {
                return Some(target.to_string());
            }
        }
    }
    None
}

fn valid_ident(raw: &str) -> Option<String> {
    let name: String = raw
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty() && !KEYWORD_NOISE.contains(&name.as_str())).then_some(name)
}

pub(crate) fn extract_type_decl(trimmed: &str) -> Option<(NodeKind, String)> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        let Some(&(_, kind)) = TYPE_KEYWORDS.iter().find(|&&(kw, _)| kw == tok) else {
            continue;
        };
        if let Some(name) = tokens.get(idx + 1).and_then(|raw| valid_ident(raw)) {
            return Some((kind, name));
        }
    }
    None
}

pub(crate) fn extract_fn_decl(trimmed: &str) -> Option<(String, u32)> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, &tok) in tokens.iter().enumerate() {
        if FN_KEYWORDS.contains(&tok) {
            if let Some(name) = tokens.get(idx + 1).and_then(|raw| valid_ident(raw)) {
                return Some((name, count_inline_params(trimmed)));
            }
        }
    }
    if !(trimmed.ends_with('{') && trimmed.contains('(') && trimmed.contains(')')) {
        return None;
    }
    let before = trimmed.split('(').next().unwrap_or("").trim();
    let parts: Vec<&str> = before.split_whitespace().collect();
    let candidate = (parts.len() >= 2)
        .then(|| valid_ident(parts[parts.len() - 1]))
        .flatten()?;
    Some((candidate, count_inline_params(trimmed)))
}

fn count_inline_params(line: &str) -> u32 {
    let Some(open) = line.find('(') else {
        return 0;
    };
    let rest = &line[open + 1..];
    let Some(close) = rest.find(')') else {
        return 0;
    };
    let inside = rest[..close].trim();
    if inside.is_empty() {
        return 0;
    }
    let n = inside
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && !matches!(*p, "self" | "&self" | "&mut self"))
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub(crate) fn count_line_branches(trimmed: &str) -> u32 {
    BRANCH_TOKENS
        .iter()
        .filter(|&&tok| trimmed.contains(tok))
        .count() as u32
}

pub(crate) fn extract_call_targets(trimmed: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = trimmed.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b'(' || idx == 0 {
            continue;
        }
        let mut start = idx;
        while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            start -= 1;
        }
        let ident = &trimmed[start..idx];
        if ident.len() > 1
            && !ident.as_bytes()[0].is_ascii_digit()
            && !KEYWORD_NOISE.contains(&ident)
        {
            out.push(ident.to_string());
        }
    }
    out
}
