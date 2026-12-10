//! Where snippets, quicklinks and notes live (Settings → Advanced → Data folder).
//!
//! By default they sit in the data dir (`snippets.json`, `quicklinks.json`, `notes.json`). With
//! a data folder chosen, `snippets.json` and `quicklinks.json` live there and each note is a
//! `.md` file in its `Notes` folder; note pins, window and settings stay in the data dir.
//! Switching folders never deletes anything from the previous place.

use std::path::{Path, PathBuf};

use launch_core::UserPrefs;
use launch_notes::NoteStore;
use launch_quicklinks::{QuicklinkDraft, QuicklinkStore};
use launch_snippets::SnippetStore;

const SNIPPETS_FILE: &str = "snippets.json";
const QUICKLINKS_FILE: &str = "quicklinks.json";
const NOTES_DIR: &str = "Notes";

/// Snippets of the current place. Only the default place gets the starter snippets on first
/// run: a chosen folder without `snippets.json` stays empty (switching moves or merges the
/// user's own snippets there), so Launch never writes defaults into someone's folder.
pub fn open_snippets(data_dir: &Path, prefs: &UserPrefs) -> SnippetStore {
    let root = prefs.library_root(data_dir);
    if prefs.library_dir.is_some() {
        SnippetStore::open(root)
    } else {
        SnippetStore::open_with_defaults(root)
    }
}

pub fn open_quicklinks(data_dir: &Path, prefs: &UserPrefs) -> QuicklinkStore {
    QuicklinkStore::open(prefs.library_root(data_dir))
}

pub fn open_notes(data_dir: &Path, prefs: &UserPrefs) -> NoteStore {
    notes_at(data_dir, prefs.library_dir.as_deref())
}

/// The notes of a place: Markdown files in `<folder>/Notes`, or `notes.json` for the default.
fn notes_at(data_dir: &Path, target: Option<&Path>) -> NoteStore {
    match target {
        Some(dir) => NoteStore::open_markdown(data_dir.to_path_buf(), dir.join(NOTES_DIR)),
        None => NoteStore::open(data_dir.to_path_buf()),
    }
}

/// "the default place" or the folder's path, for messages.
pub fn place_label(target: Option<&Path>) -> String {
    target.map_or_else(
        || "the default place".to_owned(),
        |d| d.display().to_string(),
    )
}

/// The library folder `prefs` would get for a folder picked by the user: the data dir itself
/// means the default.
pub fn normalize_choice(data_dir: &Path, picked: &Path) -> Option<PathBuf> {
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    (!same(picked, data_dir)).then(|| picked.to_path_buf())
}

/// What a folder already holds, counted without writing anything to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub snippets: usize,
    pub quicklinks: usize,
    pub notes: usize,
}

impl Contents {
    pub fn is_empty(&self) -> bool {
        self.snippets == 0 && self.quicklinks == 0 && self.notes == 0
    }

    /// "3 snippets, 1 quicklink and 12 notes" (only the non-zero parts).
    pub fn summary(&self) -> String {
        use crate::raycast_import::{join_and, plural};
        let parts: Vec<String> = [
            (self.snippets, "snippet", "snippets"),
            (self.quicklinks, "quicklink", "quicklinks"),
            (self.notes, "note", "notes"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| plural(n, one, many))
        .collect();
        if parts.is_empty() {
            "nothing yet".to_owned()
        } else {
            join_and(&parts)
        }
    }
}

/// Counts the items a place holds (`None` = the default place, the data dir), without
/// writing anything. `data_dir` holds the notes index.
pub fn contents(data_dir: &Path, target: Option<&Path>) -> Contents {
    let folder = target.unwrap_or(data_dir);
    let count = |file: &str, key: &str| {
        std::fs::read_to_string(folder.join(file))
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.get(key).and_then(|a| a.as_array()).map(Vec::len))
            .unwrap_or(0)
    };
    Contents {
        snippets: count(SNIPPETS_FILE, "snippets"),
        quicklinks: count(QUICKLINKS_FILE, "quicklinks"),
        notes: match target {
            Some(dir) => launch_notes::md_dir::count(&dir.join(NOTES_DIR)),
            None => notes_at(data_dir, None).len(),
        },
    }
}

/// Copies the current items to a place (`None` = the default place). Files it doesn't have yet
/// are copied whole; otherwise items it lacks are added (same keyword, or same name and link,
/// counts as already there). Notes go in as `.md` files in a data folder, or into `notes.json`
/// for the default place. Nothing is removed anywhere.
pub fn bring_items(
    data_dir: &Path,
    target: Option<&Path>,
    snippets: &SnippetStore,
    quicklinks: &QuicklinkStore,
    notes: &mut NoteStore,
) -> Result<(), String> {
    let folder = target.unwrap_or(data_dir);
    std::fs::create_dir_all(folder).map_err(|e| format!("Couldn't create the folder: {e}"))?;
    let now = launch_snippets::now_unix_secs();

    let snip_target = folder.join(SNIPPETS_FILE);
    let raw = snippets.export_json()?;
    if snip_target.exists() {
        SnippetStore::open(folder.to_path_buf()).import_json_merge(&raw, now)?;
    } else {
        std::fs::write(&snip_target, raw).map_err(|e| format!("Couldn't copy snippets: {e}"))?;
    }

    let ql_target = folder.join(QUICKLINKS_FILE);
    match quicklinks.store_path().filter(|p| p.exists()) {
        Some(source) if !ql_target.exists() => {
            std::fs::copy(source, &ql_target)
                .map_err(|e| format!("Couldn't copy quicklinks: {e}"))?;
        }
        _ => {
            let mut target = QuicklinkStore::open(folder.to_path_buf());
            for q in quicklinks.items() {
                target.merge_in(QuicklinkDraft::from_quicklink(q), now);
            }
        }
    }

    notes
        .flush()
        .map_err(|e| format!("Couldn't save notes: {e}"))?;
    match target {
        Some(dir) => {
            notes
                .copy_into_markdown(data_dir.to_path_buf(), dir.join(NOTES_DIR))
                .map_err(|e| format!("Couldn't copy notes: {e}"))?;
        }
        None => {
            let mut default = NoteStore::open(data_dir.to_path_buf());
            for note in notes.notes() {
                default.import_note(note.body.clone(), note.pinned, note.created_at_secs);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_snippets::SnippetDraft;

    use launch_core::test_support::TempDir;

    fn snippet(title: &str, keyword: &str) -> SnippetDraft {
        SnippetDraft {
            title: title.into(),
            content: format!("{title} text"),
            keyword: keyword.into(),
            ..SnippetDraft::default()
        }
    }

    #[test]
    fn move_then_merge_keeps_the_old_copy() {
        let tmp = TempDir::new("move");
        let data = tmp.0.join("data");
        let folder = tmp.0.join("Sync/Launch");
        let mut prefs = UserPrefs::default();

        let mut snips = open_snippets(&data, &prefs);
        snips.create(snippet("Hello", ";hi"), 1).unwrap();
        let mut links = open_quicklinks(&data, &prefs);
        links
            .create(
                QuicklinkDraft {
                    name: "Docs".into(),
                    url_template: "https://docs.rs/{query}".into(),
                    ..QuicklinkDraft::default()
                },
                1,
            )
            .unwrap();
        let mut notes = open_notes(&data, &prefs);
        notes.create("# Plans\nship it".into(), 5);
        let before = (snips.items().len(), links.items().len());

        assert!(contents(&data, Some(&folder)).is_empty());
        bring_items(&data, Some(&folder), &snips, &links, &mut notes).unwrap();
        prefs.library_dir = Some(folder.clone());
        let got = contents(&data, Some(&folder));
        assert_eq!(
            (got.snippets, got.quicklinks, got.notes),
            (before.0, before.1, 1)
        );
        assert!(folder.join("Notes/Plans.md").exists());

        // Merging again (folder now has data) adds nothing new.
        bring_items(&data, Some(&folder), &snips, &links, &mut notes).unwrap();
        assert_eq!(contents(&data, Some(&folder)), got);
        assert_eq!(open_snippets(&data, &prefs).items().len(), before.0);
        assert_eq!(open_notes(&data, &prefs).len(), 1);

        // The default location is untouched.
        let default = UserPrefs::default();
        assert_eq!(open_snippets(&data, &default).items().len(), before.0);
        assert_eq!(open_notes(&data, &default).len(), 1);

        // Back to the default place with a note written elsewhere: merging brings it in.
        std::fs::write(
            folder.join("Notes/Elsewhere.md"),
            "# Elsewhere\nfrom my phone",
        )
        .unwrap();
        let mut md = open_notes(&data, &prefs);
        assert_eq!(contents(&data, None).notes, 1);
        bring_items(&data, None, &snips, &links, &mut md).unwrap();
        assert_eq!(open_notes(&data, &default).len(), 2);
        assert!(folder.join("Notes/Elsewhere.md").exists());
    }

    #[test]
    fn merge_adds_only_missing_items() {
        let tmp = TempDir::new("merge");
        let data = tmp.0.join("data");
        let folder = tmp.0.join("lib");
        let prefs = UserPrefs {
            library_dir: Some(folder.clone()),
            ..UserPrefs::default()
        };
        let mut theirs = open_snippets(&data, &prefs);
        // A chosen folder never gets the starter snippets written into it.
        assert!(theirs.items().is_empty());
        assert!(!folder.join(SNIPPETS_FILE).exists());
        theirs.create(snippet("Theirs", ";t"), 1).unwrap();
        let theirs_count = theirs.items().len();

        let mut mine = SnippetStore::in_memory(Vec::new());
        mine.create(snippet("Mine", ";m"), 2).unwrap();
        mine.create(snippet("Dup", ";t"), 2).unwrap();
        let links = QuicklinkStore::in_memory(Vec::new());
        let mut notes = NoteStore::in_memory(Vec::new());
        bring_items(&data, Some(&folder), &mine, &links, &mut notes).unwrap();
        assert_eq!(open_snippets(&data, &prefs).items().len(), theirs_count + 1);
    }

    #[test]
    fn summary_and_choice() {
        let c = Contents {
            snippets: 3,
            quicklinks: 1,
            notes: 12,
        };
        assert_eq!(c.summary(), "3 snippets, 1 quicklink and 12 notes");
        assert_eq!(Contents::default().summary(), "nothing yet");
        let data = Path::new("/nonexistent/launch-data");
        assert_eq!(normalize_choice(data, data), None);
        assert!(normalize_choice(data, Path::new("/nonexistent/other")).is_some());
    }
}
