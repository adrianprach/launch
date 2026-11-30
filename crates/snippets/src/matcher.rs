use std::time::{Duration, Instant};

use launch_core::SnippetExpandTrigger;

use crate::Snippet;

const MAX_BUFFER_CHARS: usize = 64;
const DEDUPE_WINDOW: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelimiterKind {
    Space,
    Tab,
    Return,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyInput {
    Char(char),
    Delimiter(DelimiterKind),
    Backspace,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeywordEntry {
    pub snippet_id: String,
    pub keyword: String,
    keyword_lower: String,
    keyword_chars: usize,
    pub content: String,
}

#[derive(Clone, Debug, Default)]
pub struct KeywordTable {
    entries: Vec<KeywordEntry>,
}

impl KeywordTable {
    pub fn build_from_snippets(snippets: &[Snippet]) -> Self {
        let mut entries = Vec::new();
        for s in snippets {
            let trimmed = s.keyword.trim();
            if trimmed.is_empty() {
                continue;
            }
            entries.push(KeywordEntry {
                snippet_id: s.id.clone(),
                keyword: trimmed.to_owned(),
                keyword_lower: trimmed.to_lowercase(),
                keyword_chars: trimmed.chars().count(),
                content: s.content.clone(),
            });
        }
        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn find(&self, token_lower: &str) -> Option<&KeywordEntry> {
        self.entries
            .iter()
            .find(|entry| entry.keyword_lower == token_lower)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionMatch {
    pub snippet_id: String,
    pub keyword: String,
    pub content: String,
    pub backspaces: usize,
}

/// Stateful trailing-token matcher for global keyword expansion.
#[derive(Debug, Default)]
pub struct KeywordEngine {
    buffer: String,
    last_fired: Option<(String, Instant)>,
}

impl KeywordEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    pub fn feed(&mut self, input: KeyInput, table: &KeywordTable) -> Option<ExpansionMatch> {
        self.feed_with_trigger(
            input,
            table,
            SnippetExpandTrigger::AfterDelimiter,
            Instant::now(),
        )
    }

    pub fn feed_at(
        &mut self,
        input: KeyInput,
        table: &KeywordTable,
        now: Instant,
    ) -> Option<ExpansionMatch> {
        self.feed_with_trigger(input, table, SnippetExpandTrigger::AfterDelimiter, now)
    }

    pub fn feed_with_trigger(
        &mut self,
        input: KeyInput,
        table: &KeywordTable,
        trigger: SnippetExpandTrigger,
        now: Instant,
    ) -> Option<ExpansionMatch> {
        match input {
            KeyInput::Char(ch) => {
                if ch.is_whitespace() {
                    self.buffer.clear();
                    return None;
                }
                self.buffer.push(ch);
                let char_len = self.buffer.chars().count();
                if char_len > MAX_BUFFER_CHARS
                    && let Some((byte_idx, _)) =
                        self.buffer.char_indices().nth(char_len - MAX_BUFFER_CHARS)
                {
                    self.buffer.drain(..byte_idx);
                }
                if trigger == SnippetExpandTrigger::AsTyped
                    && !table.is_empty()
                    && let Some(matched) = match_candidate(&self.buffer, table)
                {
                    self.buffer.clear();
                    if let Some((prev_id, prev_at)) = &self.last_fired
                        && prev_id == &matched.snippet_id
                        && now.saturating_duration_since(*prev_at) < DEDUPE_WINDOW
                    {
                        return None;
                    }
                    self.last_fired = Some((matched.snippet_id.clone(), now));
                    return Some(ExpansionMatch {
                        snippet_id: matched.snippet_id.clone(),
                        keyword: matched.keyword.clone(),
                        content: matched.content.clone(),
                        backspaces: matched.keyword_chars,
                    });
                }
                None
            }
            KeyInput::Backspace => {
                self.buffer.pop();
                None
            }
            KeyInput::Reset => {
                self.buffer.clear();
                None
            }
            KeyInput::Delimiter(_) => {
                if trigger == SnippetExpandTrigger::AsTyped {
                    self.buffer.clear();
                    return None;
                }
                let candidate = self.buffer.clone();
                self.buffer.clear();
                if candidate.is_empty() || table.is_empty() {
                    return None;
                }

                let matched = match_candidate(&candidate, table)?;
                if let Some((prev_id, prev_at)) = &self.last_fired
                    && prev_id == &matched.snippet_id
                    && now.saturating_duration_since(*prev_at) < DEDUPE_WINDOW
                {
                    return None;
                }

                self.last_fired = Some((matched.snippet_id.clone(), now));
                Some(ExpansionMatch {
                    snippet_id: matched.snippet_id.clone(),
                    keyword: matched.keyword.clone(),
                    content: matched.content.clone(),
                    backspaces: matched.keyword_chars + 1,
                })
            }
        }
    }
}

fn match_candidate<'a>(candidate: &str, table: &'a KeywordTable) -> Option<&'a KeywordEntry> {
    let lower = candidate.to_lowercase();
    if let Some(entry) = table.find(&lower) {
        return Some(entry);
    }

    // Also allow symbol-prefixed keywords (e.g. `;email`) directly after opening wrappers like
    // `(`, `[`, `{`, `<`, `"`, or `'`.
    let stripped = lower.trim_start_matches(['(', '[', '{', '<', '"', '\'']);
    if stripped != lower
        && stripped.chars().next().is_some_and(is_symbol_prefix)
        && let Some(entry) = table.find(stripped)
    {
        return Some(entry);
    }
    None
}

fn is_symbol_prefix(ch: char) -> bool {
    matches!(ch, ';' | '!' | ':' | '/' | '@' | '#' | '$' | '\\')
}
