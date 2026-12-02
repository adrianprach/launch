//! Merges a parsed [`RaycastImportBundle`] into Launch's stores and preferences, and powers
//! both the Settings → Advanced UI and the `--import-rayconfig` CLI flow.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use launch_core::raycast_import::{
    RaycastImportBundle, RaycastImportError, decrypt_rayconfig_json, parse_raycast_value,
};
use launch_core::{UserPrefs, load_prefs, save_prefs};
use launch_notes::NoteStore;
use launch_quicklinks::{QuicklinkDraft, QuicklinkIcon, QuicklinkStore, validate_alias};
use launch_snippets::{SnippetDraft, SnippetStore, validate_keyword};
use rune::Shortcut;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RaycastApplyReport {
    pub snippets_added: usize,
    pub snippets_skipped: usize,
    pub quicklinks_added: usize,
    pub quicklinks_skipped: usize,
    pub notes_added: usize,
    pub notes_skipped: usize,
    pub prefs_updated: usize,
}

impl RaycastApplyReport {
    /// Accumulates counts from another import report into `self`.
    pub fn merge_from(&mut self, other: &Self) {
        self.snippets_added += other.snippets_added;
        self.snippets_skipped += other.snippets_skipped;
        self.quicklinks_added += other.quicklinks_added;
        self.quicklinks_skipped += other.quicklinks_skipped;
        self.notes_added += other.notes_added;
        self.notes_skipped += other.notes_skipped;
        self.prefs_updated += other.prefs_updated;
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.snippets_added > 0 {
            parts.push(plural(self.snippets_added, "snippet", "snippets"));
        }
        if self.quicklinks_added > 0 {
            parts.push(plural(self.quicklinks_added, "quicklink", "quicklinks"));
        }
        if self.notes_added > 0 {
            parts.push(plural(self.notes_added, "note", "notes"));
        }
        if self.prefs_updated > 0 {
            parts.push(plural(self.prefs_updated, "setting", "settings"));
        }
        if parts.is_empty() {
            let skipped = self.snippets_skipped + self.quicklinks_skipped + self.notes_skipped;
            if skipped > 0 {
                return "Everything in this file was already imported".to_owned();
            }
            return "Nothing new to import".to_owned();
        }
        let joined = match parts.as_slice() {
            [one] => one.clone(),
            [a, b] => format!("{a} and {b}"),
            [head @ .., last] => format!("{} and {last}", head.join(", ")),
            [] => String::new(),
        };
        format!("Imported {joined}")
    }
}

fn plural(n: usize, singular: &str, plural: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {plural}")
    }
}

fn valid_shortcut(raw: &str) -> Option<String> {
    let sc = raw.trim().parse::<Shortcut>().ok()?;
    sc.require_modifier().ok()?;
    Some(sc.to_string())
}

fn collect_used_app_shortcuts(prefs: &UserPrefs, notes_shortcut: Option<&str>) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw in [
        prefs.launcher_shortcut.as_str(),
        prefs.clipboard_shortcut.as_str(),
        prefs.snippets_shortcut.as_str(),
        prefs.caffeinate_shortcut.as_str(),
        prefs.notch.shortcut.as_str(),
    ] {
        if let Some(norm) = valid_shortcut(raw) {
            set.insert(norm);
        }
    }
    if let Some(n) = notes_shortcut.and_then(valid_shortcut) {
        set.insert(n);
    }
    for cmd in prefs.commands.values() {
        if let Some(norm) = valid_shortcut(&cmd.hotkey) {
            set.insert(norm);
        }
    }
    set
}

fn try_apply_app_shortcut(
    slot: &mut String,
    candidate: Option<&str>,
    used: &mut HashSet<String>,
) -> bool {
    let Some(raw) = candidate else {
        return false;
    };
    let Some(sc) = valid_shortcut(raw) else {
        return false;
    };
    if *slot == sc || used.contains(&sc) {
        return false;
    }
    if let Some(old) = valid_shortcut(slot) {
        used.remove(&old);
    }
    *slot = sc.clone();
    used.insert(sc);
    true
}

/// Applies a decoded [`RaycastImportBundle`] on top of existing Launch stores and preferences,
/// skipping duplicates and validating shortcuts/keywords/aliases.
pub fn apply_raycast_bundle(
    bundle: &RaycastImportBundle,
    prefs: &mut UserPrefs,
    snippets: &mut SnippetStore,
    quicklinks: &mut QuicklinkStore,
    mut notes: Option<&mut NoteStore>,
    now_secs: i64,
) -> RaycastApplyReport {
    let mut report = RaycastApplyReport::default();

    for snip in &bundle.snippets {
        let title_trimmed = snip.title.trim();
        let kw_trimmed = snip.keyword.trim();
        if title_trimmed.is_empty() || snip.content.trim().is_empty() {
            report.snippets_skipped += 1;
            continue;
        }
        if !kw_trimmed.is_empty() && validate_keyword(kw_trimmed).is_err() {
            report.snippets_skipped += 1;
            continue;
        }
        let dup = snippets.items().iter().any(|existing| {
            (existing.title.eq_ignore_ascii_case(title_trimmed) && existing.content == snip.content)
                || (!kw_trimmed.is_empty() && existing.keyword.eq_ignore_ascii_case(kw_trimmed))
        });
        if dup {
            report.snippets_skipped += 1;
            continue;
        }
        let shortcut = snip
            .shortcut
            .as_deref()
            .and_then(valid_shortcut)
            .filter(|sc| {
                !snippets
                    .items()
                    .iter()
                    .any(|e| e.shortcut.as_deref() == Some(sc.as_str()))
            });

        let draft = SnippetDraft {
            title: title_trimmed.to_owned(),
            keyword: kw_trimmed.to_owned(),
            content: snip.content.clone(),
            shortcut,
            tags: Vec::new(),
            pinned: false,
        };
        if snippets.create(draft, now_secs).is_ok() {
            report.snippets_added += 1;
        } else {
            report.snippets_skipped += 1;
        }
    }

    for ql in &bundle.quicklinks {
        let name_trimmed = ql.name.trim();
        let url_trimmed = ql.url_template.trim();
        if name_trimmed.is_empty() || url_trimmed.is_empty() {
            report.quicklinks_skipped += 1;
            continue;
        }
        let dup = quicklinks.items().iter().any(|existing| {
            existing.url_template.eq_ignore_ascii_case(url_trimmed)
                || existing.name.eq_ignore_ascii_case(name_trimmed)
        });
        if dup {
            report.quicklinks_skipped += 1;
            continue;
        }
        let alias = match validate_alias(&ql.alias) {
            Ok(a)
                if !a.is_empty()
                    && !quicklinks
                        .items()
                        .iter()
                        .any(|e| e.alias.eq_ignore_ascii_case(&a)) =>
            {
                a
            }
            _ => String::new(),
        };
        let draft = QuicklinkDraft {
            name: name_trimmed.to_owned(),
            url_template: url_trimmed.to_owned(),
            open_with: ql.open_with.clone(),
            open_with_name: None,
            icon: QuicklinkIcon::Auto,
            alias,
        };
        if quicklinks.create(draft, now_secs).is_ok() {
            report.quicklinks_added += 1;
        } else {
            report.quicklinks_skipped += 1;
        }
    }

    if let Some(note_store) = notes.as_deref_mut() {
        for note in &bundle.notes {
            if note_store.import_note(note.body.clone(), note.pinned, now_secs) {
                report.notes_added += 1;
            } else {
                report.notes_skipped += 1;
            }
        }
    }

    let current_notes_sc = notes.as_deref().map(|s| s.settings().shortcut.clone());
    let mut used_shortcuts = collect_used_app_shortcuts(prefs, current_notes_sc.as_deref());

    if try_apply_app_shortcut(
        &mut prefs.launcher_shortcut,
        bundle.prefs.launcher_shortcut.as_deref(),
        &mut used_shortcuts,
    ) {
        report.prefs_updated += 1;
    }
    if try_apply_app_shortcut(
        &mut prefs.clipboard_shortcut,
        bundle.prefs.clipboard_shortcut.as_deref(),
        &mut used_shortcuts,
    ) {
        report.prefs_updated += 1;
    }
    if try_apply_app_shortcut(
        &mut prefs.snippets_shortcut,
        bundle.prefs.snippets_shortcut.as_deref(),
        &mut used_shortcuts,
    ) {
        report.prefs_updated += 1;
    }
    if let Some(nav) = bundle.prefs.nav_style
        && prefs.nav_style != nav
    {
        prefs.nav_style = nav;
        report.prefs_updated += 1;
    }
    if let Some(pop) = bundle.prefs.pop_to_root_secs
        && prefs.pop_to_root_secs != pop
    {
        prefs.pop_to_root_secs = pop;
        report.prefs_updated += 1;
    }
    if let Some(menu) = bundle.prefs.show_menu_bar
        && prefs.show_menu_bar != menu
    {
        prefs.show_menu_bar = menu;
        report.prefs_updated += 1;
    }

    for cmd in &bundle.prefs.commands {
        let mut changed = false;
        let current_pref = prefs.commands.entry(cmd.id.clone()).or_default().clone();
        let mut next_pref = current_pref.clone();

        if let Some(alias) = &cmd.alias {
            let trimmed = alias.trim();
            if !trimmed.is_empty() && next_pref.alias != trimmed {
                next_pref.alias = trimmed.to_owned();
                changed = true;
            }
        }
        if let Some(hk) = cmd.hotkey.as_deref().and_then(valid_shortcut)
            && next_pref.hotkey != hk
            && !used_shortcuts.contains(&hk)
        {
            if let Some(old) = valid_shortcut(&next_pref.hotkey) {
                used_shortcuts.remove(&old);
            }
            next_pref.hotkey = hk.clone();
            used_shortcuts.insert(hk);
            changed = true;
        }
        if let Some(en) = cmd.enabled
            && next_pref.enabled != en
        {
            next_pref.enabled = en;
            changed = true;
        }
        if changed {
            prefs.commands.insert(cmd.id.clone(), next_pref);
            report.prefs_updated += 1;
        } else if prefs
            .commands
            .get(&cmd.id)
            .is_some_and(|p| *p == Default::default())
        {
            prefs.commands.remove(&cmd.id);
        }
    }

    if let Some(note_store) = notes
        && let Some(raw_ns) = &bundle.prefs.notes_shortcut
        && let Some(sc) = valid_shortcut(raw_ns)
        && note_store.settings().shortcut != sc
        && !used_shortcuts.contains(&sc)
    {
        let mut ns = note_store.settings().clone();
        ns.shortcut = sc;
        note_store.set_settings(ns);
        report.prefs_updated += 1;
    }

    report
}

/// Imports a `.rayconfig` or JSON export directly into a Launch `data_dir` (used by CLI
/// `--import-rayconfig`).
pub fn import_rayconfig_into_data_dir(
    file_path: &Path,
    password: Option<&str>,
    data_dir: &Path,
) -> Result<RaycastApplyReport, String> {
    let bytes =
        std::fs::read(file_path).map_err(|e| RaycastImportError::Io(e.to_string()).to_string())?;
    let val = decrypt_rayconfig_json(&bytes, password).map_err(|e| e.to_string())?;
    let bundle = parse_raycast_value(&val);

    std::fs::create_dir_all(data_dir).map_err(|e| format!("Failed creating data dir: {e}"))?;
    let mut prefs = load_prefs(data_dir);
    let mut snippets = SnippetStore::open(data_dir.to_path_buf());
    let mut quicklinks = QuicklinkStore::open(data_dir.to_path_buf());
    let mut notes = NoteStore::open(data_dir.to_path_buf());

    let report = apply_raycast_bundle(
        &bundle,
        &mut prefs,
        &mut snippets,
        &mut quicklinks,
        Some(&mut notes),
        launch_snippets::now_unix_secs(),
    );

    if report.prefs_updated > 0 || !data_dir.join("settings.json").exists() {
        save_prefs(data_dir, &prefs).map_err(|e| format!("Failed saving settings: {e}"))?;
    }
    Ok(report)
}

/// Imports multiple `.rayconfig` or JSON exports sequentially into `data_dir`, returning the
/// aggregated import report.
pub fn import_raycast_files_into_data_dir(
    paths: &[PathBuf],
    password: Option<&str>,
    data_dir: &Path,
) -> Result<RaycastApplyReport, String> {
    if paths.is_empty() {
        return Err("No Raycast files specified".to_owned());
    }
    let mut total = RaycastApplyReport::default();
    for path in paths {
        let report = import_rayconfig_into_data_dir(path, password, data_dir)?;
        total.merge_from(&report);
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use launch_core::NavStyle;
    use launch_core::raycast_import::{
        ImportedCommandPref, ImportedNote, ImportedPrefs, ImportedQuicklink, ImportedSnippet,
    };

    use super::*;

    #[test]
    fn apply_raycast_bundle_merges_and_deduplicates() {
        let dir = std::env::temp_dir().join(format!("launch-raycast-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let bundle = RaycastImportBundle {
            snippets: vec![
                ImportedSnippet {
                    title: "Standup".to_owned(),
                    keyword: ";standup".to_owned(),
                    content: "Yesterday / Today".to_owned(),
                    shortcut: Some("alt+shift+u".to_owned()),
                },
                ImportedSnippet {
                    title: "Bad Keyword".to_owned(),
                    keyword: "has space".to_owned(),
                    content: "ignored".to_owned(),
                    shortcut: None,
                },
            ],
            quicklinks: vec![
                ImportedQuicklink {
                    name: "Rust Docs".to_owned(),
                    url_template: "https://docs.rs/{argument name=\"crate\"}".to_owned(),
                    alias: "rs".to_owned(),
                    open_with: None,
                },
                // Duplicate alias with sample quicklinks ("gh"): alias clears, URL still imports.
                ImportedQuicklink {
                    name: "Alt GitHub".to_owned(),
                    url_template: "https://gist.github.com/".to_owned(),
                    alias: "gh".to_owned(),
                    open_with: None,
                },
            ],
            notes: vec![ImportedNote {
                title: "Imported".to_owned(),
                body: "# Imported\n\nBody text".to_owned(),
                pinned: true,
            }],
            prefs: ImportedPrefs {
                launcher_shortcut: Some("cmd+space".to_owned()),
                clipboard_shortcut: None,
                snippets_shortcut: None,
                notes_shortcut: Some("alt+shift+m".to_owned()),
                nav_style: Some(NavStyle::Vim),
                pop_to_root_secs: Some(300),
                show_menu_bar: None,
                commands: vec![ImportedCommandPref {
                    id: "builtin:clipboard".to_owned(),
                    alias: Some("cb".to_owned()),
                    hotkey: None,
                    enabled: None,
                }],
            },
        };

        let mut prefs = UserPrefs::default();
        let mut snippets = SnippetStore::in_memory(Vec::new());
        let mut quicklinks = QuicklinkStore::in_memory(launch_quicklinks::sample_quicklinks());
        let mut notes = NoteStore::in_memory(Vec::new());

        let first = apply_raycast_bundle(
            &bundle,
            &mut prefs,
            &mut snippets,
            &mut quicklinks,
            Some(&mut notes),
            1_795_820_400,
        );
        assert_eq!(first.snippets_added, 1);
        assert_eq!(first.snippets_skipped, 1);
        assert_eq!(first.quicklinks_added, 2);
        assert_eq!(first.notes_added, 1);
        assert!(first.prefs_updated >= 4);
        assert_eq!(prefs.launcher_shortcut, "super+space");
        assert_eq!(prefs.nav_style, NavStyle::Vim);
        assert_eq!(prefs.pop_to_root_secs, 300);
        assert_eq!(prefs.command_pref("builtin:clipboard").alias, "cb");
        assert_eq!(
            notes.settings().shortcut.parse::<Shortcut>().ok(),
            "alt+shift+m".parse::<Shortcut>().ok()
        );

        // Second import skips all existing items cleanly.
        let second = apply_raycast_bundle(
            &bundle,
            &mut prefs,
            &mut snippets,
            &mut quicklinks,
            Some(&mut notes),
            1_795_820_401,
        );
        assert_eq!(second.snippets_added, 0);
        assert_eq!(second.quicklinks_added, 0);
        assert_eq!(second.notes_added, 0);
        assert_eq!(second.prefs_updated, 0);
        assert_eq!(
            second.summary(),
            "Everything in this file was already imported"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
