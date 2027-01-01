//! Floating Notes window: a Raycast-Notes style sticky note toggled by a global hotkey.
//!
//! State lives in [`NotesState`] (its own `App`, like Settings). The note data is the shared
//! [`NoteStore`] in `launch-notes`; the launcher (Search Notes) and Settings → Notes reach the
//! window through a cloneable [`NotesLink`].

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use launch_core::{UserPrefs, load_prefs};
use launch_notes::{
    Autosave, InlineKind, LineKind, ListContinuation, NoteStore, NotesSettings, WindowFrame,
    analyze, continue_list, format_relative_age, inline_spans, line_index_at,
};
use nucleo_matcher::{Config, Matcher};
use rune::{
    AnyWindowSpec, App, AppHandle, AppSpec, Color, Cursor, Cx, DisplayTarget, El, GpuMemoryPolicy,
    Key, KeyEvent, LineFill, MacWindowOptions, OverlayPlacement, Phase, ResizeEdge, ScrollSpec,
    Shortcut, ShortcutId, Span, TextEdit, TextStyle, Tx, WindowHandle, WindowOptions, WindowSpec,
    col, el, row, spacer, text, text_input,
};

use crate::icons::{Glyph, render_glyph};
use crate::theme::{Palette, ThemeCache};
use crate::vim::{self, Vim};
use crate::{ActionPanelState, is_cmd_char, is_cmd_key, is_cmd_shift_char, render_keycap};

pub(crate) const NOTES_WIDTH: f32 = WindowFrame::DEFAULT_WIDTH;
pub(crate) const NOTES_HEIGHT: f32 = WindowFrame::DEFAULT_HEIGHT;
const TITLEBAR_H: f32 = 38.0;
const FOOTER_H: f32 = 40.0;
/// Fixed "now" for headless scenes (matches the clipboard/snippets scenes).
pub(crate) const SCENE_NOW_SECS: i64 = 1_795_820_400;
/// Icon tile colour slot for Notes (launcher rows, commands, Settings sidebar).
pub(crate) const NOTES_TILE: usize = 5;

/// What the launcher and Settings hold to talk to the notes window.
#[derive(Clone)]
pub struct NotesLink {
    pub store: Arc<Mutex<NoteStore>>,
    pub handle: AppHandle<NotesState>,
    pub shortcut_id: Arc<Mutex<Option<(Shortcut, ShortcutId)>>>,
}

impl NotesLink {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, NoteStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn settings(&self) -> NotesSettings {
        self.lock().settings().clone()
    }

    /// Shows the window (no-op toggle semantics: always shows).
    pub fn open(&self) {
        self.handle.update(show_notes);
    }

    /// Opens a specific note in the window.
    pub fn open_note(&self, id: String) {
        self.handle.update(move |s, tx| {
            s.switch_to(&id);
            show_notes(s, tx);
        });
    }

    /// Creates a fresh note and shows it.
    pub fn new_note(&self) {
        self.handle.update(|s, tx| {
            s.new_note(tx);
            show_notes(s, tx);
        });
    }

    /// Shows the store's current note again (after the store was swapped for another place).
    pub fn reload(&self) {
        self.handle.update(|s, _| {
            s.editing_id = None;
            s.load_current();
        });
    }

    /// Applies new settings (saved immediately) and pushes them into the window.
    pub fn apply_settings(&self, settings: NotesSettings) {
        self.lock().set_settings(settings.clone());
        self.handle.update(move |s, _| s.apply_settings(&settings));
    }

    /// Re-registers the global toggle hotkey. `None` disables it.
    pub fn rebind_shortcut(&self, next: Option<&Shortcut>) -> Result<(), String> {
        rebind_notes_shortcut(&self.handle, &self.shortcut_id, next)
    }
}

/// Registers `next` as the notes toggle, replacing the previous binding atomically.
pub fn rebind_notes_shortcut(
    handle: &AppHandle<NotesState>,
    slot: &Mutex<Option<(Shortcut, ShortcutId)>>,
    next: Option<&Shortcut>,
) -> Result<(), String> {
    crate::shortcut_ui::rebind_shortcut_slot(
        handle,
        slot,
        next,
        toggle_notes,
        "Could not release the previous Notes shortcut.",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotesAction {
    NewNote,
    BrowseNotes,
    TogglePin,
    ToggleCheckbox,
    CopyNote,
    PrevNote,
    NextNote,
    OpenSettings,
    DeleteNote,
}

struct NotesActionItem {
    id: NotesAction,
    group: u8,
    label: String,
    keycaps: &'static [&'static str],
    destructive: bool,
}

pub struct NotesState {
    pub(crate) me: AppHandle<NotesState>,
    pub(crate) store: Arc<Mutex<NoteStore>>,
    pub(crate) window: Arc<Mutex<Option<WindowHandle>>>,
    pub(crate) settings_window: Option<AppHandle<crate::settings::SettingsState>>,
    pub(crate) editor: TextEdit,
    pub(crate) editing_id: Option<String>,
    /// Vim keys, and whether Settings → Notes has them on.
    vim: Vim,
    vim_on: bool,
    autosave: Autosave,
    pub(crate) switcher_open: bool,
    pub(crate) switcher_query: TextEdit,
    pub(crate) switcher_picked: usize,
    pub(crate) action_panel: ActionPanelState,
    pub(crate) confirm_delete: bool,
    pub(crate) prefs: UserPrefs,
    pub(crate) theme_cache: RefCell<ThemeCache>,
    pub(crate) data_dir: PathBuf,
    persist: bool,
    pub(crate) fixed_now: Option<i64>,
    frame_restored: bool,
    applied_on_top: Option<bool>,
    matcher: RefCell<Matcher>,
}

impl NotesState {
    pub fn new(
        me: AppHandle<NotesState>,
        store: Arc<Mutex<NoteStore>>,
        window: Arc<Mutex<Option<WindowHandle>>>,
        settings_window: Option<AppHandle<crate::settings::SettingsState>>,
        prefs: UserPrefs,
        data_dir: PathBuf,
        persist: bool,
    ) -> Self {
        let mut state = Self {
            me,
            store,
            window,
            settings_window,
            editor: TextEdit::default(),
            editing_id: None,
            vim: Vim::default(),
            vim_on: false,
            autosave: Autosave::default(),
            switcher_open: false,
            switcher_query: TextEdit::default(),
            switcher_picked: 0,
            action_panel: ActionPanelState::default(),
            confirm_delete: false,
            theme_cache: RefCell::new(ThemeCache::default()),
            prefs,
            data_dir,
            persist,
            fixed_now: None,
            frame_restored: false,
            applied_on_top: None,
            matcher: RefCell::new(Matcher::new(Config::DEFAULT)),
        };
        state.vim_on = state.settings().vim;
        state.load_current();
        state
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, NoteStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn now_secs(&self) -> i64 {
        self.fixed_now.unwrap_or_else(launch_notes::now_unix_secs)
    }

    fn settings(&self) -> NotesSettings {
        self.lock().settings().clone()
    }

    /// Loads the store's current note into the editor (creating one when the store is empty).
    pub(crate) fn load_current(&mut self) {
        let now = self.now_secs();
        let (id, body) = {
            let mut store = self.lock();
            let id = store.ensure_current(now);
            let body = store.get(&id).map(|n| n.body.clone()).unwrap_or_default();
            (id, body)
        };
        if self.editing_id.as_deref() != Some(id.as_str()) || self.editor.text != body {
            let focused = self.editor.focused;
            self.editor = TextEdit::new(body.clone());
            self.editor.set_caret(body.len());
            self.editor.focused = focused;
            self.reset_vim();
        }
        self.editing_id = Some(id);
        self.confirm_delete = false;
    }

    /// Back to Normal mode (Insert on an empty note) when Vim keys are on.
    fn reset_vim(&mut self) {
        if self.vim_on {
            self.vim.reset(&mut self.editor);
        }
    }

    /// Offers a key to the Vim editor; `false` leaves it to the note's own shortcuts and field.
    fn vim_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.vim_on || (self.confirm_delete && ev.key == Key::Escape) {
            return false;
        }
        let effect = self.vim.key(&mut self.editor, ev);
        if effect == vim::Effect::Ignored {
            return false;
        }
        self.on_body_changed(tx);
        match effect {
            vim::Effect::Copy(text) => tx.copy(text),
            vim::Effect::Paste => tx.read_clipboard(|s: &mut Self, content, tx| {
                s.vim.paste(&mut s.editor, content.text());
                s.on_body_changed(tx);
            }),
            vim::Effect::Save => self.flush(),
            vim::Effect::Close => hide_notes(self, tx),
            vim::Effect::Handled | vim::Effect::Ignored => {}
        }
        true
    }

    /// Writes pending edits now (hide, switch, quit, blur).
    pub(crate) fn flush(&mut self) {
        self.autosave.take_dirty();
        let _ = self.lock().flush();
    }

    pub(crate) fn switch_to(&mut self, id: &str) {
        if self.editing_id.as_deref() == Some(id) {
            return;
        }
        self.flush();
        let switched = self.lock().set_current(id);
        if switched {
            let _ = self.lock().flush();
            self.load_current();
        }
    }

    pub(crate) fn new_note(&mut self, tx: &mut Tx) {
        self.flush();
        let now = self.now_secs();
        {
            let mut store = self.lock();
            store.create(String::new(), now);
            let _ = store.flush();
        }
        self.load_current();
        self.close_popovers();
        self.focus_editor(tx);
    }

    fn step_note(&mut self, delta: isize, tx: &mut Tx) {
        let Some(current) = self.editing_id.clone() else {
            return;
        };
        let next = self.lock().adjacent(&current, delta).map(str::to_owned);
        if let Some(next) = next {
            self.switch_to(&next);
            self.focus_editor(tx);
        }
    }

    fn toggle_pin(&mut self) {
        if let Some(id) = self.editing_id.clone() {
            self.flush();
            self.lock().toggle_pin(&id);
        }
    }

    fn delete_current(&mut self, tx: &mut Tx) {
        self.confirm_delete = false;
        let Some(id) = self.editing_id.take() else {
            return;
        };
        self.autosave.take_dirty();
        self.lock().delete(&id);
        self.load_current();
        let _ = self.lock().flush();
        self.focus_editor(tx);
    }

    /// Flips `- [ ]` / `- [x]` on the caret line, keeping undo history.
    fn toggle_checkbox_at_caret(&mut self, tx: &mut Tx) -> bool {
        let caret = self.editor.focus.min(self.editor.text.len());
        let line_idx = line_index_at(&self.editor.text, caret);
        let Some(info) = analyze(&self.editor.text).into_iter().nth(line_idx) else {
            return false;
        };
        let LineKind::Checkbox { checked } = info.kind else {
            return false;
        };
        let line = &self.editor.text[info.range.clone()];
        let Some(bracket) = line.find('[') else {
            return false;
        };
        let at = info.range.start + bracket + 1;
        let (anchor, focus) = (self.editor.anchor, self.editor.focus);
        self.editor.set_selection(at, at + 1);
        self.editor.insert(if checked { " " } else { "x" });
        self.editor.set_selection(anchor, focus);
        self.on_body_changed(tx);
        true
    }

    /// Return key: continue bullets / checkboxes / numbered lists / quotes.
    fn insert_newline(&mut self, tx: &mut Tx) {
        let (start, end) = self.editor.range();
        if start == end {
            let line_idx = line_index_at(&self.editor.text, start);
            let line_range = self.editor.line_range(line_idx);
            let line = self.editor.text[line_range.clone()].to_owned();
            let at_line_end = start == line_range.end;
            match continue_list(&line) {
                Some(ListContinuation::EndList) if at_line_end => {
                    self.editor.set_selection(line_range.start, line_range.end);
                    self.editor.insert("");
                    self.on_body_changed(tx);
                    return;
                }
                Some(ListContinuation::Continue(prefix)) => {
                    self.editor.insert(&format!("\n{prefix}"));
                    self.on_body_changed(tx);
                    return;
                }
                _ => {}
            }
        }
        self.editor.insert("\n");
        self.on_body_changed(tx);
    }

    /// Mirrors the editor into the store and arms the debounced autosave.
    pub(crate) fn on_body_changed(&mut self, tx: &mut Tx) {
        let Some(id) = self.editing_id.clone() else {
            return;
        };
        self.confirm_delete = false;
        let now = self.now_secs();
        let body = self.editor.text.clone();
        if self.lock().set_body(&id, &body, now) && self.autosave.touch(Instant::now()) {
            tx.wake_after(launch_notes::AUTOSAVE_DEBOUNCE);
        }
    }

    /// Poll hook: saves once the debounce has settled; re-arms for the remainder otherwise.
    pub(crate) fn poll_autosave(&mut self, tx: &mut Tx) -> bool {
        match self.autosave.take_due(Instant::now()) {
            Ok(true) => {
                let _ = self.lock().flush();
                false
            }
            Ok(false) => false,
            Err(remaining) => {
                tx.wake_after(remaining);
                false
            }
        }
    }

    pub(crate) fn apply_settings(&mut self, settings: &NotesSettings) {
        if self.applied_on_top != Some(settings.float_on_top)
            && let Some(handle) = self.window_handle()
        {
            handle.set_always_on_top(settings.float_on_top);
            self.applied_on_top = Some(settings.float_on_top);
        }
        if self.vim_on != settings.vim {
            self.vim_on = settings.vim;
            self.reset_vim();
        }
    }

    fn window_handle(&self) -> Option<WindowHandle> {
        self.window.lock().ok().and_then(|g| g.clone())
    }

    /// Whether the window is on the desktop (Space) the user is on; `None` when unknown.
    fn on_active_space(&self) -> Option<bool> {
        let number = self.window_handle()?.window_number()?;
        launch_macos_ffi::is_on_active_space(number)
    }

    /// See `launch_macos_ffi::set_moves_to_active_space`.
    pub(crate) fn set_moves_to_active_space(&self, moves: bool) {
        if let Some(number) = self.window_handle().and_then(|h| h.window_number()) {
            launch_macos_ffi::set_moves_to_active_space(number, moves);
        }
    }

    /// Remembers the window's current frame (logical points) in the store.
    pub(crate) fn capture_frame(&mut self) {
        let Some(placement) = self.window_handle().and_then(|h| h.placement()) else {
            return;
        };
        let scale = if placement.scale > 0.0 {
            placement.scale as f32
        } else {
            1.0
        };
        let frame = WindowFrame {
            x: placement.position.0 as f32 / scale,
            y: placement.position.1 as f32 / scale,
            width: placement.content_size.0 as f32 / scale,
            height: placement.content_size.1 as f32 / scale,
        };
        self.lock().set_window_frame(frame);
    }

    fn restore_frame(&mut self, tx: &mut Tx) {
        if self.frame_restored {
            self.bring_on_screen();
            return;
        }
        self.frame_restored = true;
        let frame = self
            .lock()
            .window_frame()
            .map(|f| fit_on_screen(f, &screen_areas()));
        match frame {
            Some(f) => {
                self.me.place(
                    DisplayTarget::Primary,
                    OverlayPlacement::Rect {
                        x: f.x,
                        y: f.y,
                        width: f.width,
                        height: f.height,
                    },
                );
                tx.resize_window_instant((f.width, f.height));
            }
            None => self.me.place(
                DisplayTarget::UnderPointer,
                OverlayPlacement::Edge {
                    edge: rune::ScreenEdge::Top,
                    margin: 72.0,
                    align: rune::Align::End,
                    inset: 32.0,
                },
            ),
        }
    }

    /// Moves the window back into view when the display it was on is gone (or it was left hanging
    /// off an edge), so its titlebar can always be grabbed.
    fn bring_on_screen(&mut self) {
        self.capture_frame();
        let Some(handle) = self.window_handle() else {
            return;
        };
        let (Some(placement), Some(frame)) = (handle.placement(), self.lock().window_frame())
        else {
            return;
        };
        let fitted = fit_on_screen(frame, &screen_areas());
        if (fitted.width, fitted.height) != (frame.width, frame.height) {
            handle.resize_instant((fitted.width, fitted.height));
        }
        if fitted != frame {
            let scale = if placement.scale > 0.0 {
                placement.scale as f32
            } else {
                1.0
            };
            handle.set_position((
                (fitted.x * scale).round() as i32,
                (fitted.y * scale).round() as i32,
            ));
        }
    }

    fn close_popovers(&mut self) {
        self.switcher_open = false;
        self.switcher_query.clear();
        self.switcher_picked = 0;
        self.action_panel.close();
        self.confirm_delete = false;
    }

    fn focus_editor(&mut self, tx: &mut Tx) {
        self.switcher_query.focused = false;
        self.action_panel.query.focused = false;
        self.editor.focused = true;
        tx.focus_when_shown("note-editor", false);
    }

    fn toggle_switcher(&mut self, tx: &mut Tx) {
        if self.switcher_open {
            self.close_popovers();
            self.focus_editor(tx);
            return;
        }
        self.close_popovers();
        self.switcher_open = true;
        self.editor.focused = false;
        self.switcher_query.focused = true;
        tx.focus_when_shown("notes-switcher-query", false);
    }

    fn toggle_action_panel(&mut self, tx: &mut Tx) {
        if self.action_panel.open {
            self.close_popovers();
            self.focus_editor(tx);
            return;
        }
        self.close_popovers();
        self.action_panel.open = true;
        self.editor.focused = false;
        self.action_panel.query.focused = true;
        tx.focus_when_shown("notes-action-query", false);
    }

    /// Indices into `store.notes()` for the switcher list.
    fn switcher_results(&self) -> Vec<usize> {
        let store = self.lock();
        store.search(&mut self.matcher.borrow_mut(), &self.switcher_query.text)
    }

    fn open_switcher_pick(&mut self, tx: &mut Tx) {
        let results = self.switcher_results();
        let picked = results.get(self.switcher_picked.min(results.len().saturating_sub(1)));
        let id = picked.and_then(|i| self.lock().notes().get(*i).map(|n| n.id.clone()));
        if let Some(id) = id {
            self.switch_to(&id);
        }
        self.close_popovers();
        self.focus_editor(tx);
    }

    fn open_settings(&mut self) {
        if let Some(settings) = &self.settings_window {
            settings.update(|st, _| st.ui.section = crate::settings::SettingsSection::Notes);
            settings.open();
            settings.focus();
        }
    }

    fn copy_note(&self, tx: &mut Tx) {
        tx.copy(self.editor.text.clone());
    }
}

/// Gap left between the note and a screen edge when it has to be moved back into view.
const SCREEN_MARGIN: f32 = 12.0;

/// Usable `[x, y, width, height]` of each display (menu bar and taskbar left out) in the same
/// points as `WindowFrame`, the primary display first. Empty on Linux, where the compositor
/// places windows.
fn screen_areas() -> Vec<[f32; 4]> {
    if cfg!(target_os = "linux") {
        return Vec::new();
    }
    let mut displays = rune::displays();
    displays.sort_by_key(|d| !d.primary);
    #[cfg(target_os = "macos")]
    let screens = launch_macos_ffi::screens();
    displays
        .iter()
        .map(|d| {
            let scale = if d.scale > 0.0 { d.scale as f32 } else { 1.0 };
            let ((x, y), (w, h)) = d.work_area();
            #[cfg(target_os = "macos")]
            let top = screens
                .iter()
                .find(|s| d.native_id() == Some(rune::NativeDisplayId::MacOS(s.display_id)))
                .map_or(0.0, |s| s.menu_bar_height);
            #[cfg(not(target_os = "macos"))]
            let top = 0.0;
            [
                x as f32 / scale,
                y as f32 / scale + top,
                w as f32 / scale,
                h as f32 / scale - top,
            ]
        })
        .collect()
}

/// `frame` as it is when all of it is on screen. Otherwise nudged fully into the display that
/// shows most of it, or centred on the primary display when less than half of it shows.
fn fit_on_screen(frame: WindowFrame, areas: &[[f32; 4]]) -> WindowFrame {
    let visible = |[x, y, w, h]: [f32; 4]| {
        let width = (frame.x + frame.width).min(x + w) - frame.x.max(x);
        let height = (frame.y + frame.height).min(y + h) - frame.y.max(y);
        width.max(0.0) * height.max(0.0)
    };
    let size = frame.width * frame.height;
    // 1 % of slack for rounding between pixels and points.
    let shown: f32 = areas.iter().copied().map(visible).sum();
    let best = areas
        .iter()
        .copied()
        .max_by(|a, b| visible(*a).total_cmp(&visible(*b)));
    let (Some(best), Some(primary)) = (best, areas.first().copied()) else {
        return frame;
    };
    if shown >= size * 0.99 {
        return frame;
    }
    let nudge = visible(best) >= size * 0.5;
    let [x, y, w, h] = if nudge { best } else { primary };
    let width = frame
        .width
        .min(w - 2.0 * SCREEN_MARGIN)
        .max(WindowFrame::MIN_WIDTH);
    let height = frame
        .height
        .min(h - 2.0 * SCREEN_MARGIN)
        .max(WindowFrame::MIN_HEIGHT);
    let place = |pos: f32, len: f32, start: f32, span: f32| {
        let low = start + SCREEN_MARGIN;
        let wanted = if nudge {
            pos
        } else {
            start + (span - len) / 2.0
        };
        wanted.min(start + span - SCREEN_MARGIN - len).max(low)
    };
    WindowFrame {
        x: place(frame.x, width, x, w).round(),
        y: place(frame.y, height, y, h).round(),
        width,
        height,
    }
}

/// Global hotkey handler: show when hidden, hide when shown.
pub fn toggle_notes(s: &mut NotesState, tx: &mut Tx) {
    // Open on another desktop: bring it here rather than hiding a note the user can't see.
    if s.me.is_visible() && s.on_active_space() != Some(false) {
        hide_notes(s, tx);
    } else {
        show_notes(s, tx);
    }
}

pub fn show_notes(s: &mut NotesState, tx: &mut Tx) {
    if s.persist {
        s.prefs = load_prefs(&s.data_dir);
    }
    s.theme_cache
        .borrow_mut()
        .recheck_on_show(&s.prefs, &s.data_dir, false);
    if s.lock().refresh_from_disk() {
        s.editing_id = None;
    }
    s.load_current();
    let settings = s.settings();
    s.apply_settings(&settings);
    if !s.me.is_visible() {
        s.reset_vim();
    }
    s.restore_frame(tx);
    // The window lives on one desktop (Space). Let this show move it to the desktop the user
    // is on; the flag comes off again once it has focus, so it can still be dragged elsewhere.
    s.set_moves_to_active_space(true);
    s.me.open();
    s.focus_editor(tx);
}

pub fn hide_notes(s: &mut NotesState, tx: &mut Tx) {
    s.flush();
    s.capture_frame();
    let _ = s.lock().flush();
    s.close_popovers();
    let _ = tx;
    s.set_moves_to_active_space(false);
    s.me.hide();
}

/// `App::on_close` / `on_quit`: persist text and frame.
pub fn notes_on_close(s: &mut NotesState, _tx: &mut Tx) {
    s.flush();
    s.capture_frame();
    let _ = s.lock().flush();
}

fn execute_action(s: &mut NotesState, action: NotesAction, tx: &mut Tx) {
    s.close_popovers();
    match action {
        NotesAction::NewNote => s.new_note(tx),
        NotesAction::BrowseNotes => {
            s.toggle_switcher(tx);
            return;
        }
        NotesAction::TogglePin => s.toggle_pin(),
        NotesAction::ToggleCheckbox => {
            s.toggle_checkbox_at_caret(tx);
        }
        NotesAction::CopyNote => s.copy_note(tx),
        NotesAction::PrevNote => s.step_note(-1, tx),
        NotesAction::NextNote => s.step_note(1, tx),
        NotesAction::OpenSettings => s.open_settings(),
        NotesAction::DeleteNote => s.delete_current(tx),
    }
    s.focus_editor(tx);
}

fn build_actions(s: &NotesState) -> (String, Vec<NotesActionItem>) {
    let (title, pinned) = s
        .editing_id
        .as_deref()
        .and_then(|id| s.lock().get(id).map(|n| (n.title.clone(), n.pinned)))
        .unwrap_or_else(|| (launch_notes::UNTITLED.to_owned(), false));
    let item = |id, group, label: &str, keycaps, destructive| NotesActionItem {
        id,
        group,
        label: label.to_owned(),
        keycaps,
        destructive,
    };
    let actions = vec![
        item(NotesAction::NewNote, 0, "New Note", &["⌘", "N"], false),
        item(
            NotesAction::BrowseNotes,
            0,
            "Browse Notes",
            &["⌘", "O"],
            false,
        ),
        item(
            NotesAction::TogglePin,
            1,
            if pinned { "Unpin Note" } else { "Pin Note" },
            &["⌘", "P"],
            false,
        ),
        item(
            NotesAction::ToggleCheckbox,
            1,
            "Toggle Checkbox",
            &["⌘", "↵"],
            false,
        ),
        item(
            NotesAction::CopyNote,
            1,
            "Copy Note Markdown",
            &["⌘", "⇧", "C"],
            false,
        ),
        item(
            NotesAction::PrevNote,
            1,
            "Previous Note",
            &["⌘", "["],
            false,
        ),
        item(NotesAction::NextNote, 1, "Next Note", &["⌘", "]"], false),
        item(
            NotesAction::OpenSettings,
            2,
            "Notes Settings",
            &["⌘", ","],
            false,
        ),
        item(NotesAction::DeleteNote, 2, "Delete Note", &["⌘", "⌫"], true),
    ];
    (title, actions)
}

fn filtered_actions(s: &NotesState) -> (String, Vec<NotesActionItem>) {
    let (title, all) = build_actions(s);
    let q = s.action_panel.query.text.trim().to_lowercase();
    if q.is_empty() {
        return (title, all);
    }
    (
        title,
        all.into_iter()
            .filter(|a| a.label.to_lowercase().contains(&q))
            .collect(),
    )
}

/// Editor key handling (returns true when consumed).
fn handle_editor_key(s: &mut NotesState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.vim_key(ev, tx) {
        return true;
    }
    if ev.key == Key::Escape {
        if s.confirm_delete {
            s.confirm_delete = false;
        } else {
            hide_notes(s, tx);
        }
        return true;
    }
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.new_note(tx);
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin();
        return true;
    }
    if is_cmd_char(ev, 'o') {
        s.toggle_switcher(tx);
        return true;
    }
    if is_cmd_char(ev, '[') {
        s.step_note(-1, tx);
        return true;
    }
    if is_cmd_char(ev, ']') {
        s.step_note(1, tx);
        return true;
    }
    if is_cmd_key(ev, Key::Enter) {
        s.toggle_checkbox_at_caret(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_note(tx);
        return true;
    }
    if ev.is_command(',') {
        s.open_settings();
        return true;
    }
    if is_cmd_key(ev, Key::Backspace) || is_cmd_key(ev, Key::Delete) {
        if s.confirm_delete {
            s.delete_current(tx);
        } else {
            s.confirm_delete = true;
        }
        return true;
    }
    false
}

fn handle_switcher_key(s: &mut NotesState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let n = s.switcher_results().len();
    match ev.key {
        Key::Escape => {
            s.close_popovers();
            s.focus_editor(tx);
            true
        }
        Key::Down if n > 0 => {
            s.switcher_picked = (s.switcher_picked + 1) % n;
            true
        }
        Key::Up if n > 0 => {
            s.switcher_picked = (s.switcher_picked + n - 1) % n;
            true
        }
        _ if is_cmd_char(ev, 'o') => {
            s.close_popovers();
            s.focus_editor(tx);
            true
        }
        _ if is_cmd_char(ev, 'n') => {
            s.new_note(tx);
            true
        }
        _ => false,
    }
}

fn handle_action_key(s: &mut NotesState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let n = filtered_actions(s).1.len();
    match ev.key {
        Key::Escape => {
            s.close_popovers();
            s.focus_editor(tx);
            true
        }
        Key::Down if n > 0 => {
            s.action_panel.picked = (s.action_panel.picked + 1) % n;
            true
        }
        Key::Up if n > 0 => {
            s.action_panel.picked = (s.action_panel.picked + n - 1) % n;
            true
        }
        _ if is_cmd_char(ev, 'k') => {
            s.close_popovers();
            s.focus_editor(tx);
            true
        }
        _ => false,
    }
}

fn execute_picked_action(s: &mut NotesState, tx: &mut Tx) {
    let (_, actions) = filtered_actions(s);
    if let Some(item) = actions.get(s.action_panel.picked.min(actions.len().saturating_sub(1))) {
        execute_action(s, item.id, tx);
    }
}

/// Window-level keyboard fallback so Esc and notes shortcuts work even when focus is on a
/// button/trigger rather than a text field.
fn handle_notes_window_key(s: &mut NotesState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.switcher_open {
        if handle_switcher_key(s, ev, tx) {
            return true;
        }
        if ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
            s.open_switcher_pick(tx);
            return true;
        }
        return false;
    }
    if s.action_panel.open {
        if handle_action_key(s, ev, tx) {
            return true;
        }
        if ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
            execute_picked_action(s, tx);
            return true;
        }
        return false;
    }
    handle_editor_key(s, ev, tx)
}

// ----- view ---------------------------------------------------------------------------------

pub fn notes_view(s: &NotesState, cx: &mut Cx<NotesState>) -> El {
    let system_dark = cx.system_dark();
    let p = s
        .theme_cache
        .borrow_mut()
        .palette(&s.prefs, &s.data_dir, system_dark);
    let settings = s.settings();

    let mut panel = col()
        .key("notes-panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(render_titlebar(s, &p))
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(render_editor(s, settings.font_size, &p))
        .child(render_footer(s, &p));

    panel = panel.child(
        el().key("notes-resize-grip")
            .size(14.0, 14.0)
            .pin(None, None, Some(0.0), Some(0.0))
            .paint_order(50)
            .cursor(Cursor::ResizeNwse)
            .on_drag(|_: &mut NotesState, d, tx| {
                if d.phase == Phase::Down {
                    tx.drag_resize_window(ResizeEdge::SouthEast);
                }
            }),
    );
    if s.switcher_open {
        panel = panel.child(render_switcher(s, &p));
    }
    if s.action_panel.open {
        panel = panel.child(render_action_panel(s, &p));
    }
    el().key("notes-root").w_full().h_full().child(panel)
}

fn render_titlebar(s: &NotesState, p: &Palette) -> El {
    let (title, pinned) = s
        .editing_id
        .as_deref()
        .and_then(|id| s.lock().get(id).map(|n| (n.title.clone(), n.pinned)))
        .unwrap_or_else(|| (launch_notes::UNTITLED.to_owned(), false));

    let mut switcher = row()
        .key("notes-switcher-trigger")
        .role("button")
        .label(format!("Switch note: {title}"))
        .min_w(0.0)
        .shrink()
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .center_y()
        .fill(if s.switcher_open {
            p.hover
        } else {
            Color::TRANSPARENT
        })
        .hover(p.hover)
        .on_press_tx(|s: &mut NotesState, tx| s.toggle_switcher(tx));
    if pinned {
        switcher = switcher.child(el().size(6.0, 6.0).radius(3.0).fill(p.accent));
    }
    switcher = switcher
        .child(
            text(title)
                .font(TextStyle::new(13.0, 600.0))
                .color(p.text)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(
            text("▾")
                .font(TextStyle::new(11.0, 500.0))
                .color(p.text_muted),
        );

    let plus = el()
        .key("notes-new")
        .role("button")
        .label("New note")
        .size(26.0, 26.0)
        .radius(6.0)
        .center()
        .hover(p.hover)
        .on_press_tx(|s: &mut NotesState, tx| s.new_note(tx))
        .child(render_glyph(Glyph::Plus, 14.0, p.text_muted));

    row()
        .key("notes-titlebar")
        .h(TITLEBAR_H)
        .w_full()
        .pl(8.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .fill(p.surface)
        .window_drag()
        .child(switcher)
        .child(spacer())
        .child(plus)
}

/// Inline spans, strikethrough ranges and full-width line fills for one body.
pub(crate) type Decorations = (Vec<Span>, Vec<(usize, usize, Option<Color>)>, Vec<LineFill>);

/// Spans, strikes and line fills for the markdown-lite styling of `body`.
pub(crate) fn markdown_decorations(body: &str, font_size: f32, p: &Palette) -> Decorations {
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut fills = Vec::new();
    let mut code_block: Option<usize> = None;

    for info in analyze(body) {
        let start = info.range.start;
        let end = info.range.end;
        let line = &body[start..end];
        let marker = (start + info.indent, start + info.content_start);
        let content_start = start + info.content_start;

        match info.kind {
            LineKind::CodeFence => {
                spans.push(Span::new(start, end).mono().color(p.text_faint));
                match code_block.take() {
                    Some(open) => fills.push(LineFill::new(open, end).bg(p.surface)),
                    None => code_block = Some(start),
                }
                continue;
            }
            LineKind::Code => {
                spans.push(Span::new(start, end).mono().color(p.text));
                continue;
            }
            LineKind::Heading(level) => {
                let scale = match level {
                    1 => 1.45,
                    2 => 1.25,
                    3 => 1.12,
                    _ => 1.0,
                };
                if marker.0 < marker.1 {
                    spans.push(
                        Span::new(marker.0, marker.1)
                            .color(p.text_faint)
                            .size(font_size * scale),
                    );
                }
                if content_start < end {
                    spans.push(
                        Span::new(content_start, end)
                            .weight(650.0)
                            .size(font_size * scale)
                            .color(p.text),
                    );
                }
            }
            LineKind::Bullet | LineKind::Numbered => {
                spans.push(Span::new(marker.0, marker.1).color(p.accent));
            }
            LineKind::Checkbox { checked } => {
                spans.push(Span::new(marker.0, marker.1).color(if checked {
                    p.text_faint
                } else {
                    p.accent
                }));
                if checked && content_start < end {
                    spans.push(Span::new(content_start, end).color(p.text_faint));
                    strikes.push((content_start, end, Some(p.text_faint)));
                }
            }
            LineKind::Quote => {
                spans.push(Span::new(marker.0, marker.1).color(p.text_faint));
                if content_start < end {
                    spans.push(Span::new(content_start, end).color(p.text_muted).italic());
                }
                fills.push(LineFill::new(start, end).left_bar(2.0, p.border));
            }
            LineKind::Rule => {
                spans.push(Span::new(start, end).color(p.text_faint));
                continue;
            }
            LineKind::Blank | LineKind::Paragraph => {}
        }

        // Inline code / bold inside the visible content.
        let content = &line[info.content_start.min(line.len())..];
        for span in inline_spans(content) {
            let a = content_start + span.range.start;
            let b = content_start + span.range.end;
            match span.kind {
                InlineKind::Code => {
                    spans.push(
                        Span::new(a, b)
                            .mono()
                            .size(font_size * 0.92)
                            .color(p.warning)
                            .bg(p.badge_bg, 2.0),
                    );
                }
                InlineKind::Bold => spans.push(Span::new(a, b).weight(650.0)),
                InlineKind::Text => {}
            }
        }
    }
    if let Some(open) = code_block {
        fills.push(LineFill::new(open, body.len()).bg(p.surface));
    }
    (spans, strikes, fills)
}

/// Draws Vim's block cursor over `at`: the character in `ink` on `paper`, whatever style it has.
fn with_block_cursor(
    spans: Vec<Span>,
    at: std::ops::Range<usize>,
    ink: Color,
    paper: Color,
) -> Vec<Span> {
    let (from, to) = (at.start as u32, at.end as u32);
    let mut under = Span::new(at.start, at.end);
    let mut out = Vec::with_capacity(spans.len() + 3);
    for span in spans {
        if span.end <= from || span.start >= to {
            out.push(span);
            continue;
        }
        if span.start < from {
            out.push(Span {
                end: from,
                ..span.clone()
            });
        }
        if span.end > to {
            out.push(Span {
                start: to,
                ..span.clone()
            });
        }
        under = Span {
            start: from,
            end: to,
            ..span
        };
    }
    out.push(under.color(ink).bg(paper, 0.0));
    out.sort_by_key(|span| span.start);
    out
}

fn render_editor(s: &NotesState, font_size: f32, p: &Palette) -> El {
    let body_style = TextStyle::new(font_size, 400.0).lh((font_size * 1.55).round());
    let (mut spans, strikes, fills) = markdown_decorations(&s.editor.text, font_size, p);
    let commanding = s.vim_on && s.vim.mode() != vim::Mode::Insert;
    let mut caret = p.accent;
    if commanding
        && s.editor.focused
        && let Some(at) = s.vim.block(&s.editor)
    {
        spans = with_block_cursor(spans, at, p.bg, p.accent);
        caret = Color::TRANSPARENT;
    }
    let field = text_input(&s.editor, body_style)
        .key("note-editor")
        .label("Note")
        .w_full()
        .color(p.text)
        .caret(caret, p.hover)
        // Outside Insert mode nothing but a Vim command changes the text, input methods included.
        .read_only(commanding)
        .placeholder("Start writing…", p.text_faint)
        .spans(spans)
        .strikes(strikes)
        .line_fills(fills)
        .on_edit(|s: &mut NotesState| &mut s.editor)
        .on_input_change(|s: &mut NotesState, tx| s.on_body_changed(tx))
        .on_input_key(handle_editor_key)
        .on_submit(|s: &mut NotesState, tx| s.insert_newline(tx));

    col()
        .key("note-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(18.0)
        .py(14.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(field)
}

fn footer_hint(
    key: &'static str,
    label: &'static str,
    caps: &'static [&'static str],
    color: Color,
    p: &Palette,
    on_press: impl Fn(&mut NotesState, &mut Tx) + 'static,
) -> El {
    let mut chip = row()
        .key(key)
        .role("button")
        .label(label)
        .px(5.0)
        .py(3.0)
        .gap(5.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .on_press_tx(on_press)
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(color));
    let mut keys = row().gap(2.0).center_y();
    for cap in caps {
        keys = keys.child(render_keycap(cap, 1.0, p));
    }
    chip = chip.child(keys);
    chip
}

/// The Vim mode, in the note's footer and on the launcher.
pub(crate) fn render_vim_badge(mode: &'static str, p: &Palette) -> El {
    row()
        .key("vim-mode")
        .label(format!("Vim mode: {mode}"))
        .px(6.0)
        .h(18.0)
        .radius(4.0)
        .center_y()
        .fill(p.accent)
        .child(text(mode).font(TextStyle::new(10.0, 700.0)).color(p.bg))
}

fn render_footer(s: &NotesState, p: &Palette) -> El {
    let words = s
        .editing_id
        .as_deref()
        .and_then(|id| s.lock().get(id).map(|n| n.word_count()))
        .unwrap_or(0);

    let mut bar = row()
        .key("notes-footer")
        .h(FOOTER_H)
        .w_full()
        .px(10.0)
        .gap(4.0)
        .center_y()
        .fill(p.surface);

    if s.confirm_delete {
        bar = bar
            .child(
                text("Delete this note?")
                    .font(TextStyle::new(12.0, 500.0))
                    .color(p.danger)
                    .truncate(),
            )
            .child(spacer())
            .child(footer_hint(
                "notes-confirm-cancel",
                "Cancel",
                &["esc"],
                p.text_muted,
                p,
                |s: &mut NotesState, _| s.confirm_delete = false,
            ))
            .child(footer_hint(
                "notes-confirm-delete",
                "Delete",
                &["⌘", "⌫"],
                p.danger,
                p,
                |s: &mut NotesState, tx| s.delete_current(tx),
            ));
    } else if let Some(line) = s.vim.status_line().filter(|_| s.vim_on) {
        let shown = if s.vim.prompting() {
            format!("{line}▏")
        } else {
            line
        };
        bar = bar.child(
            text(shown)
                .font(TextStyle::new(13.0, 500.0))
                .color(p.text)
                .truncate(),
        );
    } else {
        if s.vim_on {
            bar = bar.child(render_vim_badge(s.vim.mode().label(), p));
        }
        let context = if words == 1 {
            "1 word".to_owned()
        } else {
            format!("{words} words")
        };
        let pending = s.vim.pending();
        let context = if s.vim_on && !pending.is_empty() {
            pending
        } else {
            context
        };
        bar = bar
            .child(
                text(context)
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.text_faint)
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
            )
            .child(spacer())
            .child(footer_hint(
                "notes-hint-actions",
                "Actions",
                &["⌘K"],
                p.text_muted,
                p,
                |s: &mut NotesState, tx| s.toggle_action_panel(tx),
            ));
        // The mode and the keys typed so far need the room. Actions lists the rest.
        if !s.vim_on {
            bar = bar
                .child(footer_hint(
                    "notes-hint-new",
                    "New",
                    &["⌘N"],
                    p.text_muted,
                    p,
                    |s: &mut NotesState, tx| s.new_note(tx),
                ))
                .child(footer_hint(
                    "notes-hint-pin",
                    "Pin",
                    &["⌘P"],
                    p.text_muted,
                    p,
                    |s: &mut NotesState, _| s.toggle_pin(),
                ))
                .child(footer_hint(
                    "notes-hint-delete",
                    "Delete",
                    &["⌘⌫"],
                    p.text_muted,
                    p,
                    |s: &mut NotesState, _| s.confirm_delete = true,
                ));
        }
    }

    col()
        .w_full()
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(bar)
}

fn popover_shell(key: &'static str, p: &Palette) -> El {
    col()
        .key(key)
        .role("dialog")
        .radius(10.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(
            8.0,
            24.0,
            Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 }),
        )
        .paint_order(100)
}

fn render_switcher(s: &NotesState, p: &Palette) -> El {
    let results = s.switcher_results();
    let picked = s.switcher_picked.min(results.len().saturating_sub(1));
    let now = s.now_secs();
    let rows: Vec<(String, String, bool, i64)> = {
        let store = s.lock();
        results
            .iter()
            .filter_map(|i| store.notes().get(*i))
            .map(|n| (n.id.clone(), n.title.clone(), n.pinned, n.updated_at_secs))
            .collect()
    };

    let query = text_input(&s.switcher_query, TextStyle::new(13.0, 400.0))
        .key("notes-switcher-query")
        .label("Search notes")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Search notes…", p.text_faint)
        .on_edit(|s: &mut NotesState| &mut s.switcher_query)
        .on_input_change(|s: &mut NotesState, _| s.switcher_picked = 0)
        .on_input_key(handle_switcher_key)
        .on_submit(|s: &mut NotesState, tx| s.open_switcher_pick(tx));

    let mut list = col().w_full().padding(6.0).gap(2.0);
    if rows.is_empty() {
        list = list.child(
            el().h(36.0).w_full().center().child(
                text("No matching notes")
                    .font(TextStyle::new(12.5, 400.0))
                    .color(p.text_faint),
            ),
        );
    }
    for (idx, (id, title, pinned, updated)) in rows.into_iter().enumerate() {
        let selected = idx == picked;
        let current = s.editing_id.as_deref() == Some(id.as_str());
        let target = id.clone();
        let mut r = row()
            .key(format!("notes-switcher-row-{id}"))
            .role("option")
            .label(title.clone())
            .h(32.0)
            .w_full()
            .px(10.0)
            .gap(8.0)
            .radius(6.0)
            .center_y()
            .fill(if selected {
                p.hover
            } else {
                Color::TRANSPARENT
            })
            .hover(p.hover)
            .on_press_tx(move |s: &mut NotesState, tx| {
                s.switch_to(&target);
                s.close_popovers();
                s.focus_editor(tx);
            });
        r = r.child(el().size(6.0, 6.0).radius(3.0).fill(if pinned {
            p.accent
        } else {
            Color::TRANSPARENT
        }));
        r = r
            .child(
                text(title)
                    .font(TextStyle::new(13.0, if current { 600.0 } else { 400.0 }))
                    .color(p.text)
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
            )
            .child(spacer())
            .child(
                text(format_relative_age(now, updated))
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.text_faint),
            );
        list = list.child(r);
    }

    popover_shell("notes-switcher", p)
        .label("Notes")
        .w(300.0)
        .max_h(320.0)
        .pin(Some(8.0), Some(TITLEBAR_H + 2.0), None, None)
        .modal_tx(true, |s: &mut NotesState, tx| {
            s.close_popovers();
            s.focus_editor(tx);
        })
        .child(row().h(36.0).w_full().px(12.0).center_y().child(query))
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            col()
                .key("notes-switcher-scroll")
                .w_full()
                .shrink()
                .max_h(270.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

fn render_action_panel(s: &NotesState, p: &Palette) -> El {
    let (title, actions) = filtered_actions(s);
    let picked = s.action_panel.picked.min(actions.len().saturating_sub(1));

    let mut list = col().w_full().padding(6.0).gap(2.0);
    if actions.is_empty() {
        list = list.child(
            el().h(36.0).w_full().center().child(
                text("No matching actions")
                    .font(TextStyle::new(12.5, 400.0))
                    .color(p.text_faint),
            ),
        );
    }
    let mut prev_group = None;
    for (idx, item) in actions.into_iter().enumerate() {
        if prev_group.is_some_and(|g| g != item.group) {
            list = list.child(
                col()
                    .w_full()
                    .py(4.0)
                    .child(el().h(1.0).w_full().fill(p.separator)),
            );
        }
        prev_group = Some(item.group);
        let action = item.id;
        let mut caps = row().gap(3.0).center_y();
        for cap in item.keycaps {
            caps = caps.child(render_keycap(cap, 1.0, p));
        }
        list = list.child(
            row()
                .key(format!("notes-action-row-{idx}"))
                .role("option")
                .label(item.label.clone())
                .h(32.0)
                .w_full()
                .px(10.0)
                .gap(8.0)
                .radius(6.0)
                .center_y()
                .fill(if idx == picked {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press_tx(move |s: &mut NotesState, tx| execute_action(s, action, tx))
                .child(
                    text(item.label)
                        .font(TextStyle::new(13.0, 400.0))
                        .color(if item.destructive { p.danger } else { p.text })
                        .truncate(),
                )
                .child(spacer())
                .child(caps),
        );
    }

    let query = text_input(&s.action_panel.query, TextStyle::new(13.0, 400.0))
        .key("notes-action-query")
        .label("Search for actions")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Search for actions…", p.text_faint)
        .on_edit(|s: &mut NotesState| &mut s.action_panel.query)
        .on_input_change(|s: &mut NotesState, _| s.action_panel.picked = 0)
        .on_input_key(handle_action_key)
        .on_submit(|s: &mut NotesState, tx| execute_picked_action(s, tx));

    popover_shell("notes-action-panel", p)
        .label("Actions")
        .w(280.0)
        .max_h(420.0)
        .pin(None, None, Some(8.0), Some(FOOTER_H + 6.0))
        .modal_tx(true, |s: &mut NotesState, tx| {
            s.close_popovers();
            s.focus_editor(tx);
        })
        .child(
            row().w_full().px(12.0).py(10.0).center_y().child(
                text(title)
                    .font(TextStyle::new(12.0, 600.0))
                    .color(p.text_muted)
                    .truncate(),
            ),
        )
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            col()
                .key("notes-action-scroll")
                .w_full()
                .shrink()
                .max_h(336.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(row().h(36.0).w_full().px(12.0).center_y().child(query))
}

// ----- launcher: "Search Notes" mode ---------------------------------------------------------

/// Launcher-side state for the Search Notes list (lives in `Launcher::notes_search`).
pub(crate) struct NotesSearch {
    pub(crate) query: TextEdit,
    pub(crate) filtered: Vec<usize>,
    pub(crate) picked: usize,
    pub(crate) version: u64,
    matcher: RefCell<Matcher>,
}

impl Default for NotesSearch {
    fn default() -> Self {
        Self {
            query: TextEdit::default(),
            filtered: Vec::new(),
            picked: 0,
            version: 0,
            matcher: RefCell::new(Matcher::new(Config::DEFAULT)),
        }
    }
}

impl crate::Launcher {
    pub(crate) fn recompute_notes_filter(&mut self) {
        let filtered = {
            let store = self.notes.lock();
            store.search(
                &mut self.notes_search.matcher.borrow_mut(),
                &self.notes_search.query.text,
            )
        };
        self.notes_search.filtered = filtered;
        self.notes_search.version = self.notes_search.version.wrapping_add(1);
        let n = self.notes_search.filtered.len();
        self.notes_search.picked = self.notes_search.picked.min(n.saturating_sub(1));
    }

    pub(crate) fn enter_notes_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = crate::LauncherMode::Notes;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.notes_search.query.clear();
        self.notes_search.query.focused = true;
        self.notes_search.picked = 0;
        // Notes kept as Markdown may have been edited by other apps since.
        self.notes.lock().refresh_from_disk();
        self.recompute_notes_filter();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("notes-query", false);
        }
    }

    pub(crate) fn exit_notes_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = crate::LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.notes_search.query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Id of the highlighted note in Search Notes.
    pub(crate) fn picked_note_id(&self) -> Option<String> {
        let idx = *self.notes_search.filtered.get(self.notes_search.picked)?;
        self.notes.lock().notes().get(idx).map(|n| n.id.clone())
    }

    pub(crate) fn picked_note_title(&self) -> Option<String> {
        let idx = *self.notes_search.filtered.get(self.notes_search.picked)?;
        self.notes.lock().notes().get(idx).map(|n| n.title.clone())
    }

    pub(crate) fn picked_note_pinned(&self) -> bool {
        self.notes_search
            .filtered
            .get(self.notes_search.picked)
            .and_then(|idx| self.notes.lock().notes().get(*idx).map(|n| n.pinned))
            .unwrap_or(false)
    }

    /// Enter in Search Notes: open the note in the floating window, hide the launcher.
    pub(crate) fn open_picked_note(&mut self, tx: &mut Tx) {
        if let Some(id) = self.picked_note_id() {
            self.notes.open_note(id);
            crate::reset_and_close_for_own_window(self, tx);
        }
    }

    pub(crate) fn new_note_from_launcher(&mut self, tx: &mut Tx) {
        self.notes.new_note();
        crate::reset_and_close_for_own_window(self, tx);
    }

    pub(crate) fn toggle_pin_picked_note(&mut self) {
        if let Some(id) = self.picked_note_id() {
            self.notes.lock().toggle_pin(&id);
            self.notes.handle.update(|n, _| n.load_current());
            self.recompute_notes_filter();
        }
    }

    pub(crate) fn delete_picked_note(&mut self) {
        if let Some(id) = self.picked_note_id() {
            self.notes.lock().delete(&id);
            self.notes.handle.update(|n, _| {
                n.editing_id = None;
                n.load_current();
            });
            self.recompute_notes_filter();
        }
    }

    pub(crate) fn copy_picked_note(&mut self, tx: &mut Tx) {
        if let Some(id) = self.picked_note_id() {
            let body = self.notes.lock().get(&id).map(|n| n.body.clone());
            if let Some(body) = body {
                tx.copy(body);
                crate::reset_and_close(self, tx);
            }
        }
    }
}

pub(crate) fn handle_notes_search_key(s: &mut crate::Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let n = s.notes_search.filtered.len();
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if crate::is_nav_down(ev, s.prefs.nav_style) {
        if n > 0 {
            s.notes_search.picked = (s.notes_search.picked + 1).min(n - 1);
            tx.scroll_into_view(format!("notes-search-row-{}", s.notes_search.picked));
        }
        return true;
    }
    if crate::is_nav_up(ev, s.prefs.nav_style) {
        s.notes_search.picked = s.notes_search.picked.saturating_sub(1);
        tx.scroll_into_view(format!("notes-search-row-{}", s.notes_search.picked));
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.new_note_from_launcher(tx);
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_picked_note();
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_picked_note(tx);
        return true;
    }
    if is_cmd_key(ev, Key::Backspace) || is_cmd_key(ev, Key::Delete) {
        s.delete_picked_note();
        return true;
    }
    if ev.key == Key::Escape {
        if s.notes_search.query.text.is_empty() {
            s.exit_notes_mode(Some(tx));
        } else {
            s.notes_search.query.clear();
            s.notes_search.picked = 0;
            s.recompute_notes_filter();
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

pub(crate) fn render_notes_search_view(s: &crate::Launcher, p: &Palette) -> El {
    use crate::Launcher;
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (48.0 * scale).round();
    let now = s
        .fixed_now
        .as_ref()
        .map(|_| SCENE_NOW_SECS)
        .unwrap_or_else(launch_notes::now_unix_secs);

    let query = text_input(
        &s.notes_search.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("notes-query")
    .label("Search notes")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search notes…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.notes_search.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.notes_search.picked = 0;
        s.recompute_notes_filter();
    })
    .on_input_key(handle_notes_search_key)
    .on_submit(|s: &mut Launcher, tx| s.open_picked_note(tx));

    let header = row()
        .key("notes-search-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "notes-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_notes_mode(Some(tx)),
        ))
        .child(query);

    let rows: Vec<(String, String, String, bool, i64)> = {
        let store = s.notes.lock();
        s.notes_search
            .filtered
            .iter()
            .filter_map(|i| store.notes().get(*i))
            .map(|n| {
                (
                    n.id.clone(),
                    n.title.clone(),
                    n.preview(60),
                    n.pinned,
                    n.updated_at_secs,
                )
            })
            .collect()
    };
    let total = s.notes.lock().len();

    let list_body = if rows.is_empty() {
        el().key("notes-search-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(if total == 0 {
                    "No notes yet. Press ⌘N to create one."
                } else {
                    "No matching notes"
                })
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_muted)
                .wrap(),
            )
    } else {
        let mut list = col()
            .key("notes-search-results")
            .role("listbox")
            .label("Notes")
            .w_full()
            .px(8.0);
        for (i, (id, title, preview, pinned, updated)) in rows.into_iter().enumerate() {
            let on = i == s.notes_search.picked;
            let press_id = id.clone();
            let double_id = id.clone();
            let secondary_id = id;
            let mut r = row()
                .key(format!("notes-search-row-{i}"))
                .role("option")
                .label(title.clone())
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if on { p.hover } else { Color::TRANSPARENT })
                .hover(p.row_hover(on))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.select_note_by_id(&press_id);
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    if s.select_note_by_id(&double_id) {
                        s.open_picked_note(tx);
                    }
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    if s.select_note_by_id(&secondary_id) {
                        s.open_action_panel_at(Some([press.x, press.y]), tx);
                    }
                })
                .child({
                    let (tile_bg, tile_fg) = p.tile_pair(NOTES_TILE);
                    crate::icons::render_tile_glyph(
                        Glyph::TextLines,
                        (22.0 * scale).round(),
                        6.0,
                        tile_bg,
                        tile_fg,
                    )
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(title)
                                .font(TextStyle::new(13.5 * scale, 500.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(if preview.is_empty() {
                                format_relative_age(now, updated)
                            } else {
                                preview
                            })
                            .font(TextStyle::new(11.5 * scale, 400.0))
                            .color(p.text_faint)
                            .truncate(),
                        ),
                );
            if pinned {
                r = r.child(
                    text("●")
                        .font(TextStyle::new(9.0 * scale, 600.0))
                        .color(p.accent),
                );
            }
            list = list.child(r);
        }
        col()
            .key("notes-search-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let section = if s.notes_search.query.text.trim().is_empty() {
        "Recent"
    } else {
        "Results"
    };
    let list_pane = col()
        .w(290.0)
        .h_full()
        .min_h(0.0)
        .child(crate::render_section_header(section, scale, p))
        .child(list_body);

    let preview_pane = render_note_preview(s, now, scale, p);

    let body = row()
        .key("notes-search-body")
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(preview_pane);

    let footer = crate::render_action_bar(
        format!("Notes · {total} notes"),
        "Open Note",
        |s, tx| s.open_picked_note(tx),
        scale,
        p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

fn render_note_preview(s: &crate::Launcher, now: i64, scale: f32, p: &Palette) -> El {
    let container = col()
        .key("notes-search-preview")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);
    let note = s
        .notes_search
        .filtered
        .get(s.notes_search.picked)
        .and_then(|idx| {
            let store = s.notes.lock();
            store.notes().get(*idx).cloned()
        });
    let Some(note) = note else {
        return container.center().px(18.0).child(
            text("Select a note to preview")
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_muted),
        );
    };
    let font = 13.0 * scale;
    let clipped: String = note.body.chars().take(4_000).collect();
    let (spans, strikes, fills) = markdown_decorations(&clipped, font, p);
    let body = text(clipped)
        .font(TextStyle::new(font, 400.0).lh((font * 1.5).round()))
        .color(p.text)
        .wrap()
        .w_full()
        .spans(spans)
        .strikes(strikes)
        .line_fills(fills);

    let info_row = |label: &str, value: String| {
        row()
            .w_full()
            .h((26.0 * scale).round())
            .center_y()
            .child(
                text(label.to_owned())
                    .font(TextStyle::new(12.0 * scale, 400.0))
                    .color(p.text_muted),
            )
            .child(spacer())
            .child(
                text(value)
                    .font(TextStyle::new(12.0 * scale, 400.0))
                    .color(p.text),
            )
    };

    container
        .on_secondary_press(|s: &mut crate::Launcher, press, tx| {
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(
            col()
                .key("notes-preview-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(18.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            col()
                .w_full()
                .px(18.0)
                .py(8.0)
                .child(
                    text("Information")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(info_row("Words", note.word_count().to_string()))
                .child(info_row(
                    "Edited",
                    format_relative_age(now, note.updated_at_secs),
                ))
                .child(info_row(
                    "Pinned",
                    if note.pinned { "Yes" } else { "No" }.to_owned(),
                )),
        )
}

// ----- app wiring (called from main) -------------------------------------------------------

/// The notes `App`: windowless until first shown, kept alive while hidden.
pub(crate) fn build_notes_app() -> App<NotesState> {
    let spec = AppSpec::<NotesState> {
        on_key: Some(handle_notes_window_key),
        poll: Some(|s, _, tx| s.poll_autosave(tx)),
        scenes: &[
            ("notes", |s| {
                load_notes_scene(s, launch_core::ThemeRef::tokyo_night())
            }),
            ("notes-light", |s| {
                load_notes_scene(s, launch_core::ThemeRef::light())
            }),
            ("notes-graphite", |s| {
                load_notes_scene(s, launch_core::ThemeRef::graphite())
            }),
            ("notes-switcher", |s| {
                load_notes_scene(s, launch_core::ThemeRef::tokyo_night());
                open_switcher_for_scene(s);
            }),
            ("notes-actions", |s| {
                load_notes_scene(s, launch_core::ThemeRef::tokyo_night());
                open_actions_for_scene(s);
            }),
            ("notes-delete", |s| {
                load_notes_scene(s, launch_core::ThemeRef::tokyo_night());
                s.confirm_delete = true;
            }),
            ("notes-empty", |s| {
                load_notes_scene(s, launch_core::ThemeRef::tokyo_night());
                *s.lock() = NoteStore::in_memory(Vec::new());
                s.editing_id = None;
                s.load_current();
            }),
        ],
        ..AppSpec::new(
            "Launch Notes",
            (NOTES_WIDTH, NOTES_HEIGHT),
            || unreachable!(),
            notes_view,
        )
    };
    App::new(spec)
        .windowless()
        .keep_running()
        .gpu_memory_policy(GpuMemoryPolicy::MemoryUsage)
        .on_close(notes_on_close)
        .on_quit(notes_on_close)
        .on_focus(|s, focused, _| {
            if focused {
                s.set_moves_to_active_space(false);
            } else {
                s.flush();
            }
        })
}

/// macOS collection behavior for the Notes window so it participates in Spaces and Mission Control
/// (can be moved between Desktops via Mission Control or titlebar drags) instead of using Rune's
/// non-activating panel defaults (`CanJoinAllSpaces | Stationary`).
fn notes_collection_behavior() -> usize {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindowCollectionBehavior;
        (NSWindowCollectionBehavior::Managed
            | NSWindowCollectionBehavior::ParticipatesInCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary)
            .0
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

/// Floating, borderless, resizable window with rounded corners; level follows Settings.
///
/// Uses an ordinary borderless `NSWindow` with `Managed | ParticipatesInCycle |
/// FullScreenAuxiliary` so macOS allows moving the note between Desktops in Mission Control and
/// by dragging its titlebar across Spaces even while floating above other windows.
pub(crate) fn notes_window_spec(
    app: App<NotesState>,
    store: &Arc<Mutex<NoteStore>>,
    window: Arc<Mutex<Option<WindowHandle>>>,
) -> AnyWindowSpec {
    let on_top = store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .settings()
        .float_on_top;
    let options = WindowOptions {
        visible: false,
        borderless: true,
        transparent: true,
        resizable: true,
        always_on_top: on_top,
        min_size: Some((WindowFrame::MIN_WIDTH, WindowFrame::MIN_HEIGHT)),
        ..Default::default()
    }
    .macos(
        MacWindowOptions::default()
            .collection_behavior(notes_collection_behavior())
            .corner_radius(12.0)
            .accepts_first_mouse(true),
    );
    let store_on_create = Arc::clone(store);
    WindowSpec::from_app("notes", app)
        .configured_options(options)
        .on_created(move |handle| {
            let live_on_top = store_on_create
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .settings()
                .float_on_top;
            handle.set_always_on_top(live_on_top);
            // `restore_frame` uses `AppHandle::place` for one-shot initial placement across
            // displays, but Rune retains `Host::placement` and reapplies it on
            // `ScaleFactorChanged` (dragging onto a monitor with a different DPI) and on
            // every subsequent open. Calling `set_position` with the just-placed outer
            // position clears `Host::placement` so user drags and Space/display moves stick.
            if let Some(placed) = handle.placement() {
                handle.set_position(placed.position);
            }
            if let Ok(mut slot) = window.lock() {
                *slot = Some(handle);
            }
        })
        .into()
}

/// Registers the saved toggle hotkey at launch (errors are surfaced in Settings → Notes).
pub(crate) fn register_startup_shortcut(link: &NotesLink) -> Result<(), String> {
    let raw = link.settings().shortcut;
    if let Ok(sc) = raw.trim().parse::<Shortcut>() {
        link.rebind_shortcut(Some(&sc))?;
    }
    Ok(())
}

/// A link to a never-shown notes app over an in-memory store (unit tests).
#[cfg(test)]
pub(crate) fn detached_link(notes: Vec<launch_notes::Note>) -> NotesLink {
    let app = App::new(AppSpec::<NotesState>::new(
        "Launch Notes",
        (NOTES_WIDTH, NOTES_HEIGHT),
        || unreachable!(),
        notes_view,
    ));
    NotesLink {
        store: Arc::new(Mutex::new(NoteStore::in_memory(notes))),
        handle: app.handle(),
        shortcut_id: Arc::new(Mutex::new(None)),
    }
}

/// ⌘K entries for the launcher's Search Notes list.
pub(crate) fn build_notes_panel_actions(
    s: &crate::Launcher,
) -> (String, Vec<crate::PanelActionItem>) {
    use crate::{PanelActionId as Id, PanelActionItem as Item};
    let item = |id, group, label: &str, keycaps, destructive| Item {
        id,
        group,
        label: label.to_owned(),
        keycaps,
        destructive,
    };
    let Some(title) = s.picked_note_title() else {
        return (
            "Notes".to_owned(),
            vec![item(Id::NoteNew, 0, "New Note", &["⌘", "N"], false)],
        );
    };
    let pin_label = if s.picked_note_pinned() {
        "Unpin Note"
    } else {
        "Pin Note"
    };
    (
        title,
        vec![
            item(Id::NoteOpen, 0, "Open in Notes Window", &["↵"], false),
            item(
                Id::NoteCopy,
                0,
                "Copy Note Markdown",
                &["⌘", "⇧", "C"],
                false,
            ),
            item(Id::NoteTogglePin, 1, pin_label, &["⌘", "P"], false),
            item(Id::NoteNew, 1, "New Note", &["⌘", "N"], false),
            item(Id::NoteDelete, 2, "Delete Note", &["⌘", "⌫"], true),
        ],
    )
}

pub(crate) fn load_notes_search_scene(
    s: &mut crate::Launcher,
    theme: launch_core::ThemeRef,
    query: &str,
) {
    s.prefs.theme = theme;
    s.fixed_now = Some(crate::scene_fixed_now());
    *s.notes.lock() = NoteStore::in_memory(launch_notes::sample_notes());
    s.enter_notes_mode(None);
    s.notes_search.query = TextEdit::new(query);
    s.notes_search.query.focused = true;
    s.notes_search.picked = 0;
    s.recompute_notes_filter();
}

// ----- headless scenes ----------------------------------------------------------------------

pub(crate) fn load_notes_scene(s: &mut NotesState, theme: launch_core::ThemeRef) {
    s.prefs = UserPrefs::default();
    s.prefs.theme = theme;
    s.fixed_now = Some(SCENE_NOW_SECS);
    {
        let mut store = s.lock();
        *store = NoteStore::in_memory(launch_notes::sample_notes());
    }
    s.editing_id = None;
    s.close_popovers();
    s.load_current();
    s.editor.focused = true;
    s.editor.set_caret(s.editor.text.len());
}

pub(crate) fn open_switcher_for_scene(s: &mut NotesState) {
    s.close_popovers();
    s.switcher_open = true;
    s.editor.focused = false;
    s.switcher_query.focused = true;
}

pub(crate) fn open_actions_for_scene(s: &mut NotesState) {
    s.close_popovers();
    s.action_panel.open = true;
    s.editor.focused = false;
    s.action_panel.query.focused = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations_cover_headings_checkboxes_code_and_quotes() {
        let p = crate::theme::bundled_palette("TokyoNight", 4);
        let body = "# Title\n- [x] done\n- [ ] todo\n> quote\n```\ncode\n```\nuse `x`";
        let (spans, strikes, fills) = markdown_decorations(body, 14.0, &p);
        assert!(!spans.is_empty());
        let done = body.find("done").unwrap();
        assert_eq!(strikes, vec![(done, done + 4, Some(p.text_faint))]);
        assert_eq!(fills.len(), 2, "one quote bar + one code block fill");
        for s in &spans {
            assert!((s.end as usize) <= body.len());
            assert!(body.is_char_boundary(s.start as usize));
            assert!(body.is_char_boundary(s.end as usize));
        }
    }

    use rune::{Env, Mods, Runtime};

    fn runtime_with(store: NoteStore) -> Runtime<NotesState> {
        let app = App::new(AppSpec::<NotesState>::new(
            "Launch Notes",
            (NOTES_WIDTH, NOTES_HEIGHT),
            || unreachable!(),
            notes_view,
        ));
        let mut state = NotesState::new(
            app.handle(),
            Arc::new(Mutex::new(store)),
            Arc::new(Mutex::new(None)),
            None,
            UserPrefs::default(),
            PathBuf::new(),
            false,
        );
        state.fixed_now = Some(SCENE_NOW_SECS);
        state.editor.focused = true;
        let mut rt = Runtime::new(
            state,
            notes_view,
            (NOTES_WIDTH, NOTES_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt
    }

    fn set_text(rt: &mut Runtime<NotesState>, body: &str, caret: usize) {
        let body = body.to_owned();
        rt.update(move |s, tx| {
            s.editor = TextEdit::new(body);
            s.editor.focused = true;
            s.editor.set_caret(caret);
            s.on_body_changed(tx);
        });
    }

    fn cmd(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        }
    }

    #[test]
    fn return_continues_and_ends_lists() {
        let mut rt = runtime_with(NoteStore::in_memory(Vec::new()));
        set_text(&mut rt, "- [x] milk", 10);
        rt.update(|s, tx| s.insert_newline(tx));
        assert_eq!(rt.state.editor.text, "- [x] milk\n- [ ] ");
        rt.update(|s, tx| s.insert_newline(tx));
        assert_eq!(
            rt.state.editor.text, "- [x] milk\n",
            "empty item ends the list"
        );
        rt.update(|s, tx| s.insert_newline(tx));
        assert_eq!(rt.state.editor.text, "- [x] milk\n\n");
        let id = rt.state.editing_id.clone().unwrap();
        assert_eq!(rt.state.lock().get(&id).unwrap().body, "- [x] milk\n\n");
    }

    #[test]
    fn checkbox_toggles_on_caret_line_only() {
        let mut rt = runtime_with(NoteStore::in_memory(Vec::new()));
        set_text(&mut rt, "Todo\n- [ ] a\n- [ ] b", 15);
        let mut toggled = false;
        rt.update(|s, tx| toggled = s.toggle_checkbox_at_caret(tx));
        assert!(toggled);
        assert_eq!(rt.state.editor.text, "Todo\n- [ ] a\n- [x] b");
        assert_eq!(rt.state.editor.focus, 15, "caret stays put");
        rt.update(|s, tx| {
            s.editor.set_caret(0);
            toggled = s.toggle_checkbox_at_caret(tx);
        });
        assert!(!toggled);
    }

    #[test]
    fn edits_title_and_flush_on_close() {
        let dir = std::env::temp_dir().join(format!(
            "launch-notes-view-{}-{}",
            std::process::id(),
            SCENE_NOW_SECS
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rt = runtime_with(NoteStore::open(dir.clone()));
        set_text(&mut rt, "# Shopping\n- eggs", 0);
        let id = rt.state.editing_id.clone().unwrap();
        assert_eq!(rt.state.lock().get(&id).unwrap().title, "Shopping");
        assert!(rt.state.lock().is_dirty(), "edits wait for the debounce");
        rt.update(notes_on_close);
        assert!(!rt.state.lock().is_dirty());
        let reopened = NoteStore::open(dir.clone());
        assert_eq!(reopened.get(&id).unwrap().body, "# Shopping\n- eggs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cmd_backspace_needs_confirmation() {
        let mut rt = runtime_with(NoteStore::in_memory(launch_notes::sample_notes()));
        let before = rt.state.lock().len();
        rt.update(|s, tx| {
            let ev = cmd(Key::Backspace);
            assert!(handle_editor_key(s, &ev, tx));
        });
        assert!(rt.state.confirm_delete);
        assert_eq!(rt.state.lock().len(), before);
        rt.update(|s, tx| {
            let ev = KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            };
            handle_editor_key(s, &ev, tx);
        });
        assert!(!rt.state.confirm_delete, "Esc cancels before hiding");
        rt.update(|s, tx| {
            let ev = cmd(Key::Backspace);
            handle_editor_key(s, &ev, tx);
            handle_editor_key(s, &ev, tx);
        });
        assert_eq!(rt.state.lock().len(), before - 1);
        assert!(rt.state.editing_id.is_some(), "a neighbour becomes current");
    }

    #[test]
    fn new_note_and_switcher_navigation() {
        let mut rt = runtime_with(NoteStore::in_memory(launch_notes::sample_notes()));
        let first = rt.state.editing_id.clone().unwrap();
        rt.update(|s, tx| s.new_note(tx));
        assert_ne!(rt.state.editing_id.as_deref(), Some(first.as_str()));
        assert_eq!(rt.state.editor.text, "");
        // Switching away drops the blank note again.
        rt.update(|s, tx| {
            s.toggle_switcher(tx);
            s.switcher_query = TextEdit::new("groceries");
            s.open_switcher_pick(tx);
        });
        assert_eq!(rt.state.lock().len(), 4);
        assert_eq!(rt.state.lock().current().unwrap().title, "Groceries");
        assert!(rt.state.editor.text.starts_with("Groceries"));
        assert!(!rt.state.switcher_open);
    }

    #[test]
    fn notes_scenes_render() {
        let mut rt = runtime_with(NoteStore::in_memory(Vec::new()));
        rt.update(|s, _| {
            load_notes_scene(s, launch_core::ThemeRef::tokyo_night());
            open_actions_for_scene(s);
        });
        rt.frame(0.016);
        let tree = rt.accessibility_tree();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Delete Note")),
            "action panel lists Delete Note"
        );
    }

    #[test]
    fn root_commands_include_notes() {
        let items = crate::builtin_command_items(
            &PathBuf::new(),
            &UserPrefs::default(),
            &crate::caffeinate::CaffeinateLink::in_memory(),
            0,
        );
        let find = |id: &str| {
            items
                .iter()
                .find(|i| i.id.0 == id)
                .map(|i| i.actions.clone())
        };
        assert_eq!(
            find("builtin:open-notes"),
            Some(vec![launch_core::Action::OpenNotes])
        );
        assert_eq!(
            find("builtin:new-note"),
            Some(vec![launch_core::Action::CreateNote])
        );
        assert_eq!(
            find("builtin:search-notes"),
            Some(vec![launch_core::Action::SearchNotes])
        );
    }

    #[test]
    fn unterminated_fence_fills_to_end() {
        let p = crate::theme::bundled_palette("TokyoNight", 4);
        let body = "text\n```\nopen";
        let (_, _, fills) = markdown_decorations(body, 14.0, &p);
        assert_eq!(fills.len(), 1);
    }

    #[test]
    fn notes_window_key_escapes_popovers_when_unfocused() {
        let mut store = NoteStore::in_memory(vec![]);
        store.create("First\nBody".to_owned(), SCENE_NOW_SECS);
        let mut rt = runtime_with(store);
        rt.on_key = Some(handle_notes_window_key);
        let mut t = 0.016;

        // 1. Unfocused editor: first Esc cancels confirm_delete, second Esc invokes hide_notes.
        rt.pointer_down(2.0, 2.0);
        t += 0.016;
        rt.frame(t);
        rt.pointer_up(2.0, 2.0);
        t += 0.016;
        rt.frame(t);
        rt.update(|s, _| {
            s.editor.focused = false;
            s.confirm_delete = true;
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.presented_focus_key(), None);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.confirm_delete);
        assert_eq!(rt.shell_request, None);

        rt.update(|s, tx| {
            s.editor.focused = false;
            assert!(handle_notes_window_key(
                s,
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx
            ));
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.confirm_delete);

        // 2. Window key dismisses open switcher & action panel popovers even without input focus
        //    and refocuses the editor.
        rt.update(|s, tx| {
            s.editor.focused = false;
            s.switcher_open = true;
            assert!(handle_notes_window_key(
                s,
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx
            ));
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.switcher_open);
        assert!(rt.state.editor.focused);

        rt.update(|s, tx| {
            s.editor.focused = false;
            s.action_panel.open = true;
            assert!(handle_notes_window_key(
                s,
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx
            ));
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.action_panel.open);
        assert!(rt.state.editor.focused);
    }

    #[test]
    fn note_left_on_an_unplugged_monitor_comes_back_on_screen() {
        let laptop = [0.0, 32.0, 1512.0, 950.0];
        let monitor = [1512.0, 0.0, 1920.0, 1080.0];
        let frame = |x, y, width, height| WindowFrame {
            x,
            y,
            width,
            height,
        };

        // Fine where it is: on the monitor, or across both displays.
        let far = frame(2400.0, 202.0, 497.0, 532.0);
        assert_eq!(fit_on_screen(far, &[laptop, monitor]), far);
        let across = frame(1300.0, 202.0, 497.0, 532.0);
        assert_eq!(fit_on_screen(across, &[laptop, monitor]), across);
        // The monitor is gone: centred on the laptop.
        assert_eq!(
            fit_on_screen(far, &[laptop]),
            frame(508.0, 241.0, 497.0, 532.0)
        );
        // Only partly off: nudged in, clear of the edge and the menu bar.
        assert_eq!(
            fit_on_screen(frame(1200.0, 10.0, 400.0, 400.0), &[laptop]),
            frame(1100.0, 44.0, 400.0, 400.0)
        );
        // Bigger than the screen left: shrunk to fit.
        assert_eq!(
            fit_on_screen(frame(1600.0, 0.0, 1800.0, 1070.0), &[laptop]),
            frame(12.0, 44.0, 1488.0, 926.0)
        );
        // Displays unknown: left alone.
        assert_eq!(fit_on_screen(far, &[]), far);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn notes_collection_behavior_allows_moving_between_desktops() {
        use objc2_app_kit::NSWindowCollectionBehavior;
        let behavior = NSWindowCollectionBehavior(notes_collection_behavior());
        assert!(behavior.contains(NSWindowCollectionBehavior::Managed));
        assert!(behavior.contains(NSWindowCollectionBehavior::ParticipatesInCycle));
        assert!(behavior.contains(NSWindowCollectionBehavior::FullScreenAuxiliary));
        assert!(!behavior.contains(NSWindowCollectionBehavior::CanJoinAllSpaces));
        assert!(!behavior.contains(NSWindowCollectionBehavior::MoveToActiveSpace));
        assert!(!behavior.contains(NSWindowCollectionBehavior::Stationary));
        assert!(!behavior.contains(NSWindowCollectionBehavior::Transient));
        assert!(!behavior.contains(NSWindowCollectionBehavior::IgnoresCycle));
    }

    #[test]
    fn apply_settings_before_window_creation_does_not_cache_unapplied_level() {
        let mut rt = runtime_with(NoteStore::in_memory(Vec::new()));
        assert_eq!(rt.state.applied_on_top, None);
        rt.update(|s, _| {
            s.apply_settings(&NotesSettings {
                float_on_top: false,
                ..NotesSettings::default()
            });
        });
        assert_eq!(rt.state.applied_on_top, None);
    }

    fn vim_runtime(body: &str) -> Runtime<NotesState> {
        let mut rt = runtime_with(NoteStore::in_memory(Vec::new()));
        rt.on_key = Some(handle_notes_window_key);
        set_text(&mut rt, body, 0);
        rt.update(|s, _| {
            let settings = NotesSettings {
                vim: true,
                ..s.settings()
            };
            s.apply_settings(&settings);
        });
        rt.frame(0.01);
        rt
    }

    fn press(rt: &mut Runtime<NotesState>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.02);
    }

    fn type_keys(rt: &mut Runtime<NotesState>, keys: &str) {
        for c in keys.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    #[test]
    fn vim_keys_edit_and_save_the_note() {
        let mut rt = vim_runtime("one two\n- [ ] a");
        type_keys(&mut rt, "dw");
        assert_eq!(rt.state.editor.text, "two\n- [ ] a");
        let id = rt.state.editing_id.clone().unwrap();
        assert_eq!(rt.state.lock().get(&id).unwrap().body, "two\n- [ ] a");
        type_keys(&mut rt, "jAb");
        press(&mut rt, Key::Enter);
        type_keys(&mut rt, "c");
        press(&mut rt, Key::Escape);
        assert_eq!(
            rt.state.editor.text, "two\n- [ ] ab\n- [ ] c",
            "Insert mode is the usual editor, lists included"
        );
        type_keys(&mut rt, "u");
        assert_eq!(rt.state.editor.text, "two\n- [ ] a");
        // Typing by another route than the key handler: an input method.
        rt.ime(rune::Ime::Commit("x".into()));
        assert_eq!(rt.state.editor.text, "two\n- [ ] a");
    }

    #[test]
    fn vim_keeps_note_shortcuts_and_turns_off() {
        let mut rt = vim_runtime("one");
        rt.key(cmd(Key::Command('k')));
        rt.frame(0.02);
        assert!(rt.state.action_panel.open);
        rt.update(|s, _| s.close_popovers());
        rt.update(|s, tx| {
            s.confirm_delete = true;
            handle_editor_key(
                s,
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx,
            );
        });
        assert!(!rt.state.confirm_delete);
        rt.update(|s, tx| s.new_note(tx));
        assert_eq!(rt.state.vim.mode(), vim::Mode::Insert, "a new note");
        rt.update(|s, tx| {
            s.apply_settings(&NotesSettings::default());
            s.focus_editor(tx);
        });
        rt.frame(0.1);
        type_keys(&mut rt, "x");
        assert_eq!(rt.state.editor.text, "x");
    }

    #[test]
    fn block_cursor_keeps_the_style_around_it() {
        let spans = vec![Span::new(0, 5).mono(), Span::new(6, 8).bold()];
        let out = with_block_cursor(spans, 2..3, Color::BLACK, Color::WHITE);
        let ranges: Vec<_> = out.iter().map(|s| (s.start, s.end, s.mono)).collect();
        assert_eq!(
            ranges,
            [(0, 2, true), (2, 3, true), (3, 5, true), (6, 8, false)]
        );
        assert_eq!(out[1].bg, Some(Color::WHITE));
    }
}
