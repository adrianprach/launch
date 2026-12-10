use std::path::PathBuf;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::matcher::KeywordTable;
use crate::{
    Snippet, SnippetDraft, SnippetFilter, normalize_shortcut, now_unix_secs, validate_keyword,
};

const STORE_FILE: &str = "snippets.json";

#[derive(Serialize, Deserialize)]
struct PersistedSnippets {
    schema_version: u32,
    snippets: Vec<Snippet>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub skipped: usize,
}

pub struct SnippetStore {
    data_dir: Option<PathBuf>,
    snippets: Vec<Snippet>,
    next_seq: u64,
}

impl SnippetStore {
    /// Opens or initializes `<data_dir>/snippets.json`.
    /// Corrupt JSON files are backed up to `snippets.json.corrupt.<ts>`.
    pub fn open(data_dir: PathBuf) -> Self {
        let store_path = data_dir.join(STORE_FILE);
        let mut snippets = Vec::new();

        if let Ok(raw) = std::fs::read_to_string(&store_path) {
            match serde_json::from_str::<PersistedSnippets>(&raw) {
                Ok(parsed) => {
                    snippets = parsed.snippets;
                }
                Err(_) => {
                    let backup = data_dir.join(format!("{STORE_FILE}.corrupt.{}", now_unix_secs()));
                    let _ = std::fs::copy(&store_path, &backup);
                    let _ = std::fs::remove_file(&store_path);
                }
            }
        }

        let next_seq = snippets.len() as u64 + 1;
        let mut store = Self {
            data_dir: Some(data_dir),
            snippets,
            next_seq,
        };
        store.sort_canonical();
        store
    }

    /// Like [`Self::open`], but a missing `snippets.json` (first run) seeds
    /// [`crate::default_snippets`] and saves them. An existing file, even an empty list, is
    /// left as it is, so deleted defaults never come back.
    pub fn open_with_defaults(data_dir: PathBuf) -> Self {
        let first_run = !data_dir.join(STORE_FILE).exists();
        let mut store = Self::open(data_dir);
        if first_run && store.snippets.is_empty() {
            store.snippets = crate::default_snippets(now_unix_secs());
            store.next_seq = store.snippets.len() as u64 + 1;
            store.sort_canonical();
            let _ = store.save_atomic();
        }
        store
    }

    /// Creates an in-memory snippet store without disk persistence (tests & headless scenes).
    pub fn in_memory(snippets: Vec<Snippet>) -> Self {
        let next_seq = snippets.len() as u64 + 1;
        let mut store = Self {
            data_dir: None,
            snippets,
            next_seq,
        };
        store.sort_canonical();
        store
    }

    pub fn items(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn get(&self, index: usize) -> Option<&Snippet> {
        self.snippets.get(index)
    }

    pub fn get_by_id(&self, id: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Finds a snippet for `{snippet:NAME}`: exact keyword first, then title (both
    /// case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<&Snippet> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        self.snippets
            .iter()
            .find(|s| !s.keyword.is_empty() && s.keyword.eq_ignore_ascii_case(name))
            .or_else(|| {
                self.snippets
                    .iter()
                    .find(|s| s.title.trim().eq_ignore_ascii_case(name))
            })
    }

    pub fn pinned_count(&self) -> usize {
        self.snippets.iter().filter(|s| s.pinned).count()
    }

    pub fn keyword_count(&self) -> usize {
        self.snippets
            .iter()
            .filter(|s| !s.keyword.trim().is_empty())
            .count()
    }

    pub fn shortcut_count(&self) -> usize {
        self.snippets
            .iter()
            .filter(|s| s.shortcut.as_deref().is_some_and(|sc| !sc.is_empty()))
            .count()
    }

    pub fn keyword_table(&self) -> KeywordTable {
        KeywordTable::build_from_snippets(&self.snippets)
    }

    pub fn create(&mut self, draft: SnippetDraft, now_secs: i64) -> Result<Snippet, String> {
        let (title, keyword, shortcut) = self.validate_draft(&draft, None)?;

        self.next_seq = self.next_seq.wrapping_add(1);
        let id = format!("snip-{now_secs:x}-{:04x}", self.next_seq);
        let snippet = Snippet {
            id,
            title,
            keyword,
            content: draft.content,
            shortcut,
            tags: draft.tags,
            pinned: draft.pinned,
            use_count: 0,
            created_at_secs: now_secs,
            updated_at_secs: now_secs,
        };

        self.snippets.push(snippet.clone());
        self.sort_canonical();
        let _ = self.save_atomic();
        Ok(snippet)
    }

    pub fn update(
        &mut self,
        id: &str,
        draft: SnippetDraft,
        now_secs: i64,
    ) -> Result<Snippet, String> {
        let (title, keyword, shortcut) = self.validate_draft(&draft, Some(id))?;
        let Some(existing) = self.snippets.iter_mut().find(|s| s.id == id) else {
            return Err("Snippet no longer exists.".to_owned());
        };
        existing.title = title;
        existing.keyword = keyword;
        existing.content = draft.content;
        existing.shortcut = shortcut;
        existing.tags = draft.tags;
        existing.pinned = draft.pinned;
        existing.updated_at_secs = now_secs;

        let updated = existing.clone();
        self.sort_canonical();
        let _ = self.save_atomic();
        Ok(updated)
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        if self.snippets.len() != before {
            let _ = self.save_atomic();
            true
        } else {
            false
        }
    }

    pub fn toggle_pin(&mut self, id: &str, now_secs: i64) -> Option<bool> {
        let item = self.snippets.iter_mut().find(|s| s.id == id)?;
        item.pinned = !item.pinned;
        item.updated_at_secs = now_secs;
        let pinned_now = item.pinned;
        self.sort_canonical();
        let _ = self.save_atomic();
        Some(pinned_now)
    }

    pub fn record_use(&mut self, id: &str, now_secs: i64) -> bool {
        let Some(item) = self.snippets.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        item.use_count = item.use_count.saturating_add(1);
        item.updated_at_secs = now_secs;
        self.sort_canonical();
        let _ = self.save_atomic();
        true
    }

    pub fn search(&self, matcher: &mut Matcher, query: &str, filter: SnippetFilter) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self
                .snippets
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| filter.matches(item).then_some(idx))
                .collect();
        }

        let trimmed_lower = trimmed.to_lowercase();
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u8, u32, bool, u64, i64, usize)> = self
            .snippets
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                if !filter.matches(item) {
                    return None;
                }
                let kw_lower = item.keyword.trim().to_lowercase();
                let kw_tier = if !kw_lower.is_empty() && kw_lower == trimmed_lower {
                    3
                } else if !kw_lower.is_empty() && kw_lower.starts_with(&trimmed_lower) {
                    2
                } else if !kw_lower.is_empty() && kw_lower.contains(&trimmed_lower) {
                    1
                } else {
                    0
                };
                let fuzzy_score = best_snippet_score(&pattern, matcher, item, &mut buf);
                if kw_tier == 0 && fuzzy_score.is_none() {
                    return None;
                }
                Some((
                    kw_tier,
                    fuzzy_score.unwrap_or(0),
                    item.pinned,
                    item.use_count,
                    item.updated_at_secs,
                    idx,
                ))
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.4.cmp(&a.4))
                .then_with(|| a.5.cmp(&b.5))
        });

        scored.into_iter().map(|(_, _, _, _, _, idx)| idx).collect()
    }

    pub fn export_json(&self) -> Result<String, String> {
        let payload = PersistedSnippets {
            schema_version: 1,
            snippets: self.snippets.clone(),
        };
        serde_json::to_string_pretty(&payload).map_err(|err| err.to_string())
    }

    pub fn import_json_merge(&mut self, raw: &str, now_secs: i64) -> Result<ImportSummary, String> {
        let parsed: PersistedSnippets =
            serde_json::from_str(raw).map_err(|err| format!("Invalid snippets JSON: {err}"))?;
        let mut summary = ImportSummary::default();

        for mut incoming in parsed.snippets {
            let title = incoming.title.trim().to_owned();
            if title.is_empty() || incoming.content.trim().is_empty() {
                summary.skipped += 1;
                continue;
            }
            let Ok(keyword) = validate_keyword(&incoming.keyword) else {
                summary.skipped += 1;
                continue;
            };
            let shortcut = normalize_shortcut(incoming.shortcut.as_deref());

            let id_clash = !incoming.id.is_empty()
                && self
                    .snippets
                    .iter()
                    .any(|existing| existing.id == incoming.id);
            let kw_clash = !keyword.is_empty()
                && self
                    .snippets
                    .iter()
                    .any(|existing| existing.keyword.eq_ignore_ascii_case(&keyword));
            let sc_clash = shortcut.as_deref().is_some_and(|sc| {
                self.snippets
                    .iter()
                    .any(|existing| existing.shortcut.as_deref() == Some(sc))
            });

            if id_clash || kw_clash || sc_clash {
                summary.skipped += 1;
                continue;
            }

            if incoming.id.trim().is_empty() {
                self.next_seq = self.next_seq.wrapping_add(1);
                incoming.id = format!("snip-{now_secs:x}-{:04x}", self.next_seq);
            }
            incoming.title = title;
            incoming.keyword = keyword;
            incoming.shortcut = shortcut;
            self.snippets.push(incoming);
            summary.added += 1;
        }

        if summary.added > 0 {
            self.sort_canonical();
            let _ = self.save_atomic();
        }
        Ok(summary)
    }

    fn validate_draft(
        &self,
        draft: &SnippetDraft,
        self_id: Option<&str>,
    ) -> Result<(String, String, Option<String>), String> {
        let title = draft.title.trim().to_owned();
        if title.is_empty() {
            return Err("Title cannot be empty.".to_owned());
        }
        if draft.content.trim().is_empty() {
            return Err("Snippet content cannot be empty.".to_owned());
        }

        let keyword = validate_keyword(&draft.keyword).map_err(|err| err.message())?;
        if !keyword.is_empty()
            && self.snippets.iter().any(|existing| {
                Some(existing.id.as_str()) != self_id
                    && existing.keyword.eq_ignore_ascii_case(&keyword)
            })
        {
            return Err(format!("Keyword \"{keyword}\" is already used."));
        }

        let shortcut = normalize_shortcut(draft.shortcut.as_deref());
        if let Some(sc) = shortcut.as_deref()
            && self.snippets.iter().any(|existing| {
                Some(existing.id.as_str()) != self_id && existing.shortcut.as_deref() == Some(sc)
            })
        {
            return Err(format!(
                "Shortcut \"{sc}\" is already used by another snippet."
            ));
        }

        Ok((title, keyword, shortcut))
    }

    fn sort_canonical(&mut self) {
        self.snippets.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at_secs.cmp(&a.updated_at_secs))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    fn save_atomic(&self) -> std::io::Result<()> {
        let Some(dir) = &self.data_dir else {
            return Ok(());
        };
        let payload = PersistedSnippets {
            schema_version: 1,
            snippets: self.snippets.clone(),
        };
        launch_core::write_json_atomic(&dir.join(STORE_FILE), &payload)
    }
}

fn best_snippet_score(
    pattern: &Pattern,
    matcher: &mut Matcher,
    item: &Snippet,
    buf: &mut Vec<char>,
) -> Option<u32> {
    let mut best: Option<u32> = None;
    for field in [item.title.as_str(), item.keyword.as_str()] {
        if !field.is_empty()
            && let Some(s) = pattern.score(Utf32Str::new(field, buf), matcher)
        {
            best = Some(best.map_or(s, |b| b.max(s)));
        }
    }
    for tag in &item.tags {
        if let Some(s) = pattern.score(Utf32Str::new(tag, buf), matcher) {
            best = Some(best.map_or(s, |b| b.max(s)));
        }
    }
    let content_prefix: String = item.content.chars().take(1_024).collect();
    if let Some(s) = pattern.score(Utf32Str::new(&content_prefix, buf), matcher) {
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    best
}
