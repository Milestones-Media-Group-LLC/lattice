//! Single-pass `O(N)` ridge feature extractor (`R0` Boundary/Prior through `R5` Import & Error
//! Idioms) operating over string-sanitized source text via declarative pattern tables.

use super::ridge_tables::{
    DECL_CONTAINS_RULES, DECL_PREFIX_RULES, EXTRA_LEX_NEEDLES, EXTRA_OP_NEEDLES,
    IDIOM_CONTAINS_RULES, IMPORT_PREFIX_RULES, INDENT_STARTERS, OP_PATTERNS, PREPROC_PREFIXES,
};
use lattice_core::RidgeKind;
use std::collections::BTreeMap;
use std::path::Path;

/// One normalized signal ridge extracted from an input snippet/file.
#[derive(Debug, Clone, Default)]
pub struct ExtractedRidge {
    pub kind: i32,
    pub weights: BTreeMap<String, f32>,
    pub observability: f32,
}

/// Complete 6-ridge observation matrix extracted from `(rel_path, source)`.
#[derive(Debug, Clone, Default)]
pub struct InputRidges {
    pub extension: Option<String>,
    pub filename: Option<String>,
    pub shebang: Option<String>,
    pub ridges: Vec<ExtractedRidge>,
}

fn bump(map: &mut BTreeMap<String, f32>, key: &str, amount: f32) {
    *map.entry(key.to_string()).or_insert(0.0) += amount;
}

fn parse_shebang(source: &str) -> Option<String> {
    let rest = source.lines().next()?.trim().strip_prefix("#!")?.trim();
    let mut parts = rest.split_whitespace();
    let cmd = parts.next()?;
    let bin = cmd.rsplit('/').next().unwrap_or(cmd);
    let interp = if bin == "env" {
        parts.find(|p| !p.starts_with('-')).unwrap_or("")
    } else {
        bin
    };
    let clean = interp.trim().to_ascii_lowercase();
    (!clean.is_empty()).then_some(clean)
}

fn parse_syntax_anchor(source: &str) -> Option<String> {
    let head = source.get(..source.len().min(512)).unwrap_or(source);
    let dart_anchors = [
        "import 'package:",
        "import \"package:",
        "import 'dart:",
        "import \"dart:",
    ];
    if dart_anchors.iter().any(|a| head.contains(a)) {
        return Some("dart".to_string());
    }
    if head.contains("<?php") {
        return Some("php".to_string());
    }
    None
}

fn parse_shebang_or_anchor(source: &str) -> Option<String> {
    parse_shebang(source).or_else(|| parse_syntax_anchor(source))
}

fn strip_strings_preserve_lines(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let (mut i, mut quote) = (0usize, None::<u8>);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'\n' {
                out.push('\n');
                if q != b'`' {
                    quote = None;
                }
            } else if b == q {
                quote = None;
                out.push(' ');
            }
            i += 1;
            continue;
        }
        if matches!(b, b'"' | b'`') {
            quote = Some(b);
            out.push(' ');
        } else {
            out.push(b as char);
        }
        i += 1;
    }
    out
}

fn normalize_ridge(kind: RidgeKind, raw: BTreeMap<String, f32>, scale: f32) -> ExtractedRidge {
    let mass: f32 = raw.values().map(|v| v.abs()).sum();
    if mass <= 1e-6 {
        return ExtractedRidge {
            kind: kind as i32,
            weights: BTreeMap::new(),
            observability: 0.0,
        };
    }
    let norm = raw.values().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
    ExtractedRidge {
        kind: kind as i32,
        weights: raw.into_iter().map(|(k, v)| (k, v / norm)).collect(),
        observability: (mass / scale).clamp(0.0, 1.0),
    }
}

fn collect_op_signals(
    lower: &str,
    lex: &mut BTreeMap<String, f32>,
    ops: &mut BTreeMap<String, f32>,
) {
    for pat in OP_PATTERNS {
        let cnt = lower.matches(pat).count();
        if cnt == 0 {
            continue;
        }
        let w = (1.0 + cnt as f32).ln();
        bump(ops, pat, w);
        if matches!(*pat, "<?php" | "<!doctype" | "<?xml" | "@import" | "$this") {
            bump(lex, pat, w * 2.0);
        }
    }
    for &(needle, key, w) in EXTRA_OP_NEEDLES {
        if lower.contains(needle) {
            bump(ops, key, w);
        }
    }
}

fn collect_lexical_and_ops(
    sanitized: &str,
    lex: &mut BTreeMap<String, f32>,
    ops: &mut BTreeMap<String, f32>,
) {
    let lower = sanitized.to_ascii_lowercase();
    collect_op_signals(&lower, lex, ops);
    for tok in
        lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '@'))
    {
        if (2..=24).contains(&tok.len()) {
            bump(lex, tok, 1.0);
        }
    }
    for v in lex.values_mut() {
        *v = (1.0 + *v).ln();
    }
    for &(needle, key, w) in EXTRA_LEX_NEEDLES {
        if lower.contains(needle) {
            bump(lex, key, w);
        }
    }
}

#[derive(Default)]
struct LineStats {
    code_lines: u32,
    semi_lines: u32,
    brace_lines: u32,
    indent_colon_lines: u32,
    end_lines: u32,
    fi_lines: u32,
    c_comments: u32,
    hash_comments: u32,
    preproc_hash: u32,
    xml_lines: u32,
    css_prop_lines: u32,
    php_sigils: u32,
    colon_type_hits: u32,
    fn_decls: u32,
    err_idioms: u32,
}

fn scan_line(
    trimmed: &str,
    st: &mut LineStats,
    decl: &mut BTreeMap<String, f32>,
    idiom: &mut BTreeMap<String, f32>,
) {
    if trimmed.is_empty() {
        return;
    }
    if trimmed.starts_with("//") || trimmed.starts_with("/*") {
        st.c_comments += 1;
        return;
    }
    if PREPROC_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
        record_preproc(trimmed, st, idiom);
        return;
    }
    if trimmed.starts_with('#') && !trimmed.starts_with("#[") {
        st.hash_comments += 1;
        return;
    }
    record_code_shape(trimmed, st);
    record_decl_rules(trimmed, st, decl);
    record_param_shape(trimmed, st, decl);
    record_idiom_rules(trimmed, st, idiom);
}

fn record_preproc(trimmed: &str, st: &mut LineStats, idiom: &mut BTreeMap<String, f32>) {
    st.preproc_hash += 1;
    if !trimmed.starts_with("#include") {
        return;
    }
    bump(idiom, "imp_include", 1.5);
    if trimmed.contains(".h>") || trimmed.contains("stddef") || trimmed.contains("stdint") {
        bump(idiom, "imp_include_c", 1.5);
    }
}

fn is_css_prop_line(trimmed: &str) -> bool {
    trimmed.ends_with(';')
        && trimmed.contains(':')
        && !trimmed.contains('(')
        && !trimmed.contains('?')
        && !trimmed.starts_with("case ")
        && !trimmed.starts_with("default:")
}

fn record_code_shape(trimmed: &str, st: &mut LineStats) {
    st.code_lines += 1;
    st.semi_lines += u32::from(trimmed.ends_with(';'));
    st.brace_lines += u32::from(trimmed.contains('{') || trimmed.contains('}'));
    let is_indent =
        trimmed.ends_with(':') && INDENT_STARTERS.iter().any(|p| trimmed.starts_with(p));
    st.indent_colon_lines += u32::from(is_indent);
    st.end_lines += u32::from(trimmed == "end" || trimmed.ends_with(" end"));
    st.fi_lines += u32::from(matches!(trimmed, "fi" | "done" | "esac"));
    st.xml_lines += u32::from(trimmed.starts_with('<') && trimmed.ends_with('>'));
    st.php_sigils += u32::from(trimmed.contains('$'));
    st.css_prop_lines += u32::from(is_css_prop_line(trimmed));
}

fn record_decl_rules(trimmed: &str, st: &mut LineStats, decl: &mut BTreeMap<String, f32>) {
    for &(prefix, key, w, is_fn) in DECL_PREFIX_RULES {
        if trimmed.starts_with(prefix) {
            st.fn_decls += u32::from(is_fn);
            bump(decl, key, w);
        }
    }
    for &(needle, key, w, is_fn) in DECL_CONTAINS_RULES {
        if trimmed.contains(needle) {
            st.fn_decls += u32::from(is_fn);
            bump(decl, key, w);
        }
    }
    if trimmed.starts_with("def ") {
        st.fn_decls += 1;
        let key = if trimmed.ends_with(':') {
            "decl_def_colon"
        } else {
            "decl_def_end"
        };
        bump(decl, key, 1.8);
    }
    if trimmed.starts_with("type ") && trimmed.contains(" struct ") {
        bump(decl, "type_struct", 1.8);
    }
}

fn record_param_shape(trimmed: &str, st: &mut LineStats, decl: &mut BTreeMap<String, f32>) {
    let (Some(o), Some(c)) = (trimmed.find('('), trimmed.find(')')) else {
        return;
    };
    if c <= o + 2 {
        return;
    }
    let inner = &trimmed[o + 1..c];
    if inner.contains(": ") {
        st.colon_type_hits += 1;
        bump(decl, "param_colon", 1.2);
    } else if trimmed.starts_with("func ") && inner.contains(' ') {
        bump(decl, "param_name_type", 1.5);
    } else if is_c_method_header(trimmed, inner) {
        st.fn_decls += 1;
        bump(decl, "param_type_name", 1.0);
        bump(decl, "decl_c_method", 1.0);
    }
}

fn is_c_method_header(trimmed: &str, inner: &str) -> bool {
    let ctrl = ["if", "for", "while", "switch", "catch"];
    trimmed.ends_with('{')
        && !ctrl.iter().any(|k| trimmed.starts_with(k))
        && inner.split_whitespace().count() >= 2
}

fn record_idiom_rules(trimmed: &str, st: &mut LineStats, idiom: &mut BTreeMap<String, f32>) {
    for &(prefix, key, w) in IMPORT_PREFIX_RULES {
        if trimmed.starts_with(prefix) {
            bump(idiom, key, w);
        }
    }
    if trimmed.starts_with("from ") && trimmed.contains(" import ") {
        bump(idiom, "imp_from_import", 1.6);
    }
    for &(needle, key, w, is_err) in IDIOM_CONTAINS_RULES {
        if trimmed.contains(needle) {
            st.err_idioms += u32::from(is_err);
            bump(idiom, key, w);
        }
    }
}

fn finalize_geometry(st: &LineStats) -> BTreeMap<String, f32> {
    let mut geom = BTreeMap::new();
    let semi_ratio = st.semi_lines as f32 / st.code_lines.max(1) as f32;
    let flags: [(bool, &str, f32); 13] = [
        (st.code_lines >= 3 && semi_ratio >= 0.35, "semi_high", 1.0),
        (st.code_lines >= 3 && semi_ratio < 0.35, "semi_low", 1.0),
        (st.brace_lines >= 2, "braces", 1.0),
        (
            st.indent_colon_lines >= 1 && st.brace_lines == 0,
            "indent_colon",
            1.5,
        ),
        (st.end_lines >= 1 && st.brace_lines <= 1, "keyword_end", 1.6),
        (st.fi_lines >= 1, "shell_fi", 1.8),
        (st.c_comments > 0, "c_comment", 0.8),
        (st.hash_comments > 0, "hash_comment", 1.0),
        (st.preproc_hash > 0, "preproc_hash", 1.4),
        (st.xml_lines >= 2, "xml_tags", 2.0),
        (st.css_prop_lines >= 2 && st.fn_decls == 0, "css_props", 2.0),
        (st.php_sigils >= 2, "php_sigil", 1.6),
        (st.colon_type_hits >= 1, "colon_type", 1.0),
    ];
    for (cond, key, w) in flags {
        if cond {
            bump(&mut geom, key, w);
        }
    }
    geom
}

/// Extract all 6 normalized signal ridges (`R0` boundary metadata + `R1..R5` vectors) from input.
pub fn extract_input_ridges(rel_path: Option<&str>, source: &str) -> InputRidges {
    let (extension, filename) = rel_path
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let path = Path::new(p);
            (
                path.extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase),
                path.file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string),
            )
        })
        .unwrap_or((None, None));
    let sanitized = strip_strings_preserve_lines(source);
    let (mut lex, mut ops, mut decl, mut idiom) = (
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let mut st = LineStats::default();
    collect_lexical_and_ops(&sanitized, &mut lex, &mut ops);
    for line in sanitized.lines() {
        scan_line(line.trim(), &mut st, &mut decl, &mut idiom);
    }
    if st.fn_decls == 0 && (st.css_prop_lines >= 2 || st.xml_lines >= 2) {
        bump(&mut decl, "no_fn_decls", 1.2);
    }
    if st.err_idioms == 0 && st.code_lines >= 6 {
        bump(&mut idiom, "no_err_idioms", 0.5);
    }
    InputRidges {
        extension,
        filename,
        shebang: parse_shebang_or_anchor(source),
        ridges: vec![
            normalize_ridge(RidgeKind::LexicalKeywords, lex, 6.0),
            normalize_ridge(RidgeKind::OperatorBigrams, ops, 2.5),
            normalize_ridge(RidgeKind::StructuralGeometry, finalize_geometry(&st), 2.0),
            normalize_ridge(RidgeKind::DeclarationSyntax, decl, 2.0),
            normalize_ridge(RidgeKind::ImportErrorIdioms, idiom, 1.5),
        ],
    }
}
