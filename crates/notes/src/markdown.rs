//! Markdown-lite: just enough structure for the notes UI to style lines.
//!
//! Recognised per line: ATX headings (`#`..`######` + space), bullets (`-`, `*`, `+`),
//! checkboxes (`- [ ]`, `- [x]`), numbered items (`1.` / `1)`), block quotes (`>`),
//! horizontal rules (`---`, `***`), and fenced code blocks (```` ``` ````).
//! Inline: `code` spans and `**bold**`. Everything else is plain text.
//!
//! All offsets are byte offsets into the input and always fall on char boundaries.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    Paragraph,
    Heading(u8),
    Bullet,
    Numbered,
    Checkbox {
        checked: bool,
    },
    Quote,
    Rule,
    /// The ```` ``` ```` line itself.
    CodeFence,
    /// A line inside a fenced code block.
    Code,
}

impl LineKind {
    pub const fn is_list(self) -> bool {
        matches!(
            self,
            LineKind::Bullet | LineKind::Numbered | LineKind::Checkbox { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineInfo {
    pub kind: LineKind,
    /// Byte range of this line inside the analysed text (excluding the `\n`).
    pub range: Range<usize>,
    /// Bytes of leading whitespace (relative to the line start).
    pub indent: usize,
    /// Where the visible content starts after the marker (relative to the line start).
    pub content_start: usize,
}

impl LineInfo {
    pub fn marker<'a>(&self, line: &'a str) -> &'a str {
        line.get(self.indent..self.content_start).unwrap_or("")
    }
}

/// Classifies one line without fence context (fences are handled by [`analyze`]).
/// `range` is `0..line.len()`.
pub fn classify_line(line: &str) -> LineInfo {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let range = 0..line.len();
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let info = |kind, content_start| LineInfo {
        kind,
        range: range.clone(),
        indent,
        content_start,
    };

    if trimmed.trim_end().is_empty() {
        return info(LineKind::Blank, line.len());
    }
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        return info(LineKind::CodeFence, line.len());
    }

    // Heading: 1-6 '#' then space or end of line.
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            let content = indent + hashes + (rest.len() - rest.trim_start().len());
            return info(LineKind::Heading(hashes as u8), content);
        }
    }

    // Rule: 3+ of the same of - * _ with optional spaces, nothing else.
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() >= 3
        && let Some(first) = compact.chars().next()
        && matches!(first, '-' | '*' | '_')
        && compact.chars().all(|c| c == first)
    {
        return info(LineKind::Rule, line.len());
    }

    let bytes = trimmed.as_bytes();

    // Bullet / checkbox.
    if matches!(bytes[0], b'-' | b'*' | b'+') && (bytes.len() == 1 || bytes[1] == b' ') {
        let after = indent + 1 + usize::from(bytes.len() > 1);
        let rest = &trimmed[(after - indent).min(trimmed.len())..];
        if let Some(checked) = checkbox_state(rest) {
            let mut content = after + 3;
            if line.as_bytes().get(content) == Some(&b' ') {
                content += 1;
            }
            return info(LineKind::Checkbox { checked }, content.min(line.len()));
        }
        return info(LineKind::Bullet, after.min(line.len()));
    }

    // Numbered: digits then '.' or ')' then space/end.
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.') | Some(b')'))
        && matches!(bytes.get(digits + 1), None | Some(b' '))
    {
        let content = indent + digits + 1 + usize::from(bytes.len() > digits + 1);
        return info(LineKind::Numbered, content.min(line.len()));
    }

    if bytes[0] == b'>' {
        let content = indent + 1 + usize::from(bytes.get(1) == Some(&b' '));
        return info(LineKind::Quote, content.min(line.len()));
    }

    info(LineKind::Paragraph, indent)
}

/// `[ ]` / `[x]` / `[X]` followed by a space or end of text.
fn checkbox_state(rest: &str) -> Option<bool> {
    let b = rest.as_bytes();
    if b.len() < 3 || b[0] != b'[' || b[2] != b']' {
        return None;
    }
    if !(b.len() == 3 || b[3] == b' ') {
        return None;
    }
    match b[1] {
        b' ' => Some(false),
        b'x' | b'X' => Some(true),
        _ => None,
    }
}

/// Classifies every line of `body`, tracking fenced code blocks.
/// Line ranges are absolute byte offsets into `body`.
pub fn analyze(body: &str) -> Vec<LineInfo> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut start = 0usize;
    for raw in body.split('\n') {
        let mut info = classify_line(raw);
        let len = info.range.end;
        if in_fence {
            if info.kind == LineKind::CodeFence {
                in_fence = false;
            } else {
                info.kind = LineKind::Code;
                info.content_start = 0;
                info.indent = 0;
            }
        } else if info.kind == LineKind::CodeFence {
            in_fence = true;
        }
        info.range = start..start + len;
        out.push(info);
        start += raw.len() + 1;
    }
    out
}

/// Zero-based line index containing byte `offset` (clamped to the text length).
pub fn line_index_at(body: &str, offset: usize) -> usize {
    let mut end = offset.min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    body[..end].bytes().filter(|b| *b == b'\n').count()
}

/// Flips `[ ]` ↔ `[x]` on line `line_idx`. Returns the new body, or `None` when that line
/// is not a checkbox (or does not exist, or sits inside a code fence).
pub fn toggle_checkbox_at_line(body: &str, line_idx: usize) -> Option<String> {
    let info = analyze(body).into_iter().nth(line_idx)?;
    let LineKind::Checkbox { checked } = info.kind else {
        return None;
    };
    let line = &body[info.range.clone()];
    let bracket = line.find('[')?;
    let mark_at = info.range.start + bracket + 1;
    let mut out = String::with_capacity(body.len());
    out.push_str(&body[..mark_at]);
    out.push(if checked { ' ' } else { 'x' });
    out.push_str(&body[mark_at + 1..]);
    Some(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListContinuation {
    /// Insert this prefix at the start of the new line (e.g. `"- [ ] "`, `"3. "`).
    Continue(String),
    /// The current item is empty: remove its marker instead of adding a new line.
    EndList,
}

/// What pressing Return at the end of `line` should do for list/quote lines.
pub fn continue_list(line: &str) -> Option<ListContinuation> {
    let info = classify_line(line);
    let indent = &line[..info.indent];
    let content_empty = line
        .get(info.content_start..)
        .is_none_or(|c| c.trim().is_empty());
    let prefix = match info.kind {
        LineKind::Bullet => format!("{indent}{} ", &line[info.indent..info.indent + 1]),
        LineKind::Checkbox { .. } => {
            format!("{indent}{} [ ] ", &line[info.indent..info.indent + 1])
        }
        LineKind::Numbered => {
            let marker = info.marker(line).trim_end();
            let digits: String = marker.chars().take_while(char::is_ascii_digit).collect();
            let delim = marker.chars().last().unwrap_or('.');
            let next = digits.parse::<u64>().unwrap_or(0).saturating_add(1);
            format!("{indent}{next}{delim} ")
        }
        LineKind::Quote => format!("{indent}> "),
        _ => return None,
    };
    Some(if content_empty {
        ListContinuation::EndList
    } else {
        ListContinuation::Continue(prefix)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineKind {
    Text,
    Code,
    Bold,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub kind: InlineKind,
    /// Byte range including the delimiters (backticks / asterisks).
    pub range: Range<usize>,
    /// Byte range of the visible content (delimiters excluded).
    pub inner: Range<usize>,
}

/// Splits one line of text into plain / `code` / `**bold**` spans covering the whole input.
/// Unclosed delimiters are plain text.
pub fn inline_spans(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut plain_start = 0usize;
    let mut i = 0usize;
    let bytes = text.as_bytes();
    let push_plain = |spans: &mut Vec<InlineSpan>, from: usize, to: usize| {
        if to > from {
            spans.push(InlineSpan {
                kind: InlineKind::Text,
                range: from..to,
                inner: from..to,
            });
        }
    };
    while i < bytes.len() {
        let (kind, delim): (InlineKind, &str) = if bytes[i] == b'`' {
            (InlineKind::Code, "`")
        } else if text[i..].starts_with("**") {
            (InlineKind::Bold, "**")
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let open_end = i + delim.len();
        let close = text[open_end..].find(delim).map(|p| open_end + p);
        match close {
            Some(close_at) if close_at > open_end => {
                push_plain(&mut spans, plain_start, i);
                let end = close_at + delim.len();
                spans.push(InlineSpan {
                    kind,
                    range: i..end,
                    inner: open_end..close_at,
                });
                i = end;
                plain_start = end;
            }
            _ => i = open_end,
        }
    }
    push_plain(&mut spans, plain_start, text.len());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(line: &str) -> LineKind {
        classify_line(line).kind
    }

    #[test]
    fn classifies_line_kinds() {
        assert_eq!(kind(""), LineKind::Blank);
        assert_eq!(kind("   "), LineKind::Blank);
        assert_eq!(kind("# Title"), LineKind::Heading(1));
        assert_eq!(kind("### Third"), LineKind::Heading(3));
        assert_eq!(kind("####### seven"), LineKind::Paragraph);
        assert_eq!(kind("#hashtag"), LineKind::Paragraph);
        assert_eq!(kind("- item"), LineKind::Bullet);
        assert_eq!(kind("  * nested"), LineKind::Bullet);
        assert_eq!(kind("-notalist"), LineKind::Paragraph);
        assert_eq!(kind("- [ ] todo"), LineKind::Checkbox { checked: false });
        assert_eq!(kind("- [x] done"), LineKind::Checkbox { checked: true });
        assert_eq!(kind("+ [X] done"), LineKind::Checkbox { checked: true });
        assert_eq!(kind("- [y] nope"), LineKind::Bullet);
        assert_eq!(kind("- [ ]"), LineKind::Checkbox { checked: false });
        assert_eq!(kind("1. first"), LineKind::Numbered);
        assert_eq!(kind("10) tenth"), LineKind::Numbered);
        assert_eq!(kind("2024.01 not a list"), LineKind::Paragraph);
        assert_eq!(kind("> quote"), LineKind::Quote);
        assert_eq!(kind("---"), LineKind::Rule);
        assert_eq!(kind("* * *"), LineKind::Rule);
        assert_eq!(kind("```rust"), LineKind::CodeFence);
        assert_eq!(kind("plain text"), LineKind::Paragraph);
    }

    #[test]
    fn content_start_skips_markers() {
        let line = "  - [x] ship it";
        let info = classify_line(line);
        assert_eq!(&line[info.content_start..], "ship it");
        assert_eq!(info.marker(line), "- [x] ");
        let line = "## Heading";
        assert_eq!(&line[classify_line(line).content_start..], "Heading");
        let line = "3. three";
        assert_eq!(&line[classify_line(line).content_start..], "three");
    }

    #[test]
    fn analyze_tracks_code_fences_and_offsets() {
        let body = "# T\n```\n# not heading\n- [ ] not box\n```\n- [ ] box";
        let lines = analyze(body);
        let kinds: Vec<_> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                LineKind::Heading(1),
                LineKind::CodeFence,
                LineKind::Code,
                LineKind::Code,
                LineKind::CodeFence,
                LineKind::Checkbox { checked: false },
            ]
        );
        assert_eq!(&body[lines[2].range.clone()], "# not heading");
        assert_eq!(&body[lines[5].range.clone()], "- [ ] box");
    }

    #[test]
    fn toggles_checkbox_at_line() {
        let body = "Todo\n- [ ] one\n  - [x] two\nplain";
        let once = toggle_checkbox_at_line(body, 1).unwrap();
        assert_eq!(once, "Todo\n- [x] one\n  - [x] two\nplain");
        let twice = toggle_checkbox_at_line(&once, 2).unwrap();
        assert_eq!(twice, "Todo\n- [x] one\n  - [ ] two\nplain");
        assert_eq!(
            toggle_checkbox_at_line(&twice, 1).unwrap(),
            "Todo\n- [ ] one\n  - [ ] two\nplain"
        );
        assert!(toggle_checkbox_at_line(body, 0).is_none());
        assert!(toggle_checkbox_at_line(body, 3).is_none());
        assert!(toggle_checkbox_at_line(body, 99).is_none());
    }

    #[test]
    fn toggle_ignores_checkboxes_in_code_and_keeps_crlf() {
        let body = "```\n- [ ] code\n```";
        assert!(toggle_checkbox_at_line(body, 1).is_none());
        let crlf = "- [ ] a\r\n- [ ] b";
        assert_eq!(
            toggle_checkbox_at_line(crlf, 1).unwrap(),
            "- [ ] a\r\n- [x] b"
        );
    }

    #[test]
    fn line_index_from_offset() {
        let body = "ab\ncd\n\nef";
        assert_eq!(line_index_at(body, 0), 0);
        assert_eq!(line_index_at(body, 3), 1);
        assert_eq!(line_index_at(body, 6), 2);
        assert_eq!(line_index_at(body, 999), 3);
        assert_eq!(line_index_at("é\nx", 1), 0);
    }

    #[test]
    fn list_continuation() {
        assert_eq!(
            continue_list("- milk"),
            Some(ListContinuation::Continue("- ".into()))
        );
        assert_eq!(
            continue_list("  - [x] done"),
            Some(ListContinuation::Continue("  - [ ] ".into()))
        );
        assert_eq!(
            continue_list("9. nine"),
            Some(ListContinuation::Continue("10. ".into()))
        );
        assert_eq!(
            continue_list("> said"),
            Some(ListContinuation::Continue("> ".into()))
        );
        assert_eq!(continue_list("- "), Some(ListContinuation::EndList));
        assert_eq!(continue_list("- [ ] "), Some(ListContinuation::EndList));
        assert_eq!(continue_list("plain"), None);
        assert_eq!(continue_list("# heading"), None);
    }

    #[test]
    fn inline_code_and_bold_spans() {
        let text = "run `cargo test` **now** ok";
        let spans = inline_spans(text);
        let kinds: Vec<_> = spans.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            vec![
                InlineKind::Text,
                InlineKind::Code,
                InlineKind::Text,
                InlineKind::Bold,
                InlineKind::Text
            ]
        );
        assert_eq!(&text[spans[1].inner.clone()], "cargo test");
        assert_eq!(&text[spans[3].inner.clone()], "now");
        let covered: usize = spans.iter().map(|s| s.range.len()).sum();
        assert_eq!(covered, text.len());
    }

    #[test]
    fn unclosed_inline_delimiters_are_plain() {
        let spans = inline_spans("a `b **c");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, InlineKind::Text);
        assert!(
            inline_spans("``")
                .iter()
                .all(|s| s.kind == InlineKind::Text)
        );
        assert!(inline_spans("").is_empty());
        let uni = inline_spans("é `ü` ß");
        assert_eq!(uni[1].kind, InlineKind::Code);
    }
}
