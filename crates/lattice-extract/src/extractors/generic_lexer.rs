//! Stateful single-pass string/comment sanitizer and balanced delimiter parameter counter
//! parameterized by [`LanguageProfile`].

use lattice_core::{CommentStyle, LanguageProfile, StringDelimiterStyle};

/// Stateful single-pass line sanitizer parameterized by [`LanguageProfile`].
#[derive(Debug, Default)]
pub(crate) struct LexerState {
    in_block_comment: bool,
    in_triple_quote: Option<u8>,
}

/// Output of sanitizing one source line.
pub(crate) struct SanitizedLine {
    pub is_blank: bool,
    pub is_comment_only: bool,
    pub has_banner: bool,
    pub code: String,
}

impl LexerState {
    pub(crate) fn sanitize_line(&mut self, raw: &str, profile: &LanguageProfile) -> SanitizedLine {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return SanitizedLine {
                is_blank: true,
                is_comment_only: false,
                has_banner: false,
                code: String::new(),
            };
        }
        if profile.preprocessor_hash && trimmed.starts_with('#') {
            return SanitizedLine {
                is_blank: false,
                is_comment_only: false,
                has_banner: false,
                code: trimmed.to_string(),
            };
        }
        let comment_style =
            CommentStyle::try_from(profile.comment_style).unwrap_or(CommentStyle::CStyle);
        let string_style = StringDelimiterStyle::try_from(profile.string_style)
            .unwrap_or(StringDelimiterStyle::DoubleAndSingle);
        let (code, comment_buf) = self.scan_bytes(trimmed, comment_style, string_style);
        let code_trimmed = code.trim().to_string();
        let is_comment_only = code_trimmed.is_empty();
        SanitizedLine {
            is_blank: false,
            is_comment_only,
            has_banner: is_comment_only && has_banner_divider(&comment_buf),
            code: code_trimmed,
        }
    }

    fn scan_bytes(
        &mut self,
        trimmed: &str,
        comment_style: CommentStyle,
        string_style: StringDelimiterStyle,
    ) -> (String, String) {
        let bytes = trimmed.as_bytes();
        let mut code = String::with_capacity(bytes.len());
        let mut comment = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if self.in_block_comment {
                i = self.advance_block_comment(bytes, i, comment_style, &mut comment);
                continue;
            }
            if self.in_triple_quote.is_some() {
                i = self.advance_triple_quote(bytes, i);
                continue;
            }
            if let Some(rest) = check_line_comment(&bytes[i..], comment_style) {
                comment.push_str(rest);
                break;
            }
            if let Some(skip) = check_block_comment_start(&bytes[i..], comment_style) {
                self.in_block_comment = true;
                i += skip;
                continue;
            }
            if let Some(next_i) = self.try_skip_string(bytes, i, string_style) {
                code.push_str("\"\"");
                i = next_i;
                continue;
            }
            code.push(bytes[i] as char);
            i += 1;
        }
        (code, comment)
    }

    fn advance_block_comment(
        &mut self,
        bytes: &[u8],
        i: usize,
        style: CommentStyle,
        comment: &mut String,
    ) -> usize {
        let end_seq: &[u8] = if style == CommentStyle::Xml {
            b"-->"
        } else {
            b"*/"
        };
        if bytes[i..].starts_with(end_seq) {
            self.in_block_comment = false;
            i + end_seq.len()
        } else {
            comment.push(bytes[i] as char);
            i + 1
        }
    }

    fn advance_triple_quote(&mut self, bytes: &[u8], i: usize) -> usize {
        let tq = self.in_triple_quote.unwrap_or(b'"');
        if i + 2 < bytes.len() && bytes[i] == tq && bytes[i + 1] == tq && bytes[i + 2] == tq {
            self.in_triple_quote = None;
            i + 3
        } else {
            i + 1
        }
    }

    fn try_skip_string(
        &mut self,
        bytes: &[u8],
        start: usize,
        style: StringDelimiterStyle,
    ) -> Option<usize> {
        let b = bytes[start];
        if is_triple_start(bytes, start, style) {
            self.in_triple_quote = Some(b);
            return Some(start + 3);
        }
        if b == b'"' || (b == b'`' && style == StringDelimiterStyle::BacktickRaw) {
            return Some(skip_quoted(bytes, start, b));
        }
        if b == b'\'' {
            return if style == StringDelimiterStyle::DoubleWithCharSingle {
                skip_single_char_literal(bytes, start)
            } else {
                Some(skip_quoted(bytes, start, b'\''))
            };
        }
        None
    }
}

fn is_triple_start(bytes: &[u8], start: usize, style: StringDelimiterStyle) -> bool {
    let b = bytes[start];
    style == StringDelimiterStyle::TripleQuoted
        && matches!(b, b'"' | b'\'')
        && start + 2 < bytes.len()
        && bytes[start + 1] == b
        && bytes[start + 2] == b
}

fn check_line_comment(slice: &[u8], style: CommentStyle) -> Option<&str> {
    let hit = match style {
        CommentStyle::Hash => slice.starts_with(b"#"),
        CommentStyle::DoubleDash => slice.starts_with(b"--"),
        CommentStyle::Xml => false,
        _ => slice.starts_with(b"//"),
    };
    hit.then(|| std::str::from_utf8(slice).unwrap_or(""))
}

fn check_block_comment_start(slice: &[u8], style: CommentStyle) -> Option<usize> {
    if style == CommentStyle::Xml && slice.starts_with(b"<!--") {
        Some(4)
    } else if matches!(style, CommentStyle::CStyle | CommentStyle::Unspecified)
        && slice.starts_with(b"/*")
    {
        Some(2)
    } else {
        None
    }
}

fn skip_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && quote != b'`' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_single_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    if start > 0 && bytes[start - 1].is_ascii_digit() {
        return None;
    }
    if start + 2 < bytes.len() && bytes[start + 1] != b'\\' && bytes[start + 2] == b'\'' {
        return Some(start + 3);
    }
    if start + 3 < bytes.len() && bytes[start + 1] == b'\\' && bytes[start + 3] == b'\'' {
        return Some(start + 4);
    }
    None
}

pub(crate) fn has_banner_divider(line: &str) -> bool {
    let (mut run, mut prev) = (0usize, None::<char>);
    for ch in line.chars() {
        if matches!(ch, '=' | '-' | '#' | '~' | '*') {
            run = if Some(ch) == prev { run + 1 } else { 1 };
            prev = Some(ch);
            if run >= 8 {
                return true;
            }
        } else {
            prev = None;
            run = 0;
        }
    }
    false
}

#[derive(Default)]
struct DelimDepth {
    paren: i32,
    angle: i32,
    bracket: i32,
    brace: i32,
}

impl DelimDepth {
    fn step(&mut self, b: u8) {
        match b {
            b'(' => self.paren += 1,
            b')' => self.paren = (self.paren - 1).max(0),
            b'<' => self.angle += 1,
            b'>' => self.angle = (self.angle - 1).max(0),
            b'[' => self.bracket += 1,
            b']' => self.bracket = (self.bracket - 1).max(0),
            b'{' => self.brace += 1,
            b'}' => self.brace = (self.brace - 1).max(0),
            _ => {}
        }
    }

    fn is_top_level(&self) -> bool {
        self.paren == 0 && self.angle == 0 && self.bracket == 0 && self.brace == 0
    }
}

fn find_matching_close_paren(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// Count top-level parameters inside the first balanced `(...)` group, ignoring commas inside
/// nested generics (`Map<K, List<V>>`), tuples (`(i32, i32)`), or brackets (`[a, b]`).
pub(crate) fn count_balanced_params(sig: &str) -> (bool, u32) {
    let Some(open) = sig.find('(') else {
        return (true, 0);
    };
    let Some(close) = find_matching_close_paren(sig.as_bytes(), open) else {
        return (false, 0);
    };
    let inside = sig[open + 1..close].trim();
    if inside.is_empty() {
        return (true, 0);
    }
    let mut depth = DelimDepth::default();
    let (mut seg_start, mut count) = (0usize, 0u32);
    for (i, &b) in inside.as_bytes().iter().enumerate() {
        if b == b',' && depth.is_top_level() {
            count += u32::from(is_counted_param(inside[seg_start..i].trim()));
            seg_start = i + 1;
        } else {
            depth.step(b);
        }
    }
    count += u32::from(is_counted_param(inside[seg_start..].trim()));
    (true, count)
}

fn is_counted_param(p: &str) -> bool {
    !p.is_empty() && !matches!(p, "self" | "&self" | "&mut self" | "void")
}
