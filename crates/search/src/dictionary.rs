//! Dictionary lookups: `define serendipity`, `meaning of ephemeral`, `literally meaning`.
//!
//! The text comes from a lookup function the app installs with [`set_lookup`] (on macOS, the
//! system dictionary through `launch-macos-ffi`); this module recognises the query and turns
//! the dictionary's plain text into an [`Entry`] with parts of speech, numbered senses,
//! examples and the PHRASES / DERIVATIVES / USAGE / ORIGIN sections. Nothing here touches the
//! network, and with no lookup installed (tests, headless runs, other platforms) queries get
//! no card.

use std::sync::{Arc, RwLock};

use launch_core::{AnswerCard, AnswerKind, DefinitionPreview};

/// Looks a term up and returns the dictionary's plain-text entry.
pub type LookupFn = fn(&str) -> Option<String>;

static LOOKUP: RwLock<Option<LookupFn>> = RwLock::new(None);

/// Installs (or removes) the function that reads the dictionary.
pub fn set_lookup(lookup: Option<LookupFn>) {
    if let Ok(mut slot) = LOOKUP.write() {
        *slot = lookup;
    }
}

/// Whether a lookup function is installed.
pub fn has_lookup() -> bool {
    LOOKUP.read().is_ok_and(|slot| slot.is_some())
}

/// Looks `term` up and parses the entry. `None` when nothing is installed or nothing matches.
pub fn lookup(term: &str) -> Option<Entry> {
    let lookup = (*LOOKUP.read().ok()?)?;
    let raw = lookup(term)?;
    Entry::parse(&raw, term)
}

/// Lists the words spelling suggestions are picked from (lowercase or not; anything that
/// isn't a plain word is skipped).
pub type WordsFn = fn() -> Vec<String>;

static WORDS_SOURCE: RwLock<Option<WordsFn>> = RwLock::new(None);
/// The word list, read from [`WORDS_SOURCE`] on the first suggestion and kept.
static WORDS: RwLock<Option<Arc<[Box<str>]>>> = RwLock::new(None);

/// Installs (or removes) where spelling suggestions come from. With none (tests, headless
/// runs), a word with no entry gets no suggestions.
pub fn set_words(source: Option<WordsFn>) {
    if let Ok(mut slot) = WORDS_SOURCE.write() {
        *slot = source;
    }
    if let Ok(mut words) = WORDS.write() {
        *words = None;
    }
}

/// The local word lists: `/usr/share/dict/words` (macOS ships one; on Linux it comes with a
/// `words` package) and, on Linux, the headwords of the installed StarDict dictionaries.
/// File reads only.
pub fn system_words() -> Vec<String> {
    let words: Vec<String> = std::fs::read_to_string("/usr/share/dict/words")
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    let words = {
        let mut words = words;
        words.extend(crate::stardict::installed_headwords());
        words
    };
    words
}

fn word_list() -> Option<Arc<[Box<str>]>> {
    if let Some(words) = WORDS.read().ok()?.as_ref() {
        return Some(Arc::clone(words));
    }
    let source = (*WORDS_SOURCE.read().ok()?)?;
    let mut list: Vec<Box<str>> = source()
        .into_iter()
        .filter(|w| is_plain_word(w))
        .map(|w| w.to_lowercase().into_boxed_str())
        .collect();
    // Nothing to pick from yet: look again next time, a dictionary may be installed by then.
    if list.is_empty() {
        return None;
    }
    list.sort_unstable();
    list.dedup();
    let list: Arc<[Box<str>]> = list.into();
    if let Ok(mut slot) = WORDS.write() {
        *slot = Some(Arc::clone(&list));
    }
    Some(list)
}

/// A single lowercase-able word: letters (and inner hyphens or apostrophes), no capital
/// first letter (the macOS list's proper nouns: "Paris" is no suggestion for "parse").
fn is_plain_word(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(char::is_lowercase)
        && word.chars().count() <= MAX_TERM_CHARS
        && chars.all(|c| c.is_alphabetic() || matches!(c, '-' | '\''))
}

/// Most suggestions shown for a word with no entry.
pub const MAX_SUGGESTIONS: usize = 4;

/// Close spellings of `term` that the dictionary has entries for, best first. Empty for
/// phrases, very short words, or when no word list or lookup is installed.
pub fn suggestions(term: &str) -> Vec<String> {
    let Some(lookup) = LOOKUP.read().ok().and_then(|slot| *slot) else {
        return Vec::new();
    };
    let Some(words) = word_list() else {
        return Vec::new();
    };
    suggestions_from(term, lookup, &words)
}

/// [`suggestions`] with the lookup and word list given. The usual typos (swapped letters, a
/// doubled or missing double letter) come first and are checked against the dictionary
/// directly, which also finds forms a word list leaves out ("occurred"); then close words
/// from the list.
fn suggestions_from(term: &str, lookup: LookupFn, words: &[Box<str>]) -> Vec<String> {
    let term = term.trim().to_lowercase();
    let mut candidates = typo_fixes(&term);
    candidates.extend(close_words(&term, words, 12));
    let mut out: Vec<String> = Vec::new();
    for word in candidates {
        if out.len() == MAX_SUGGESTIONS {
            break;
        }
        if word != term && !out.contains(&word) && lookup(&word).is_some() {
            out.push(word);
        }
    }
    out
}

/// The word a misspelt `term` can only be ("nextl" → "next"): the one suggestion a single edit
/// away. `None` when several are as close, so the person picks.
pub fn sure_correction(term: &str, suggestions: &[String]) -> Option<String> {
    let term: Vec<char> = term.trim().to_lowercase().chars().collect();
    let mut scratch = Vec::new();
    let mut close = suggestions.iter().filter(|word| {
        let word: Vec<char> = word.chars().collect();
        edit_distance(&term, &word, 1, &mut scratch).is_some()
    });
    let only = close.next()?;
    close.next().is_none().then(|| only.clone())
}

/// The spellings one common slip away: neighbours swapped ("teh"), a double letter typed
/// once ("ocured", "occured") or a single letter typed twice ("neccessary").
fn typo_fixes(term: &str) -> Vec<String> {
    let chars: Vec<char> = term.chars().collect();
    if chars.len() < 3 || chars.iter().any(|c| !c.is_alphabetic()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0..chars.len() - 1 {
        if chars[i] != chars[i + 1] {
            let mut swapped = chars.clone();
            swapped.swap(i, i + 1);
            out.push(swapped.into_iter().collect());
        }
    }
    for i in 0..chars.len() {
        let doubled_here = i > 0 && chars[i - 1] == chars[i];
        let mut fixed = chars.clone();
        if doubled_here {
            fixed.remove(i);
        } else {
            fixed.insert(i, chars[i]);
        }
        out.push(fixed.into_iter().collect());
    }
    out
}

/// Up to `limit` words from `words` (sorted, lowercase) within a small edit distance of
/// `term`: one edit for words of up to 4 letters, two for longer ones. Swapped neighbours
/// count as one edit ("recieve"). Ranked by distance, then a matching first letter, then
/// the closest length.
pub fn close_words(term: &str, words: &[Box<str>], limit: usize) -> Vec<String> {
    let term: Vec<char> = term.trim().to_lowercase().chars().collect();
    if term.len() < 3 || term.iter().any(|c| c.is_whitespace()) {
        return Vec::new();
    }
    let max = if term.len() <= 4 { 1 } else { 2 };
    let mut found: Vec<(usize, bool, usize, &str)> = Vec::new();
    let mut scratch = Vec::new();
    for word in words {
        let len = word.chars().count();
        if len.abs_diff(term.len()) > max {
            continue;
        }
        let cand: Vec<char> = word.chars().collect();
        if cand == term {
            continue;
        }
        if let Some(d) = edit_distance(&term, &cand, max, &mut scratch) {
            found.push((d, cand[0] != term[0], len.abs_diff(term.len()), word));
        }
    }
    found.sort_unstable();
    found
        .into_iter()
        .take(limit)
        .map(|(.., w)| w.to_owned())
        .collect()
}

/// Optimal-string-alignment distance between `a` and `b`, or `None` once it must exceed
/// `max`. `scratch` is reused between calls.
pub(crate) fn edit_distance(
    a: &[char],
    b: &[char],
    max: usize,
    scratch: &mut Vec<usize>,
) -> Option<usize> {
    let w = b.len() + 1;
    scratch.clear();
    scratch.resize((a.len() + 1) * w, 0);
    let at = |i: usize, j: usize| i * w + j;
    for j in 0..=b.len() {
        scratch[at(0, j)] = j;
    }
    for i in 1..=a.len() {
        scratch[at(i, 0)] = i;
        let mut row_min = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (scratch[at(i - 1, j)] + 1)
                .min(scratch[at(i, j - 1)] + 1)
                .min(scratch[at(i - 1, j - 1)] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(scratch[at(i - 2, j - 2)] + 1);
            }
            scratch[at(i, j)] = d;
            row_min = row_min.min(d);
        }
        if row_min > max {
            return None;
        }
    }
    let d = scratch[at(a.len(), b.len())];
    (d <= max).then_some(d)
}

/// Longest term accepted from a query, in characters.
const MAX_TERM_CHARS: usize = 48;
/// Most words in a looked-up term (`look up`, `deus ex machina`).
const MAX_TERM_WORDS: usize = 4;

/// The term in a dictionary query, or `None` when the query isn't one.
///
/// `define x`, `def x`, `dict x`, `dictionary x`, `definition of x`, `meaning of x`,
/// `what does x mean`, `what is the meaning of x`, `x meaning`, `x definition`.
pub fn parse_query(query: &str) -> Option<String> {
    let q = query.trim().trim_end_matches('?').trim();
    let lower = q.to_lowercase();
    // Byte offsets line up: `to_lowercase` keeps ASCII prefixes the same length, and only
    // ASCII prefixes are matched.
    const PREFIXES: [&str; 8] = [
        "what is the meaning of ",
        "definition of ",
        "meaning of ",
        "dictionary ",
        "define ",
        "dict ",
        "def ",
        "what does ",
    ];
    const SUFFIXES: [&str; 2] = [" meaning", " definition"];
    let mut term = None;
    for prefix in PREFIXES {
        if lower.starts_with(prefix) && q.is_char_boundary(prefix.len()) {
            let rest = &q[prefix.len()..];
            term = Some(if prefix == "what does " {
                let lower_rest = rest.to_lowercase();
                let cut = lower_rest.strip_suffix(" mean")?.len();
                rest.get(..cut)?
            } else {
                rest
            });
            break;
        }
    }
    if term.is_none() {
        for suffix in SUFFIXES {
            if lower.ends_with(suffix) && q.len() > suffix.len() {
                term = q.get(..q.len() - suffix.len());
                break;
            }
        }
    }
    let term = term?
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '“' | '”'));
    is_term(term).then(|| term.to_owned())
}

fn is_term(term: &str) -> bool {
    let words = term.split_whitespace().count();
    !term.is_empty()
        && term.chars().count() <= MAX_TERM_CHARS
        && (1..=MAX_TERM_WORDS).contains(&words)
        && term.chars().any(char::is_alphabetic)
        && term
            .chars()
            .all(|c| c.is_alphabetic() || c == ' ' || matches!(c, '-' | '\'' | '’' | '.'))
}

/// The answer card for a dictionary query, or `None` when the query isn't one or no lookup
/// is installed. A term the dictionary doesn't know still gets a card, so the person can open
/// Dictionary.app (which also downloads dictionaries the first time).
pub fn evaluate(query: &str) -> Option<AnswerCard> {
    let term = parse_query(query)?;
    if !has_lookup() {
        return None;
    }
    Some(match lookup(&term) {
        Some(entry) => entry.card(&term),
        None => {
            let suggestions = suggestions(&term);
            let corrected = sure_correction(&term, &suggestions)
                .and_then(|word| lookup(&word).map(|entry| entry.card(&word)));
            corrected.unwrap_or_else(|| not_found_card(&term, suggestions))
        }
    })
}

fn not_found_card(term: &str, suggestions: Vec<String>) -> AnswerCard {
    let secondary = match suggestions.first() {
        Some(best) => format!("Did you mean “{best}”? Enter looks it up"),
        None if cfg!(target_os = "macos") => "Enter searches Dictionary.app".to_owned(),
        None if !crate::stardict::any_installed() => {
            "No dictionary is installed. Define Word says how to add one".to_owned()
        }
        None => "Not in your StarDict dictionaries".to_owned(),
    };
    AnswerCard {
        kind: AnswerKind::Definition,
        badge: "DICT",
        input_echo: term.to_owned(),
        primary: format!("No entry for “{term}”"),
        secondary,
        copy_value: term.to_owned(),
        alt_copy_value: None,
        zones: Vec::new(),
        calendar: None,
        definition: Some(DefinitionPreview {
            term: term.to_owned(),
            headword: term.to_owned(),
            pronunciation: None,
            part_of_speech: None,
            definition: None,
            example: None,
            more: 0,
            suggestions,
        }),
    }
}

// --- Parsed entries ----------------------------------------------------------------------------

/// One dictionary entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The entry's word, which can differ from what was typed (`ran` → `run`).
    pub headword: String,
    /// `1` in `Paris 1`, when the dictionary has several entries for the word.
    pub homograph: Option<u32>,
    pub pronunciation: Option<String>,
    /// A note on the whole entry, before any part of speech: `(US English color)`.
    pub note: Option<String>,
    pub parts: Vec<Part>,
    /// PHRASES, PHRASAL VERBS, DERIVATIVES, USAGE and ORIGIN, in the dictionary's order.
    pub notes: Vec<Note>,
}

/// The senses under one part of speech (or the whole entry, for names and places).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// `noun`, `verb`, …; empty for entries without one (places, people).
    pub name: String,
    /// What comes before the first sense: inflections, `[mass noun]`, `(US English color)`.
    pub note: String,
    pub senses: Vec<Sense>,
}

/// A numbered sense, or one of its `•` sub-senses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sense {
    /// Leading grammar and register labels: `[no object]`, `[with object]`.
    pub labels: String,
    pub definition: String,
    pub examples: Vec<String>,
    pub subsenses: Vec<Sense>,
}

/// A PHRASES / PHRASAL VERBS / DERIVATIVES / USAGE / ORIGIN section.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Phrases,
    PhrasalVerbs,
    Derivatives,
    Usage,
    Origin,
}

impl NoteKind {
    pub fn title(self) -> &'static str {
        match self {
            NoteKind::Phrases => "Phrases",
            NoteKind::PhrasalVerbs => "Phrasal verbs",
            NoteKind::Derivatives => "Derivatives",
            NoteKind::Usage => "Usage",
            NoteKind::Origin => "Origin",
        }
    }

    fn marker(self) -> &'static str {
        match self {
            NoteKind::Phrases => "PHRASES",
            NoteKind::PhrasalVerbs => "PHRASAL VERBS",
            NoteKind::Derivatives => "DERIVATIVES",
            NoteKind::Usage => "USAGE",
            NoteKind::Origin => "ORIGIN",
        }
    }
}

/// Longest PHRASAL VERBS first, so it isn't read as PHRASES.
const NOTE_KINDS: [NoteKind; 5] = [
    NoteKind::PhrasalVerbs,
    NoteKind::Phrases,
    NoteKind::Derivatives,
    NoteKind::Usage,
    NoteKind::Origin,
];

/// Parts of speech that start a section, longest first.
const PARTS_OF_SPEECH: [&str; 25] = [
    "cardinal number",
    "ordinal number",
    "auxiliary verb",
    "combining form",
    "predeterminer",
    "abbreviation",
    "interjection",
    "exclamation",
    "preposition",
    "conjunction",
    "contraction",
    "plural noun",
    "proper noun",
    "modal verb",
    "determiner",
    "adjective",
    "pronoun",
    "article",
    "adverb",
    "number",
    "prefix",
    "suffix",
    "symbol",
    "noun",
    "verb",
];

impl Entry {
    /// Parses the dictionary's plain text. `term` stands in for the headword when the text
    /// doesn't start with one.
    pub fn parse(raw: &str, term: &str) -> Option<Entry> {
        let raw = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if raw.is_empty() {
            return None;
        }
        let (head, pronunciation, body) = split_header(&raw);
        let (headword, homograph) = match head {
            Some(head) => split_homograph(head),
            None => (term.trim().to_owned(), None),
        };
        let (body, notes) = split_notes(body);
        let mut split = split_parts(body);
        // `(US English color) noun …`: a bracketed lead before the first part of speech is a
        // note on the whole entry, not a sense.
        let mut note = None;
        if split.len() > 1
            && split[0].0.is_empty()
            && split[0].1.starts_with(['(', '['])
            && split[0].1.ends_with([')', ']'])
        {
            note = Some(split.remove(0).1.to_owned());
        }
        let parts = split
            .into_iter()
            .map(|(name, text)| parse_part(name, text))
            .filter(|p| !p.senses.is_empty() || !p.note.is_empty())
            .collect();
        Some(Entry {
            headword,
            homograph,
            pronunciation,
            note,
            parts,
            notes,
        })
    }

    /// The first sense with a definition, and the part of speech it is under.
    pub fn first_sense(&self) -> Option<(&Part, &Sense)> {
        self.parts.iter().find_map(|part| {
            part.senses
                .iter()
                .find(|s| !s.definition.is_empty())
                .map(|s| (part, s))
        })
    }

    /// Senses (and sub-senses) in the whole entry.
    pub fn sense_count(&self) -> usize {
        self.parts
            .iter()
            .flat_map(|p| &p.senses)
            .map(|s| 1 + s.subsenses.len())
            .sum()
    }

    pub fn note(&self, kind: NoteKind) -> Option<&str> {
        self.notes
            .iter()
            .find(|n| n.kind == kind)
            .map(|n| n.text.as_str())
    }

    /// The entry as readable plain text, for copying.
    pub fn to_plain_text(&self) -> String {
        let mut out = self.headword.clone();
        if let Some(p) = &self.pronunciation {
            out.push_str(&format!(" /{p}/"));
        }
        if let Some(note) = &self.note {
            out.push(' ');
            out.push_str(note);
        }
        for part in &self.parts {
            out.push_str("\n\n");
            if !part.name.is_empty() {
                out.push_str(&part.name);
                if !part.note.is_empty() {
                    out.push(' ');
                    out.push_str(&part.note);
                }
                out.push('\n');
            }
            for (i, sense) in part.senses.iter().enumerate() {
                let lead = if part.senses.len() > 1 {
                    format!("{}. ", i + 1)
                } else {
                    String::new()
                };
                out.push_str(&format!("{lead}{}\n", sense.plain()));
                for sub in &sense.subsenses {
                    out.push_str(&format!("   • {}\n", sub.plain()));
                }
            }
        }
        for note in &self.notes {
            out.push_str(&format!("\n{}: {}\n", note.kind.title(), note.text));
        }
        out.trim_end().to_owned()
    }

    fn card(&self, term: &str) -> AnswerCard {
        let first = self.first_sense();
        let definition = first.map(|(_, s)| s.definition.clone());
        let part_of_speech = first.map(|(p, _)| p.name.clone()).filter(|n| !n.is_empty());
        let example = first.and_then(|(_, s)| s.examples.first().cloned());
        let more = self.sense_count().saturating_sub(1);
        let mut secondary = Vec::new();
        if let Some(pos) = &part_of_speech {
            secondary.push(pos.clone());
        }
        if let Some(p) = &self.pronunciation {
            secondary.push(format!("/{p}/"));
        }
        secondary.push("Enter shows the full entry".to_owned());
        let primary = definition.clone().unwrap_or_else(|| self.headword.clone());
        AnswerCard {
            kind: AnswerKind::Definition,
            badge: "DICT",
            input_echo: self.headword.clone(),
            primary: primary.clone(),
            secondary: secondary.join(" · "),
            copy_value: primary,
            alt_copy_value: Some(self.to_plain_text()),
            zones: Vec::new(),
            calendar: None,
            definition: Some(DefinitionPreview {
                term: term.to_owned(),
                headword: self.headword.clone(),
                pronunciation: self.pronunciation.clone(),
                part_of_speech,
                definition,
                example,
                more,
                suggestions: Vec::new(),
            }),
        }
    }
}

impl Sense {
    /// `[labels] definition: example | example`.
    fn plain(&self) -> String {
        let mut s = String::new();
        if !self.labels.is_empty() {
            s.push_str(&self.labels);
            s.push(' ');
        }
        s.push_str(&self.definition);
        if !self.examples.is_empty() {
            s.push_str(": ");
            s.push_str(&self.examples.join(" | "));
        }
        s
    }
}

// --- Parsing helpers -------------------------------------------------------------------------

/// `word | pronunciation | rest` → (word, pronunciation, rest). Entries without the leading
/// pipes keep the whole text as the body.
fn split_header(raw: &str) -> (Option<&str>, Option<String>, &str) {
    const MAX_HEAD: usize = 80;
    if let Some((head, rest)) = raw.split_once(" | ")
        && head.len() <= MAX_HEAD
        && !head.contains(':')
        && let Some((pron, body)) = rest.split_once(" |")
        && pron.len() <= MAX_HEAD
        && !pron.contains(':')
    {
        let pron = pron.trim();
        return (
            Some(head.trim()),
            (!pron.is_empty()).then(|| pron.to_owned()),
            body.trim(),
        );
    }
    (None, None, raw)
}

/// `Paris 1` → (`Paris`, Some(1)).
fn split_homograph(head: &str) -> (String, Option<u32>) {
    if let Some((word, n)) = head.rsplit_once(' ')
        && let Ok(n) = n.parse::<u32>()
        && n < 10
    {
        return (word.trim().to_owned(), Some(n));
    }
    (head.trim().to_owned(), None)
}

/// Byte offsets of ` MARKER ` (or a trailing ` MARKER`) for every note section, in order.
fn split_notes(body: &str) -> (&str, Vec<Note>) {
    let mut found: Vec<(usize, usize, NoteKind)> = Vec::new();
    for kind in NOTE_KINDS {
        let marker = kind.marker();
        let mut from = 0;
        while let Some(at) = body[from..].find(marker).map(|i| i + from) {
            let end = at + marker.len();
            let before_ok = at == 0 || body[..at].ends_with(' ');
            let after_ok = end == body.len() || body[end..].starts_with(' ');
            let overlaps = found.iter().any(|&(s, e, _)| at < e && end > s);
            if before_ok && after_ok && !overlaps {
                found.push((at, end, kind));
            }
            from = end;
        }
    }
    found.sort_by_key(|&(at, _, _)| at);
    let Some(&(first, _, _)) = found.first() else {
        return (body, Vec::new());
    };
    let notes = found
        .iter()
        .enumerate()
        .map(|(i, &(_, end, kind))| {
            let stop = found.get(i + 1).map_or(body.len(), |&(at, _, _)| at);
            Note {
                kind,
                text: body[end..stop].trim().to_owned(),
            }
        })
        .filter(|n| !n.text.is_empty())
        .collect();
    (body[..first].trim(), notes)
}

/// Whether `body[..at]` ends a sentence or a bracket, so what follows can start a section.
fn at_boundary(body: &str, at: usize) -> bool {
    if at == 0 {
        return true;
    }
    let before = body[..at].trim_end();
    before.is_empty() || before.ends_with(['.', '!', '?', ')', '’', '\'', '”'])
}

/// Splits the definitions into (part of speech, text) runs. Text before the first part of
/// speech (a place's numbered senses, say) gets an empty name.
fn split_parts(body: &str) -> Vec<(&'static str, &str)> {
    let mut starts: Vec<(usize, usize, &'static str)> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if body.is_char_boundary(i) && (i == 0 || body.as_bytes()[i - 1] == b' ') {
            for pos in PARTS_OF_SPEECH {
                let end = i + pos.len();
                if body[i..].starts_with(pos)
                    && (end == body.len() || body.as_bytes()[end] == b' ')
                    && at_boundary(body, i)
                {
                    starts.push((i, end, pos));
                    i = end;
                    break;
                }
            }
        }
        i += 1;
    }
    let mut parts = Vec::new();
    let lead_end = starts.first().map_or(body.len(), |&(at, _, _)| at);
    let lead = body[..lead_end].trim();
    if !lead.is_empty() {
        parts.push(("", lead));
    }
    for (n, &(_, end, name)) in starts.iter().enumerate() {
        let stop = starts.get(n + 1).map_or(body.len(), |&(at, _, _)| at);
        parts.push((name, body[end..stop].trim()));
    }
    parts
}

/// Finds ` N ` for N = 1, 2, … in order. A number starts a sense after a sentence end or a
/// `]` label, or (the dictionary sometimes drops the full stop) when a `[label]` or
/// `(qualifier)` follows it. `running at 11 per cent` is not sense 11.
fn numbered_starts(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut n = 1;
    loop {
        let label = format!("{n} ");
        let mut hit = None;
        let mut search = from;
        while let Some(at) = text[search..].find(&label).map(|i| i + search) {
            let digit_before = text[..at].ends_with(|c: char| c.is_ascii_digit());
            let space_before = at == 0 || text[..at].ends_with(' ');
            let after = &text[at + label.len()..];
            let starts_sense = at_boundary(text, at)
                || text[..at].trim_end().ends_with(']')
                || after.starts_with(['[', '(']);
            if space_before && !digit_before && starts_sense {
                hit = Some(at);
                break;
            }
            search = at + label.len();
        }
        let Some(at) = hit else { break };
        out.push((at, at + label.len()));
        from = at + label.len();
        n += 1;
    }
    out
}

fn parse_part(name: &'static str, text: &str) -> Part {
    let starts = numbered_starts(text);
    let (note, chunks): (&str, Vec<&str>) = match starts.first() {
        Some(&(first, _)) => (
            text[..first].trim(),
            starts
                .iter()
                .enumerate()
                .map(|(i, &(_, body))| {
                    let stop = starts.get(i + 1).map_or(text.len(), |&(at, _)| at);
                    text[body..stop].trim()
                })
                .collect(),
        ),
        None => split_unnumbered(text),
    };
    Part {
        name: name.to_owned(),
        note: note.to_owned(),
        senses: chunks.into_iter().map(parse_sense).collect(),
    }
}

/// An unnumbered part: leading inflections/labels in brackets are the note only when the
/// rest still has a definition; `[mass noun] the occurrence…` keeps its label on the sense.
fn split_unnumbered(text: &str) -> (&str, Vec<&str>) {
    let text = text.trim();
    if text.is_empty() {
        return ("", Vec::new());
    }
    // A note in parentheses: `(US English color) noun …` has already been split off as
    // the part before `noun`, so here only the sense remains.
    ("", vec![text])
}

fn parse_sense(chunk: &str) -> Sense {
    let mut pieces = chunk.split(" • ").map(str::trim).filter(|p| !p.is_empty());
    let mut sense = pieces.next().map(parse_single).unwrap_or_default();
    sense.subsenses = pieces.map(parse_single).collect();
    sense
}

/// `[labels] definition: example | example`.
fn parse_single(text: &str) -> Sense {
    let (labels, rest) = leading_labels(text);
    let (definition, examples) = match find_example_colon(rest) {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (rest, ""),
    };
    let examples = examples
        .split(" | ")
        .map(clean_example)
        .filter(|e| !e.is_empty())
        .collect();
    Sense {
        labels: labels.to_owned(),
        definition: definition.trim().trim_end_matches('.').trim().to_owned(),
        examples,
        subsenses: Vec::new(),
    }
}

/// Leading `[…]` groups.
fn leading_labels(text: &str) -> (&str, &str) {
    let mut end = 0;
    let bytes = text.as_bytes();
    while end < text.len() && bytes[end] == b'[' {
        let Some(close) = text[end..].find(']') else {
            break;
        };
        end += close + 1;
        while end < text.len() && bytes[end] == b' ' {
            end += 1;
        }
    }
    (text[..end].trim(), text[end..].trim())
}

/// The `:` that starts the examples: the first one followed by a space, outside brackets.
fn find_example_colon(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ':' if depth <= 0 && text[i + 1..].starts_with(' ') => return Some(i),
            _ => {}
        }
    }
    None
}

/// Drops a leading `[with object] :` label and the closing full stop.
fn clean_example(example: &str) -> String {
    let mut e = example.trim();
    if e.starts_with('[')
        && let Some(close) = e.find(']')
    {
        let rest = e[close + 1..].trim_start();
        if let Some(after) = rest.strip_prefix(':') {
            e = after.trim_start();
        }
    }
    e.trim_end_matches('.').trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(words: &[&str]) -> Vec<Box<str>> {
        let mut out: Vec<Box<str>> = words.iter().map(|w| (*w).into()).collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn close_words_catch_common_typos() {
        let words = list(&[
            "receive",
            "recede",
            "relieve",
            "separate",
            "desperate",
            "definitely",
            "defiantly",
            "accommodate",
            "the",
            "then",
            "tea",
            "serendipity",
        ]);
        assert_eq!(close_words("recieve", &words, 3)[0], "receive");
        assert_eq!(close_words("seperate", &words, 3)[0], "separate");
        assert_eq!(close_words("definately", &words, 3)[0], "definitely");
        assert_eq!(close_words("accomodate", &words, 3), vec!["accommodate"]);
        assert_eq!(close_words("serendipty", &words, 3), vec!["serendipity"]);
        // Short words allow one edit only; a correct word isn't suggested to itself.
        assert_eq!(close_words("teh", &words, 5), vec!["tea", "the"]);
        assert!(
            close_words("receive", &words, 3)
                .iter()
                .all(|w| w != "receive")
        );
        // Phrases and tiny words get nothing.
        assert!(close_words("look up", &words, 3).is_empty());
        assert!(close_words("th", &words, 3).is_empty());
    }

    #[test]
    fn suggestions_only_offer_words_with_entries() {
        // The shared lookup isn't touched: other tests run alongside.
        fn lookup(term: &str) -> Option<String> {
            matches!(term, "receive" | "occurred" | "the" | "necessary")
                .then(|| format!("{term} | x | noun a word."))
        }
        let words = list(&["receive", "relieve", "recife", "necessary", "occur"]);
        assert_eq!(suggestions_from("recieve", lookup, &words), vec!["receive"]);
        // Not in the word list, found as a typo fix.
        assert_eq!(
            suggestions_from("occured", lookup, &words),
            vec!["occurred"]
        );
        assert_eq!(suggestions_from("Teh", lookup, &words), vec!["the"]);
        assert_eq!(
            suggestions_from("neccessary", lookup, &words),
            vec!["necessary"]
        );
        assert!(suggestions_from("zzzzzz", lookup, &words).is_empty());

        let next = close_words("nextl", &list(&["next", "newt", "nestle"]), 4);
        assert_eq!(sure_correction("nextl", &next).as_deref(), Some("next"));
        let either = ["receive".to_owned(), "relieve".to_owned()];
        assert_eq!(sure_correction("recieve", &either), None);
        assert_eq!(sure_correction("recieve", &[]), None);

        let card = not_found_card("recieve", vec!["receive".to_owned()]);
        assert!(card.secondary.starts_with("Did you mean “receive”"));
        assert_eq!(
            card.definition.map(|d| d.suggestions),
            Some(vec!["receive".to_owned()])
        );
    }

    /// Run by hand: `cargo test -p launch-search real_word_list -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the system word list"]
    fn real_word_list() {
        let words: Vec<Box<str>> = {
            let mut w: Vec<Box<str>> = system_words()
                .into_iter()
                .filter(|w| is_plain_word(w))
                .map(|w| w.to_lowercase().into_boxed_str())
                .collect();
            w.sort_unstable();
            w.dedup();
            w
        };
        for typo in [
            "recieve",
            "seperate",
            "definately",
            "accomodate",
            "serendipty",
            "teh",
            "ephemral",
            "occured",
            "wierd",
            "neccessary",
        ] {
            let start = std::time::Instant::now();
            let found = close_words(typo, &words, 8);
            println!("{typo:>12} {:>6.1?} {found:?}", start.elapsed());
        }
    }

    const SERENDIPITY: &str = "serendipity | ˌsɛr(ə)nˈdɪpɪti | noun [mass noun] the occurrence and development of events by chance in a happy or beneficial way: a fortunate stroke of serendipity | [count noun] : a series of small serendipities. ORIGIN 1754: coined by Horace Walpole, suggested by The Three Princes of Serendip, the title of a fairy tale in which the heroes ‘were always making discoveries, by accidents and sagacity, of things they were not in quest of’.";

    const EPHEMERAL: &str = "ephemeral | ɪˈfɛm(ə)r(ə)l | adjective lasting for a very short time: fashions are ephemeral: new ones regularly drive out the old | works of more than ephemeral interest. • (chiefly of plants) having a very short life cycle: chickweed is an ephemeral weed, producing several generations in one season. noun an ephemeral plant: ephemerals avoid the periods of drought as seeds. DERIVATIVES ephemerality | ɪfɛm(ə)ˈralɪti, ɪfiːm(ə)ˈralɪti | noun ephemerally adverb ephemeralness noun ORIGIN late 16th century: from Greek ephēmeros (see ephemera) + -al.";

    const LITERALLY: &str = "literally | ˈlɪt(ə)rəli | adverb in a literal manner or sense; exactly: the driver took it literally when asked to go straight over the roundabout | tiramisu, literally translated ‘pull-me-up’. • informal used for emphasis while not being literally true: I was literally blown away by the response I got. USAGE In its standard use literally means ‘in a literal sense, as opposed to a non-literal or exaggerated sense’.";

    const RUN: &str = "run | rʌn | verb (runs) (, running) (past; ran | ran |) (past participle; run) 1 [no object] move at a speed faster than a walk, never having both or all the feet on the ground at the same time: the dog ran across the road | she ran the last few yards, breathing heavily. • run as a sport or for exercise: I run every morning. 2 pass or cause to pass quickly in a particular direction: [no object, with adverbial of direction] : the rumour ran through the pack of photographers. 3 (with reference to a liquid) flow or cause to flow: she ran cold water into a basin. 4 extend or cause to extend in a particular direction: cobbled streets run down to a tiny harbour. • [no object] pass into or reach a specified state or level: inflation is running at 11 per cent. noun 1 an act or spell of running: I usually go for a run in the morning | a cross-country run. 2 a journey accomplished or route taken by a vehicle: the London–Liverpool run. PHRASES on the run 1 trying to avoid being captured: a criminal on the run from the FBI. PHRASAL VERBS run across (run across someone) meet or find someone by chance. DERIVATIVES runnable adjective ORIGIN Old English rinnan, irnan (verb), of Germanic origin.";

    const NEW_YORK: &str = "New York | ˌnjuː ˈjɔːk | 1 (also New York State) a state in the north-eastern US; population 19,490,297 (est. 2008); capital, Albany. 2 (also New York City) a major city and port in south-eastern New York, situated on the Atlantic coast at the mouth of the Hudson River; population 8,363,710 (est. 2008).";

    const PARIS: &str = "Paris 1 | ˈparɪs | the capital of France, on the River Seine; population 2,203,817 (2006). The city's neoclassical architecture dates from the modernization of the Napoleonic era ORIGIN named after the Parisii, a Gallic people who settled on the Île de la Cité.";

    fn parse(raw: &str) -> Entry {
        Entry::parse(raw, "term").expect("parses")
    }

    #[test]
    fn queries_that_ask_for_a_definition() {
        for (q, want) in [
            ("define serendipity", Some("serendipity")),
            ("Define  Serendipity ", Some("Serendipity")),
            ("def ephemeral", Some("ephemeral")),
            ("meaning of look up", Some("look up")),
            ("definition of deus ex machina", Some("deus ex machina")),
            ("what does ephemeral mean?", Some("ephemeral")),
            ("what is the meaning of life", Some("life")),
            ("literally meaning", Some("literally")),
            ("café definition", Some("café")),
            ("define “ennui”", Some("ennui")),
            ("define", None),
            ("define ", None),
            ("define 42", None),
            ("define a b c d e", None),
            ("serendipity", None),
            ("defender", None),
            ("define x+y", None),
            ("what does it", None),
        ] {
            assert_eq!(parse_query(q).as_deref(), want, "{q}");
        }
    }

    #[test]
    fn simple_entry_with_examples_and_origin() {
        let e = parse(SERENDIPITY);
        assert_eq!(e.headword, "serendipity");
        assert_eq!(e.pronunciation.as_deref(), Some("ˌsɛr(ə)nˈdɪpɪti"));
        assert_eq!(e.parts.len(), 1);
        let part = &e.parts[0];
        assert_eq!(part.name, "noun");
        let sense = &part.senses[0];
        assert_eq!(sense.labels, "[mass noun]");
        assert_eq!(
            sense.definition,
            "the occurrence and development of events by chance in a happy or beneficial way"
        );
        assert_eq!(
            sense.examples,
            vec![
                "a fortunate stroke of serendipity",
                "a series of small serendipities"
            ]
        );
        assert!(
            e.note(NoteKind::Origin)
                .unwrap()
                .starts_with("1754: coined")
        );
    }

    #[test]
    fn two_parts_of_speech_subsenses_and_derivatives() {
        let e = parse(EPHEMERAL);
        let names: Vec<_> = e.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["adjective", "noun"]);
        let adj = &e.parts[0].senses[0];
        assert_eq!(adj.definition, "lasting for a very short time");
        // The example's own colon stays in the example.
        assert_eq!(
            adj.examples[0],
            "fashions are ephemeral: new ones regularly drive out the old"
        );
        assert_eq!(adj.subsenses.len(), 1);
        assert_eq!(
            adj.subsenses[0].definition,
            "(chiefly of plants) having a very short life cycle"
        );
        assert_eq!(e.parts[1].senses[0].definition, "an ephemeral plant");
        assert!(
            e.note(NoteKind::Derivatives)
                .unwrap()
                .starts_with("ephemerality")
        );
        assert!(e.note(NoteKind::Origin).unwrap().starts_with("late 16th"));
        assert_eq!(e.sense_count(), 3);
    }

    #[test]
    fn usage_notes() {
        let e = parse(LITERALLY);
        assert_eq!(e.parts[0].name, "adverb");
        assert_eq!(
            e.parts[0].senses[0].subsenses[0].definition,
            "informal used for emphasis while not being literally true"
        );
        assert!(
            e.note(NoteKind::Usage)
                .unwrap()
                .starts_with("In its standard use")
        );
    }

    #[test]
    fn numbered_senses_inflections_and_every_section() {
        let e = parse(RUN);
        assert_eq!(e.headword, "run");
        let verb = &e.parts[0];
        assert_eq!(verb.name, "verb");
        assert_eq!(
            verb.note,
            "(runs) (, running) (past; ran | ran |) (past participle; run)"
        );
        assert_eq!(verb.senses.len(), 4, "the 11 in an example is not sense 11");
        assert_eq!(verb.senses[0].labels, "[no object]");
        assert_eq!(verb.senses[0].subsenses.len(), 1);
        assert_eq!(
            verb.senses[1].examples,
            vec!["the rumour ran through the pack of photographers"]
        );
        let noun = &e.parts[1];
        assert_eq!(noun.name, "noun");
        assert_eq!(noun.senses.len(), 2);
        assert_eq!(noun.senses[1].examples, vec!["the London–Liverpool run"]);
        let kinds: Vec<_> = e.notes.iter().map(|n| n.kind).collect();
        assert_eq!(
            kinds,
            [
                NoteKind::Phrases,
                NoteKind::PhrasalVerbs,
                NoteKind::Derivatives,
                NoteKind::Origin
            ]
        );
        // "runnable adjective" inside DERIVATIVES is not a new part of speech.
        assert_eq!(e.parts.len(), 2);
    }

    #[test]
    fn places_have_numbered_senses_without_a_part_of_speech() {
        let e = parse(NEW_YORK);
        assert_eq!(e.headword, "New York");
        assert_eq!(e.parts.len(), 1);
        assert_eq!(e.parts[0].name, "");
        assert_eq!(e.parts[0].senses.len(), 2);
        assert!(
            e.parts[0].senses[1]
                .definition
                .starts_with("(also New York City) a major city")
        );

        let p = parse(PARIS);
        assert_eq!((p.headword.as_str(), p.homograph), ("Paris", Some(1)));
        assert!(
            p.parts[0].senses[0]
                .definition
                .starts_with("the capital of France")
        );
        assert!(p.note(NoteKind::Origin).is_some());
    }

    #[test]
    fn senses_after_labels_or_without_a_full_stop() {
        let light = parse(
            "light 1 | lʌɪt | noun 1 [mass noun] the natural agent that stimulates sight: \
             the light of the sun. • Physics electromagnetic radiation: The velocity of light \
             in a vacuum is 299,792 km per second 2 [in singular] an expression in someone's \
             eyes: a shrewd light in his eyes. verb (past lit | lɪt |) (past participle lit or \
             lighted) [with object] 1 provide with light: the room was lit by lamps. 2 make \
             (something) start burning: he lit a cigarette.",
        );
        assert_eq!(light.homograph, Some(1));
        assert_eq!(light.parts[0].senses.len(), 2);
        assert_eq!(light.parts[0].senses[1].labels, "[in singular]");
        let verb = &light.parts[1];
        assert_eq!(
            verb.note,
            "(past lit | lɪt |) (past participle lit or lighted) [with object]"
        );
        assert_eq!(verb.senses.len(), 2);
        assert_eq!(verb.senses[0].definition, "provide with light");
    }

    #[test]
    fn a_spelling_note_belongs_to_the_entry() {
        let colour = parse(
            "colour | ˈkʌlə | (US English color) noun [mass noun] the property possessed by \
             an object of producing different sensations on the eye: the lights changed colour.",
        );
        assert_eq!(colour.note.as_deref(), Some("(US English color)"));
        assert_eq!(colour.parts.len(), 1);
        assert_eq!(colour.parts[0].name, "noun");
    }

    #[test]
    fn text_without_a_header_still_parses() {
        let e = Entry::parse("a word with no header: an example", "thing").unwrap();
        assert_eq!(e.headword, "thing");
        assert_eq!(e.parts[0].senses[0].definition, "a word with no header");
        assert!(Entry::parse("   ", "x").is_none());
    }

    #[test]
    fn plain_text_copy_reads_well() {
        let text = parse(EPHEMERAL).to_plain_text();
        assert!(
            text.starts_with("ephemeral /ɪˈfɛm(ə)r(ə)l/\n\nadjective\n"),
            "{text}"
        );
        assert!(text.contains("   • (chiefly of plants) having a very short life cycle"));
        assert!(text.contains("\nOrigin: late 16th century"));
    }

    fn sample_lookup(term: &str) -> Option<String> {
        match term.to_lowercase().as_str() {
            "serendipity" => Some(SERENDIPITY.to_owned()),
            "ran" | "run" => Some(RUN.to_owned()),
            _ => None,
        }
    }

    #[test]
    fn cards_for_found_and_missing_words() {
        set_lookup(Some(sample_lookup));
        let card = evaluate("define serendipity").expect("card");
        assert_eq!(card.kind, AnswerKind::Definition);
        assert_eq!(card.input_echo, "serendipity");
        assert!(card.primary.starts_with("the occurrence and development"));
        assert!(card.secondary.starts_with("noun · /ˌsɛr(ə)nˈdɪpɪti/"));
        let preview = card.definition.expect("preview");
        assert_eq!(
            preview.example.as_deref(),
            Some("a fortunate stroke of serendipity")
        );
        assert_eq!(preview.more, 0);

        // An inflection finds its headword.
        let ran = evaluate("define ran").expect("ran");
        assert_eq!(ran.input_echo, "run");
        assert_eq!(ran.definition.unwrap().term, "ran");

        let missing = evaluate("define qwzx").expect("still a card");
        assert_eq!(missing.primary, "No entry for “qwzx”");
        assert!(missing.definition.unwrap().definition.is_none());

        assert!(evaluate("serendipity").is_none(), "needs a define prefix");
        set_lookup(None);
        assert!(evaluate("define serendipity").is_none());
    }
}
