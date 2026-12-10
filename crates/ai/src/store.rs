//! `<data_dir>/ai_conversations.json`: saved Quick AI conversations with pinning and retention.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::now_unix_secs;

pub const STORE_FILE: &str = "ai_conversations.json";
pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_CONVERSATIONS: usize = 500;
pub const UNTITLED: &str = "New Conversation";
const TITLE_MAX_CHARS: usize = 80;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTurn {
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub created_at_secs: i64,
    /// Text the question is about (a clipboard entry), sent along with `prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

impl AiTurn {
    /// What the model receives for this turn: the prompt, plus its context in a fence.
    pub fn request_content(&self) -> String {
        prompt_with_context(&self.prompt, self.context.as_deref())
    }
}

/// `prompt`, then `context` (when there is one) in a code fence longer than any run of
/// backticks inside it, so the text can never close the fence early.
pub fn prompt_with_context(prompt: &str, context: Option<&str>) -> String {
    let Some(context) = context.filter(|c| !c.trim().is_empty()) else {
        return prompt.to_owned();
    };
    let longest = context.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!(
        "{prompt}\n\nText:\n{fence}\n{}\n{fence}",
        context.trim_end()
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConversation {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub turns: Vec<AiTurn>,
    #[serde(default)]
    pub created_at_secs: i64,
    #[serde(default)]
    pub updated_at_secs: i64,
}

impl AiConversation {
    pub fn last_response(&self) -> Option<&str> {
        self.turns
            .iter()
            .rev()
            .find(|t| !t.response.trim().is_empty())
            .map(|t| t.response.as_str())
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        for (idx, turn) in self.turns.iter().enumerate() {
            if idx > 0 {
                out.push_str("\n\n---\n\n");
            }
            out.push_str("## ");
            out.push_str(turn.prompt.trim());
            if let Some(context) = turn.context.as_deref().filter(|c| !c.trim().is_empty()) {
                out.push_str("\n\n");
                out.push_str(&prompt_with_context("", Some(context))[2..]);
            }
            if !turn.response.trim().is_empty() {
                out.push_str("\n\n");
                out.push_str(turn.response.trim());
            } else if let Some(err) = &turn.error {
                out.push_str("\n\nError: ");
                out.push_str(err.trim());
            }
        }
        out
    }
}

pub fn derive_title(prompt: &str) -> String {
    let Some(line) = prompt.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return UNTITLED.to_owned();
    };
    let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return UNTITLED.to_owned();
    }
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(TITLE_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

#[derive(Serialize, Deserialize)]
struct Persisted {
    schema_version: u32,
    #[serde(default)]
    conversations: Vec<AiConversation>,
}

pub struct AiConversationStore {
    data_dir: Option<PathBuf>,
    conversations: Vec<AiConversation>,
    retention_days: u32,
    next_seq: u64,
    recovered_from: Option<PathBuf>,
}

impl AiConversationStore {
    /// Opens `<data_dir>/ai_conversations.json`, recovering corrupt files and applying retention.
    pub fn open(data_dir: PathBuf, retention_days: u32, now_secs: i64) -> Self {
        let path = data_dir.join(STORE_FILE);
        let mut parsed = None;
        let mut recovered_from = None;
        if let Ok(raw) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<Persisted>(&raw) {
                Ok(p) => parsed = Some(p),
                Err(_) => {
                    let backup = data_dir.join(format!("{STORE_FILE}.corrupt.{}", now_unix_secs()));
                    if std::fs::copy(&path, &backup).is_ok() {
                        let _ = std::fs::remove_file(&path);
                        recovered_from = Some(backup);
                    }
                }
            }
        }
        let mut store = Self::from_parts(Some(data_dir), parsed, retention_days);
        store.recovered_from = recovered_from;
        if store.prune(now_secs) > 0 {
            let _ = store.save_atomic();
        }
        store
    }

    /// Store without disk persistence (tests and headless scenes).
    pub fn in_memory(conversations: Vec<AiConversation>) -> Self {
        Self::from_parts(
            None,
            Some(Persisted {
                schema_version: SCHEMA_VERSION,
                conversations,
            }),
            0,
        )
    }

    fn from_parts(
        data_dir: Option<PathBuf>,
        parsed: Option<Persisted>,
        retention_days: u32,
    ) -> Self {
        let mut conversations = parsed.map_or_else(Vec::new, |p| p.conversations);
        conversations.retain(|c| !c.id.trim().is_empty());
        let mut seen = HashSet::new();
        conversations.retain(|c| seen.insert(c.id.clone()));
        for conv in &mut conversations {
            if conv.title.trim().is_empty() {
                let first_prompt = conv.turns.first().map_or("", |t| t.prompt.as_str());
                conv.title = derive_title(first_prompt);
            }
        }
        let mut store = Self {
            data_dir,
            next_seq: conversations.len() as u64,
            conversations,
            retention_days: retention_days.min(3_650),
            recovered_from: None,
        };
        store.sort_canonical();
        store
    }

    /// Conversations in canonical order: pinned first, then most recently updated.
    pub fn conversations(&self) -> &[AiConversation] {
        &self.conversations
    }

    pub fn len(&self) -> usize {
        self.conversations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.conversations.is_empty()
    }

    pub fn pinned_count(&self) -> usize {
        self.conversations.iter().filter(|c| c.pinned).count()
    }

    pub fn get(&self, id: &str) -> Option<&AiConversation> {
        self.conversations.iter().find(|c| c.id == id)
    }

    pub fn store_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join(STORE_FILE))
    }

    pub fn retention_days(&self) -> u32 {
        self.retention_days
    }

    pub fn recovered_from(&self) -> Option<&Path> {
        self.recovered_from.as_deref()
    }

    pub fn fresh_id(&mut self, now_secs: i64) -> String {
        loop {
            self.next_seq = self.next_seq.wrapping_add(1);
            let id = format!("ai-{now_secs:x}-{:04x}", self.next_seq);
            if self.get(&id).is_none() {
                return id;
            }
        }
    }

    pub fn upsert(&mut self, mut conv: AiConversation, now_secs: i64) {
        if conv.title.trim().is_empty() {
            let first_prompt = conv.turns.first().map_or("", |t| t.prompt.as_str());
            conv.title = derive_title(first_prompt);
        }
        if conv.created_at_secs == 0 {
            conv.created_at_secs = now_secs;
        }
        if conv.updated_at_secs == 0 {
            conv.updated_at_secs = now_secs;
        }
        if let Some(existing) = self.conversations.iter_mut().find(|c| c.id == conv.id) {
            *existing = conv;
        } else {
            self.conversations.push(conv);
        }
        self.sort_canonical();
        self.prune(now_secs);
        let _ = self.save_atomic();
    }

    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let conv = self.conversations.iter_mut().find(|c| c.id == id)?;
        conv.pinned = !conv.pinned;
        let pinned = conv.pinned;
        self.sort_canonical();
        let _ = self.save_atomic();
        Some(pinned)
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.conversations.len();
        self.conversations.retain(|c| c.id != id);
        if self.conversations.len() == before {
            return false;
        }
        let _ = self.save_atomic();
        true
    }

    pub fn clear_unpinned(&mut self) -> usize {
        let before = self.conversations.len();
        self.conversations.retain(|c| c.pinned);
        let removed = before.saturating_sub(self.conversations.len());
        if removed > 0 {
            let _ = self.save_atomic();
        }
        removed
    }

    pub fn set_retention_days(&mut self, days: u32, now_secs: i64) -> usize {
        self.retention_days = days.min(3_650);
        let removed = self.prune(now_secs);
        if removed > 0 {
            let _ = self.save_atomic();
        }
        removed
    }

    /// Removes expired unpinned conversations and enforces `MAX_CONVERSATIONS` on unpinned rows.
    /// Pinned conversations are never automatically removed.
    pub fn prune(&mut self, now_secs: i64) -> usize {
        let before = self.conversations.len();
        if self.retention_days > 0 {
            let cutoff = now_secs.saturating_sub(i64::from(self.retention_days) * 86_400);
            self.conversations
                .retain(|c| c.pinned || c.updated_at_secs >= cutoff);
        }
        self.sort_canonical();
        while self.conversations.len() > MAX_CONVERSATIONS {
            let Some(pos) = self.conversations.iter().rposition(|c| !c.pinned) else {
                break;
            };
            self.conversations.remove(pos);
        }
        before.saturating_sub(self.conversations.len())
    }

    /// Indices into [`Self::conversations`] matching `query` (and `pinned_only`).
    pub fn search(&self, matcher: &mut Matcher, query: &str, pinned_only: bool) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self
                .conversations
                .iter()
                .enumerate()
                .filter(|(_, c)| !pinned_only || c.pinned)
                .map(|(idx, _)| idx)
                .collect();
        }

        let needle = trimmed.to_lowercase();
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u8, u32, bool, i64, usize)> = self
            .conversations
            .iter()
            .enumerate()
            .filter(|(_, c)| !pinned_only || c.pinned)
            .filter_map(|(idx, conv)| {
                let title_lower = conv.title.to_lowercase();
                let title_score = pattern.score(Utf32Str::new(&conv.title, &mut buf), matcher);
                let body_score = conv
                    .turns
                    .iter()
                    .flat_map(|t| {
                        [t.prompt.as_str(), t.model.as_str()]
                            .into_iter()
                            .chain(t.response.lines().take(200))
                    })
                    .filter(|s| !s.trim().is_empty())
                    .filter_map(|line| pattern.score(Utf32Str::new(line, &mut buf), matcher))
                    .max();
                let body_substr = conv.turns.iter().any(|t| {
                    t.prompt.to_lowercase().contains(&needle)
                        || t.response.to_lowercase().contains(&needle)
                });
                let tier = if title_lower.contains(&needle) {
                    3
                } else if title_score.is_some() {
                    2
                } else if body_score.is_some() || body_substr {
                    1
                } else {
                    return None;
                };
                let score = title_score.unwrap_or(0).max(body_score.unwrap_or(0));
                Some((tier, score, conv.pinned, conv.updated_at_secs, idx))
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.4.cmp(&b.4))
        });
        scored.into_iter().map(|s| s.4).collect()
    }

    fn sort_canonical(&mut self) {
        self.conversations.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at_secs.cmp(&a.updated_at_secs))
                .then_with(|| b.created_at_secs.cmp(&a.created_at_secs))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    fn save_atomic(&self) -> std::io::Result<()> {
        let Some(dir) = &self.data_dir else {
            return Ok(());
        };
        let payload = Persisted {
            schema_version: SCHEMA_VERSION,
            conversations: self.conversations.clone(),
        };
        launch_core::write_json_atomic(&dir.join(STORE_FILE), &payload)
    }
}

/// Deterministic conversations for headless scenes and tests.
pub fn sample_conversations(now_secs: i64) -> Vec<AiConversation> {
    vec![
        AiConversation {
            id: "ai-sample-1".to_owned(),
            title: "Rust trait objects vs generics".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            pinned: true,
            turns: vec![
                AiTurn {
                    context: None,
                    prompt: "When should I pick `impl Trait` over `Box<dyn Trait>` in Rust?"
                        .to_owned(),
                    response: "Use **`impl Trait`** (static dispatch) when you know the concrete type at compile time and want zero-cost inlining.\n\nUse **`Box<dyn Trait>`** (dynamic dispatch) when:\n- Storing **heterogeneous types** in a `Vec<Box<dyn Handler>>`\n- Keeping compile times and binary size smaller across module boundaries\n\n```rust\nlet handlers: Vec<Box<dyn Fn()>> = vec![Box::new(|| println!(\"hi\"))];\n```".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now_secs - 3_600,
                },
                AiTurn {
                    context: None,
                    prompt: "Does `dyn Trait` require object safety?".to_owned(),
                    response: "Yes—all methods on a `dyn` trait must be *dyn-compatible*: no generic type parameters on methods, and no bare `Self` return types.".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now_secs - 3_400,
                },
            ],
            created_at_secs: now_secs - 3_600,
            updated_at_secs: now_secs - 3_400,
        },
        AiConversation {
            id: "ai-sample-2".to_owned(),
            title: "HTTP status 429 backoff header".to_owned(),
            model: "google/gemini-2.5-flash".to_owned(),
            pinned: false,
            turns: vec![AiTurn {
                context: None,
                prompt: "What header tells HTTP clients how long to wait after a 429?".to_owned(),
                response: "Look for **`Retry-After`**, which is either a number of seconds (`Retry-After: 30`) or an HTTP-date timestamp.".to_owned(),
                model: "google/gemini-2.5-flash".to_owned(),
                error: None,
                created_at_secs: now_secs - 7_200,
            }],
            created_at_secs: now_secs - 7_200,
            updated_at_secs: now_secs - 7_200,
        },
        AiConversation {
            id: "ai-sample-3".to_owned(),
            title: "Find largest files in directory".to_owned(),
            model: "llama3.2".to_owned(),
            pinned: false,
            turns: vec![AiTurn {
                context: None,
                prompt: "Quick macOS terminal command for top 10 largest files here?".to_owned(),
                response: "Run `du -ah . | sort -hr | head -n 10` in the target folder.".to_owned(),
                model: "llama3.2".to_owned(),
                error: None,
                created_at_secs: now_secs - 172_800,
            }],
            created_at_secs: now_secs - 172_800,
            updated_at_secs: now_secs - 172_800,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn context_is_fenced_past_its_own_backticks() {
        assert_eq!(prompt_with_context("Hi", None), "Hi");
        assert_eq!(prompt_with_context("Hi", Some("  ")), "Hi");
        assert_eq!(
            prompt_with_context("Summarize", Some("a b\n")),
            "Summarize\n\nText:\n```\na b\n```"
        );
        let tricky = "x ```` y";
        let out = prompt_with_context("Explain", Some(tricky));
        assert!(out.contains("`````\nx ```` y\n`````"), "{out}");
        let turn = AiTurn {
            prompt: "Fix".into(),
            context: Some("teh".into()),
            ..AiTurn::default()
        };
        assert_eq!(turn.request_content(), "Fix\n\nText:\n```\nteh\n```");
    }

    use super::*;
    use nucleo_matcher::Config;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let unique = format!(
                "launch-ai-store-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mk_conv(id: &str, prompt: &str, updated: i64, pinned: bool) -> AiConversation {
        AiConversation {
            id: id.to_owned(),
            title: String::new(),
            model: "gpt-4o-mini".to_owned(),
            pinned,
            turns: vec![AiTurn {
                context: None,
                prompt: prompt.to_owned(),
                response: format!("Reply to {prompt}"),
                model: "gpt-4o-mini".to_owned(),
                error: None,
                created_at_secs: updated,
            }],
            created_at_secs: updated,
            updated_at_secs: updated,
        }
    }

    #[test]
    fn round_trips_pins_retention_and_clear_unpinned() {
        let dir = TempDir::new("roundtrip");
        let now = 1_800_000_000_i64;
        {
            let mut store = AiConversationStore::open(dir.0.clone(), 7, now);
            assert!(store.is_empty());

            // Older than 7 days, unpinned -> will be pruned immediately on upsert/open.
            let old_unpinned = mk_conv("old-unpinned", "Old chat", now - 8 * 86_400, false);
            // Older than 7 days, pinned -> must survive retention pruning.
            let old_pinned = mk_conv("old-pinned", "Keep forever", now - 30 * 86_400, true);
            // Recent unpinned.
            let recent = mk_conv("recent", "Recent question", now - 3_600, false);

            store.upsert(old_unpinned, now);
            store.upsert(old_pinned, now);
            store.upsert(recent, now);

            assert_eq!(store.len(), 2);
            assert_eq!(store.pinned_count(), 1);
            assert_eq!(store.conversations()[0].id, "old-pinned");
            assert_eq!(store.conversations()[1].id, "recent");
        }

        let mut reopened = AiConversationStore::open(dir.0.clone(), 7, now);
        assert_eq!(reopened.len(), 2);
        assert_eq!(reopened.conversations()[0].title, "Keep forever");

        // Tightening retention to 1 day leaves the recent 1h chat and pinned chat.
        assert_eq!(reopened.set_retention_days(1, now), 0);
        // Advancing time by 2 days drops `recent` while preserving `old-pinned`.
        assert_eq!(reopened.prune(now + 2 * 86_400), 1);
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened.conversations()[0].id, "old-pinned");

        // Add another unpinned and test toggle_pin + clear_unpinned.
        reopened.upsert(mk_conv("temp", "Temp chat", now, false), now);
        assert_eq!(reopened.toggle_pin("temp"), Some(true));
        assert_eq!(reopened.pinned_count(), 2);
        assert_eq!(reopened.toggle_pin("temp"), Some(false));
        assert_eq!(reopened.clear_unpinned(), 1);
        assert_eq!(reopened.len(), 1);
        assert_eq!(reopened.conversations()[0].id, "old-pinned");
    }

    #[test]
    fn corrupt_file_is_backed_up_and_cap_preserves_pinned() {
        let dir = TempDir::new("corrupt");
        std::fs::write(dir.0.join(STORE_FILE), "{ broken json").unwrap();
        let now = 1_800_000_000_i64;
        let mut store = AiConversationStore::open(dir.0.clone(), 0, now);
        assert!(store.is_empty());
        assert!(store.recovered_from().is_some_and(|p| p.exists()));

        store.upsert(mk_conv("pin-1", "Pinned anchor", now - 9_999, true), now);
        for i in 0..(MAX_CONVERSATIONS + 5) {
            store.upsert(
                mk_conv(&format!("u-{i}"), "Item", now + i as i64, false),
                now + i as i64,
            );
        }
        assert_eq!(store.len(), MAX_CONVERSATIONS);
        assert!(store.get("pin-1").is_some(), "pinned item never evicted");
    }

    #[test]
    fn search_ranks_title_over_body_and_supports_pinned_filter() {
        let now = 1_800_000_000_i64;
        let store = AiConversationStore::in_memory(sample_conversations(now));
        let mut matcher = Matcher::new(Config::DEFAULT);

        assert_eq!(store.search(&mut matcher, "", false), vec![0, 1, 2]);
        assert_eq!(store.search(&mut matcher, "", true), vec![0]);

        let hits = store.search(&mut matcher, "Retry-After", false);
        assert_eq!(hits[0], 1);

        let hits = store.search(&mut matcher, "Rust", false);
        assert_eq!(hits[0], 0);

        let mut ranked_store = AiConversationStore::in_memory(vec![
            mk_conv("body-hit", "General HTTP tips", now, false),
            mk_conv("title-hit", "Custom timeout guide", now - 100, false),
        ]);
        ranked_store.upsert(
            AiConversation {
                id: "body-hit".to_owned(),
                title: "General HTTP tips".to_owned(),
                model: "gpt-4o-mini".to_owned(),
                pinned: false,
                turns: vec![AiTurn {
                    context: None,
                    prompt: "Details".to_owned(),
                    response: "Mentions timeout handling in the body.".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now,
                }],
                created_at_secs: now,
                updated_at_secs: now,
            },
            now,
        );
        let hits = ranked_store.search(&mut matcher, "timeout", false);
        assert_eq!(
            ranked_store.conversations()[hits[0]].id,
            "title-hit",
            "title match must outrank newer body-only match"
        );
    }
}
