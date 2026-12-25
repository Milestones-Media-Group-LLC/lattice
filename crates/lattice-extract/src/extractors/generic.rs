//! Tier 3 Generic Polyglot Fallback Strategy built on the exact same [`SyntaxStrategy`]
//! and [`AnalysisSpine`] contract as every built-in AST and plugin adapter.

use super::generic_lexer::{
    count_line_branches, extract_call_targets, extract_fn_decl, extract_import_target,
    extract_type_decl, has_banner_divider, is_comment_or_block, is_empty_catch_line,
};
use anyhow::Result;
use lattice_core::{
    AdapterCapability, AdapterManifest, AdapterRuntime, AnalysisBuilder, CallableMetrics, EdgeKind,
    FileComplexityMetrics, NodeKind, SpineInput, SymbolSpec, SyntaxStrategy,
    ADAPTER_MANIFEST_SCHEMA_VERSION,
};
use std::path::Path;

/// Curated polyglot source extensions handled out of the box by [`GenericFallbackStrategy`].
pub const GENERIC_FALLBACK_EXTENSIONS: &[(&str, &str)] = &[
    ("c", "c"),
    ("h", "c"),
    ("cc", "cpp"),
    ("cpp", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("java", "java"),
    ("kt", "kotlin"),
    ("kts", "kotlin"),
    ("cs", "csharp"),
    ("rb", "ruby"),
    ("swift", "swift"),
    ("zig", "zig"),
    ("sql", "sql"),
    ("sh", "shell"),
    ("bash", "shell"),
    ("zsh", "shell"),
    ("hcl", "hcl"),
    ("tf", "hcl"),
    ("scala", "scala"),
    ("php", "php"),
    ("lua", "lua"),
    ("ex", "elixir"),
    ("exs", "elixir"),
    ("graphql", "graphql"),
    ("gql", "graphql"),
    ("nix", "nix"),
    ("toml", "toml"),
    ("xml", "xml"),
];

/// Look up canonical fallback language label by extension (without leading dot).
pub fn fallback_language_for_ext(ext: &str) -> Option<&'static str> {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    GENERIC_FALLBACK_EXTENSIONS
        .iter()
        .find_map(|&(e, lang)| (e == lower).then_some(lang))
}

/// Look up canonical fallback language label from a language name or alias.
pub fn fallback_language_for_name(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    if lower == "generic" {
        return Some("generic");
    }
    fallback_language_for_ext(&lower).or_else(|| {
        GENERIC_FALLBACK_EXTENSIONS
            .iter()
            .find_map(|&(_, lang)| (lang == lower).then_some(lang))
    })
}

/// Strategy implementing Tier 3 lexical/brace/indentation fallback extraction and complexity.
#[derive(Debug, Clone)]
pub struct GenericFallbackStrategy {
    extensions: Vec<String>,
    catch_all: bool,
    priority: u32,
}

impl GenericFallbackStrategy {
    pub const ID: &'static str = "extractor.generic.fallback";
    pub const VERSION: &'static str = "0.1.0";
    pub const DEFAULT_PRIORITY: u32 = 900;

    pub fn default_polyglot() -> Self {
        Self {
            extensions: GENERIC_FALLBACK_EXTENSIONS
                .iter()
                .map(|&(ext, _)| ext.to_string())
                .collect(),
            catch_all: false,
            priority: Self::DEFAULT_PRIORITY,
        }
    }

    pub fn catch_all() -> Self {
        Self {
            extensions: Vec::new(),
            catch_all: true,
            priority: Self::DEFAULT_PRIORITY,
        }
    }

    pub fn with_extensions(extensions: Vec<String>, priority: u32) -> Self {
        let catch_all = extensions.is_empty();
        Self {
            extensions,
            catch_all,
            priority,
        }
    }
}

impl Default for GenericFallbackStrategy {
    fn default() -> Self {
        Self::default_polyglot()
    }
}

impl SyntaxStrategy for GenericFallbackStrategy {
    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
            id: Self::ID.to_string(),
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            runtime: AdapterRuntime::GenericFallback as i32,
            priority: self.priority,
            capabilities: vec![
                AdapterCapability::Graph as i32,
                AdapterCapability::Complexity as i32,
            ],
            extensions: self.extensions.clone(),
            languages: vec!["generic".to_string()],
            command: String::new(),
            args: Vec::new(),
            pass_env: Vec::new(),
            timeout_ms: 0,
            max_output_bytes: 0,
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        if self.catch_all {
            return true;
        }
        let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
            return false;
        };
        self.extensions
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext))
    }

    fn analyze_into(
        &self,
        input: &SpineInput<'_>,
        out: &mut AnalysisBuilder,
        requested: &[AdapterCapability],
    ) -> Result<()> {
        let lang = Path::new(&input.rel_path)
            .extension()
            .and_then(|s| s.to_str())
            .and_then(fallback_language_for_ext)
            .unwrap_or("generic");
        out.set_language(lang);
        let want_graph = requested.is_empty() || requested.contains(&AdapterCapability::Graph);
        let mut scanner = FallbackScanner::new(lang, &input.file_id, want_graph);
        let metrics = scanner.run(input.source, out);
        if requested.contains(&AdapterCapability::Complexity) {
            out.complexity = Some(metrics);
        }
        Ok(())
    }
}

struct ActiveCallable {
    line: u32,
    params: u32,
    start_brace: i32,
    start_indent: usize,
    uses_braces: bool,
    end_line: u32,
    body_nonblank_lines: u32,
    branch_complexity: u32,
    max_control_nesting: u32,
    call_count: u32,
    owner_id: String,
}

impl ActiveCallable {
    fn into_metrics(self) -> CallableMetrics {
        CallableMetrics {
            line: self.line,
            span_lines: self.end_line.saturating_sub(self.line) + 1,
            params: self.params,
            body_nonblank_lines: self.body_nonblank_lines,
            stmt_count: self.body_nonblank_lines,
            branch_complexity: self.branch_complexity,
            max_control_nesting: self.max_control_nesting,
            call_count: self.call_count,
            is_concrete: self.body_nonblank_lines > 0,
            in_trait_or_interface: false,
            in_test: false,
        }
    }
}

struct FallbackScanner<'a> {
    lang: &'a str,
    file_id: &'a str,
    want_graph: bool,
    blank_lines: u32,
    comment_lines: u32,
    imports_count: u32,
    banner_lines: Vec<u32>,
    empty_catch_lines: Vec<u32>,
    callables: Vec<CallableMetrics>,
    active: Option<ActiveCallable>,
    brace_depth: i32,
    max_depth: u32,
    in_block_comment: bool,
}

impl<'a> FallbackScanner<'a> {
    fn new(lang: &'a str, file_id: &'a str, want_graph: bool) -> Self {
        Self {
            lang,
            file_id,
            want_graph,
            blank_lines: 0,
            comment_lines: 0,
            imports_count: 0,
            banner_lines: Vec::new(),
            empty_catch_lines: Vec::new(),
            callables: Vec::new(),
            active: None,
            brace_depth: 0,
            max_depth: 0,
            in_block_comment: false,
        }
    }

    fn maybe_close_active(&mut self, line_no: u32, indent: usize) {
        let Some(cur) = self.active.as_ref() else {
            return;
        };
        let ended_indent = !cur.uses_braces && indent <= cur.start_indent && line_no > cur.line;
        let ended_brace =
            cur.uses_braces && self.brace_depth <= cur.start_brace && line_no > cur.line;
        if ended_indent || ended_brace {
            if let Some(done) = self.active.take() {
                self.callables.push(done.into_metrics());
            }
        }
    }

    fn start_callable(
        &mut self,
        name: String,
        params: u32,
        meta: (u32, usize, bool),
        out: &mut AnalysisBuilder,
    ) {
        let (line_no, indent, uses_braces) = meta;
        if let Some(done) = self.active.take() {
            self.callables.push(done.into_metrics());
        }
        let owner_id = if self.want_graph {
            out.add_symbol(
                self.file_id,
                SymbolSpec {
                    scope: None,
                    name,
                    kind: NodeKind::Function,
                    line: line_no as usize,
                    end_line: None,
                    signature: None,
                },
            )
        } else {
            self.file_id.to_string()
        };
        self.active = Some(ActiveCallable {
            line: line_no,
            params,
            start_brace: self.brace_depth,
            start_indent: indent,
            uses_braces,
            end_line: line_no,
            body_nonblank_lines: 0,
            branch_complexity: 1,
            max_control_nesting: 0,
            call_count: 0,
            owner_id,
        });
    }

    fn handle_code_line(
        &mut self,
        trimmed: &str,
        line_no: u32,
        indent: usize,
        out: &mut AnalysisBuilder,
    ) {
        let open_b = trimmed.bytes().filter(|&b| b == b'{').count() as i32;
        let close_b = trimmed.bytes().filter(|&b| b == b'}').count() as i32;

        if let Some((kind, name)) = extract_type_decl(trimmed) {
            if self.want_graph {
                let _ = out.add_symbol(
                    self.file_id,
                    SymbolSpec {
                        scope: None,
                        name,
                        kind,
                        line: line_no as usize,
                        end_line: None,
                        signature: None,
                    },
                );
            }
        } else if let Some((name, params)) = extract_fn_decl(trimmed) {
            let uses_braces = open_b > 0 || trimmed.ends_with('{');
            self.start_callable(name, params, (line_no, indent, uses_braces), out);
        } else {
            self.record_body_or_calls(trimmed, line_no, out);
        }
        self.brace_depth = (self.brace_depth + open_b - close_b).max(0);
        self.max_depth = self.max_depth.max(self.brace_depth as u32);
    }

    fn record_body_or_calls(&mut self, trimmed: &str, line_no: u32, out: &mut AnalysisBuilder) {
        let calls = extract_call_targets(trimmed);
        if let Some(cur) = self.active.as_mut() {
            cur.end_line = line_no;
            cur.body_nonblank_lines += 1;
            cur.branch_complexity += count_line_branches(trimmed);
            let rel_nest = (self.brace_depth - cur.start_brace)
                .saturating_sub(1)
                .max(0) as u32;
            cur.max_control_nesting = cur.max_control_nesting.max(rel_nest);
            cur.call_count += u32::try_from(calls.len()).unwrap_or(0);
            if self.want_graph {
                for callee in calls {
                    out.add_ref(&cur.owner_id, &callee, EdgeKind::Calls, line_no as usize);
                }
            }
        } else if self.want_graph {
            for callee in calls {
                out.add_ref(self.file_id, &callee, EdgeKind::Calls, line_no as usize);
            }
        }
    }

    fn step_line(&mut self, raw: &str, line_no: u32, out: &mut AnalysisBuilder) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.blank_lines += 1;
            return;
        }
        if is_comment_or_block(trimmed, &mut self.in_block_comment) {
            self.comment_lines += 1;
            if has_banner_divider(trimmed) {
                self.banner_lines.push(line_no);
            }
            return;
        }
        if is_empty_catch_line(trimmed) {
            self.empty_catch_lines.push(line_no);
        }
        if let Some(target) = extract_import_target(trimmed) {
            self.imports_count += 1;
            if self.want_graph {
                out.add_ref(self.file_id, &target, EdgeKind::Imports, line_no as usize);
            }
        }
        let indent = raw
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        self.maybe_close_active(line_no, indent);
        self.handle_code_line(trimmed, line_no, indent, out);
    }

    fn run(&mut self, source: &str, out: &mut AnalysisBuilder) -> FileComplexityMetrics {
        let lines: Vec<&str> = if source.is_empty() {
            Vec::new()
        } else {
            source.split('\n').collect()
        };
        for (idx, raw) in lines.iter().enumerate() {
            let line_no = u32::try_from(idx + 1).unwrap_or(u32::MAX);
            self.step_line(raw, line_no, out);
        }
        if let Some(done) = self.active.take() {
            self.callables.push(done.into_metrics());
        }
        let total_lines = u32::try_from(lines.len()).unwrap_or(u32::MAX);
        let code_lines = total_lines.saturating_sub(self.blank_lines + self.comment_lines);
        FileComplexityMetrics {
            language: self.lang.to_string(),
            mode: AdapterRuntime::GenericFallback as i32,
            has_syntax_errors: false,
            total_lines,
            code_lines,
            blank_lines: self.blank_lines,
            comment_lines: self.comment_lines,
            ast_nodes: 0,
            max_ast_depth: self.max_depth,
            imports_count: self.imports_count,
            unwrap_or_panic_count: 0,
            unwrap_first_line: 0,
            banner_comment_lines: std::mem::take(&mut self.banner_lines),
            empty_catch_lines: std::mem::take(&mut self.empty_catch_lines),
            single_method_interface_lines: Vec::new(),
            callables: std::mem::take(&mut self.callables),
        }
    }
}
