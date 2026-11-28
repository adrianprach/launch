use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};

#[derive(Clone, Debug)]
pub struct AppCatalog {
    pub items: Vec<SearchItem>,
    pub discovery_ms: f64,
}

impl AppCatalog {
    pub fn discover() -> Self {
        let started = Instant::now();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for dir in app_search_dirs() {
            collect_bundles_in(&dir, 0, &mut seen, &mut items);
        }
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
        items.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.id.0.cmp(&b.id.0))
        });
        let discovery_ms = started.elapsed().as_secs_f64() * 1000.0;
        if items.is_empty() {
            items = sample_apps();
        }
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

pub fn filter_items(matcher: &mut Matcher, items: &[SearchItem], query: &str) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..items.len()).collect();
    }
    let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, u8, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let title_score = pattern.score(Utf32Str::new(&item.title, &mut buf), matcher);
            let kw_score = item
                .keywords
                .iter()
                .filter_map(|kw| pattern.score(Utf32Str::new(kw, &mut buf), matcher))
                .max();
            let exact_kw = item
                .keywords
                .iter()
                .any(|kw| kw.eq_ignore_ascii_case(trimmed));
            let (best, priority) = match (title_score, kw_score) {
                (Some(t), Some(k)) => {
                    if exact_kw {
                        (t.max(k), 0)
                    } else if t >= k {
                        (t, 1)
                    } else {
                        (k, 2)
                    }
                }
                (Some(t), None) => (t, 1),
                (None, Some(k)) => (k, if exact_kw { 0 } else { 2 }),
                (None, None) => return None,
            };
            Some((best, priority, item.title.len(), idx))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.1.eq(&0)
            .cmp(&b.1.eq(&0))
            .reverse()
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    scored.into_iter().map(|(_, _, _, idx)| idx).collect()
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

fn app_search_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
    ];
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        dirs.push(PathBuf::from(home).join("Applications"));
    }
    dirs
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
