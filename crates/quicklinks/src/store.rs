use std::path::PathBuf;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::websearch::SearchEngine;
use crate::{Quicklink, QuicklinkDraft, default_quicklinks, now_unix_secs, validate_alias};

const STORE_FILE: &str = "quicklinks.json";
const SCHEMA_VERSION: u32 = 1;

/// Web search preferences, kept in `quicklinks.json` next to the quicklinks they belong with
/// (the same self-contained layout `notes.json` uses), so `crates/core` prefs stay untouched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicklinkSettings {
    #[serde(default)]
    pub default_engine: SearchEngine,
    /// Used when `default_engine` is `Custom`; `{query}` (or `%s`) marks the search terms.
    #[serde(default)]
    pub custom_engine_url: String,
    #[serde(default = "default_true")]
    pub show_web_fallback: bool,
}

fn default_true() -> bool {
    true
}

impl Default for QuicklinkSettings {
    fn default() -> Self {
        Self {
            default_engine: SearchEngine::default(),
            custom_engine_url: String::new(),
            show_web_fallback: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedQuicklinks {
    schema_version: u32,
    #[serde(default)]
    settings: QuicklinkSettings,
    #[serde(default)]
    quicklinks: Vec<Quicklink>,
}

pub struct QuicklinkStore {
    data_dir: Option<PathBuf>,
    quicklinks: Vec<Quicklink>,
    settings: QuicklinkSettings,
    next_seq: u64,
    recovered_from: Option<PathBuf>,
}

impl QuicklinkStore {
    /// Opens `<data_dir>/quicklinks.json`. A missing file seeds the defaults (first run) and
    /// saves them; a corrupt file is copied to `quicklinks.json.corrupt.<secs>`, removed, and
    /// the store starts from the defaults again.
    pub fn open(data_dir: PathBuf) -> Self {
        let path = data_dir.join(STORE_FILE);
        let now = now_unix_secs();
        let mut recovered_from = None;
        let (quicklinks, settings, seed) = match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<PersistedQuicklinks>(&raw) {
                Ok(parsed) => (parsed.quicklinks, parsed.settings, false),
                Err(_) => {
                    let backup = data_dir.join(format!("{STORE_FILE}.corrupt.{now}"));
                    let _ = std::fs::copy(&path, &backup);
                    let _ = std::fs::remove_file(&path);
                    recovered_from = Some(backup);
                    (default_quicklinks(now), QuicklinkSettings::default(), true)
                }
            },
            Err(_) => (default_quicklinks(now), QuicklinkSettings::default(), true),
        };
        let mut store = Self {
            data_dir: Some(data_dir),
            quicklinks: sanitize(quicklinks),
            settings,
            next_seq: 0,
            recovered_from,
        };
        store.next_seq = store.quicklinks.len() as u64;
        store.sort_canonical();
        if seed {
            let _ = store.save_atomic();
        }
        store
    }

    /// In-memory store (tests and headless scenes); never touches disk.
    pub fn in_memory(quicklinks: Vec<Quicklink>) -> Self {
        let mut store = Self {
            data_dir: None,
            next_seq: quicklinks.len() as u64,
            quicklinks: sanitize(quicklinks),
            settings: QuicklinkSettings::default(),
            recovered_from: None,
        };
        store.sort_canonical();
        store
    }

    pub fn items(&self) -> &[Quicklink] {
        &self.quicklinks
    }

    pub fn len(&self) -> usize {
        self.quicklinks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.quicklinks.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Quicklink> {
        self.quicklinks.get(index)
    }

    pub fn get_by_id(&self, id: &str) -> Option<&Quicklink> {
        self.quicklinks.iter().find(|q| q.id == id)
    }

    pub fn settings(&self) -> &QuicklinkSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: QuicklinkSettings) {
        if self.settings != settings {
            self.settings = settings;
            let _ = self.save_atomic();
        }
    }

    /// Path of `quicklinks.json`, `None` for an in-memory store.
    pub fn store_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join(STORE_FILE))
    }

    /// Backup written when a corrupt file was recovered on open.
    pub fn recovered_from(&self) -> Option<&PathBuf> {
        self.recovered_from.as_ref()
    }

    /// Adds `draft` from another collection (an import, another data folder) unless a quicklink
    /// with the same name or link, ignoring case, is already here. An alias that's invalid or
    /// already taken is dropped rather than refusing the link. Whether it was added.
    pub fn merge_in(&mut self, mut draft: QuicklinkDraft, now_secs: i64) -> bool {
        draft.name = draft.name.trim().to_owned();
        draft.url_template = draft.url_template.trim().to_owned();
        if draft.name.is_empty() || draft.url_template.is_empty() {
            return false;
        }
        let dup = self.quicklinks.iter().any(|e| {
            e.url_template.eq_ignore_ascii_case(&draft.url_template)
                || e.name.eq_ignore_ascii_case(&draft.name)
        });
        if dup {
            return false;
        }
        draft.alias = match validate_alias(&draft.alias) {
            Ok(a)
                if !a.is_empty()
                    && !self
                        .quicklinks
                        .iter()
                        .any(|e| e.alias.eq_ignore_ascii_case(&a)) =>
            {
                a
            }
            _ => String::new(),
        };
        self.create(draft, now_secs).is_ok()
    }

    pub fn create(&mut self, draft: QuicklinkDraft, now_secs: i64) -> Result<Quicklink, String> {
        let (name, url, alias) = self.validate(&draft, None)?;
        self.next_seq = self.next_seq.wrapping_add(1);
        let item = Quicklink {
            id: format!("ql-{now_secs:x}-{:04x}", self.next_seq),
            name,
            url_template: url,
            open_with: clean_opt(draft.open_with),
            open_with_name: clean_opt(draft.open_with_name),
            icon: draft.icon,
            alias,
            created_at_secs: now_secs,
            updated_at_secs: now_secs,
        };
        self.quicklinks.push(item.clone());
        self.sort_canonical();
        let _ = self.save_atomic();
        Ok(item)
    }

    pub fn update(
        &mut self,
        id: &str,
        draft: QuicklinkDraft,
        now_secs: i64,
    ) -> Result<Quicklink, String> {
        let (name, url, alias) = self.validate(&draft, Some(id))?;
        let Some(existing) = self.quicklinks.iter_mut().find(|q| q.id == id) else {
            return Err("Quicklink no longer exists.".to_owned());
        };
        existing.name = name;
        existing.url_template = url;
        existing.open_with = clean_opt(draft.open_with);
        existing.open_with_name = clean_opt(draft.open_with_name);
        existing.icon = draft.icon;
        existing.alias = alias;
        existing.updated_at_secs = now_secs;
        let updated = existing.clone();
        self.sort_canonical();
        let _ = self.save_atomic();
        Ok(updated)
    }

    /// Copies a quicklink as "<name> Copy" (alias cleared so it stays unique).
    pub fn duplicate(&mut self, id: &str, now_secs: i64) -> Option<Quicklink> {
        let source = self.get_by_id(id)?.clone();
        let mut draft = QuicklinkDraft::from_quicklink(&source);
        draft.name = format!("{} Copy", source.name);
        draft.alias = String::new();
        self.create(draft, now_secs).ok()
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.quicklinks.len();
        self.quicklinks.retain(|q| q.id != id);
        let changed = self.quicklinks.len() != before;
        if changed {
            let _ = self.save_atomic();
        }
        changed
    }

    /// Fuzzy search over name, alias, URL template and open-with app. Exact alias ranks
    /// first, then alias prefix, then the best fuzzy score. An empty query keeps the
    /// canonical (name) order.
    pub fn search(&self, matcher: &mut Matcher, query: &str) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return (0..self.quicklinks.len()).collect();
        }
        let lower = trimmed.to_lowercase();
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u8, u32, usize)> = self
            .quicklinks
            .iter()
            .enumerate()
            .filter_map(|(idx, q)| {
                let alias = q.alias.to_lowercase();
                let tier = if !alias.is_empty() && alias == lower {
                    2
                } else if !alias.is_empty() && alias.starts_with(&lower) {
                    1
                } else {
                    0
                };
                let app = q.open_with_label().unwrap_or_default();
                let score = [q.name.as_str(), q.alias.as_str(), &q.url_template, &app]
                    .into_iter()
                    .filter(|f| !f.is_empty())
                    .filter_map(|f| pattern.score(Utf32Str::new(f, &mut buf), matcher))
                    .max();
                if tier == 0 && score.is_none() {
                    return None;
                }
                Some((tier, score.unwrap_or(0), idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        scored.into_iter().map(|(_, _, idx)| idx).collect()
    }

    fn validate(
        &self,
        draft: &QuicklinkDraft,
        self_id: Option<&str>,
    ) -> Result<(String, String, String), String> {
        let name = draft.name.trim().to_owned();
        if name.is_empty() {
            return Err("Name can't be empty.".to_owned());
        }
        let url = draft.url_template.trim().to_owned();
        if url.is_empty() {
            return Err("URL can't be empty.".to_owned());
        }
        let alias = validate_alias(&draft.alias)?;
        if !alias.is_empty()
            && self
                .quicklinks
                .iter()
                .any(|q| Some(q.id.as_str()) != self_id && q.alias.eq_ignore_ascii_case(&alias))
        {
            return Err(format!("Alias \"{alias}\" is already used."));
        }
        Ok((name, url, alias))
    }

    fn sort_canonical(&mut self) {
        self.quicklinks.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    fn save_atomic(&self) -> std::io::Result<()> {
        let Some(dir) = &self.data_dir else {
            return Ok(());
        };
        let payload = PersistedQuicklinks {
            schema_version: SCHEMA_VERSION,
            settings: self.settings.clone(),
            quicklinks: self.quicklinks.clone(),
        };
        launch_core::write_json_atomic(&dir.join(STORE_FILE), &payload)
    }
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Drops entries with empty or duplicate ids, names or URLs (hand-edited files).
fn sanitize(items: Vec<Quicklink>) -> Vec<Quicklink> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|q| {
            !q.id.trim().is_empty()
                && !q.name.trim().is_empty()
                && !q.url_template.trim().is_empty()
                && seen.insert(q.id.clone())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QuicklinkIcon;
    use nucleo_matcher::Config;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "launch-quicklinks-{label}-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn draft(name: &str, url: &str, alias: &str) -> QuicklinkDraft {
        QuicklinkDraft {
            name: name.into(),
            url_template: url.into(),
            alias: alias.into(),
            ..QuicklinkDraft::default()
        }
    }

    #[test]
    fn first_run_seeds_defaults_and_round_trips() {
        let dir = temp_dir("roundtrip");
        let mut store = QuicklinkStore::open(dir.clone());
        assert_eq!(store.len(), default_quicklinks(0).len(), "defaults seeded");
        assert!(dir.join(STORE_FILE).exists(), "seed saved");
        let created = store
            .create(
                QuicklinkDraft {
                    open_with: Some("com.apple.Safari".into()),
                    open_with_name: Some("Safari".into()),
                    icon: QuicklinkIcon::Globe,
                    ..draft("Maps", "https://maps.apple.com/?q={argument}", "map")
                },
                10,
            )
            .expect("create");
        let mut settings = store.settings().clone();
        settings.default_engine = SearchEngine::Kagi;
        settings.show_web_fallback = false;
        store.set_settings(settings.clone());

        let reopened = QuicklinkStore::open(dir.clone());
        assert_eq!(reopened.len(), default_quicklinks(0).len() + 1);
        assert_eq!(reopened.get_by_id(&created.id), Some(&created));
        assert_eq!(reopened.settings(), &settings);

        let raw = std::fs::read_to_string(dir.join(STORE_FILE)).expect("file");
        assert!(raw.contains("\"schema_version\": 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_everything_does_not_reseed() {
        let dir = temp_dir("noreseed");
        let mut store = QuicklinkStore::open(dir.clone());
        let ids: Vec<String> = store.items().iter().map(|q| q.id.clone()).collect();
        for id in ids {
            assert!(store.delete(&id));
        }
        assert!(QuicklinkStore::open(dir.clone()).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_backed_up_and_recovered() {
        let dir = temp_dir("corrupt");
        std::fs::write(dir.join(STORE_FILE), "{ not json").expect("write");
        let store = QuicklinkStore::open(dir.clone());
        assert_eq!(
            store.len(),
            default_quicklinks(0).len(),
            "falls back to defaults"
        );
        let backup = store.recovered_from().expect("backup path").clone();
        assert!(backup.exists());
        assert_eq!(
            std::fs::read_to_string(&backup).expect("backup"),
            "{ not json"
        );
        assert!(QuicklinkStore::open(dir.clone()).recovered_from().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validation_alias_uniqueness_and_duplicate() {
        let mut store = QuicklinkStore::in_memory(Vec::new());
        assert!(store.create(draft("", "https://a", ""), 1).is_err());
        assert!(store.create(draft("A", " ", ""), 1).is_err());
        let a = store.create(draft("A", "https://a", "aa"), 1).expect("a");
        assert!(store.create(draft("B", "https://b", "AA"), 1).is_err());
        assert!(store.create(draft("B", "https://b", "a a"), 1).is_err());
        assert!(
            store
                .update(&a.id, draft("A2", "https://a2", "aa"), 2)
                .is_ok()
        );
        let copy = store.duplicate(&a.id, 3).expect("dup");
        assert_eq!(copy.name, "A2 Copy");
        assert!(copy.alias.is_empty());
        assert_ne!(copy.id, a.id);
    }

    #[test]
    fn search_ranks_exact_alias_first() {
        let store = QuicklinkStore::in_memory(crate::sample_quicklinks());
        let mut m = Matcher::new(Config::DEFAULT);
        let hits = store.search(&mut m, "gh");
        assert_eq!(store.items()[hits[0]].alias, "gh");
        let hits = store.search(&mut m, "crates");
        assert_eq!(store.items()[hits[0]].name, "Search crates.io");
        let hits = store.search(&mut m, "safari");
        assert_eq!(store.items()[hits[0]].name, "Rust std docs");
        assert_eq!(store.search(&mut m, "").len(), store.len());
    }
}
