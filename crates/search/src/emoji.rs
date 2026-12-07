use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use launch_core::ClipboardPrimaryAction;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

const STORE_FILE: &str = "emoji.json";
const MAX_FREQUENT_ALL: usize = 16;
const MAX_FREQUENT_ONLY: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EmojiCategory {
    #[default]
    All,
    Pinned,
    FrequentlyUsed,
    SmileysAndEmotion,
    PeopleAndBody,
    AnimalsAndNature,
    FoodAndDrink,
    TravelAndPlaces,
    Activities,
    Objects,
    Symbols,
    Flags,
    Arrows,
    Geometric,
    Math,
    Currency,
    Punctuation,
    Technical,
    Greek,
}

impl EmojiCategory {
    pub const ALL: [EmojiCategory; 19] = [
        Self::All,
        Self::Pinned,
        Self::FrequentlyUsed,
        Self::SmileysAndEmotion,
        Self::PeopleAndBody,
        Self::AnimalsAndNature,
        Self::FoodAndDrink,
        Self::TravelAndPlaces,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
        Self::Arrows,
        Self::Geometric,
        Self::Math,
        Self::Currency,
        Self::Punctuation,
        Self::Technical,
        Self::Greek,
    ];

    pub const BROWSE_CATEGORIES: [EmojiCategory; 16] = [
        Self::SmileysAndEmotion,
        Self::PeopleAndBody,
        Self::AnimalsAndNature,
        Self::FoodAndDrink,
        Self::TravelAndPlaces,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
        Self::Arrows,
        Self::Geometric,
        Self::Math,
        Self::Currency,
        Self::Punctuation,
        Self::Technical,
        Self::Greek,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pinned => "pinned",
            Self::FrequentlyUsed => "frequent",
            Self::SmileysAndEmotion => "smileys",
            Self::PeopleAndBody => "people",
            Self::AnimalsAndNature => "animals",
            Self::FoodAndDrink => "food",
            Self::TravelAndPlaces => "travel",
            Self::Activities => "activities",
            Self::Objects => "objects",
            Self::Symbols => "symbols",
            Self::Flags => "flags",
            Self::Arrows => "arrows",
            Self::Geometric => "geometric",
            Self::Math => "math",
            Self::Currency => "currency",
            Self::Punctuation => "punctuation",
            Self::Technical => "technical",
            Self::Greek => "greek",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All Categories",
            Self::Pinned => "Pinned",
            Self::FrequentlyUsed => "Frequently Used",
            Self::SmileysAndEmotion => "Smileys & Emotion",
            Self::PeopleAndBody => "People & Body",
            Self::AnimalsAndNature => "Animals & Nature",
            Self::FoodAndDrink => "Food & Drink",
            Self::TravelAndPlaces => "Travel & Places",
            Self::Activities => "Activities",
            Self::Objects => "Objects",
            Self::Symbols => "Symbols",
            Self::Flags => "Flags",
            Self::Arrows => "Arrows",
            Self::Geometric => "Geometric & Shapes",
            Self::Math => "Math",
            Self::Currency => "Currency",
            Self::Punctuation => "Punctuation",
            Self::Technical => "Technical & Keyboard",
            Self::Greek => "Greek & Letterlike",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&c| c == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&c| c == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    const fn from_emojis_group(group: emojis::Group) -> Self {
        match group {
            emojis::Group::SmileysAndEmotion => Self::SmileysAndEmotion,
            emojis::Group::PeopleAndBody => Self::PeopleAndBody,
            emojis::Group::AnimalsAndNature => Self::AnimalsAndNature,
            emojis::Group::FoodAndDrink => Self::FoodAndDrink,
            emojis::Group::TravelAndPlaces => Self::TravelAndPlaces,
            emojis::Group::Activities => Self::Activities,
            emojis::Group::Objects => Self::Objects,
            emojis::Group::Symbols => Self::Symbols,
            emojis::Group::Flags => Self::Flags,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinTonePref {
    #[default]
    Default,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl SkinTonePref {
    pub const ALL: [SkinTonePref; 6] = [
        Self::Default,
        Self::Light,
        Self::MediumLight,
        Self::Medium,
        Self::MediumDark,
        Self::Dark,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Light => "Light",
            Self::MediumLight => "Medium-Light",
            Self::Medium => "Medium",
            Self::MediumDark => "Medium-Dark",
            Self::Dark => "Dark",
        }
    }

    pub const fn swatch(self) -> &'static str {
        match self {
            Self::Default => "🟡",
            Self::Light => "🏻",
            Self::MediumLight => "🏼",
            Self::Medium => "🏽",
            Self::MediumDark => "🏾",
            Self::Dark => "🏿",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub const fn to_emojis_tone(self) -> emojis::SkinTone {
        match self {
            Self::Default => emojis::SkinTone::Default,
            Self::Light => emojis::SkinTone::Light,
            Self::MediumLight => emojis::SkinTone::MediumLight,
            Self::Medium => emojis::SkinTone::Medium,
            Self::MediumDark => emojis::SkinTone::MediumDark,
            Self::Dark => emojis::SkinTone::Dark,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EmojiEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub display_name: String,
    pub shortcodes: Vec<&'static str>,
    pub keywords: &'static [&'static str],
    pub category: EmojiCategory,
    pub is_unicode_symbol: bool,
    emoji_ref: Option<&'static emojis::Emoji>,
    max_version: emojis::EmojiVersion,
}

impl EmojiEntry {
    pub fn supports_skin_tone(&self) -> bool {
        self.emoji_ref.is_some_and(|e| e.skin_tone().is_some())
    }

    pub fn glyph_for(&self, tone: SkinTonePref) -> &'static str {
        if tone == SkinTonePref::Default {
            return self.id;
        }
        self.emoji_ref
            .and_then(|e| e.with_skin_tone(tone.to_emojis_tone()))
            .filter(|e| e.emoji_version() <= self.max_version)
            .map_or(self.id, emojis::Emoji::as_str)
    }

    pub fn primary_shortcode(&self) -> Option<String> {
        self.shortcodes.first().map(|s| format!(":{s}:"))
    }

    pub fn unicode_codepoints(&self, tone: SkinTonePref) -> String {
        self.glyph_for(tone)
            .chars()
            .map(|c| format!("U+{:04X}", c as u32))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiSection {
    pub title: &'static str,
    pub indices: Vec<usize>,
}

pub struct EmojiCatalog {
    entries: Vec<EmojiEntry>,
    by_id: HashMap<&'static str, usize>,
    by_category: HashMap<EmojiCategory, Vec<usize>>,
}

impl Default for EmojiCatalog {
    fn default() -> Self {
        Self::new(17, 0)
    }
}

impl EmojiCatalog {
    pub fn new(max_major: u32, max_minor: u32) -> Self {
        let max_version = emojis::EmojiVersion::new(max_major, max_minor);
        let mut entries = Vec::with_capacity(2_200);
        let mut by_id = HashMap::with_capacity(2_200);
        let mut by_category: HashMap<EmojiCategory, Vec<usize>> = HashMap::new();

        for e in emojis::iter() {
            if e.emoji_version() > max_version {
                continue;
            }
            let id = e.as_str();
            let category = EmojiCategory::from_emojis_group(e.group());
            let idx = entries.len();
            let entry = EmojiEntry {
                id,
                name: e.name(),
                display_name: title_case(e.name()),
                shortcodes: e.shortcodes().collect(),
                keywords: extra_emoji_keywords(id),
                category,
                is_unicode_symbol: false,
                emoji_ref: Some(e),
                max_version,
            };
            entries.push(entry);
            by_id.insert(id, idx);
            by_category.entry(category).or_default().push(idx);
        }

        for sym in UNICODE_SYMBOLS {
            if by_id.contains_key(sym.glyph) {
                continue;
            }
            let idx = entries.len();
            let entry = EmojiEntry {
                id: sym.glyph,
                name: sym.name,
                display_name: title_case(sym.name),
                shortcodes: Vec::new(),
                keywords: sym.keywords,
                category: sym.category,
                is_unicode_symbol: true,
                emoji_ref: None,
                max_version,
            };
            entries.push(entry);
            by_id.insert(sym.glyph, idx);
            by_category.entry(sym.category).or_default().push(idx);
        }

        Self {
            entries,
            by_id,
            by_category,
        }
    }

    pub fn entries(&self) -> &[EmojiEntry] {
        &self.entries
    }

    pub fn entry(&self, idx: usize) -> Option<&EmojiEntry> {
        self.entries.get(idx)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn browse_sections(
        &self,
        category: EmojiCategory,
        store: &EmojiStore,
        now_secs: i64,
    ) -> Vec<EmojiSection> {
        let mut sections = Vec::new();
        match category {
            EmojiCategory::All => {
                let pinned_indices: Vec<usize> = store
                    .pinned()
                    .iter()
                    .filter_map(|id| self.index_of(id))
                    .collect();
                if !pinned_indices.is_empty() {
                    sections.push(EmojiSection {
                        title: "Pinned",
                        indices: pinned_indices,
                    });
                }

                let pinned_set: HashSet<&str> = store.pinned().iter().map(String::as_str).collect();
                let frequent_indices: Vec<usize> = store
                    .frequently_used_ids(MAX_FREQUENT_ALL + pinned_set.len(), now_secs)
                    .into_iter()
                    .filter(|id| !pinned_set.contains(*id))
                    .filter_map(|id| self.index_of(id))
                    .take(MAX_FREQUENT_ALL)
                    .collect();
                if !frequent_indices.is_empty() {
                    sections.push(EmojiSection {
                        title: "Frequently Used",
                        indices: frequent_indices,
                    });
                }

                for &cat in &EmojiCategory::BROWSE_CATEGORIES {
                    if let Some(indices) = self.by_category.get(&cat)
                        && !indices.is_empty()
                    {
                        sections.push(EmojiSection {
                            title: cat.label(),
                            indices: indices.clone(),
                        });
                    }
                }
            }
            EmojiCategory::Pinned => {
                let indices: Vec<usize> = store
                    .pinned()
                    .iter()
                    .filter_map(|id| self.index_of(id))
                    .collect();
                if !indices.is_empty() {
                    sections.push(EmojiSection {
                        title: "Pinned",
                        indices,
                    });
                }
            }
            EmojiCategory::FrequentlyUsed => {
                let indices: Vec<usize> = store
                    .frequently_used_ids(MAX_FREQUENT_ONLY, now_secs)
                    .into_iter()
                    .filter_map(|id| self.index_of(id))
                    .collect();
                if !indices.is_empty() {
                    sections.push(EmojiSection {
                        title: "Frequently Used",
                        indices,
                    });
                }
            }
            specific => {
                if let Some(indices) = self.by_category.get(&specific)
                    && !indices.is_empty()
                {
                    sections.push(EmojiSection {
                        title: specific.label(),
                        indices: indices.clone(),
                    });
                }
            }
        }
        sections
    }

    pub fn search(
        &self,
        query: &str,
        category: EmojiCategory,
        store: &EmojiStore,
        now_secs: i64,
    ) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self
                .browse_sections(category, store, now_secs)
                .into_iter()
                .flat_map(|s| s.indices)
                .collect();
        }

        let q_lower = trimmed.to_lowercase();
        let q_clean = q_lower.trim_matches(':');
        let tokens: Vec<&str> = q_lower.split_whitespace().collect();
        if tokens.is_empty() {
            return Vec::new();
        }

        let pinned_set: HashSet<&str> = store.pinned().iter().map(String::as_str).collect();
        let allowed_set: Option<HashSet<usize>> = match category {
            EmojiCategory::Pinned => Some(
                store
                    .pinned()
                    .iter()
                    .filter_map(|id| self.index_of(id))
                    .collect(),
            ),
            EmojiCategory::FrequentlyUsed => Some(
                store
                    .usage
                    .keys()
                    .filter_map(|id| self.index_of(id.as_str()))
                    .collect(),
            ),
            _ => None,
        };

        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut char_buf = Vec::new();
        let token_patterns: Vec<Option<Pattern>> = tokens
            .iter()
            .map(|tok| {
                let clean = tok.trim_matches(':');
                if clean.chars().count() >= 2 {
                    Some(Pattern::parse(
                        clean,
                        CaseMatching::Ignore,
                        Normalization::Smart,
                    ))
                } else {
                    None
                }
            })
            .collect();

        type SearchRank = (u8, bool, u8, Reverse<bool>, Reverse<u64>, usize);
        let mut scored: Vec<(SearchRank, usize)> = Vec::new();

        for (idx, entry) in self.entries.iter().enumerate() {
            if let Some(allowed) = &allowed_set {
                if !allowed.contains(&idx) {
                    continue;
                }
            } else if !matches!(
                category,
                EmojiCategory::All | EmojiCategory::Pinned | EmojiCategory::FrequentlyUsed
            ) && entry.category != category
            {
                continue;
            }

            let mut worst_tier = 0u8;
            let mut matched = true;
            for (tok_idx, tok) in tokens.iter().enumerate() {
                if let Some(tier) = match_token(
                    entry,
                    tok,
                    store.skin_tone,
                    token_patterns[tok_idx].as_ref(),
                    &mut matcher,
                    &mut char_buf,
                ) {
                    worst_tier = worst_tier.max(tier);
                } else {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }

            // Promote full-phrase exact name/keyword/shortcode matches ahead of partial token hits.
            if !q_clean.is_empty() {
                if entry.shortcodes.contains(&q_clean) {
                    worst_tier = worst_tier.min(1);
                } else if entry.name == q_clean || entry.keywords.contains(&q_clean) {
                    worst_tier = worst_tier.min(2);
                }
            }

            let tier_group = match worst_tier {
                0..=2 => 0u8,
                3..=4 => 1u8,
                _ => 2u8,
            };
            let is_pinned = pinned_set.contains(entry.id);
            let frecency = store
                .usage
                .get(entry.id)
                .map_or(0, |u| frecency_score(u, now_secs));
            scored.push((
                (
                    tier_group,
                    entry.is_unicode_symbol,
                    worst_tier,
                    Reverse(is_pinned),
                    Reverse(frecency),
                    idx,
                ),
                idx,
            ));
        }

        scored.sort_unstable_by_key(|(key, _)| *key);
        scored.into_iter().map(|(_, idx)| idx).collect()
    }
}

fn match_token(
    entry: &EmojiEntry,
    tok: &str,
    tone: SkinTonePref,
    fuzzy_pattern: Option<&Pattern>,
    matcher: &mut Matcher,
    buf: &mut Vec<char>,
) -> Option<u8> {
    if entry.id == tok || entry.glyph_for(tone) == tok {
        return Some(0);
    }
    let clean = tok.trim_matches(':');
    if clean.is_empty() {
        return None;
    }

    if entry.shortcodes.contains(&clean) {
        return Some(1);
    }
    if entry.name == clean || entry.keywords.contains(&clean) {
        return Some(2);
    }

    if has_word_prefix(entry.name, clean)
        || entry.shortcodes.iter().any(|s| has_word_prefix(s, clean))
        || entry.keywords.iter().any(|k| has_word_prefix(k, clean))
    {
        return Some(3);
    }

    if entry.name.contains(clean)
        || entry.shortcodes.iter().any(|s| s.contains(clean))
        || entry.keywords.iter().any(|k| k.contains(clean))
    {
        return Some(4);
    }

    if let Some(pat) = fuzzy_pattern {
        let mut hit = pat.score(Utf32Str::new(entry.name, buf), matcher).is_some();
        if !hit {
            hit = entry
                .shortcodes
                .iter()
                .any(|s| pat.score(Utf32Str::new(s, buf), matcher).is_some());
        }
        if !hit {
            hit = entry
                .keywords
                .iter()
                .any(|k| pat.score(Utf32Str::new(k, buf), matcher).is_some());
        }
        if hit {
            return Some(5);
        }
    }

    None
}

fn has_word_prefix(haystack: &str, needle: &str) -> bool {
    haystack
        .split([' ', '-', '_', '/'])
        .any(|word| !word.is_empty() && word.starts_with(needle))
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap_next = true;
    for ch in s.chars() {
        if ch == ' ' || ch == '-' || ch == '/' {
            out.push(ch);
            cap_next = true;
        } else if cap_next {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiUsage {
    pub count: u32,
    pub last_used_secs: i64,
}

const fn default_primary_action() -> ClipboardPrimaryAction {
    ClipboardPrimaryAction::Paste
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct EmojiStoreFile {
    #[serde(default)]
    pinned: Vec<String>,
    #[serde(default)]
    usage: HashMap<String, EmojiUsage>,
    #[serde(default)]
    skin_tone: SkinTonePref,
    #[serde(default = "default_primary_action")]
    primary_action: ClipboardPrimaryAction,
}

#[derive(Clone, Debug)]
pub struct EmojiStore {
    pinned: Vec<String>,
    usage: HashMap<String, EmojiUsage>,
    pub skin_tone: SkinTonePref,
    pub primary_action: ClipboardPrimaryAction,
    path: Option<PathBuf>,
}

impl Default for EmojiStore {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            usage: HashMap::new(),
            skin_tone: SkinTonePref::Default,
            primary_action: ClipboardPrimaryAction::Paste,
            path: None,
        }
    }
}

impl EmojiStore {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn load(data_dir: &Path) -> Self {
        if data_dir.as_os_str().is_empty() {
            return Self::in_memory();
        }
        let path = data_dir.join(STORE_FILE);
        let mut store = match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<EmojiStoreFile>(&raw) {
                Ok(file) => Self {
                    pinned: file.pinned,
                    usage: file.usage,
                    skin_tone: file.skin_tone,
                    primary_action: file.primary_action,
                    path: Some(path),
                },
                Err(_) => Self {
                    path: Some(path),
                    ..Self::default()
                },
            },
            Err(_) => Self {
                path: Some(path),
                ..Self::default()
            },
        };
        // Deduplicate pinned entries preserving order.
        let mut seen = HashSet::new();
        store.pinned.retain(|id| seen.insert(id.clone()));
        store
    }

    pub fn save(&self) -> std::io::Result<()> {
        use std::io::Write as _;

        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let file = EmojiStoreFile {
            pinned: self.pinned.clone(),
            usage: self.usage.clone(),
            skin_tone: self.skin_tone,
            primary_action: self.primary_action,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn pinned(&self) -> &[String] {
        &self.pinned
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.iter().any(|p| p == id)
    }

    pub fn toggle_pin(&mut self, id: &str) -> bool {
        if let Some(pos) = self.pinned.iter().position(|p| p == id) {
            self.pinned.remove(pos);
            let _ = self.save();
            false
        } else {
            self.pinned.push(id.to_owned());
            let _ = self.save();
            true
        }
    }

    pub fn has_usage(&self) -> bool {
        !self.usage.is_empty()
    }

    pub fn record_use(&mut self, id: &str, now_secs: i64) {
        let entry = self.usage.entry(id.to_owned()).or_insert(EmojiUsage {
            count: 0,
            last_used_secs: now_secs,
        });
        entry.count = entry.count.saturating_add(1);
        entry.last_used_secs = entry.last_used_secs.max(now_secs);
        let _ = self.save();
    }

    pub fn frequently_used_ids(&self, limit: usize, now_secs: i64) -> Vec<&str> {
        let mut items: Vec<((u64, i64, &str), &str)> = self
            .usage
            .iter()
            .map(|(id, u)| {
                (
                    (frecency_score(u, now_secs), u.last_used_secs, id.as_str()),
                    id.as_str(),
                )
            })
            .collect();
        items.sort_unstable_by(|a, b| {
            b.0.0
                .cmp(&a.0.0)
                .then_with(|| b.0.1.cmp(&a.0.1))
                .then_with(|| a.0.2.cmp(b.0.2))
        });
        items.into_iter().take(limit).map(|(_, id)| id).collect()
    }

    pub fn reset_frequently_used(&mut self) {
        self.usage.clear();
        let _ = self.save();
    }

    pub fn set_skin_tone(&mut self, tone: SkinTonePref) {
        self.skin_tone = tone;
        let _ = self.save();
    }

    pub fn set_primary_action(&mut self, action: ClipboardPrimaryAction) {
        self.primary_action = action;
        let _ = self.save();
    }
}

fn frecency_score(u: &EmojiUsage, now_secs: i64) -> u64 {
    let age = now_secs.saturating_sub(u.last_used_secs).max(0);
    let recency_bonus = if age <= 3_600 {
        500
    } else if age <= 86_400 {
        300
    } else if age <= 7 * 86_400 {
        150
    } else if age <= 30 * 86_400 {
        50
    } else {
        0
    };
    u64::from(u.count).saturating_mul(100) + recency_bonus
}

#[derive(Clone, Copy)]
struct UnicodeSymbolSpec {
    glyph: &'static str,
    name: &'static str,
    category: EmojiCategory,
    keywords: &'static [&'static str],
}

const fn sym(
    glyph: &'static str,
    name: &'static str,
    category: EmojiCategory,
    keywords: &'static [&'static str],
) -> UnicodeSymbolSpec {
    UnicodeSymbolSpec {
        glyph,
        name,
        category,
        keywords,
    }
}

const UNICODE_SYMBOLS: &[UnicodeSymbolSpec] = &[
    // Arrows
    sym(
        "←",
        "leftwards arrow",
        EmojiCategory::Arrows,
        &["left", "arrow", "pointing", "back", "previous"],
    ),
    sym(
        "↑",
        "upwards arrow",
        EmojiCategory::Arrows,
        &["up", "arrow", "pointing", "north"],
    ),
    sym(
        "→",
        "rightwards arrow",
        EmojiCategory::Arrows,
        &["right", "arrow", "pointing", "next", "forward"],
    ),
    sym(
        "↓",
        "downwards arrow",
        EmojiCategory::Arrows,
        &["down", "arrow", "pointing", "south"],
    ),
    sym(
        "↔",
        "left right arrow",
        EmojiCategory::Arrows,
        &["arrow", "horizontal", "both", "bidirectional", "pointing"],
    ),
    sym(
        "↕",
        "up down arrow",
        EmojiCategory::Arrows,
        &["arrow", "vertical", "both", "pointing"],
    ),
    sym(
        "↖",
        "north west arrow",
        EmojiCategory::Arrows,
        &["arrow", "top left", "diagonal", "pointing"],
    ),
    sym(
        "↗",
        "north east arrow",
        EmojiCategory::Arrows,
        &["arrow", "top right", "external", "diagonal", "pointing"],
    ),
    sym(
        "↘",
        "south east arrow",
        EmojiCategory::Arrows,
        &["arrow", "bottom right", "diagonal", "pointing"],
    ),
    sym(
        "↙",
        "south west arrow",
        EmojiCategory::Arrows,
        &["arrow", "bottom left", "diagonal", "pointing"],
    ),
    sym(
        "↩",
        "leftwards arrow with hook",
        EmojiCategory::Arrows,
        &["return", "reply", "undo", "arrow", "pointing"],
    ),
    sym(
        "↪",
        "rightwards arrow with hook",
        EmojiCategory::Arrows,
        &["forward", "redo", "arrow", "pointing"],
    ),
    sym(
        "⇄",
        "rightwards arrow over leftwards arrow",
        EmojiCategory::Arrows,
        &["swap", "exchange", "arrows", "pointing"],
    ),
    sym(
        "⇅",
        "upwards arrow leftwards of downwards arrow",
        EmojiCategory::Arrows,
        &["sort", "swap", "arrows", "pointing"],
    ),
    sym(
        "⇆",
        "leftwards arrow over rightwards arrow",
        EmojiCategory::Arrows,
        &["swap", "exchange", "arrows", "pointing"],
    ),
    sym(
        "⇐",
        "leftwards double arrow",
        EmojiCategory::Arrows,
        &["implies", "double arrow", "left", "pointing"],
    ),
    sym(
        "⇒",
        "rightwards double arrow",
        EmojiCategory::Arrows,
        &["implies", "double arrow", "right", "fat arrow", "pointing"],
    ),
    sym(
        "⇑",
        "upwards double arrow",
        EmojiCategory::Arrows,
        &["double arrow", "up", "pointing"],
    ),
    sym(
        "⇓",
        "downwards double arrow",
        EmojiCategory::Arrows,
        &["double arrow", "down", "pointing"],
    ),
    sym(
        "⇔",
        "left right double arrow",
        EmojiCategory::Arrows,
        &["iff", "equivalent", "double arrow", "pointing"],
    ),
    sym(
        "➔",
        "heavy wide-headed rightwards arrow",
        EmojiCategory::Arrows,
        &["arrow", "right", "pointing"],
    ),
    sym(
        "➜",
        "heavy round-tipped rightwards arrow",
        EmojiCategory::Arrows,
        &["arrow", "right", "pointing"],
    ),
    sym(
        "➝",
        "triangle-headed rightwards arrow",
        EmojiCategory::Arrows,
        &["arrow", "right", "pointing"],
    ),
    sym(
        "➞",
        "heavy triangle-headed rightwards arrow",
        EmojiCategory::Arrows,
        &["arrow", "right", "pointing"],
    ),
    sym(
        "➤",
        "black rightwards arrowhead",
        EmojiCategory::Arrows,
        &["arrow", "cursor", "right", "pointing"],
    ),
    sym(
        "↺",
        "anticlockwise open circle arrow",
        EmojiCategory::Arrows,
        &["undo", "refresh", "rotate", "counterclockwise"],
    ),
    sym(
        "↻",
        "clockwise open circle arrow",
        EmojiCategory::Arrows,
        &["redo", "reload", "refresh", "rotate", "clockwise"],
    ),
    sym(
        "⟲",
        "anticlockwise gapped circle arrow",
        EmojiCategory::Arrows,
        &["reset", "rotate", "counterclockwise"],
    ),
    sym(
        "⟳",
        "clockwise gapped circle arrow",
        EmojiCategory::Arrows,
        &["refresh", "sync", "rotate", "clockwise"],
    ),
    sym(
        "⇩",
        "downwards white arrow",
        EmojiCategory::Arrows,
        &["down", "arrow", "pointing"],
    ),
    // Geometric & Shapes
    sym(
        "▲",
        "black up-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "up", "shape", "caret"],
    ),
    sym(
        "△",
        "white up-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "up", "outline", "delta"],
    ),
    sym(
        "▴",
        "black up-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "up", "small"],
    ),
    sym(
        "▵",
        "white up-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "up", "small", "outline"],
    ),
    sym(
        "▶",
        "black right-pointing triangle",
        EmojiCategory::Geometric,
        &["play", "triangle", "right"],
    ),
    sym(
        "▷",
        "white right-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "right", "outline"],
    ),
    sym(
        "▸",
        "black right-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "right", "small"],
    ),
    sym(
        "▹",
        "white right-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "right", "small", "outline"],
    ),
    sym(
        "▼",
        "black down-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "down", "dropdown"],
    ),
    sym(
        "▽",
        "white down-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "down", "outline", "nabla"],
    ),
    sym(
        "▾",
        "black down-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "down", "small", "caret"],
    ),
    sym(
        "▿",
        "white down-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "down", "small", "outline"],
    ),
    sym(
        "◀",
        "black left-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "left", "back"],
    ),
    sym(
        "◁",
        "white left-pointing triangle",
        EmojiCategory::Geometric,
        &["triangle", "left", "outline"],
    ),
    sym(
        "◂",
        "black left-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "left", "small"],
    ),
    sym(
        "◃",
        "white left-pointing small triangle",
        EmojiCategory::Geometric,
        &["triangle", "left", "small", "outline"],
    ),
    sym(
        "◆",
        "black diamond",
        EmojiCategory::Geometric,
        &["diamond", "shape", "rhombus"],
    ),
    sym(
        "◇",
        "white diamond",
        EmojiCategory::Geometric,
        &["diamond", "outline", "shape"],
    ),
    sym(
        "◈",
        "white diamond containing black small diamond",
        EmojiCategory::Geometric,
        &["diamond", "shape"],
    ),
    sym(
        "◉",
        "fisheye",
        EmojiCategory::Geometric,
        &["circle", "radio", "target", "dot"],
    ),
    sym(
        "○",
        "white circle",
        EmojiCategory::Geometric,
        &["circle", "outline", "ring"],
    ),
    sym(
        "◌",
        "dotted circle",
        EmojiCategory::Geometric,
        &["circle", "dotted", "placeholder"],
    ),
    sym(
        "●",
        "black circle",
        EmojiCategory::Geometric,
        &["circle", "dot", "filled", "bullet"],
    ),
    sym(
        "◐",
        "circle with left half black",
        EmojiCategory::Geometric,
        &["circle", "contrast", "half"],
    ),
    sym(
        "◑",
        "circle with right half black",
        EmojiCategory::Geometric,
        &["circle", "contrast", "half"],
    ),
    sym(
        "■",
        "black square",
        EmojiCategory::Geometric,
        &["square", "stop", "filled"],
    ),
    sym(
        "□",
        "white square",
        EmojiCategory::Geometric,
        &["square", "outline", "box"],
    ),
    sym(
        "▢",
        "white square with rounded corners",
        EmojiCategory::Geometric,
        &["square", "rounded", "box"],
    ),
    sym(
        "▪",
        "black small square",
        EmojiCategory::Geometric,
        &["square", "small", "bullet"],
    ),
    sym(
        "▫",
        "white small square",
        EmojiCategory::Geometric,
        &["square", "small", "outline"],
    ),
    sym(
        "▬",
        "black rectangle",
        EmojiCategory::Geometric,
        &["rectangle", "bar"],
    ),
    sym(
        "★",
        "black star",
        EmojiCategory::Geometric,
        &["star", "favorite", "rating"],
    ),
    sym(
        "☆",
        "white star",
        EmojiCategory::Geometric,
        &["star", "outline", "favorite"],
    ),
    sym(
        "✦",
        "black four pointed star",
        EmojiCategory::Geometric,
        &["star", "sparkle"],
    ),
    sym(
        "✧",
        "white four pointed star",
        EmojiCategory::Geometric,
        &["star", "sparkle", "outline"],
    ),
    sym(
        "✩",
        "stress outlined white star",
        EmojiCategory::Geometric,
        &["star", "outline"],
    ),
    sym(
        "✪",
        "circled white star",
        EmojiCategory::Geometric,
        &["star", "circle"],
    ),
    sym(
        "✫",
        "open centre black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✬",
        "black centre white star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✭",
        "outlined black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✮",
        "heavy outlined black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym("✯", "pinwheel star", EmojiCategory::Geometric, &["star"]),
    sym(
        "✰",
        "shadowed white star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✱",
        "heavy asterisk",
        EmojiCategory::Geometric,
        &["asterisk", "star"],
    ),
    sym(
        "✳",
        "eight spoked asterisk",
        EmojiCategory::Geometric,
        &["asterisk", "star"],
    ),
    sym(
        "✵",
        "eight pointed pinwheel star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✶",
        "six pointed black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✷",
        "eight pointed rectilinear black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✸",
        "heavy eight pointed rectilinear black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "✹",
        "twelve pointed black star",
        EmojiCategory::Geometric,
        &["star"],
    ),
    sym(
        "❖",
        "black diamond minus white x",
        EmojiCategory::Geometric,
        &["diamond", "ornament"],
    ),
    // Math
    sym(
        "±",
        "plus-minus sign",
        EmojiCategory::Math,
        &["plus", "minus", "tolerance", "math"],
    ),
    sym(
        "×",
        "multiplication sign",
        EmojiCategory::Math,
        &["multiply", "times", "cross", "math"],
    ),
    sym(
        "÷",
        "division sign",
        EmojiCategory::Math,
        &["divide", "obelus", "math"],
    ),
    sym(
        "≠",
        "not equal to",
        EmojiCategory::Math,
        &["not equal", "inequality", "math"],
    ),
    sym(
        "≈",
        "almost equal to",
        EmojiCategory::Math,
        &["approx", "approximately", "math"],
    ),
    sym(
        "≡",
        "identical to",
        EmojiCategory::Math,
        &["equivalent", "triple bar", "hamburger", "math"],
    ),
    sym(
        "≤",
        "less-than or equal to",
        EmojiCategory::Math,
        &["less than", "lte", "math"],
    ),
    sym(
        "≥",
        "greater-than or equal to",
        EmojiCategory::Math,
        &["greater than", "gte", "math"],
    ),
    sym(
        "∞",
        "infinity",
        EmojiCategory::Math,
        &["infinity", "forever", "loop", "math"],
    ),
    sym(
        "√",
        "square root",
        EmojiCategory::Math,
        &["sqrt", "radical", "math"],
    ),
    sym(
        "∑",
        "n-ary summation",
        EmojiCategory::Math,
        &["sum", "sigma", "total", "math"],
    ),
    sym(
        "∏",
        "n-ary product",
        EmojiCategory::Math,
        &["product", "pi", "math"],
    ),
    sym(
        "∫",
        "integral",
        EmojiCategory::Math,
        &["integral", "calculus", "math"],
    ),
    sym(
        "∂",
        "partial differential",
        EmojiCategory::Math,
        &["partial", "derivative", "math"],
    ),
    sym(
        "∆",
        "increment",
        EmojiCategory::Math,
        &["delta", "difference", "change", "math"],
    ),
    sym(
        "∇",
        "nabla",
        EmojiCategory::Math,
        &["gradient", "del", "math"],
    ),
    sym(
        "∈",
        "element of",
        EmojiCategory::Math,
        &["in", "set", "member", "math"],
    ),
    sym(
        "∉",
        "not an element of",
        EmojiCategory::Math,
        &["not in", "set", "math"],
    ),
    sym(
        "⊂",
        "subset of",
        EmojiCategory::Math,
        &["subset", "set", "math"],
    ),
    sym(
        "⊃",
        "superset of",
        EmojiCategory::Math,
        &["superset", "set", "math"],
    ),
    sym(
        "⊆",
        "subset of or equal to",
        EmojiCategory::Math,
        &["subset", "set", "math"],
    ),
    sym(
        "⊇",
        "superset of or equal to",
        EmojiCategory::Math,
        &["superset", "set", "math"],
    ),
    sym(
        "∪",
        "union",
        EmojiCategory::Math,
        &["union", "set", "or", "math"],
    ),
    sym(
        "∩",
        "intersection",
        EmojiCategory::Math,
        &["intersection", "set", "and", "math"],
    ),
    sym(
        "∧",
        "logical and",
        EmojiCategory::Math,
        &["and", "conjunction", "logic", "math"],
    ),
    sym(
        "∨",
        "logical or",
        EmojiCategory::Math,
        &["or", "disjunction", "logic", "math"],
    ),
    sym(
        "¬",
        "not sign",
        EmojiCategory::Math,
        &["not", "negation", "logic", "math"],
    ),
    sym(
        "∀",
        "for all",
        EmojiCategory::Math,
        &["forall", "universal", "quantifier", "math"],
    ),
    sym(
        "∃",
        "there exists",
        EmojiCategory::Math,
        &["exists", "existential", "quantifier", "math"],
    ),
    sym(
        "∅",
        "empty set",
        EmojiCategory::Math,
        &["null", "empty", "void", "math"],
    ),
    sym(
        "∴",
        "therefore",
        EmojiCategory::Math,
        &["therefore", "proof", "math"],
    ),
    sym(
        "∵",
        "because",
        EmojiCategory::Math,
        &["because", "since", "math"],
    ),
    sym(
        "∝",
        "proportional to",
        EmojiCategory::Math,
        &["proportional", "math"],
    ),
    sym(
        "∠",
        "angle",
        EmojiCategory::Math,
        &["angle", "geometry", "math"],
    ),
    sym(
        "°",
        "degree sign",
        EmojiCategory::Math,
        &["degree", "temperature", "angle"],
    ),
    sym(
        "′",
        "prime",
        EmojiCategory::Math,
        &["prime", "feet", "minutes"],
    ),
    sym(
        "″",
        "double prime",
        EmojiCategory::Math,
        &["double prime", "inches", "seconds"],
    ),
    sym(
        "‰",
        "per mille sign",
        EmojiCategory::Math,
        &["permille", "thousand"],
    ),
    sym(
        "¼",
        "vulgar fraction one quarter",
        EmojiCategory::Math,
        &["quarter", "fraction", "1/4"],
    ),
    sym(
        "½",
        "vulgar fraction one half",
        EmojiCategory::Math,
        &["half", "fraction", "1/2"],
    ),
    sym(
        "¾",
        "vulgar fraction three quarters",
        EmojiCategory::Math,
        &["three quarters", "fraction", "3/4"],
    ),
    sym(
        "⅓",
        "vulgar fraction one third",
        EmojiCategory::Math,
        &["third", "fraction", "1/3"],
    ),
    sym(
        "⅔",
        "vulgar fraction two thirds",
        EmojiCategory::Math,
        &["two thirds", "fraction", "2/3"],
    ),
    sym(
        "⅛",
        "vulgar fraction one eighth",
        EmojiCategory::Math,
        &["eighth", "fraction", "1/8"],
    ),
    sym(
        "⅜",
        "vulgar fraction three eighths",
        EmojiCategory::Math,
        &["fraction", "3/8"],
    ),
    sym(
        "⅝",
        "vulgar fraction five eighths",
        EmojiCategory::Math,
        &["fraction", "5/8"],
    ),
    sym(
        "⅞",
        "vulgar fraction seven eighths",
        EmojiCategory::Math,
        &["fraction", "7/8"],
    ),
    sym(
        "⁰",
        "superscript zero",
        EmojiCategory::Math,
        &["superscript", "power", "0"],
    ),
    sym(
        "¹",
        "superscript one",
        EmojiCategory::Math,
        &["superscript", "power", "1"],
    ),
    sym(
        "²",
        "superscript two",
        EmojiCategory::Math,
        &["squared", "superscript", "power", "2"],
    ),
    sym(
        "³",
        "superscript three",
        EmojiCategory::Math,
        &["cubed", "superscript", "power", "3"],
    ),
    sym(
        "⁴",
        "superscript four",
        EmojiCategory::Math,
        &["superscript", "power", "4"],
    ),
    sym(
        "⁵",
        "superscript five",
        EmojiCategory::Math,
        &["superscript", "power", "5"],
    ),
    sym(
        "⁶",
        "superscript six",
        EmojiCategory::Math,
        &["superscript", "power", "6"],
    ),
    sym(
        "⁷",
        "superscript seven",
        EmojiCategory::Math,
        &["superscript", "power", "7"],
    ),
    sym(
        "⁸",
        "superscript eight",
        EmojiCategory::Math,
        &["superscript", "power", "8"],
    ),
    sym(
        "⁹",
        "superscript nine",
        EmojiCategory::Math,
        &["superscript", "power", "9"],
    ),
    sym(
        "₀",
        "subscript zero",
        EmojiCategory::Math,
        &["subscript", "0"],
    ),
    sym(
        "₁",
        "subscript one",
        EmojiCategory::Math,
        &["subscript", "1"],
    ),
    sym(
        "₂",
        "subscript two",
        EmojiCategory::Math,
        &["subscript", "2"],
    ),
    sym(
        "₃",
        "subscript three",
        EmojiCategory::Math,
        &["subscript", "3"],
    ),
    sym(
        "₄",
        "subscript four",
        EmojiCategory::Math,
        &["subscript", "4"],
    ),
    sym(
        "₅",
        "subscript five",
        EmojiCategory::Math,
        &["subscript", "5"],
    ),
    sym(
        "₆",
        "subscript six",
        EmojiCategory::Math,
        &["subscript", "6"],
    ),
    sym(
        "₇",
        "subscript seven",
        EmojiCategory::Math,
        &["subscript", "7"],
    ),
    sym(
        "₈",
        "subscript eight",
        EmojiCategory::Math,
        &["subscript", "8"],
    ),
    sym(
        "₉",
        "subscript nine",
        EmojiCategory::Math,
        &["subscript", "9"],
    ),
    // Currency
    sym(
        "$",
        "dollar sign",
        EmojiCategory::Currency,
        &["dollar", "usd", "currency", "money"],
    ),
    sym(
        "€",
        "euro sign",
        EmojiCategory::Currency,
        &["euro", "eur", "currency", "money"],
    ),
    sym(
        "£",
        "pound sign",
        EmojiCategory::Currency,
        &["pound", "gbp", "sterling", "currency", "money"],
    ),
    sym(
        "¥",
        "yen sign",
        EmojiCategory::Currency,
        &["yen", "jpy", "yuan", "cny", "currency", "money"],
    ),
    sym(
        "¢",
        "cent sign",
        EmojiCategory::Currency,
        &["cent", "currency", "money"],
    ),
    sym(
        "₹",
        "indian rupee sign",
        EmojiCategory::Currency,
        &["rupee", "inr", "currency", "money"],
    ),
    sym(
        "₽",
        "ruble sign",
        EmojiCategory::Currency,
        &["ruble", "rub", "currency"],
    ),
    sym(
        "₩",
        "won sign",
        EmojiCategory::Currency,
        &["won", "krw", "currency"],
    ),
    sym(
        "₺",
        "turkish lira sign",
        EmojiCategory::Currency,
        &["lira", "try", "currency"],
    ),
    sym(
        "₴",
        "hryvnia sign",
        EmojiCategory::Currency,
        &["hryvnia", "uah", "currency"],
    ),
    sym(
        "₫",
        "dong sign",
        EmojiCategory::Currency,
        &["dong", "vnd", "currency"],
    ),
    sym(
        "฿",
        "thai currency symbol baht",
        EmojiCategory::Currency,
        &["baht", "thb", "currency"],
    ),
    sym(
        "₪",
        "new sheqel sign",
        EmojiCategory::Currency,
        &["shekel", "ils", "currency"],
    ),
    sym(
        "₿",
        "bitcoin sign",
        EmojiCategory::Currency,
        &["bitcoin", "btc", "crypto", "currency"],
    ),
    sym(
        "₱",
        "peso sign",
        EmojiCategory::Currency,
        &["peso", "php", "currency"],
    ),
    sym(
        "₦",
        "naira sign",
        EmojiCategory::Currency,
        &["naira", "ngn", "currency"],
    ),
    sym(
        "₡",
        "colon sign",
        EmojiCategory::Currency,
        &["colon", "crc", "currency"],
    ),
    sym(
        "₵",
        "cedi sign",
        EmojiCategory::Currency,
        &["cedi", "ghs", "currency"],
    ),
    sym(
        "₸",
        "tenge sign",
        EmojiCategory::Currency,
        &["tenge", "kzt", "currency"],
    ),
    sym(
        "₼",
        "manat sign",
        EmojiCategory::Currency,
        &["manat", "azn", "currency"],
    ),
    sym(
        "₾",
        "lari sign",
        EmojiCategory::Currency,
        &["lari", "gel", "currency"],
    ),
    sym(
        "¤",
        "currency sign",
        EmojiCategory::Currency,
        &["currency", "generic"],
    ),
    // Punctuation
    sym(
        "·",
        "middle dot",
        EmojiCategory::Punctuation,
        &[
            "middot",
            "interpunct",
            "decimal point",
            "bullet point",
            "dot",
            "separator",
        ],
    ),
    sym(
        "•",
        "bullet",
        EmojiCategory::Punctuation,
        &["bullet", "dot", "list", "bullet point"],
    ),
    sym(
        "‣",
        "triangular bullet",
        EmojiCategory::Punctuation,
        &["bullet", "triangle", "list"],
    ),
    sym(
        "⁃",
        "hyphen bullet",
        EmojiCategory::Punctuation,
        &["bullet", "dash", "list"],
    ),
    sym(
        "…",
        "horizontal ellipsis",
        EmojiCategory::Punctuation,
        &["ellipsis", "dots", "three dots"],
    ),
    sym(
        "–",
        "en dash",
        EmojiCategory::Punctuation,
        &["en dash", "dash", "range"],
    ),
    sym(
        "—",
        "em dash",
        EmojiCategory::Punctuation,
        &["em dash", "dash", "long dash"],
    ),
    sym(
        "―",
        "horizontal bar",
        EmojiCategory::Punctuation,
        &["bar", "dash", "quote"],
    ),
    sym(
        "‘",
        "left single quotation mark",
        EmojiCategory::Punctuation,
        &["quote", "single quote"],
    ),
    sym(
        "’",
        "right single quotation mark",
        EmojiCategory::Punctuation,
        &["quote", "apostrophe", "single quote"],
    ),
    sym(
        "‚",
        "single low-9 quotation mark",
        EmojiCategory::Punctuation,
        &["quote"],
    ),
    sym(
        "“",
        "left double quotation mark",
        EmojiCategory::Punctuation,
        &["quote", "double quote"],
    ),
    sym(
        "”",
        "right double quotation mark",
        EmojiCategory::Punctuation,
        &["quote", "double quote"],
    ),
    sym(
        "„",
        "double low-9 quotation mark",
        EmojiCategory::Punctuation,
        &["quote", "double quote"],
    ),
    sym(
        "‹",
        "single left-pointing angle quotation mark",
        EmojiCategory::Punctuation,
        &["guillemet", "quote", "angle"],
    ),
    sym(
        "›",
        "single right-pointing angle quotation mark",
        EmojiCategory::Punctuation,
        &["guillemet", "quote", "angle"],
    ),
    sym(
        "«",
        "left-pointing double angle quotation mark",
        EmojiCategory::Punctuation,
        &["guillemet", "quote", "angle"],
    ),
    sym(
        "»",
        "right-pointing double angle quotation mark",
        EmojiCategory::Punctuation,
        &["guillemet", "quote", "angle"],
    ),
    sym(
        "§",
        "section sign",
        EmojiCategory::Punctuation,
        &["section", "legal"],
    ),
    sym(
        "¶",
        "pilcrow sign",
        EmojiCategory::Punctuation,
        &["paragraph", "pilcrow"],
    ),
    sym(
        "†",
        "dagger",
        EmojiCategory::Punctuation,
        &["dagger", "footnote"],
    ),
    sym(
        "‡",
        "double dagger",
        EmojiCategory::Punctuation,
        &["double dagger", "footnote"],
    ),
    sym(
        "©",
        "copyright sign",
        EmojiCategory::Punctuation,
        &["copyright"],
    ),
    sym(
        "®",
        "registered sign",
        EmojiCategory::Punctuation,
        &["registered", "trademark"],
    ),
    sym(
        "™",
        "trade mark sign",
        EmojiCategory::Punctuation,
        &["trademark", "tm"],
    ),
    sym(
        "℠",
        "service mark",
        EmojiCategory::Punctuation,
        &["service mark", "sm"],
    ),
    sym(
        "№",
        "numero sign",
        EmojiCategory::Punctuation,
        &["numero", "number", "no"],
    ),
    sym(
        "℃",
        "degree celsius",
        EmojiCategory::Punctuation,
        &["celsius", "temperature"],
    ),
    sym(
        "℉",
        "degree fahrenheit",
        EmojiCategory::Punctuation,
        &["fahrenheit", "temperature"],
    ),
    sym(
        "℗",
        "sound recording copyright",
        EmojiCategory::Punctuation,
        &["phonogram", "copyright"],
    ),
    sym(
        "‽",
        "interrobang",
        EmojiCategory::Punctuation,
        &["interrobang", "question", "exclamation"],
    ),
    sym(
        "¡",
        "inverted exclamation mark",
        EmojiCategory::Punctuation,
        &["exclamation", "spanish"],
    ),
    sym(
        "¿",
        "inverted question mark",
        EmojiCategory::Punctuation,
        &["question", "spanish"],
    ),
    sym(
        "※",
        "reference mark",
        EmojiCategory::Punctuation,
        &["reference", "note", "kome"],
    ),
    sym(
        "⁂",
        "asterism",
        EmojiCategory::Punctuation,
        &["asterism", "stars"],
    ),
    // Technical & Keyboard
    sym(
        "⌘",
        "place of interest sign",
        EmojiCategory::Technical,
        &["command", "cmd", "apple", "mac", "clover", "key"],
    ),
    sym(
        "⌥",
        "option key",
        EmojiCategory::Technical,
        &["option", "alt", "mac", "key"],
    ),
    sym(
        "⌃",
        "up arrowhead",
        EmojiCategory::Technical,
        &["control", "ctrl", "caret", "mac", "key"],
    ),
    sym(
        "⇧",
        "upwards white arrow",
        EmojiCategory::Technical,
        &["shift", "mac", "key", "up", "pointing"],
    ),
    sym(
        "⇪",
        "upwards white arrow from bar",
        EmojiCategory::Technical,
        &["caps lock", "capslock", "mac", "key"],
    ),
    sym(
        "↵",
        "downwards arrow with corner leftwards",
        EmojiCategory::Technical,
        &["enter", "return", "newline", "key"],
    ),
    sym(
        "⏎",
        "return symbol",
        EmojiCategory::Technical,
        &["return", "enter", "key"],
    ),
    sym(
        "⌫",
        "erase to the left",
        EmojiCategory::Technical,
        &["backspace", "delete", "mac", "key"],
    ),
    sym(
        "⌦",
        "erase to the right",
        EmojiCategory::Technical,
        &["forward delete", "delete", "key"],
    ),
    sym(
        "⇥",
        "rightwards arrow to bar",
        EmojiCategory::Technical,
        &["tab", "indent", "key"],
    ),
    sym(
        "⇤",
        "leftwards arrow to bar",
        EmojiCategory::Technical,
        &["backtab", "shift tab", "key"],
    ),
    sym(
        "⎋",
        "broken circle with northwest arrow",
        EmojiCategory::Technical,
        &["escape", "esc", "mac", "key"],
    ),
    sym(
        "␣",
        "open box",
        EmojiCategory::Technical,
        &["space", "spacebar", "key"],
    ),
    sym(
        "⏏",
        "eject symbol",
        EmojiCategory::Technical,
        &["eject", "mac", "key"],
    ),
    sym(
        "⏻",
        "power symbol",
        EmojiCategory::Technical,
        &["power", "standby", "on", "off"],
    ),
    sym(
        "⌂",
        "house",
        EmojiCategory::Technical,
        &["home", "house", "key"],
    ),
    sym(
        "✓",
        "check mark",
        EmojiCategory::Technical,
        &["check", "tick", "done", "yes"],
    ),
    sym(
        "✔",
        "heavy check mark",
        EmojiCategory::Technical,
        &["check", "tick", "done", "yes"],
    ),
    sym(
        "✕",
        "multiplication x",
        EmojiCategory::Technical,
        &["close", "cancel", "cross", "x"],
    ),
    sym(
        "✖",
        "heavy multiplication x",
        EmojiCategory::Technical,
        &["close", "cancel", "cross", "x"],
    ),
    sym(
        "✗",
        "ballot x",
        EmojiCategory::Technical,
        &["cross", "no", "wrong", "x"],
    ),
    sym(
        "✘",
        "heavy ballot x",
        EmojiCategory::Technical,
        &["cross", "no", "wrong", "x"],
    ),
    sym(
        "☐",
        "ballot box",
        EmojiCategory::Technical,
        &["checkbox", "unchecked", "todo", "box"],
    ),
    sym(
        "☑",
        "ballot box with check",
        EmojiCategory::Technical,
        &["checkbox", "checked", "done"],
    ),
    sym(
        "☒",
        "ballot box with x",
        EmojiCategory::Technical,
        &["checkbox", "cross", "box"],
    ),
    // Greek & Letterlike
    sym(
        "α",
        "greek small letter alpha",
        EmojiCategory::Greek,
        &["alpha", "greek"],
    ),
    sym(
        "β",
        "greek small letter beta",
        EmojiCategory::Greek,
        &["beta", "greek"],
    ),
    sym(
        "γ",
        "greek small letter gamma",
        EmojiCategory::Greek,
        &["gamma", "greek"],
    ),
    sym(
        "δ",
        "greek small letter delta",
        EmojiCategory::Greek,
        &["delta", "greek"],
    ),
    sym(
        "ε",
        "greek small letter epsilon",
        EmojiCategory::Greek,
        &["epsilon", "greek"],
    ),
    sym(
        "ζ",
        "greek small letter zeta",
        EmojiCategory::Greek,
        &["zeta", "greek"],
    ),
    sym(
        "η",
        "greek small letter eta",
        EmojiCategory::Greek,
        &["eta", "greek"],
    ),
    sym(
        "θ",
        "greek small letter theta",
        EmojiCategory::Greek,
        &["theta", "greek"],
    ),
    sym(
        "ι",
        "greek small letter iota",
        EmojiCategory::Greek,
        &["iota", "greek"],
    ),
    sym(
        "κ",
        "greek small letter kappa",
        EmojiCategory::Greek,
        &["kappa", "greek"],
    ),
    sym(
        "λ",
        "greek small letter lambda",
        EmojiCategory::Greek,
        &["lambda", "greek"],
    ),
    sym(
        "μ",
        "greek small letter mu",
        EmojiCategory::Greek,
        &["mu", "micro", "greek"],
    ),
    sym(
        "ν",
        "greek small letter nu",
        EmojiCategory::Greek,
        &["nu", "greek"],
    ),
    sym(
        "ξ",
        "greek small letter xi",
        EmojiCategory::Greek,
        &["xi", "greek"],
    ),
    sym(
        "ο",
        "greek small letter omicron",
        EmojiCategory::Greek,
        &["omicron", "greek"],
    ),
    sym(
        "π",
        "greek small letter pi",
        EmojiCategory::Greek,
        &["pi", "greek", "math"],
    ),
    sym(
        "ρ",
        "greek small letter rho",
        EmojiCategory::Greek,
        &["rho", "greek"],
    ),
    sym(
        "σ",
        "greek small letter sigma",
        EmojiCategory::Greek,
        &["sigma", "greek"],
    ),
    sym(
        "τ",
        "greek small letter tau",
        EmojiCategory::Greek,
        &["tau", "greek"],
    ),
    sym(
        "υ",
        "greek small letter upsilon",
        EmojiCategory::Greek,
        &["upsilon", "greek"],
    ),
    sym(
        "φ",
        "greek small letter phi",
        EmojiCategory::Greek,
        &["phi", "greek"],
    ),
    sym(
        "χ",
        "greek small letter chi",
        EmojiCategory::Greek,
        &["chi", "greek"],
    ),
    sym(
        "ψ",
        "greek small letter psi",
        EmojiCategory::Greek,
        &["psi", "greek"],
    ),
    sym(
        "ω",
        "greek small letter omega",
        EmojiCategory::Greek,
        &["omega", "greek"],
    ),
    sym(
        "Γ",
        "greek capital letter gamma",
        EmojiCategory::Greek,
        &["gamma", "greek"],
    ),
    sym(
        "Δ",
        "greek capital letter delta",
        EmojiCategory::Greek,
        &["delta", "greek"],
    ),
    sym(
        "Θ",
        "greek capital letter theta",
        EmojiCategory::Greek,
        &["theta", "greek"],
    ),
    sym(
        "Λ",
        "greek capital letter lambda",
        EmojiCategory::Greek,
        &["lambda", "greek"],
    ),
    sym(
        "Ξ",
        "greek capital letter xi",
        EmojiCategory::Greek,
        &["xi", "greek"],
    ),
    sym(
        "Π",
        "greek capital letter pi",
        EmojiCategory::Greek,
        &["pi", "greek"],
    ),
    sym(
        "Σ",
        "greek capital letter sigma",
        EmojiCategory::Greek,
        &["sigma", "greek"],
    ),
    sym(
        "Φ",
        "greek capital letter phi",
        EmojiCategory::Greek,
        &["phi", "greek"],
    ),
    sym(
        "Ψ",
        "greek capital letter psi",
        EmojiCategory::Greek,
        &["psi", "greek"],
    ),
    sym(
        "Ω",
        "greek capital letter omega",
        EmojiCategory::Greek,
        &["omega", "ohm", "greek"],
    ),
    sym(
        "ℓ",
        "script small l",
        EmojiCategory::Greek,
        &["liter", "litre", "ell", "script"],
    ),
    sym(
        "ℏ",
        "planck constant over two pi",
        EmojiCategory::Greek,
        &["hbar", "planck", "physics"],
    ),
    sym(
        "ℝ",
        "double-struck capital r",
        EmojiCategory::Greek,
        &["reals", "real numbers", "math"],
    ),
    sym(
        "ℤ",
        "double-struck capital z",
        EmojiCategory::Greek,
        &["integers", "math"],
    ),
    sym(
        "ℕ",
        "double-struck capital n",
        EmojiCategory::Greek,
        &["naturals", "natural numbers", "math"],
    ),
    sym(
        "ℚ",
        "double-struck capital q",
        EmojiCategory::Greek,
        &["rationals", "math"],
    ),
    sym(
        "ℂ",
        "double-struck capital c",
        EmojiCategory::Greek,
        &["complex numbers", "math"],
    ),
    sym(
        "ℙ",
        "double-struck capital p",
        EmojiCategory::Greek,
        &["probability", "primes", "math"],
    ),
    sym(
        "Å",
        "angstrom sign",
        EmojiCategory::Greek,
        &["angstrom", "physics"],
    ),
    sym(
        "Ω",
        "ohm sign",
        EmojiCategory::Greek,
        &["ohm", "resistance", "omega"],
    ),
    sym(
        "℮",
        "estimated symbol",
        EmojiCategory::Greek,
        &["estimated", "e"],
    ),
];

fn extra_emoji_keywords(base: &str) -> &'static [&'static str] {
    match base {
        // Smileys & faces
        "😀" => &["happy", "smile", "grin", "cheerful"],
        "😃" => &["happy", "smile", "excited"],
        "😄" => &["happy", "smile", "laugh", "glad"],
        "😁" => &["grin", "happy", "cheese"],
        "😆" => &["laugh", "lol", "haha", "xd"],
        "😅" => &["sweat", "nervous", "phew", "awkward"],
        "🤣" => &["rofl", "lmao", "lol", "laugh", "hilarious"],
        "😂" => &["lol", "lmao", "laugh", "crying", "tears", "haha"],
        "🙂" => &["smile", "okay", "fine"],
        "🙃" => &["sarcasm", "irony", "silly", "upside down"],
        "🫠" => &["melt", "melting", "hot", "embarrassed", "disappear"],
        "😉" => &["wink", "flirt", "joke"],
        "😊" => &["blush", "happy", "wholesome", "warm"],
        "😇" => &["angel", "innocent", "halo"],
        "🥰" => &["love", "adore", "hearts", "affection"],
        "😍" => &["love", "crush", "heart eyes"],
        "🤩" => &["wow", "amazing", "star", "excited"],
        "😘" => &["kiss", "love", "muah"],
        "😋" => &["yum", "delicious", "tasty"],
        "😛" => &["tongue", "silly", "playful"],
        "😜" => &["wink", "crazy", "silly"],
        "🤪" => &["crazy", "wild", "goofy", "zany"],
        "🤨" => &["skeptical", "suspicious", "sus", "hmm"],
        "🧐" => &["monocle", "inspect", "classy", "hmm"],
        "🤓" => &["nerd", "geek", "smart", "glasses"],
        "😎" => &["cool", "awesome", "sunglasses", "chill"],
        "🥳" => &["party", "celebrate", "birthday", "woohoo"],
        "😏" => &["smirk", "sly", "smug"],
        "😒" => &["unimpressed", "meh", "annoyed"],
        "😞" => &["sad", "disappointed", "bummer"],
        "😔" => &["sad", "pensive", "sorry"],
        "😟" => &["worried", "concerned"],
        "😕" => &["confused", "unsure"],
        "🙁" => &["sad", "frown"],
        "☹️" => &["sad", "frown"],
        "😣" => &["struggle", "frustrated"],
        "😖" => &["cringe", "frustrated"],
        "😫" => &["tired", "exhausted", "ugh"],
        "😩" => &["weary", "tired", "dramatic"],
        "🥺" => &["pleading", "please", "puppy eyes"],
        "😢" => &["cry", "sad", "tear"],
        "😭" => &["cry", "sob", "sad", "tears"],
        "😤" => &["triumph", "huff", "mad", "proud"],
        "😠" => &["angry", "mad"],
        "😡" => &["angry", "mad", "rage", "furious"],
        "🤬" => &["swear", "curse", "angry", "mad"],
        "🤯" => &["mindblown", "shocked", "wow", "explosion"],
        "😳" => &["blush", "flushed", "shy", "shocked"],
        "🥵" => &["hot", "heat", "sweating"],
        "🥶" => &["cold", "freezing", "ice"],
        "😱" => &["scream", "shock", "omg", "scared"],
        "😨" => &["scared", "fear"],
        "😰" => &["anxious", "nervous", "sweat"],
        "😥" => &["relieved", "sad", "phew"],
        "🤗" => &["hug", "warm", "welcome"],
        "🤔" => &["think", "thinking", "hmm", "wonder"],
        "🫡" => &["salute", "respect", "yes sir", "aye"],
        "🤫" => &["shh", "quiet", "secret", "hush"],
        "🤭" => &["oops", "giggle", "whoops"],
        "🫢" => &["gasp", "oops", "shocked"],
        "🫣" => &["peek", "shy", "scared"],
        "🤥" => &["lie", "liar", "pinocchio"],
        "😶" => &["speechless", "silent", "mute"],
        "😐" => &["neutral", "blank", "meh", "poker face"],
        "😑" => &["expressionless", "blank", "done"],
        "😬" => &["awkward", "yikes", "cringe", "grimace"],
        "🙄" => &["eyeroll", "whatever", "ugh"],
        "😮" => &["surprised", "wow", "oh"],
        "😴" => &["sleep", "zzz", "tired", "nap"],
        "🥱" => &["yawn", "tired", "bored"],
        "😵" => &["dizzy", "dead", "knocked out"],
        "😵‍💫" => &["dizzy", "confused", "hypnotized"],
        "🤐" => &["zip", "secret", "quiet", "mute"],
        "🥴" => &["woozy", "drunk", "dizzy"],
        "🤢" => &["sick", "gross", "nausea"],
        "🤮" => &["vomit", "puke", "gross", "sick"],
        "🤧" => &["sneeze", "sick", "tissue"],
        "😷" => &["mask", "sick", "covid"],
        "🤒" => &["sick", "fever", "ill"],
        "🤕" => &["hurt", "injured", "ouch"],
        "🤑" => &["money", "rich", "cash"],
        "🤠" => &["cowboy", "yeehaw"],
        "😈" => &["devil", "mischief", "evil"],
        "🤡" => &["clown", "fool", "joke"],
        "💩" => &["poop", "crap", "shit"],
        "👻" => &["ghost", "boo", "spooky", "halloween"],
        "💀" => &["skull", "dead", "lmao", "rip"],
        "☠️" => &["skull", "danger", "poison", "pirate"],
        "👽" => &["alien", "ufo", "space"],
        "🤖" => &["robot", "ai", "bot", "automation"],
        "🫶" => &["love", "heart", "thanks", "care"],
        "❤️" => &["love", "heart", "like", "favorite"],
        "🩷" => &["heart", "pink", "love"],
        "🧡" => &["heart", "orange", "love"],
        "💛" => &["heart", "yellow", "love"],
        "💚" => &["heart", "green", "love"],
        "💙" => &["heart", "blue", "love"],
        "🩵" => &["heart", "light blue", "love"],
        "💜" => &["heart", "purple", "love"],
        "🖤" => &["heart", "black", "love"],
        "🤍" => &["heart", "white", "love"],
        "💔" => &["heartbreak", "broken", "sad"],
        "❤️‍🔥" => &["passion", "love", "fire"],
        "💯" => &["100", "perfect", "score", "agree", "facts"],
        "💥" => &["boom", "explosion", "bang", "crash"],
        "💫" => &["dizzy", "sparkle", "star"],
        "💦" => &["sweat", "water", "splash"],
        "💨" => &["dash", "fast", "wind", "fart"],
        "💬" => &["chat", "comment", "message", "speech"],
        "💭" => &["thought", "idea", "think"],
        "💤" => &["sleep", "zzz", "nap"],

        // People, hands & gestures
        "👋" => &["hi", "hello", "bye", "wave", "welcome"],
        "🤚" => &["stop", "hand", "high five"],
        "🖐️" => &["hand", "five", "stop"],
        "✋" => &["stop", "high five", "hand"],
        "👌" => &["ok", "okay", "perfect", "nice"],
        "🤌" => &["italian", "chef kiss", "what"],
        "🤏" => &["tiny", "small", "little", "bit"],
        "✌️" => &["peace", "victory", "two"],
        "🤞" => &["luck", "hope", "fingers crossed"],
        "🫰" => &["money", "love", "finger heart", "snap"],
        "🤟" => &["love", "rock"],
        "🤘" => &["rock", "metal", "horns"],
        "🤙" => &["call", "shaka", "hang loose", "chill"],
        "👈" => &["pointing", "left", "finger"],
        "👉" => &["pointing", "right", "finger"],
        "👆" => &["pointing", "up", "above", "finger"],
        "👇" => &["pointing", "down", "below", "finger"],
        "☝️" => &["pointing", "up", "one", "idea", "actually"],
        "🫵" => &["pointing", "you", "viewer", "finger"],
        "👍" => &["yes", "ok", "good", "like", "approve", "lgtm", "thumbs up"],
        "👎" => &["no", "bad", "dislike", "reject", "thumbs down"],
        "✊" => &["fist", "solidarity", "power"],
        "👊" => &["bump", "fist bump", "punch"],
        "👏" => &["clap", "applause", "bravo", "congrats"],
        "🙌" => &["celebrate", "praise", "hooray", "yay"],
        "👐" => &["open hands", "jazz hands"],
        "🤲" => &["palms", "please", "give"],
        "🤝" => &["deal", "agree", "handshake", "partner"],
        "🙏" => &["please", "thanks", "thank you", "pray", "hope"],
        "💪" => &["strong", "muscle", "gym", "flex", "power"],
        "🧠" => &["brain", "smart", "think", "mind", "ai"],
        "👀" => &["eyes", "look", "looking", "watch", "review", "ptal"],
        "🤦" => &["facepalm", "doh", "ugh"],
        "🤷" => &["shrug", "idk", "dunno", "whatever"],
        "🙋" => &["question", "me", "volunteer", "raise hand"],

        // Nature, weather & animals
        "🐶" => &["dog", "puppy", "pet"],
        "🐱" => &["cat", "kitty", "pet"],
        "🦊" => &["fox"],
        "🐻" => &["bear"],
        "🦁" => &["lion", "king"],
        "🐸" => &["frog", "pepe"],
        "🦋" => &["butterfly"],
        "🐛" => &["bug", "insect", "issue"],
        "🐝" => &["bee", "honey"],
        "🐢" => &["turtle", "slow"],
        "🐙" => &["octopus", "github"],
        "🦄" => &["unicorn", "magic", "startup"],
        "🌸" => &["flower", "sakura", "spring", "cherry blossom"],
        "🌹" => &["rose", "flower", "love"],
        "🌻" => &["sunflower", "flower"],
        "🍀" => &["luck", "clover", "irish"],
        "🌱" => &["seedling", "grow", "plant", "sprout"],
        "🌲" => &["tree", "forest", "pine"],
        "🌴" => &["palm", "tropical", "vacation"],
        "🔥" => &["fire", "lit", "hot", "flame", "awesome"],
        "✨" => &["sparkle", "sparkles", "magic", "new", "ai", "clean"],
        "⭐" => &["star", "favorite"],
        "🌟" => &["star", "glow"],
        "⚡" => &["fast", "lightning", "bolt", "zap", "power", "energy"],
        "☀️" => &["sun", "sunny", "day", "bright", "weather"],
        "🌤️" => &["weather", "partly sunny"],
        "☁️" => &["cloud", "weather"],
        "🌧️" => &["rain", "weather"],
        "❄️" => &["snow", "cold", "winter", "ice"],
        "🌈" => &["rainbow", "pride"],
        "🌙" => &["moon", "night", "dark", "sleep"],
        "🌍" => &["earth", "world", "globe", "planet"],
        "🌎" => &["earth", "world", "globe"],
        "🌏" => &["earth", "world", "globe"],

        // Food & drink
        "☕" => &["coffee", "cafe", "espresso", "morning", "caffeine"],
        "🍵" => &["tea", "matcha", "green tea"],
        "🍺" => &["beer", "drink", "cheers", "pub"],
        "🍻" => &["cheers", "beer", "toast", "celebrate"],
        "🍷" => &["wine", "drink"],
        "🍕" => &["pizza", "food", "lunch"],
        "🍔" => &["burger", "hamburger", "food"],
        "🍟" => &["fries", "food"],
        "🌮" => &["taco", "food"],
        "🍣" => &["sushi", "food"],
        "🍎" => &["apple", "fruit", "mac"],
        "🍌" => &["banana", "fruit"],
        "🥑" => &["avocado", "fruit"],
        "🍰" => &["cake", "dessert", "birthday"],
        "🎂" => &["birthday", "cake", "party"],
        "🍪" => &["cookie", "snack"],

        // Travel, places & activities
        "🚀" => &["rocket", "launch", "ship", "deploy", "fast", "space"],
        "✈️" => &["plane", "airplane", "flight", "travel"],
        "🚗" => &["car", "drive", "auto"],
        "🚲" => &["bike", "bicycle"],
        "🏠" => &["home", "house"],
        "🏢" => &["office", "work", "building"],
        "🎉" => &["party", "tada", "celebrate", "congrats", "hooray"],
        "🎊" => &["party", "confetti", "celebrate"],
        "🎁" => &["gift", "present", "birthday"],
        "🏆" => &["trophy", "win", "winner", "award", "first"],
        "🥇" => &["gold", "first", "win", "medal"],
        "🎯" => &["target", "goal", "bullseye", "focus"],
        "🎮" => &["game", "gaming", "controller"],
        "🎵" => &["music", "note", "song"],
        "🎶" => &["music", "notes", "song"],

        // Objects & symbols
        "💻" => &["laptop", "computer", "code", "dev", "macbook"],
        "🖥️" => &["desktop", "monitor", "computer", "screen"],
        "⌨️" => &["keyboard", "type"],
        "📱" => &["phone", "iphone", "mobile"],
        "📷" => &["camera", "photo"],
        "🎥" => &["video", "camera", "record"],
        "🎧" => &["headphones", "music", "audio"],
        "🔊" => &["volume", "loud", "sound", "speaker"],
        "🔇" => &["mute", "silent", "quiet"],
        "🔔" => &["bell", "notify", "notification", "alert"],
        "🔕" => &["mute", "silent", "dnd"],
        "📢" => &["announce", "megaphone", "news"],
        "💡" => &["idea", "bulb", "light", "tip"],
        "🔍" => &["search", "find", "zoom", "magnifier"],
        "🔎" => &["search", "find", "magnifier"],
        "🔒" => &["lock", "private", "secure", "closed"],
        "🔓" => &["unlock", "open", "public"],
        "🔑" => &["key", "password", "auth", "access"],
        "🔧" => &["wrench", "fix", "tool", "config"],
        "🔨" => &["hammer", "build", "tool"],
        "🛠️" => &["tools", "fix", "build", "wip"],
        "⚙️" => &["gear", "settings", "config", "preferences"],
        "🧪" => &["test", "lab", "experiment", "science"],
        "🧬" => &["dna", "science"],
        "📦" => &["package", "box", "ship", "release", "build"],
        "📧" => &["email", "mail", "message"],
        "✉️" => &["mail", "email", "letter"],
        "📝" => &["note", "memo", "write", "edit", "docs"],
        "📄" => &["file", "page", "document"],
        "📁" => &["folder", "directory"],
        "📋" => &["clipboard", "paste", "copy", "list"],
        "📌" => &["pin", "pinned", "bookmark"],
        "📎" => &["attach", "attachment", "paperclip"],
        "🔗" => &["link", "url", "hyperlink"],
        "🗑️" => &["trash", "delete", "remove", "bin"],
        "📅" => &["calendar", "date", "schedule"],
        "📆" => &["calendar", "date", "schedule"],
        "⏰" => &["alarm", "clock", "time", "timer"],
        "⏱️" => &["stopwatch", "timer", "fast"],
        "⏳" => &["hourglass", "wait", "loading"],
        "💰" => &["money", "cash", "rich", "dollar"],
        "💵" => &["dollar", "money", "cash"],
        "💳" => &["card", "credit", "pay"],
        "📈" => &["chart", "growth", "up", "stocks"],
        "📉" => &["chart", "down", "stocks"],
        "🏷️" => &["tag", "label", "price"],
        "🔖" => &["bookmark", "save"],
        "📚" => &["books", "docs", "learn", "read"],
        "📖" => &["book", "read", "open"],
        "👑" => &["crown", "king", "queen", "vip"],
        "💎" => &["gem", "diamond", "ruby", "value"],
        "🛑" => &["stop", "halt", "block"],
        "⚠️" => &["warning", "warn", "caution", "alert"],
        "🚫" => &["no", "ban", "forbidden", "stop"],
        "✅" => &["check", "yes", "done", "ok", "pass", "approved"],
        "❌" => &["no", "wrong", "fail", "error", "cancel", "close"],
        "❓" => &["question", "help", "what"],
        "❗" => &["exclamation", "important", "alert"],
        "➕" => &["plus", "add"],
        "➖" => &["minus", "subtract"],
        "➗" => &["divide"],
        "♻️" => &["recycle", "reuse", "green"],
        "🔀" => &["shuffle", "random", "merge"],
        "🔁" => &["repeat", "loop", "retry"],
        "▶️" => &["play", "start", "run"],
        "⏸️" => &["pause", "wait"],
        "⏹️" => &["stop"],
        "⏭️" => &["next", "skip"],
        "⏮️" => &["previous", "back"],
        "🆕" => &["new", "fresh"],
        "🆓" => &["free"],
        "🆙" => &["up", "upgrade"],
        "🆗" => &["ok", "okay"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_cap_filters_unsupported_emoji_18() {
        let cat = EmojiCatalog::new(17, 0);
        // Emoji 18.0 should be excluded.
        assert!(cat.index_of("🫫").is_none());
        // Emoji 16.0 and 17.0 should be included.
        assert!(cat.index_of("🫩").is_some());
        assert!(cat.index_of("🫪").is_some());
    }

    #[test]
    fn unicode_symbols_are_unique_and_non_emoji_presentation() {
        let cat = EmojiCatalog::default();
        let mut seen = HashSet::new();
        for entry in cat.entries() {
            assert!(
                seen.insert(entry.id),
                "duplicate catalog id: {:?}",
                entry.id
            );
            if entry.is_unicode_symbol {
                assert!(
                    !entry.id.contains('\u{FE0F}'),
                    "unicode symbol {:?} should not contain U+FE0F",
                    entry.id
                );
                assert!(
                    emojis::get(entry.id).is_none_or(|e| e.as_str() != entry.id),
                    "unicode symbol {:?} collided with Emoji_Presentation emoji in emojis crate",
                    entry.id
                );
            }
        }
    }

    #[test]
    fn search_point_ranks_pointing_emojis_then_unicode_symbols() {
        let cat = EmojiCatalog::default();
        let store = EmojiStore::in_memory();
        let results = cat.search("point", EmojiCategory::All, &store, 1_700_000_000);
        assert!(!results.is_empty());

        let glyphs: Vec<&str> = results.iter().map(|&i| cat.entries[i].id).collect();
        // Top results should include pointing-hand emojis and hundred points before disappointed face and arrows.
        let top12 = &glyphs[..12.min(glyphs.len())];
        for expected in ["👆", "👇", "👈", "👉", "☝️", "🫵", "💯"] {
            assert!(
                top12.contains(&expected),
                "expected {expected} in top 12 for 'point', got {top12:?}"
            );
        }
        let pos_viewer = glyphs.iter().position(|g| *g == "🫵").unwrap();
        let pos_disappointed = glyphs.iter().position(|g| *g == "😞").unwrap();
        let pos_arrow = glyphs.iter().position(|g| *g == "→").unwrap();
        assert!(pos_viewer < pos_disappointed);
        assert!(pos_disappointed < pos_arrow);
    }

    #[test]
    fn search_shortcodes_symbols_and_fuzzy() {
        let cat = EmojiCatalog::default();
        let store = EmojiStore::in_memory();

        let r1 = cat.search(":rocket:", EmojiCategory::All, &store, 0);
        assert_eq!(cat.entries[r1[0]].id, "🚀");

        let r2 = cat.search("rocket", EmojiCategory::All, &store, 0);
        assert_eq!(cat.entries[r2[0]].id, "🚀");

        let cmd = cat.search("cmd", EmojiCategory::All, &store, 0);
        assert_eq!(cat.entries[cmd[0]].id, "⌘");

        let em_dash = cat.search("em dash", EmojiCategory::All, &store, 0);
        assert_eq!(cat.entries[em_dash[0]].id, "—");

        let euro_sign = cat.search("euro sign", EmojiCategory::All, &store, 0);
        assert_eq!(cat.entries[euro_sign[0]].id, "€");

        let euro = cat.search("euro", EmojiCategory::All, &store, 0);
        assert!(euro.iter().take(3).any(|&i| cat.entries[i].id == "€"));

        let fuzzy = cat.search("rockt", EmojiCategory::All, &store, 0);
        assert!(
            fuzzy.iter().take(5).any(|&i| cat.entries[i].id == "🚀"),
            "expected fuzzy match for rocket"
        );
    }

    #[test]
    fn skin_tone_resolves_when_supported_and_keeps_base_otherwise() {
        let cat = EmojiCatalog::default();
        let viewer = cat.entry(cat.index_of("🫵").unwrap()).unwrap();
        assert!(viewer.supports_skin_tone());
        assert_eq!(viewer.glyph_for(SkinTonePref::Default), "🫵");
        assert_eq!(viewer.glyph_for(SkinTonePref::Medium), "🫵🏽");
        assert_eq!(viewer.display_name, "Index Pointing At The Viewer");

        let rocket = cat.entry(cat.index_of("🚀").unwrap()).unwrap();
        assert!(!rocket.supports_skin_tone());
        assert_eq!(rocket.glyph_for(SkinTonePref::Medium), "🚀");
    }

    #[test]
    fn store_round_trips_pins_usage_skin_tone_and_primary_action() {
        let tmp =
            std::env::temp_dir().join(format!("launch-emoji-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        let mut store = EmojiStore::load(&tmp);
        assert_eq!(store.primary_action, ClipboardPrimaryAction::Paste);
        assert!(store.toggle_pin("🚀"));
        assert!(store.is_pinned("🚀"));
        store.record_use("🔥", 1_000);
        store.record_use("🔥", 1_010);
        store.record_use("🎉", 1_005);
        store.set_skin_tone(SkinTonePref::MediumLight);
        store.set_primary_action(ClipboardPrimaryAction::Copy);

        let reloaded = EmojiStore::load(&tmp);
        assert!(reloaded.is_pinned("🚀"));
        assert_eq!(reloaded.skin_tone, SkinTonePref::MediumLight);
        assert_eq!(reloaded.primary_action, ClipboardPrimaryAction::Copy);
        assert_eq!(reloaded.frequently_used_ids(5, 1_020), vec!["🔥", "🎉"]);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
