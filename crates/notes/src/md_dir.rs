//! Notes kept as Markdown files in a folder the user chose (Settings → Advanced → Data folder),
//! one `<title>.md` per note, so other apps (Obsidian, an editor, a sync client) can open and
//! change them.
//!
//! Only the text lives in the files. Pins, creation times, the current note, the window frame
//! and notes settings stay in Launch's own `notes.json`, under `markdown` entries keyed by
//! folder, so the files stay plain Markdown and the default-location notes are kept untouched.
//! A file is renamed when its note's title changes (when the new name is free), written only
//! when its text changed, and removed with its note only if nobody else changed it meanwhile.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{TITLE_MAX_CHARS, UNTITLED};

/// Larger files are left alone (not notes Launch should load whole).
const MAX_NOTE_BYTES: u64 = 4 * 1024 * 1024;

/// What Launch remembers about one Markdown note (in `notes.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdEntry {
    /// The folder, as a path string.
    pub dir: String,
    /// File name inside it (`Groceries.md`).
    pub file: String,
    pub id: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub created_at_secs: i64,
}

/// A file on disk as Launch last wrote or read it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MdFile {
    pub name: String,
    pub written: String,
    pub mtime: Option<SystemTime>,
    /// The title stem the name follows. Only such files are renamed when the title changes;
    /// a name someone chose elsewhere (a body that doesn't start with it) is kept.
    pub follows_title: bool,
}

/// The Markdown-folder side of a `NoteStore`.
pub(crate) struct MdState {
    pub dir: PathBuf,
    /// Note id → its file.
    pub files: HashMap<String, MdFile>,
    /// `notes.json`'s own notes (the default location), written back unchanged.
    pub passthrough: Vec<crate::Note>,
    /// Index entries for other folders, written back unchanged.
    pub other_entries: Vec<MdEntry>,
    /// Notes deleted in Launch whose files go on the next save.
    pub deleted: HashSet<String>,
}

/// One `.md` file found in the folder; `body` is `None` when the caller didn't need it read.
pub(crate) struct Found {
    pub name: String,
    pub body: Option<String>,
    pub mtime: Option<SystemTime>,
}

pub(crate) fn dir_key(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

/// The `.md` files directly in `dir` (not hidden, not huge), by name, with every body read.
pub(crate) fn scan(dir: &Path) -> Vec<Found> {
    scan_reading(dir, |_, _| true)
}

/// How many notes (`.md` files) `dir` holds, without reading them.
pub fn count(dir: &Path) -> usize {
    scan_reading(dir, |_, _| false).len()
}

/// Like [`scan`], reading a file's body only when `read(name, mtime)` says so (a file that
/// fails to read as UTF-8 is left out).
pub(crate) fn scan_reading(
    dir: &Path,
    read: impl Fn(&str, Option<SystemTime>) -> bool,
) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Found> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') || !is_markdown(&name) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || meta.len() > MAX_NOTE_BYTES {
                return None;
            }
            let mtime = meta.modified().ok();
            let body = if read(&name, mtime) {
                Some(std::fs::read_to_string(entry.path()).ok()?)
            } else {
                None
            };
            Some(Found { name, body, mtime })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn is_markdown(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

pub(crate) fn secs(t: Option<SystemTime>) -> Option<i64> {
    let d = t?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
}

/// A file stem for a title: no path separators or characters other systems reject, no
/// leading dots, at most [`TITLE_MAX_CHARS`] characters.
pub fn file_stem_for(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .take(TITLE_MAX_CHARS)
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', '…'])
        .trim();
    if trimmed.is_empty() {
        UNTITLED.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// `<stem>.md`, or `<stem> 2.md`, `<stem> 3.md` … when taken (case-insensitively).
pub(crate) fn unique_name(stem: &str, taken: &HashSet<String>) -> String {
    let first = format!("{stem}.md");
    if !taken.contains(&first.to_lowercase()) {
        return first;
    }
    (2..)
        .map(|n| format!("{stem} {n}.md"))
        .find(|name| !taken.contains(&name.to_lowercase()))
        .unwrap_or(first)
}

/// Whether `name` is `stem.md` or one of its numbered variants (`stem 2.md`).
pub(crate) fn has_stem(name: &str, stem: &str) -> bool {
    let Some(base) = name
        .strip_suffix(".md")
        .or_else(|| name.strip_suffix(".markdown"))
    else {
        return false;
    };
    if base == stem {
        return true;
    }
    base.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix(' '))
        .is_some_and(|n| n.parse::<u32>().is_ok())
}

/// Writes `body` to `dir/name` through a hidden temporary file. Returns the new mtime.
pub(crate) fn write_atomic(
    dir: &Path,
    name: &str,
    body: &str,
) -> std::io::Result<Option<SystemTime>> {
    // A hidden temporary name, so apps watching the folder don't list it as a note.
    let path = dir.join(name);
    launch_core::write_atomic_via(
        &path,
        &dir.join(format!(".{name}.launch-tmp")),
        body.as_bytes(),
    )?;
    Ok(std::fs::metadata(&path).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_are_safe_and_names_unique() {
        assert_eq!(file_stem_for("Groceries"), "Groceries");
        assert_eq!(file_stem_for("a/b: c?"), "a-b- c-");
        assert_eq!(file_stem_for("..hidden"), "hidden");
        assert_eq!(file_stem_for("   "), UNTITLED);
        let taken: HashSet<String> = ["groceries.md".to_owned(), "groceries 2.md".to_owned()]
            .into_iter()
            .collect();
        assert_eq!(unique_name("Groceries", &taken), "Groceries 3.md");
        assert_eq!(unique_name("Todo", &taken), "Todo.md");
        assert!(has_stem("Groceries 2.md", "Groceries"));
        assert!(has_stem("Groceries.md", "Groceries"));
        assert!(!has_stem("Groceries list.md", "Groceries"));
    }
}
