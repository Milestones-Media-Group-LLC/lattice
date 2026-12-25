//! Multi-line callable, scope, and empty-catch state machine backing [`super::generic`].

use super::generic_decls::{
    count_line_branches, extract_call_targets, extract_fn_decl, extract_import_target,
    extract_type_decl, is_catch_header,
};
use super::generic_lexer::{count_balanced_params, LexerState};
use lattice_core::{
    AdapterRuntime, AnalysisBuilder, BlockDelimiterStyle, CallableMetrics, EdgeKind,
    FileComplexityMetrics, LanguageProfile, NodeKind, SymbolSpec,
};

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

struct PendingSig {
    name: String,
    line: u32,
    indent: usize,
    buf: String,
}

struct PendingCatch {
    line: u32,
    uses_braces: bool,
    start_brace: i32,
    start_indent: usize,
    has_code_stmt: bool,
}

pub(crate) struct FallbackScanner<'a> {
    lang: &'a str,
    file_id: &'a str,
    want_graph: bool,
    profile: LanguageProfile,
    lexer: LexerState,
    blank_lines: u32,
    comment_lines: u32,
    imports_count: u32,
    banner_lines: Vec<u32>,
    empty_catch_lines: Vec<u32>,
    callables: Vec<CallableMetrics>,
    active: Option<ActiveCallable>,
    pending_sig: Option<PendingSig>,
    pending_catch: Option<PendingCatch>,
    brace_depth: i32,
    max_depth: u32,
}

impl<'a> FallbackScanner<'a> {
    pub(crate) fn new(
        lang: &'a str,
        file_id: &'a str,
        want_graph: bool,
        profile: LanguageProfile,
    ) -> Self {
        Self {
            lang,
            file_id,
            want_graph,
            profile,
            lexer: LexerState::default(),
            blank_lines: 0,
            comment_lines: 0,
            imports_count: 0,
            banner_lines: Vec::new(),
            empty_catch_lines: Vec::new(),
            callables: Vec::new(),
            active: None,
            pending_sig: None,
            pending_catch: None,
            brace_depth: 0,
            max_depth: 0,
        }
    }

    fn uses_brace_blocks(&self) -> bool {
        !matches!(
            BlockDelimiterStyle::try_from(self.profile.block_style).ok(),
            Some(BlockDelimiterStyle::IndentColon | BlockDelimiterStyle::KeywordEnd)
        )
    }

    fn is_active_closed(
        &self,
        cur: &ActiveCallable,
        line_no: u32,
        indent: usize,
        code: &str,
    ) -> bool {
        if line_no <= cur.line {
            return false;
        }
        if cur.uses_braces {
            return self.brace_depth <= cur.start_brace;
        }
        indent <= cur.start_indent || code == "end" && indent == cur.start_indent
    }

    fn maybe_close_active(&mut self, line_no: u32, indent: usize, code: &str) {
        let should_close = self
            .active
            .as_ref()
            .is_some_and(|cur| self.is_active_closed(cur, line_no, indent, code));
        if should_close {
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

    fn advance_pending_catch(&mut self, code: &str, line_no: u32, indent: usize, next_depth: i32) {
        let Some(mut pc) = self.pending_catch.take() else {
            return;
        };
        let closed = if pc.uses_braces {
            if !code.trim_matches(['{', '}', ' ', ';']).is_empty() {
                pc.has_code_stmt = true;
            }
            next_depth <= pc.start_brace
        } else {
            let done = code == "end" || indent <= pc.start_indent;
            if !done && code != "pass" && code != "..." && line_no > pc.line {
                pc.has_code_stmt = true;
            }
            done
        };
        if closed {
            if !pc.has_code_stmt {
                self.empty_catch_lines.push(pc.line);
            }
        } else {
            self.pending_catch = Some(pc);
        }
    }

    fn inspect_catch_start(&mut self, code: &str, line_no: u32, indent: usize) {
        if !is_catch_header(code, &self.profile) {
            return;
        }
        if code.contains("{}") || code.contains("{ }") {
            self.empty_catch_lines.push(line_no);
            return;
        }
        self.pending_catch = Some(PendingCatch {
            line: line_no,
            uses_braces: self.uses_brace_blocks() || code.ends_with('{'),
            start_brace: self.brace_depth,
            start_indent: indent,
            has_code_stmt: false,
        });
    }

    fn continue_pending_sig(&mut self, code: &str, out: &mut AnalysisBuilder) -> bool {
        let Some(mut ps) = self.pending_sig.take() else {
            return false;
        };
        ps.buf.push(' ');
        ps.buf.push_str(code);
        let (complete, params) = count_balanced_params(&ps.buf);
        if complete {
            let uses_braces = self.uses_brace_blocks() || code.contains('{');
            self.start_callable(ps.name, params, (ps.line, ps.indent, uses_braces), out);
        } else {
            self.pending_sig = Some(ps);
        }
        true
    }

    fn handle_code_line(
        &mut self,
        code: &str,
        line_no: u32,
        indent: usize,
        out: &mut AnalysisBuilder,
    ) {
        let open_b = code.bytes().filter(|&b| b == b'{').count() as i32;
        let close_b = code.bytes().filter(|&b| b == b'}').count() as i32;
        let next_depth = (self.brace_depth + open_b - close_b).max(0);

        self.advance_pending_catch(code, line_no, indent, next_depth);
        self.inspect_catch_start(code, line_no, indent);

        if !self.continue_pending_sig(code, out) {
            self.dispatch_decl_or_body(code, line_no, indent, open_b, out);
        }
        self.brace_depth = next_depth;
        self.max_depth = self.max_depth.max(self.brace_depth as u32);
    }

    fn dispatch_decl_or_body(
        &mut self,
        code: &str,
        line_no: u32,
        indent: usize,
        open_b: i32,
        out: &mut AnalysisBuilder,
    ) {
        if let Some((kind, name)) = extract_type_decl(code, &self.profile) {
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
            return;
        }
        if let Some(hdr) = extract_fn_decl(code, &self.profile) {
            if hdr.paren_complete {
                let uses_braces = self.uses_brace_blocks() && (open_b > 0 || code.ends_with('{'));
                self.start_callable(hdr.name, hdr.params, (line_no, indent, uses_braces), out);
            } else {
                self.pending_sig = Some(PendingSig {
                    name: hdr.name,
                    line: line_no,
                    indent,
                    buf: code.to_string(),
                });
            }
            return;
        }
        self.record_body_or_calls(code, line_no, out);
    }

    fn record_body_or_calls(&mut self, code: &str, line_no: u32, out: &mut AnalysisBuilder) {
        let calls = extract_call_targets(code, &self.profile);
        if let Some(cur) = self.active.as_mut() {
            cur.end_line = line_no;
            cur.body_nonblank_lines += 1;
            cur.branch_complexity += count_line_branches(code);
            let rel = (self.brace_depth - cur.start_brace)
                .saturating_sub(1)
                .max(0) as u32;
            cur.max_control_nesting = cur.max_control_nesting.max(rel);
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
        let san = self.lexer.sanitize_line(raw, &self.profile);
        if san.is_blank {
            self.blank_lines += 1;
            return;
        }
        if san.is_comment_only {
            self.comment_lines += 1;
            if san.has_banner {
                self.banner_lines.push(line_no);
            }
            return;
        }
        if let Some(target) = extract_import_target(raw.trim(), &self.profile) {
            self.imports_count += 1;
            if self.want_graph {
                out.add_ref(self.file_id, &target, EdgeKind::Imports, line_no as usize);
            }
        }
        let indent = raw
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        self.maybe_close_active(line_no, indent, &san.code);
        self.handle_code_line(&san.code, line_no, indent, out);
    }

    pub(crate) fn run(&mut self, source: &str, out: &mut AnalysisBuilder) -> FileComplexityMetrics {
        let lines: Vec<&str> = if source.is_empty() {
            Vec::new()
        } else {
            source.split('\n').collect()
        };
        for (idx, raw) in lines.iter().enumerate() {
            self.step_line(raw, u32::try_from(idx + 1).unwrap_or(u32::MAX), out);
        }
        if let Some(done) = self.active.take() {
            self.callables.push(done.into_metrics());
        }
        let total_lines = u32::try_from(lines.len()).unwrap_or(u32::MAX);
        FileComplexityMetrics {
            language: self.lang.to_string(),
            mode: AdapterRuntime::GenericFallback as i32,
            has_syntax_errors: false,
            total_lines,
            code_lines: total_lines.saturating_sub(self.blank_lines + self.comment_lines),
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
