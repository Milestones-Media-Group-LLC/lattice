//! Canonical conservative unknown-edge marker detection shared across all adapters.
//!
//! Detecting dynamic/reflective/macro constructs once inside `lattice-extract` ensures every
//! downstream consumer receives the same fail-closed uncertainty markers without duplicating
//! per-language marker tables.

use lattice_core::AnalysisBuilder;

const RUST_MARKERS: &[(&str, &str)] = &[
    ("macro_rules!", "macro_definition"),
    ("include!", "dynamic_include"),
    ("include_str!", "dynamic_include"),
    ("transmute", "unsafe_transmute"),
    ("extern \"", "ffi_boundary"),
    ("dyn Any", "dynamic_dispatch"),
    ("#[proc_macro", "proc_macro"),
];

const DART_MARKERS: &[(&str, &str)] = &[
    ("dart:mirrors", "reflection"),
    ("reflect(", "reflection"),
    ("noSuchMethod", "dynamic_dispatch"),
    ("Function.apply", "dynamic_dispatch"),
    ("eval(", "dynamic_eval"),
];

const PROTO_MARKERS: &[(&str, &str)] = &[
    ("google.protobuf.Any", "dynamic_any"),
    ("extensions ", "proto_extension"),
    ("extend ", "proto_extension"),
    ("option (", "custom_option"),
];

const GO_MARKERS: &[(&str, &str)] = &[
    ("reflect.", "reflection"),
    ("plugin.Open", "dynamic_plugin"),
    ("//go:generate", "code_generation"),
];

const PYTHON_MARKERS: &[(&str, &str)] = &[
    ("importlib", "dynamic_import"),
    ("__import__(", "dynamic_import"),
    ("exec(", "dynamic_eval"),
    ("eval(", "dynamic_eval"),
    ("getattr(", "reflection"),
];

const JS_TS_MARKERS: &[(&str, &str)] = &[
    ("eval(", "dynamic_eval"),
    ("new Function(", "dynamic_eval"),
    ("import(", "dynamic_import"),
    ("require(", "dynamic_require"),
];

fn rust_glob_use_target(line: &str) -> Option<&str> {
    let after_use = line
        .strip_prefix("use ")
        .or_else(|| line.split_once(" use ").map(|(_, rest)| rest))?;
    after_use
        .contains('*')
        .then(|| after_use.trim_end_matches(';').trim())
}

fn markers_for_language(lang: &str) -> &'static [(&'static str, &'static str)] {
    match lang {
        "rust" => RUST_MARKERS,
        "dart" => DART_MARKERS,
        "protobuf" | "proto" => PROTO_MARKERS,
        "go" => GO_MARKERS,
        "python" => PYTHON_MARKERS,
        "typescript" | "tsx" | "javascript" | "ts" | "js" => JS_TS_MARKERS,
        _ => &[],
    }
}

fn scan_language_specials(lang: &str, line: &str, line_no: u32, out: &mut AnalysisBuilder) {
    if lang == "rust" {
        if let Some(target) = rust_glob_use_target(line) {
            out.add_unknown_edge("glob_import", target, line_no);
        }
        return;
    }
    if lang == "dart" {
        for directive in ["import ", "export ", "part "] {
            if let Some(rest) = line.strip_prefix(directive) {
                if rest.contains("dart:mirrors") || line.contains(" if (") {
                    out.add_unknown_edge("dynamic_import", line, line_no);
                }
            }
        }
    }
}

/// Scans `source` for conservative language-specific unknown/dynamic edge markers and records
/// them into `out`.
pub fn scan_unknown_edges(lang: &str, source: &str, out: &mut AnalysisBuilder) {
    let markers = markers_for_language(lang);
    if markers.is_empty() && !matches!(lang, "rust" | "dart") {
        return;
    }
    for (idx, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || (line.starts_with("//") && !line.starts_with("//go:generate")) {
            continue;
        }
        let line_no = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        scan_language_specials(lang, line, line_no, out);
        for &(needle, kind) in markers {
            if line.contains(needle) {
                out.add_unknown_edge(kind, line, line_no);
            }
        }
    }
}
