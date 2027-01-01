use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem, SearchSensitivity};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};

#[derive(Clone, Debug)]
pub struct AppCatalog {
    pub items: Vec<SearchItem>,
    pub discovery_ms: f64,
}

pub fn default_app_search_dirs() -> Vec<PathBuf> {
    launch_core::default_app_search_paths()
}

impl AppCatalog {
    /// Apps in the default places (sample apps on macOS when none are found, e.g. in CI).
    pub fn discover() -> Self {
        let mut catalog = Self::discover_in(&default_app_search_dirs());
        if catalog.items.is_empty() && cfg!(target_os = "macos") {
            catalog.items = sample_apps();
        }
        catalog
    }

    /// Linux: `.desktop` entries in `dirs` (precedence order), sorted by title.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn discover_desktop_entries_in(dirs: &[PathBuf]) -> Self {
        use crate::desktop_entries as de;
        let started = Instant::now();
        let mut items = de::discover(dirs, &de::current_desktops(), &de::locale_fallbacks());
        sort_by_title(&mut items);
        Self {
            items,
            discovery_ms: started.elapsed().as_secs_f64() * 1000.0,
        }
    }

    /// Windows: Start Menu shortcuts in `dirs`, plus the `shell:AppsFolder` apps (Store/UWP)
    /// when `dirs` holds one of the default Start Menu folders, sorted by title.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn discover_start_menu_in(dirs: &[PathBuf]) -> Self {
        use crate::windows_apps as wa;
        let started = Instant::now();
        let env = |name: &str| std::env::var(name).ok();
        let shortcuts = wa::collect_shortcuts(dirs, &env);
        let defaults = launch_core::default_app_search_paths();
        let same = |a: &PathBuf, b: &PathBuf| {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        };
        let apps_folder: Vec<(String, String)> =
            if dirs.iter().any(|d| defaults.iter().any(|def| same(d, def))) {
                apps_folder_entries()
            } else {
                Vec::new()
            };
        let self_exe = std::env::current_exe().ok();
        let mut items = wa::build_items(&shortcuts, &apps_folder, self_exe.as_deref());
        sort_by_title(&mut items);
        Self {
            items,
            discovery_ms: started.elapsed().as_secs_f64() * 1000.0,
        }
    }

    pub fn discover_in(dirs: &[PathBuf]) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::discover_desktop_entries_in(dirs)
        }
        #[cfg(target_os = "windows")]
        {
            Self::discover_start_menu_in(dirs)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            Self::discover_bundles_in(dirs)
        }
    }

    /// macOS: `.app` bundles in `dirs`.
    pub fn discover_bundles_in(dirs: &[PathBuf]) -> Self {
        let started = Instant::now();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut include_finder = false;
        let core_services = Path::new("/System/Library/CoreServices");
        let core_services_apps = Path::new("/System/Library/CoreServices/Applications");

        for dir in dirs {
            let expanded = expand_tilde(dir);
            if expanded == core_services || expanded == core_services_apps {
                include_finder = true;
            }
            collect_bundles_in(&expanded, 0, &mut seen, &mut items);
        }

        if include_finder {
            let finder = PathBuf::from("/System/Library/CoreServices/Finder.app");
            if finder.exists() {
                let canonical = std::fs::canonicalize(&finder).unwrap_or(finder);
                if seen.insert(canonical.clone()) {
                    items.push(SearchItem {
                        id: ItemId(format!("app:{}", canonical.display())),
                        kind: ItemKind::App,
                        title: "Finder".to_owned(),
                        subtitle: "/System/Library/CoreServices".to_owned(),
                        icon: IconRef::AppBundle(canonical.clone()),
                        keywords: vec!["finder".to_owned()],
                        actions: vec![Action::OpenPath(canonical)],
                    });
                }
            }
        }

        sort_by_title(&mut items);
        let discovery_ms = started.elapsed().as_secs_f64() * 1000.0;
        Self {
            items,
            discovery_ms,
        }
    }

    pub fn from_items(items: Vec<SearchItem>, discovery_ms: f64) -> Self {
        Self {
            items,
            discovery_ms,
        }
    }

    pub fn filter(&self, matcher: &mut Matcher, query: &str) -> Vec<usize> {
        filter_items(matcher, &self.items, query)
    }
}

fn min_score_for(sensitivity: SearchSensitivity, query_chars: usize) -> u32 {
    match sensitivity {
        SearchSensitivity::Low => 0,
        SearchSensitivity::Medium => {
            if query_chars <= 1 {
                0
            } else {
                (query_chars as u32).saturating_mul(14)
            }
        }
        SearchSensitivity::High => {
            if query_chars <= 1 {
                20
            } else {
                (query_chars as u32).saturating_mul(24)
            }
        }
    }
}

pub fn filter_items_with_options(
    matcher: &mut Matcher,
    items: &[SearchItem],
    query: &str,
    sensitivity: SearchSensitivity,
    aliases: &HashMap<String, String>,
) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..items.len()).collect();
    }
    let query_chars = trimmed.chars().count();
    let min_score = min_score_for(sensitivity, query_chars);
    let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, u8, bool, bool, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let alias_opt = aliases
                .get(&item.id.0)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let exact_alias = alias_opt.is_some_and(|a| a.eq_ignore_ascii_case(trimmed));
            let exact_kw = item
                .keywords
                .iter()
                .any(|kw| kw.eq_ignore_ascii_case(trimmed));
            let exact_title =
                item.kind != ItemKind::Snippet && item.title.eq_ignore_ascii_case(trimmed);
            // A setting's keyword ("clock", "siri") may be an app's name, so it never counts as
            // an exact match, and apps and commands that match as well come first.
            let setting = item.kind == ItemKind::SystemSetting;
            let title_score = pattern.score(Utf32Str::new(&item.title, &mut buf), matcher);
            let kw_score = item
                .keywords
                .iter()
                .filter_map(|kw| pattern.score(Utf32Str::new(kw, &mut buf), matcher))
                .max();
            let alias_score =
                alias_opt.and_then(|alias| pattern.score(Utf32Str::new(alias, &mut buf), matcher));
            let aux_score = match (kw_score, alias_score) {
                (Some(k), Some(a)) => Some(k.max(a)),
                (Some(k), None) => Some(k),
                (None, Some(a)) => Some(a),
                (None, None) => None,
            };

            let (best, tier) = if exact_alias {
                let best = title_score
                    .into_iter()
                    .chain(aux_score)
                    .max()
                    .unwrap_or(0)
                    .max(10_000);
                (best, 0_u8)
            } else if (exact_title || exact_kw) && !setting {
                let best = title_score.into_iter().chain(aux_score).max().unwrap_or(0);
                // The very name typed out beats another item's keyword.
                let best = if exact_title { best.max(10_000) } else { best };
                (best, 1_u8)
            } else {
                match (title_score, aux_score) {
                    (Some(t), Some(a)) => {
                        let (best, tier) = if t >= a { (t, 2_u8) } else { (a, 3_u8) };
                        if best < min_score {
                            return None;
                        }
                        (best, tier)
                    }
                    (Some(t), None) => {
                        if t < min_score {
                            return None;
                        }
                        (t, 2_u8)
                    }
                    (None, Some(a)) => {
                        if a < min_score {
                            return None;
                        }
                        (a, 3_u8)
                    }
                    (None, None) => return None,
                }
            };
            // Snippets sit below apps, commands and quicklinks that match just as
            // well (same name, same keyword); typing a snippet's exact keyword or
            // alias still puts it above fuzzy matches.
            let snippet = item.kind == ItemKind::Snippet;
            Some((best, tier, snippet, setting, item.title.len(), idx))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.1.eq(&0)
            .cmp(&a.1.eq(&0))
            .then_with(|| b.1.eq(&1).cmp(&a.1.eq(&1)))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.4.cmp(&b.4))
            .then_with(|| a.5.cmp(&b.5))
    });
    if scored.is_empty() && sensitivity != SearchSensitivity::High {
        return misspelt_matches(items, trimmed);
    }
    scored.into_iter().map(|(_, _, _, _, _, idx)| idx).collect()
}

/// Most items offered for a query that only matches with its spelling corrected.
const MAX_MISSPELT: usize = 8;

/// Items whose name (or a word or keyword of it) starts with something close to `query`, for a
/// query nothing matches as typed ("firefxo", "setings"): one edit up to 5 letters, two above.
fn misspelt_matches(items: &[SearchItem], query: &str) -> Vec<usize> {
    let query: Vec<char> = query.to_lowercase().chars().collect();
    if query.len() < 4 || !query.iter().all(|c| c.is_alphabetic() || *c == ' ') {
        return Vec::new();
    }
    let max = if query.len() <= 5 { 1 } else { 2 };
    let mut scratch = Vec::new();
    let mut distance = |text: &str| -> Option<usize> {
        let text: Vec<char> = text.to_lowercase().chars().collect();
        // The first letter is rarely the slip, and requiring it keeps odd matches out.
        if text.first() != query.first() {
            return None;
        }
        // The whole word, or its start while it is still being typed.
        (query.len() - max..=query.len() + max)
            .filter(|len| *len <= text.len())
            .filter_map(|len| {
                crate::dictionary::edit_distance(&query, &text[..len], max, &mut scratch)
            })
            .min()
    };
    let mut found: Vec<(usize, bool, bool, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let title = std::iter::once(item.title.as_str())
                .chain(item.title.split_whitespace())
                .filter_map(&mut distance)
                .min();
            let keyword = item
                .keywords
                .iter()
                .filter_map(|kw| distance(kw))
                .min()
                .filter(|k| title.is_none_or(|t| *k < t));
            Some((
                keyword.or(title)?,
                keyword.is_some(),
                item.kind == ItemKind::SystemSetting,
                item.title.len(),
                idx,
            ))
        })
        .collect();
    found.sort_unstable();
    found.truncate(MAX_MISSPELT);
    found.into_iter().map(|(.., idx)| idx).collect()
}

pub fn filter_items(matcher: &mut Matcher, items: &[SearchItem], query: &str) -> Vec<usize> {
    filter_items_with_options(
        matcher,
        items,
        query,
        SearchSensitivity::Low,
        &HashMap::new(),
    )
}

pub fn sample_apps() -> Vec<SearchItem> {
    [
        ("Safari", "/Applications/Safari.app"),
        (
            "System Settings",
            "/System/Applications/System Settings.app",
        ),
        ("Terminal", "/System/Applications/Utilities/Terminal.app"),
        ("Finder", "/System/Library/CoreServices/Finder.app"),
        ("Notes", "/System/Applications/Notes.app"),
        (
            "Activity Monitor",
            "/System/Applications/Utilities/Activity Monitor.app",
        ),
    ]
    .into_iter()
    .map(|(title, path)| {
        let pb = PathBuf::from(path);
        SearchItem {
            id: ItemId(format!("sample:{title}")),
            kind: ItemKind::App,
            title: title.to_owned(),
            subtitle: path.to_owned(),
            icon: IconRef::Symbol(title),
            keywords: vec![title.to_lowercase()],
            actions: vec![Action::OpenPath(pb)],
        }
    })
    .collect()
}

pub fn seeded_query_apps(existing: &[SearchItem]) -> Vec<SearchItem> {
    let mut out = sample_apps();
    let mut seen_titles: HashSet<String> = out.iter().map(|i| i.title.to_lowercase()).collect();
    for item in existing {
        if seen_titles.insert(item.title.to_lowercase()) {
            out.push(item.clone());
        }
    }
    out
}

pub fn stress_apps(count: usize) -> Vec<SearchItem> {
    (1..=count)
        .map(|i| {
            let path = format!("/Applications/Synthetic/App {i:05}.app");
            SearchItem {
                id: ItemId(format!("stress:{i:05}")),
                kind: ItemKind::App,
                title: format!("App {i:05}"),
                subtitle: path.clone(),
                icon: IconRef::Symbol("A"),
                keywords: Vec::new(),
                actions: vec![Action::OpenPath(PathBuf::from(path))],
            }
        })
        .collect()
}

/// The `shell:AppsFolder` apps as `(name, parsing name)` (Windows; COM in launch-macos-ffi).
#[cfg(target_os = "windows")]
fn apps_folder_entries() -> Vec<(String, String)> {
    launch_macos_ffi::apps_folder_entries()
        .into_iter()
        .map(|e| (e.name, e.parsing_name))
        .collect()
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
fn apps_folder_entries() -> Vec<(String, String)> {
    Vec::new()
}

fn sort_by_title(items: &mut [SearchItem]) {
    // Ids are unique, so the order is total and the unstable sort is deterministic.
    items.sort_by_cached_key(|item| (item.title.to_lowercase(), item.id.0.clone()));
}

fn expand_tilde(dir: &Path) -> PathBuf {
    let Some(raw) = dir.to_str() else {
        return dir.to_path_buf();
    };
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(rest);
        }
    } else if raw == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dir.to_path_buf()
}

fn collect_bundles_in(
    dir: &Path,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<SearchItem>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() && !file_type.is_symlink() {
            continue;
        }
        let is_app = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"));
        if is_app {
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(canonical.clone()) {
                let title = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("App")
                    .to_owned();
                let subtitle = path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let id = ItemId(format!("app:{}", canonical.display()));
                out.push(SearchItem {
                    id,
                    kind: ItemKind::App,
                    title,
                    subtitle,
                    icon: IconRef::AppBundle(canonical.clone()),
                    keywords: Vec::new(),
                    actions: vec![Action::OpenPath(canonical)],
                });
            }
            continue;
        }
        if depth < 2 && file_type.is_dir() {
            collect_bundles_in(&path, depth + 1, seen, out);
        }
    }
}

#[cfg(test)]
mod misspelt_tests {
    use super::*;

    fn item(title: &str) -> SearchItem {
        SearchItem {
            id: ItemId(format!("app:{title}")),
            kind: ItemKind::App,
            title: title.to_owned(),
            subtitle: String::new(),
            icon: IconRef::Symbol("x"),
            keywords: vec![title.to_lowercase()],
            actions: Vec::new(),
        }
    }

    #[test]
    fn a_name_typed_in_full_beats_another_items_keyword() {
        let mut setter = item("Waypaper");
        setter.keywords.push("wallpapers".to_owned());
        let items = [setter, item("Wallpapers")];
        let mut matcher = Matcher::new(nucleo_matcher::Config::DEFAULT);
        let found = filter_items_with_options(
            &mut matcher,
            &items,
            "wallpapers",
            SearchSensitivity::Medium,
            &HashMap::new(),
        );
        assert_eq!(found, [1, 0]);
    }

    #[test]
    fn a_misspelt_name_still_finds_the_item() {
        let items: Vec<SearchItem> = ["Firefox", "Text Editor", "Settings", "Nextcloud"]
            .map(item)
            .into();
        let mut matcher = Matcher::new(nucleo_matcher::Config::DEFAULT);
        let mut find = |query: &str, sensitivity| -> Vec<&str> {
            filter_items_with_options(&mut matcher, &items, query, sensitivity, &HashMap::new())
                .into_iter()
                .map(|i| items[i].title.as_str())
                .collect()
        };
        let medium = SearchSensitivity::Medium;
        assert_eq!(find("nextl", medium), ["Nextcloud"]);
        assert_eq!(find("firefxo", medium), ["Firefox"]);
        assert_eq!(find("settigns", medium), ["Settings"]);
        assert_eq!(find("editro", medium), ["Text Editor"]);
        assert!(find("nextl", SearchSensitivity::High).len() <= 1);
        assert!(find("firefxo", SearchSensitivity::High).is_empty());
        assert!(find("zzzzzz", medium).is_empty());
        assert!(find("fxo", medium).is_empty());
    }
}
