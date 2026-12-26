//! Declarative lexical, declaration, import, and error-idiom pattern tables for [`super::ridges`].

pub(crate) const OP_PATTERNS: &[&str] = &[
    "<?php",
    "<!doctype",
    "<?xml",
    "@import",
    "@override",
    "@div",
    "[]const",
    "#include",
    "#ifndef",
    "#define",
    "$this",
    "$((",
    "===",
    "!==",
    "->",
    "=>",
    "::",
    ":=",
    "?.",
    "?:",
    "??",
    "~/",
    "<-",
    "#[",
    "#{",
    "[[",
    "]]",
    "$(",
    ".{",
    "<<",
    "</",
    "/>",
    "<?",
    "<!",
    "&&",
    "!=",
    "//",
    "**",
    "--",
];

pub(crate) const EXTRA_OP_NEEDLES: &[(&str, &str, f32)] = &[
    ("px;", "px", 1.5),
    ("px ", "px", 1.5),
    ("rem;", "rem", 1.5),
    ("rem ", "rem", 1.5),
];

pub(crate) const EXTRA_LEX_NEEDLES: &[(&str, &str, f32)] = &[
    ("<context>", "<context>", 2.0),
    ("<message>", "<message>", 2.0),
    ("<html", "<html", 2.0),
    ("<svg", "<svg", 2.0),
];

pub(crate) const PREPROC_PREFIXES: &[&str] =
    &["#include", "#ifndef", "#define", "#pragma", "#endif"];
pub(crate) const INDENT_STARTERS: &[&str] = &["def ", "class ", "if ", "for ", "except"];

pub(crate) const DECL_PREFIX_RULES: &[(&str, &str, f32, bool)] = &[
    ("pub fn ", "decl_fn", 1.5, true),
    ("fn ", "decl_fn", 1.5, true),
    ("pub ", "vis_pub", 1.0, false),
    ("public ", "vis_public", 1.0, false),
    ("export ", "vis_export", 1.2, false),
    ("func ", "decl_func", 1.5, true),
    ("fun ", "decl_fun", 1.8, true),
    ("function ", "decl_function", 1.5, true),
];

pub(crate) const DECL_CONTAINS_RULES: &[(&str, &str, f32, bool)] = &[
    (" fun ", "decl_fun", 1.8, true),
    (" function ", "decl_function", 1.5, true),
    (") -> ", "ret_arrow", 1.4, false),
    ("): ", "ret_colon", 1.4, false),
];

pub(crate) const IMPORT_PREFIX_RULES: &[(&str, &str, f32)] = &[
    ("use ", "imp_use", 1.4),
    ("using ", "imp_using", 1.6),
    ("require ", "imp_require", 1.6),
    ("require_relative ", "imp_require", 1.6),
    ("source ", "imp_source", 1.6),
    ("import ", "imp_import", 1.0),
];

pub(crate) const IDIOM_CONTAINS_RULES: &[(&str, &str, f32, bool)] = &[
    ("java.", "imp_java", 2.0, false),
    ("package:", "imp_dart_pkg", 2.0, false),
    ("dart:", "imp_dart_pkg", 2.0, false),
    ("@import(", "imp_zig", 2.0, false),
    ("except ", "err_except", 2.0, true),
    ("except:", "err_except", 2.0, true),
    ("rescue", "err_rescue", 2.0, true),
    ("catch", "err_catch", 1.3, true),
    ("} catch {", "err_do_catch", 1.5, false),
    ("err != nil", "err_go_nil", 2.0, true),
    ("Result<", "err_result", 1.5, true),
    ("Option<", "err_result", 1.5, true),
    ("println!(", "macro_bang", 1.5, false),
    ("format!(", "macro_bang", 1.5, false),
    ("vec![", "macro_bang", 1.5, false),
];
