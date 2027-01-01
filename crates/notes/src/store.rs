//! `<data_dir>/notes.json`: every note plus the notes window frame and notes settings.
//!
//! Writes are atomic (`notes.json.tmp` + fsync + rename). A file that fails to parse is
//! copied to `notes.json.corrupt.<unix-secs>` and the store starts empty, mirroring the
//! snippets and clipboard stores. Body edits only mark the store dirty; the app flushes on
//! autosave settle, hide, note switch and quit.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::md_dir::{self, MdEntry, MdFile, MdState};
use crate::{Note, derive_title, markdown, now_unix_secs};

pub const STORE_FILE: &str = "notes.json";
pub const SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_SHORTCUT: &str = "alt+shift+n";
pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const MIN_FONT_SIZE: f32 = 11.0;
pub const MAX_FONT_SIZE: f32 = 24.0;

/// Lines of a body that participate in fuzzy matching (keeps search O(notes) on huge notes).
const SEARCH_MAX_LINES: usize = 400;

/// Last on-screen frame of the notes window, in logical points (top-left origin).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl WindowFrame {
    pub const DEFAULT_WIDTH: f32 = 420.0;
    pub const DEFAULT_HEIGHT: f32 = 480.0;
    pub const MIN_WIDTH: f32 = 280.0;
    pub const MIN_HEIGHT: f32 = 220.0;

    /// Clamps the size to the minimum and drops non-finite values.
    pub fn sanitized(self) -> Option<Self> {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite());
        finite.then(|| Self {
            x: self.x,
            y: self.y,
            width: self.width.max(Self::MIN_WIDTH),
            height: self.height.max(Self::MIN_HEIGHT),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesSettings {
    /// Global toggle hotkey in Launch's shortcut syntax (`alt+shift+n`). Empty = disabled.
    pub shortcut: String,
    /// Keep the notes window above other apps' windows.
    pub float_on_top: bool,
    /// Editor font size in points.
    pub font_size: f32,
    /// Edit with Vim keys.
    pub vim: bool,
}

impl Default for NotesSettings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_SHORTCUT.to_owned(),
            float_on_top: true,
            font_size: DEFAULT_FONT_SIZE,
            vim: false,
        }
    }
}

impl NotesSettings {
    fn sanitized(mut self) -> Self {
        if !self.font_size.is_finite() {
            self.font_size = DEFAULT_FONT_SIZE;
        }
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.shortcut = self.shortcut.trim().to_owned();
        self
    }
}

#[derive(Serialize, Deserialize)]
struct Persisted {
    schema_version: u32,
    #[serde(default)]
    current_id: Option<String>,
    #[serde(default)]
    notes: Vec<Note>,
    #[serde(default)]
    window: Option<WindowFrame>,
    #[serde(default)]
    settings: NotesSettings,
    /// Notes kept as Markdown in user folders: what isn't in the files (see `md_dir`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    markdown: Vec<MdEntry>,
}

impl Default for Persisted {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            current_id: None,
            notes: Vec::new(),
            window: None,
            settings: NotesSettings::default(),
            markdown: Vec::new(),
        }
    }
}

pub struct NoteStore {
    data_dir: Option<PathBuf>,
    notes: Vec<Note>,
    current_id: Option<String>,
    window: Option<WindowFrame>,
    settings: NotesSettings,
    next_seq: u64,
    dirty: bool,
    recovered_from: Option<PathBuf>,
    /// Markdown index entries, written back unchanged while notes live in `notes.json`.
    md_index: Vec<MdEntry>,
    /// Set when the notes are Markdown files in a folder ([`Self::open_markdown`]).
    md: Option<MdState>,
}

impl NoteStore {
    /// Opens or initializes `<data_dir>/notes.json`. Never fails: unreadable files start empty
    /// and a corrupt file is preserved as `notes.json.corrupt.<ts>` (see [`Self::recovered_from`]).
    pub fn open(data_dir: PathBuf) -> Self {
        let (mut parsed, recovered_from) = read_persisted(&data_dir);
        let md_index = parsed
            .as_mut()
            .map(|p| std::mem::take(&mut p.markdown))
            .unwrap_or_default();
        let mut store = Self::from_parts(Some(data_dir), parsed);
        store.recovered_from = recovered_from;
        store.md_index = md_index;
        store
    }

    /// Notes as Markdown files in `notes_dir` (one `<title>.md` each), with pins, the current
    /// note, the window frame and settings kept in `<data_dir>/notes.json`. The notes stored
    /// in `notes.json` itself are left as they are.
    pub fn open_markdown(data_dir: PathBuf, notes_dir: PathBuf) -> Self {
        let (parsed, recovered_from) = read_persisted(&data_dir);
        let parsed = parsed.unwrap_or_default();
        let key = md_dir::dir_key(&notes_dir);
        let (mine, others): (Vec<MdEntry>, Vec<MdEntry>) =
            parsed.markdown.into_iter().partition(|e| e.dir == key);
        let mut files = HashMap::new();
        let mut notes = Vec::new();
        for found in md_dir::scan(&notes_dir) {
            let entry = mine.iter().find(|e| e.file == found.name);
            let (note, file) = md_note(found, entry);
            files.insert(note.id.clone(), file);
            notes.push(note);
        }
        let mut store = Self::from_parts(
            Some(data_dir),
            Some(Persisted {
                schema_version: SCHEMA_VERSION,
                current_id: parsed.current_id,
                notes,
                window: parsed.window,
                settings: parsed.settings,
                markdown: Vec::new(),
            }),
        );
        store.recovered_from = recovered_from;
        store.md = Some(MdState {
            dir: notes_dir,
            files,
            passthrough: parsed.notes,
            other_entries: others,
            deleted: HashSet::new(),
        });
        store
    }

    /// Copies these notes into the Markdown folder `notes_dir` as new `.md` files, keeping pins
    /// and creation times. Notes whose text is already there and blank notes are skipped; nothing
    /// is removed here. Flush this store first. Returns how many notes were added.
    pub fn copy_into_markdown(
        &self,
        data_dir: PathBuf,
        notes_dir: PathBuf,
    ) -> std::io::Result<usize> {
        let mut target = Self::open_markdown(data_dir, notes_dir);
        let mut added = 0;
        for note in &self.notes {
            let body = note.body.trim();
            if body.is_empty() || target.notes.iter().any(|n| n.body.trim() == body) {
                continue;
            }
            let mut copy = note.clone();
            if target.get(&copy.id).is_some() {
                copy.id = target.fresh_id(note.created_at_secs);
            }
            target.notes.push(copy);
            added += 1;
        }
        if added > 0 {
            target.sort_canonical();
            if target.current_id.is_none() {
                target.current_id = target.notes.first().map(|n| n.id.clone());
            }
            target.dirty = true;
            target.flush()?;
        }
        Ok(added)
    }

    /// The Markdown folder, when notes are kept there.
    pub fn markdown_dir(&self) -> Option<&Path> {
        self.md.as_ref().map(|m| m.dir.as_path())
    }

    /// Picks up changes other apps made to the Markdown files (new, edited, removed notes).
    /// Unsaved edits are written first. Returns whether anything changed; no-op otherwise.
    pub fn refresh_from_disk(&mut self) -> bool {
        if self.md.is_none() {
            return false;
        }
        let _ = self.flush();
        let Some(md) = &mut self.md else {
            return false;
        };
        // Only files that are new or changed since Launch last saw them are read.
        let seen: HashMap<&str, Option<std::time::SystemTime>> = md
            .files
            .values()
            .map(|f| (f.name.as_str(), f.mtime))
            .collect();
        let found = md_dir::scan_reading(&md.dir, |name, mtime| {
            seen.get(name).is_none_or(|known| *known != mtime)
        });
        drop(seen);
        let mut changed = false;
        // Known files that disappeared.
        let names: HashSet<&str> = found.iter().map(|f| f.name.as_str()).collect();
        let gone: Vec<String> = md
            .files
            .iter()
            .filter(|(_, f)| !names.contains(f.name.as_str()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            md.files.remove(&id);
            self.notes.retain(|n| n.id != id);
            changed = true;
        }
        let ids_by_name: HashMap<String, String> = md
            .files
            .iter()
            .map(|(id, f)| (f.name.clone(), id.clone()))
            .collect();
        for f in found {
            // A known file that wasn't read hasn't changed.
            let Some(body) = f.body.clone() else {
                continue;
            };
            match ids_by_name.get(&f.name) {
                Some(id) => {
                    let Some(file) = md.files.get_mut(id) else {
                        continue;
                    };
                    file.mtime = f.mtime;
                    if file.written != body {
                        if let Some(note) = self.notes.iter_mut().find(|n| n.id == *id) {
                            note.title = derive_title(&body);
                            note.body = body.clone();
                            note.updated_at_secs =
                                md_dir::secs(f.mtime).unwrap_or(note.updated_at_secs);
                        }
                        file.written = body;
                        changed = true;
                    }
                }
                None => {
                    if self.notes.iter().any(|n| n.id == format!("md:{}", f.name)) {
                        continue;
                    }
                    let (note, file) = md_note(f, None);
                    md.files.insert(note.id.clone(), file);
                    self.notes.push(note);
                    changed = true;
                }
            }
        }
        if changed {
            if self
                .current_id
                .as_deref()
                .is_some_and(|id| self.get(id).is_none())
            {
                self.current_id = None;
            }
            self.sort_canonical();
            if self.current_id.is_none() {
                self.current_id = self.notes.first().map(|n| n.id.clone());
            }
        }
        changed
    }

    /// Store without disk persistence (tests and headless scenes).
    pub fn in_memory(notes: Vec<Note>) -> Self {
        let current_id = notes.first().map(|n| n.id.clone());
        Self::from_parts(
            None,
            Some(Persisted {
                current_id,
                notes,
                ..Persisted::default()
            }),
        )
    }

    fn from_parts(data_dir: Option<PathBuf>, parsed: Option<Persisted>) -> Self {
        let (current_id, mut notes, window, settings) = match parsed {
            Some(p) => (p.current_id, p.notes, p.window, p.settings),
            None => (None, Vec::new(), None, NotesSettings::default()),
        };
        notes.retain(|n| !n.id.trim().is_empty());
        let mut seen = std::collections::HashSet::new();
        notes.retain(|n| seen.insert(n.id.clone()));
        for note in &mut notes {
            note.title = derive_title(&note.body);
        }
        let mut store = Self {
            data_dir,
            next_seq: notes.len() as u64,
            notes,
            current_id,
            window: window.and_then(WindowFrame::sanitized),
            settings: settings.sanitized(),
            dirty: false,
            recovered_from: None,
            md_index: Vec::new(),
            md: None,
        };
        if store
            .current_id
            .as_deref()
            .is_some_and(|id| store.get(id).is_none())
        {
            store.current_id = None;
        }
        store.sort_canonical();
        if store.current_id.is_none() {
            store.current_id = store.notes.first().map(|n| n.id.clone());
        }
        let keep = store.current_id.clone();
        store.prune_blank_except(keep.as_deref());
        store
    }

    // ----- accessors ------------------------------------------------------------------------

    /// Notes in canonical order: pinned first, then most recently updated.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn len(&self) -> usize {
        self.notes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.notes.iter().position(|n| n.id == id)
    }

    pub fn current_id(&self) -> Option<&str> {
        self.current_id.as_deref()
    }

    pub fn current(&self) -> Option<&Note> {
        self.current_id.as_deref().and_then(|id| self.get(id))
    }

    pub fn window_frame(&self) -> Option<WindowFrame> {
        self.window
    }

    pub fn settings(&self) -> &NotesSettings {
        &self.settings
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// `<data_dir>/notes.json` for persistent stores.
    pub fn store_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join(STORE_FILE))
    }

    /// Backup path when `open` found a corrupt file.
    pub fn recovered_from(&self) -> Option<&Path> {
        self.recovered_from.as_deref()
    }

    /// Id of the note `delta` steps away from `id` in canonical order (wrapping).
    pub fn adjacent(&self, id: &str, delta: isize) -> Option<&str> {
        let len = self.notes.len() as isize;
        if len == 0 {
            return None;
        }
        let idx = self.index_of(id)? as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        self.notes.get(next).map(|n| n.id.as_str())
    }

    // ----- mutations ------------------------------------------------------------------------

    /// Returns the current note id, creating an empty note when there is none.
    pub fn ensure_current(&mut self, now_secs: i64) -> String {
        if let Some(id) = self.current_id.clone()
            && self.get(&id).is_some()
        {
            return id;
        }
        if let Some(first) = self.notes.first().map(|n| n.id.clone()) {
            self.current_id = Some(first.clone());
            self.dirty = true;
            return first;
        }
        self.create(String::new(), now_secs)
    }

    /// Creates a note, makes it current and returns its id. A blank previously-current note is
    /// dropped (so ⌘N twice does not pile up empty notes). Saved on the next flush.
    pub fn create(&mut self, body: String, now_secs: i64) -> String {
        if let Some(current) = self.current()
            && current.is_blank()
            && body.trim().is_empty()
        {
            return current.id.clone();
        }
        let id = self.fresh_id(now_secs);
        self.notes.push(Note::new(id.clone(), body, now_secs));
        self.current_id = Some(id.clone());
        self.prune_blank_except(Some(&id));
        self.sort_canonical();
        self.dirty = true;
        id
    }

    /// Imports an external note without disturbing `current_id`, skipping empty or exact-duplicate
    /// bodies. Returns `true` if inserted and flushed to disk.
    pub fn import_note(&mut self, body: String, pinned: bool, now_secs: i64) -> bool {
        let trimmed = body.trim();
        if trimmed.is_empty()
            || self
                .notes
                .iter()
                .any(|existing| existing.body.trim() == trimmed)
        {
            return false;
        }
        let id = self.fresh_id(now_secs);
        let mut note = Note::new(id, body, now_secs);
        note.pinned = pinned;
        self.notes.push(note);
        if self.current_id.is_none() {
            self.current_id = self.notes.first().map(|n| n.id.clone());
        }
        self.sort_canonical();
        self.dirty = true;
        let _ = self.flush();
        true
    }

    /// Switches the current note. Drops the previous note if it is blank.
    pub fn set_current(&mut self, id: &str) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        if self.current_id.as_deref() != Some(id) {
            self.current_id = Some(id.to_owned());
            self.prune_blank_except(Some(id));
            self.dirty = true;
        }
        true
    }

    /// Replaces a note's body (re-deriving the title). Marks dirty; does not write.
    pub fn set_body(&mut self, id: &str, body: &str, now_secs: i64) -> bool {
        let Some(note) = self.notes.iter_mut().find(|n| n.id == id) else {
            return false;
        };
        if note.body == body {
            return false;
        }
        note.body = body.to_owned();
        note.title = derive_title(body);
        note.updated_at_secs = now_secs;
        self.sort_canonical();
        self.dirty = true;
        true
    }

    /// Flips the checkbox on `line_idx` of note `id`. Marks dirty.
    pub fn toggle_checkbox(&mut self, id: &str, line_idx: usize, now_secs: i64) -> bool {
        let Some(new_body) = self
            .get(id)
            .and_then(|n| markdown::toggle_checkbox_at_line(&n.body, line_idx))
        else {
            return false;
        };
        self.set_body(id, &new_body, now_secs)
    }

    /// Pins / unpins and saves immediately. Returns the new pinned state.
    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let note = self.notes.iter_mut().find(|n| n.id == id)?;
        note.pinned = !note.pinned;
        let pinned = note.pinned;
        self.sort_canonical();
        self.dirty = true;
        let _ = self.flush();
        Some(pinned)
    }

    /// Deletes a note and saves immediately. If it was current, the next note in canonical
    /// order becomes current (or none when the store is now empty).
    pub fn delete(&mut self, id: &str) -> bool {
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        self.notes.remove(idx);
        if let Some(md) = &mut self.md {
            md.deleted.insert(id.to_owned());
        }
        if self.current_id.as_deref() == Some(id) {
            let next = idx.min(self.notes.len().saturating_sub(1));
            self.current_id = self.notes.get(next).map(|n| n.id.clone());
        }
        self.dirty = true;
        let _ = self.flush();
        true
    }

    /// Remembers the window frame (saved with the next flush).
    pub fn set_window_frame(&mut self, frame: WindowFrame) {
        let frame = frame.sanitized();
        if frame.is_some() && frame != self.window {
            self.window = frame;
            self.dirty = true;
        }
    }

    /// Replaces the settings and saves immediately.
    pub fn set_settings(&mut self, settings: NotesSettings) {
        let settings = settings.sanitized();
        if settings != self.settings {
            self.settings = settings;
            self.dirty = true;
            let _ = self.flush();
        }
    }

    /// Writes to disk when dirty. Returns `Ok(true)` when a write happened. In-memory stores
    /// just clear the flag.
    pub fn flush(&mut self) -> std::io::Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        self.save_atomic()?;
        self.dirty = false;
        Ok(true)
    }

    // ----- search ---------------------------------------------------------------------------

    /// Indices into [`Self::notes`] matching `query`. Empty query = canonical order.
    /// Ranking: title substring > title fuzzy > body-only match; then fuzzy score; then
    /// pinned; then most recently updated.
    pub fn search(&self, matcher: &mut Matcher, query: &str) -> Vec<usize> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return (0..self.notes.len()).collect();
        }
        let needle = trimmed.to_lowercase();
        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u8, u32, bool, i64, usize)> = self
            .notes
            .iter()
            .enumerate()
            .filter_map(|(idx, note)| {
                let title_lower = note.title.to_lowercase();
                let title_score = pattern.score(Utf32Str::new(&note.title, &mut buf), matcher);
                let body_score = note
                    .body
                    .lines()
                    .take(SEARCH_MAX_LINES)
                    .filter(|l| !l.trim().is_empty())
                    .filter_map(|l| pattern.score(Utf32Str::new(l, &mut buf), matcher))
                    .max();
                let tier = if title_lower.contains(&needle) {
                    3
                } else if title_score.is_some() {
                    2
                } else if body_score.is_some() {
                    1
                } else {
                    return None;
                };
                let score = title_score.unwrap_or(0).max(body_score.unwrap_or(0));
                Some((tier, score, note.pinned, note.updated_at_secs, idx))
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

    // ----- internals ------------------------------------------------------------------------

    fn fresh_id(&mut self, now_secs: i64) -> String {
        loop {
            self.next_seq = self.next_seq.wrapping_add(1);
            let id = format!("note-{now_secs:x}-{:04x}", self.next_seq);
            if self.get(&id).is_none() {
                return id;
            }
        }
    }

    fn prune_blank_except(&mut self, keep: Option<&str>) {
        let before = self.notes.len();
        self.notes
            .retain(|n| !n.is_blank() || n.pinned || Some(n.id.as_str()) == keep);
        if self.notes.len() != before {
            self.dirty = true;
        }
    }

    fn sort_canonical(&mut self) {
        self.notes.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at_secs.cmp(&a.updated_at_secs))
                .then_with(|| b.created_at_secs.cmp(&a.created_at_secs))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    /// Writes each changed note to its Markdown file (renaming files whose title changed and
    /// removing deleted notes' files, unless another app changed them), and returns the index
    /// entries for `notes.json`.
    fn save_markdown(&mut self) -> std::io::Result<Vec<MdEntry>> {
        let Some(md) = &mut self.md else {
            return Ok(Vec::new());
        };
        std::fs::create_dir_all(&md.dir)?;
        // Deleted notes: remove their file only if it still holds what Launch wrote.
        for id in std::mem::take(&mut md.deleted) {
            if let Some(file) = md.files.remove(&id) {
                let path = md.dir.join(&file.name);
                if std::fs::read_to_string(&path).is_ok_and(|now| now == file.written) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        // Notes dropped for being blank keep their file (it may be someone's empty note).
        let live: HashSet<&str> = self.notes.iter().map(|n| n.id.as_str()).collect();
        md.files.retain(|id, _| live.contains(id.as_str()));

        let mut taken: HashSet<String> = md.files.values().map(|f| f.name.to_lowercase()).collect();
        for found in md_dir::scan_reading(&md.dir, |_, _| false) {
            taken.insert(found.name.to_lowercase());
        }
        let mut first_error = None;
        for note in &self.notes {
            if note.is_blank() && !md.files.contains_key(&note.id) {
                continue;
            }
            let stem = md_dir::file_stem_for(&note.title);
            let current = md.files.get(&note.id).cloned();
            let name = match &current {
                Some(file) if !file.follows_title || md_dir::has_stem(&file.name, &stem) => {
                    file.name.clone()
                }
                Some(file) => {
                    taken.remove(&file.name.to_lowercase());
                    let name = md_dir::unique_name(&stem, &taken);
                    if std::fs::rename(md.dir.join(&file.name), md.dir.join(&name)).is_ok() {
                        name
                    } else {
                        file.name.clone()
                    }
                }
                None => md_dir::unique_name(&stem, &taken),
            };
            taken.insert(name.to_lowercase());
            let unchanged = current
                .as_ref()
                .is_some_and(|f| f.written == note.body && f.name == name);
            let mut mtime = current.as_ref().and_then(|f| f.mtime);
            if !unchanged || current.as_ref().is_some_and(|f| f.name != name) {
                match md_dir::write_atomic(&md.dir, &name, &note.body) {
                    Ok(t) => mtime = t,
                    Err(e) => {
                        first_error.get_or_insert(e);
                        continue;
                    }
                }
            }
            md.files.insert(
                note.id.clone(),
                MdFile {
                    follows_title: current.as_ref().is_none_or(|f| f.follows_title),
                    name,
                    written: note.body.clone(),
                    mtime,
                },
            );
        }
        if let Some(e) = first_error {
            return Err(e);
        }
        let key = md_dir::dir_key(&md.dir);
        let mut entries = md.other_entries.clone();
        for note in &self.notes {
            if let Some(file) = md.files.get(&note.id) {
                entries.push(MdEntry {
                    dir: key.clone(),
                    file: file.name.clone(),
                    id: note.id.clone(),
                    pinned: note.pinned,
                    created_at_secs: note.created_at_secs,
                });
            }
        }
        Ok(entries)
    }

    fn save_atomic(&mut self) -> std::io::Result<()> {
        let Some(dir) = self.data_dir.clone() else {
            return Ok(());
        };
        let (notes, markdown) = if self.md.is_some() {
            let entries = self.save_markdown()?;
            let passthrough = self
                .md
                .as_ref()
                .map(|m| m.passthrough.clone())
                .unwrap_or_default();
            (passthrough, entries)
        } else {
            (self.notes.clone(), self.md_index.clone())
        };
        let payload = Persisted {
            schema_version: SCHEMA_VERSION,
            current_id: self.current_id.clone(),
            notes,
            window: self.window,
            settings: self.settings.clone(),
            markdown,
        };
        launch_core::write_json_atomic(&dir.join(STORE_FILE), &payload)
    }
}

/// A note and its file record from a scanned `.md` file (read in full), with the id, pin and
/// creation time from its index `entry` when there is one.
fn md_note(found: md_dir::Found, entry: Option<&MdEntry>) -> (Note, MdFile) {
    let body = found.body.unwrap_or_default();
    let id = entry.map_or_else(|| format!("md:{}", found.name), |e| e.id.clone());
    let updated = md_dir::secs(found.mtime).unwrap_or_else(now_unix_secs);
    let mut note = Note::new(id, body.clone(), updated);
    note.created_at_secs = entry
        .map(|e| e.created_at_secs)
        .filter(|c| *c > 0)
        .unwrap_or(updated);
    note.pinned = entry.is_some_and(|e| e.pinned);
    let follows_title = md_dir::has_stem(&found.name, &md_dir::file_stem_for(&note.title));
    let file = MdFile {
        name: found.name,
        written: body,
        mtime: found.mtime,
        follows_title,
    };
    (note, file)
}

/// Reads `<data_dir>/notes.json`; a file that fails to parse is set aside as
/// `notes.json.corrupt.<ts>` (returned as the second value).
fn read_persisted(data_dir: &Path) -> (Option<Persisted>, Option<PathBuf>) {
    let path = data_dir.join(STORE_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return (None, None);
    };
    match serde_json::from_str::<Persisted>(&raw) {
        Ok(p) => (Some(p), None),
        Err(_) => {
            let backup = data_dir.join(format!("{STORE_FILE}.corrupt.{}", now_unix_secs()));
            if std::fs::copy(&path, &backup).is_ok() {
                let _ = std::fs::remove_file(&path);
                (None, Some(backup))
            } else {
                (None, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_notes;
    use nucleo_matcher::Config;

    use launch_core::test_support::TempDir;

    fn titles(store: &NoteStore, idxs: &[usize]) -> Vec<String> {
        idxs.iter()
            .map(|i| store.notes()[*i].title.clone())
            .collect()
    }

    fn md_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|r| {
                r.flatten()
                    .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn copy_into_markdown_adds_missing_notes_and_keeps_the_original() {
        let tmp = TempDir::new("md-copy");
        let data = tmp.0.join("data");
        let folder = tmp.0.join("Library/Notes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Ideas.md"), "# Ideas\nalready here").unwrap();
        let mut store = NoteStore::open(data.clone());
        let pinned = store.create("# Plans\nship it".into(), 10);
        store.toggle_pin(&pinned);
        store.create("# Ideas\nalready here".into(), 20);
        store.flush().unwrap();

        assert_eq!(
            store
                .copy_into_markdown(data.clone(), folder.clone())
                .unwrap(),
            1
        );
        assert_eq!(md_files(&folder), vec!["Ideas.md", "Plans.md"]);
        let md = NoteStore::open_markdown(data.clone(), folder.clone());
        assert!(
            md.get(&pinned).is_some_and(|n| n.pinned),
            "pin carried over"
        );
        // Copying again adds nothing; the default store still has both notes.
        assert_eq!(store.copy_into_markdown(data.clone(), folder).unwrap(), 0);
        assert_eq!(NoteStore::open(data).len(), 2);
    }

    #[test]
    fn markdown_folder_round_trip_rename_and_pins() {
        let tmp = TempDir::new("md");
        let data = tmp.0.join("data");
        let folder = tmp.0.join("Library/Notes");
        // A note in the default location stays where it is.
        {
            let mut store = NoteStore::open(data.clone());
            store.create("# Private\nkept in notes.json".into(), 50);
            store.flush().unwrap();
        }
        let id = {
            let mut store = NoteStore::open_markdown(data.clone(), folder.clone());
            assert!(store.is_empty(), "the folder starts empty");
            let id = store.create("# Groceries\n- milk".into(), 100);
            store.toggle_pin(&id);
            store.flush().unwrap();
            id
        };
        assert_eq!(md_files(&folder), vec!["Groceries.md"]);
        assert_eq!(
            std::fs::read_to_string(folder.join("Groceries.md")).unwrap(),
            "# Groceries\n- milk"
        );

        // Reopened: same id and pin (from notes.json), text from the file.
        let mut store = NoteStore::open_markdown(data.clone(), folder.clone());
        assert_eq!(store.len(), 1);
        let note = store.get(&id).expect("same id");
        assert!(note.pinned);
        // A new title renames the file.
        store.set_body(&id, "# Shopping\n- milk\n- eggs", 200);
        store.flush().unwrap();
        assert_eq!(md_files(&folder), vec!["Shopping.md"]);
        drop(store);

        // The default-location note is untouched.
        let json = NoteStore::open(data.clone());
        assert_eq!(json.len(), 1);
        assert_eq!(json.notes()[0].title, "Private");
    }

    #[test]
    fn markdown_folder_follows_other_apps_and_deletes_safely() {
        let tmp = TempDir::new("md-ext");
        let data = tmp.0.join("data");
        let folder = tmp.0.join("Notes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Ideas.md"), "# Ideas\none").unwrap();
        std::fs::write(folder.join("readme.txt"), "not a note").unwrap();
        std::fs::write(folder.join("Empty.md"), "").unwrap();

        let mut store = NoteStore::open_markdown(data.clone(), folder.clone());
        let ideas = store
            .notes()
            .iter()
            .find(|n| n.title == "Ideas")
            .map(|n| n.id.clone())
            .expect("existing Markdown files load");

        // Another app edits a file and adds one.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(folder.join("Ideas.md"), "# Ideas\none\ntwo").unwrap();
        std::fs::write(folder.join("Travel.md"), "# Travel").unwrap();
        assert!(store.refresh_from_disk());
        assert_eq!(store.get(&ideas).unwrap().body, "# Ideas\none\ntwo");
        assert!(store.notes().iter().any(|n| n.title == "Travel"));

        // Deleting removes the file; an empty file nobody touched in Launch stays.
        store.delete(&ideas);
        store.flush().unwrap();
        assert!(!folder.join("Ideas.md").exists());
        assert!(folder.join("Empty.md").exists());
        assert!(folder.join("readme.txt").exists());

        // A file removed elsewhere disappears from Launch.
        std::fs::remove_file(folder.join("Travel.md")).unwrap();
        assert!(store.refresh_from_disk());
        assert!(!store.notes().iter().any(|n| n.title == "Travel"));
    }

    #[test]
    fn round_trips_notes_window_and_settings() {
        let tmp = TempDir::new("roundtrip");
        let (a, b) = {
            let mut store = NoteStore::open(tmp.0.clone());
            assert!(store.is_empty());
            let a = store.create("# First\nbody".into(), 100);
            let b = store.create("Second note".into(), 200);
            store.set_body(&a, "# First edited\nmore", 300);
            store.toggle_pin(&b);
            store.set_window_frame(WindowFrame {
                x: 40.0,
                y: 60.0,
                width: 500.0,
                height: 520.0,
            });
            store.set_settings(NotesSettings {
                shortcut: "cmd+shift+j".into(),
                float_on_top: false,
                font_size: 16.0,
                vim: true,
            });
            store.set_current(&a);
            assert!(store.flush().is_ok());
            assert!(!store.is_dirty());
            (a, b)
        };

        let store = NoteStore::open(tmp.0.clone());
        assert_eq!(store.len(), 2);
        assert_eq!(store.current_id(), Some(a.as_str()));
        assert_eq!(store.notes()[0].id, b, "pinned first");
        let first = store.get(&a).unwrap();
        assert_eq!(first.title, "First edited");
        assert_eq!(first.body, "# First edited\nmore");
        assert_eq!(first.created_at_secs, 100);
        assert_eq!(first.updated_at_secs, 300);
        assert!(store.get(&b).unwrap().pinned);
        assert_eq!(
            store.window_frame(),
            Some(WindowFrame {
                x: 40.0,
                y: 60.0,
                width: 500.0,
                height: 520.0
            })
        );
        assert_eq!(store.settings().shortcut, "cmd+shift+j");
        assert!(!store.settings().float_on_top);
        assert_eq!(store.settings().font_size, 16.0);

        let raw = std::fs::read_to_string(tmp.0.join(STORE_FILE)).unwrap();
        assert!(raw.contains("\"schema_version\": 1"));
        assert!(!tmp.0.join("notes.json.tmp").exists());
    }

    #[test]
    fn edits_are_not_written_until_flush() {
        let tmp = TempDir::new("debounce");
        let mut store = NoteStore::open(tmp.0.clone());
        let id = store.create("draft".into(), 1);
        store.flush().unwrap();
        store.set_body(&id, "draft edited", 2);
        assert!(store.is_dirty());
        assert_eq!(
            NoteStore::open(tmp.0.clone()).get(&id).unwrap().body,
            "draft"
        );
        assert!(store.flush().unwrap());
        assert!(!store.flush().unwrap());
        assert_eq!(
            NoteStore::open(tmp.0.clone()).get(&id).unwrap().body,
            "draft edited"
        );
    }

    #[test]
    fn corrupt_file_is_backed_up_and_store_starts_empty() {
        let tmp = TempDir::new("corrupt");
        std::fs::write(tmp.0.join(STORE_FILE), "{ not json").unwrap();
        let mut store = NoteStore::open(tmp.0.clone());
        assert!(store.is_empty());
        let backup = store.recovered_from().unwrap().to_path_buf();
        assert!(backup.exists());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "{ not json");
        assert!(!tmp.0.join(STORE_FILE).exists());

        store.create("fresh".into(), 5);
        store.flush().unwrap();
        assert_eq!(NoteStore::open(tmp.0.clone()).len(), 1);
    }

    #[test]
    fn tolerates_missing_fields_bad_values_and_dangling_current() {
        let tmp = TempDir::new("lenient");
        let raw = r#"{
            "schema_version": 1,
            "current_id": "gone",
            "notes": [
                {"id": "n1", "body": "Hello\nworld", "updated_at_secs": 5},
                {"id": "n1", "body": "duplicate"},
                {"id": "", "body": "no id"},
                {"id": "n2", "body": "  ", "updated_at_secs": 1}
            ],
            "window": {"x": 0, "y": 0, "width": 10, "height": 10},
            "settings": {"font_size": 99}
        }"#;
        std::fs::write(tmp.0.join(STORE_FILE), raw).unwrap();
        let store = NoteStore::open(tmp.0.clone());
        assert_eq!(
            store.len(),
            1,
            "duplicates, empty ids and blank notes dropped"
        );
        assert_eq!(store.current_id(), Some("n1"));
        assert_eq!(store.current().unwrap().title, "Hello");
        let frame = store.window_frame().unwrap();
        assert_eq!(frame.width, WindowFrame::MIN_WIDTH);
        assert_eq!(store.settings().font_size, MAX_FONT_SIZE);
        assert_eq!(store.settings().shortcut, DEFAULT_SHORTCUT);
        assert!(store.recovered_from().is_none());
    }

    #[test]
    fn blank_notes_are_pruned_when_switching_away() {
        let mut store = NoteStore::in_memory(sample_notes());
        let before = store.len();
        let blank = store.create(String::new(), 10);
        assert_eq!(store.len(), before + 1);
        assert_eq!(
            store.create(String::new(), 11),
            blank,
            "no second blank note"
        );
        assert!(store.set_current("note-002"));
        assert_eq!(store.len(), before);
        assert!(store.get(&blank).is_none());
    }

    #[test]
    fn ensure_current_creates_when_empty() {
        let mut store = NoteStore::in_memory(Vec::new());
        assert!(store.current().is_none());
        let id = store.ensure_current(42);
        assert_eq!(store.current_id(), Some(id.as_str()));
        assert_eq!(store.ensure_current(43), id);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn delete_moves_current_to_neighbour() {
        let mut store = NoteStore::in_memory(sample_notes());
        let order: Vec<String> = store.notes().iter().map(|n| n.id.clone()).collect();
        store.set_current(&order[1]);
        assert!(store.delete(&order[1]));
        assert_eq!(store.current_id(), Some(order[2].as_str()));
        assert!(!store.delete("missing"));
        let last = store.notes().last().unwrap().id.clone();
        store.set_current(&last);
        store.delete(&last);
        assert_eq!(
            store.current_id(),
            store.notes().last().map(|n| n.id.as_str())
        );
    }

    #[test]
    fn canonical_order_is_pinned_then_recent() {
        let mut store = NoteStore::in_memory(sample_notes());
        let ids: Vec<&str> = store.notes().iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["note-001", "note-002", "note-003", "note-004"]);
        store.set_body("note-004", "Snippet ideas edited", 1_900_000_000);
        let ids: Vec<&str> = store.notes().iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["note-001", "note-004", "note-002", "note-003"]);
        assert_eq!(store.adjacent("note-001", -1), Some("note-003"));
        assert_eq!(store.adjacent("note-003", 1), Some("note-001"));
    }

    #[test]
    fn search_ranks_title_over_body_and_pinned_recent_ties() {
        let mut store = NoteStore::in_memory(sample_notes());
        let mut matcher = Matcher::new(Config::DEFAULT);

        let all = store.search(&mut matcher, "  ");
        assert_eq!(all, vec![0, 1, 2, 3]);

        // "groceries" is a title; "coffee" lives only in its body.
        let hits = store.search(&mut matcher, "groceries");
        assert_eq!(titles(&store, &hits)[0], "Groceries");
        let hits = store.search(&mut matcher, "coffee");
        assert_eq!(titles(&store, &hits), vec!["Groceries"]);

        // "meeting" is in note-003's title; no other note mentions it.
        let hits = store.search(&mut matcher, "meeting");
        assert_eq!(titles(&store, &hits)[0], "Meeting with design");

        // Title substring beats a body-only match of the same word.
        store.create("Footer polish\nlauncher footer only".into(), 50);
        let hits = store.search(&mut matcher, "footer");
        let ranked = titles(&store, &hits);
        assert_eq!(ranked[0], "Footer polish");
        assert!(ranked.contains(&"Meeting with design".to_owned()));

        assert!(store.search(&mut matcher, "zzqqxx").is_empty());
    }

    #[test]
    fn search_ties_prefer_pinned_then_recent() {
        let mk = |id: &str, updated: i64, pinned: bool| {
            let mut n = Note::new(id.into(), "Todo list".into(), 0);
            n.updated_at_secs = updated;
            n.pinned = pinned;
            n
        };
        let store = NoteStore::in_memory(vec![
            mk("old", 1, false),
            mk("new", 9, false),
            mk("pin", 0, true),
        ]);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let hits = store.search(&mut matcher, "todo");
        let ids: Vec<&str> = hits.iter().map(|i| store.notes()[*i].id.as_str()).collect();
        assert_eq!(ids, ["pin", "new", "old"]);
    }

    #[test]
    fn toggle_checkbox_updates_body_and_title() {
        let mut store = NoteStore::in_memory(sample_notes());
        assert!(store.toggle_checkbox("note-001", 6, 7));
        assert!(
            store
                .get("note-001")
                .unwrap()
                .body
                .contains("- [x] Floating window")
        );
        assert!(
            !store.toggle_checkbox("note-001", 0, 8),
            "heading is not a checkbox"
        );
        assert!(store.is_dirty());
    }

    #[test]
    fn in_memory_flush_never_touches_disk() {
        let mut store = NoteStore::in_memory(sample_notes());
        store.set_body("note-002", "changed", 1);
        assert!(store.flush().unwrap());
        assert!(store.store_path().is_none());
    }
}
