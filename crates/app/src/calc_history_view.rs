//! Calculator History: every calculator answer you copied or pasted from the launcher
//! (`2+2`, `5 km in mi`, `0xff in dec`, `100 usd in eur`). ↵ copies the answer, ⌘↵ pastes
//! it, Tab puts the expression back in the search field to edit, ⇧↵ starts a new
//! calculation from the answer. Kept on disk in `<data dir>/calculator_history.json`.

use std::path::{Path, PathBuf};

use launch_core::{AnswerCard, AnswerKind, write_json_atomic};
use rune::{
    Color, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, spacer, text,
    text_input,
};
use serde::{Deserialize, Serialize};

use crate::icons::{Glyph, render_tile_glyph};
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_key};

/// Tile colour slot for Calculator History.
pub(crate) const CALC_HISTORY_TILE: usize = 3;

/// The most entries kept; the oldest are dropped first.
const MAX_ENTRIES: usize = 200;

const FILE_NAME: &str = "calculator_history.json";

/// One remembered calculation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CalcEntry {
    /// What was typed (`(12*7)+15%`).
    pub(crate) question: String,
    /// The answer as the card showed it (`96.6`, `3.11 mi`).
    pub(crate) answer: String,
    /// What ↵ copies (the card's copy value).
    pub(crate) copy: String,
    /// The card's badge (`MATH`, `UNIT`, `BASE`).
    #[serde(default)]
    pub(crate) badge: String,
    /// Unix seconds of the last time it was used.
    pub(crate) at: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<CalcEntry>,
}

/// Calculator kinds whose answers are remembered.
pub(crate) fn is_calculator_card(card: &AnswerCard) -> bool {
    matches!(
        card.kind,
        AnswerKind::Math | AnswerKind::Unit | AnswerKind::Base
    )
}

fn history_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// The history, newest first. Loaded on first use.
#[derive(Default)]
pub(crate) struct CalcHistory {
    entries: Option<Vec<CalcEntry>>,
}

impl CalcHistory {
    fn entries_mut(&mut self, data_dir: &Path, persist: bool) -> &mut Vec<CalcEntry> {
        self.entries.get_or_insert_with(|| {
            if !persist {
                return Vec::new();
            }
            std::fs::read(history_path(data_dir))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<HistoryFile>(&bytes).ok())
                .map(|f| f.entries)
                .unwrap_or_default()
        })
    }

    pub(crate) fn entries(&self) -> &[CalcEntry] {
        self.entries.as_deref().unwrap_or(&[])
    }

    fn save(&self, data_dir: &Path, persist: bool) {
        if !persist {
            return;
        }
        let file = HistoryFile {
            entries: self.entries().to_vec(),
        };
        let _ = write_json_atomic(&history_path(data_dir), &file);
    }

    /// Puts `entry` first, replacing an earlier entry for the same question.
    fn record(&mut self, entry: CalcEntry, data_dir: &Path, persist: bool) {
        let list = self.entries_mut(data_dir, persist);
        list.retain(|e| e.question != entry.question);
        list.insert(0, entry);
        list.truncate(MAX_ENTRIES);
        self.save(data_dir, persist);
    }
}

/// Launcher-side state for the Calculator History screen (lives in `Launcher::calc`).
#[derive(Default)]
pub(crate) struct CalcHistoryUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) history: CalcHistory,
    pub(crate) flash: Option<String>,
}

impl CalcHistoryUi {
    pub(crate) fn reset_view(&mut self) {
        self.query.clear();
        self.picked = 0;
        self.flash = None;
    }
}

fn matches(e: &CalcEntry, query: &str) -> bool {
    query.is_empty()
        || e.question.to_lowercase().contains(query)
        || e.answer.to_lowercase().contains(query)
}

fn visible(s: &Launcher) -> Vec<usize> {
    let query = s.calc.query.text.trim().to_lowercase();
    s.calc
        .history
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| matches(e, &query))
        .map(|(i, _)| i)
        .collect()
}

fn picked_index(s: &Launcher) -> Option<usize> {
    let rows = visible(s);
    rows.get(s.calc.picked.min(rows.len().checked_sub(1)?))
        .copied()
}

fn picked_entry(s: &Launcher) -> Option<&CalcEntry> {
    s.calc.history.entries().get(picked_index(s)?)
}

/// "just now", "5m ago", "3h ago", "Yesterday", "4d ago", then the number of weeks.
fn age_label(now: i64, at: i64) -> String {
    let secs = (now - at).max(0);
    match secs {
        0..60 => "just now".to_owned(),
        60..3_600 => format!("{}m ago", secs / 60),
        3_600..86_400 => format!("{}h ago", secs / 3_600),
        86_400..172_800 => "Yesterday".to_owned(),
        172_800..1_209_600 => format!("{}d ago", secs / 86_400),
        _ => format!("{}w ago", secs / 604_800),
    }
}

impl Launcher {
    /// Remembers the calculation behind the root answer card (called when it is copied or
    /// pasted). Date, time-zone and dictionary cards are not remembered.
    pub(crate) fn record_calculation(&mut self) {
        let Some(card) = self.answer.as_ref().filter(|c| is_calculator_card(c)) else {
            return;
        };
        let question = self.query.text.trim().to_owned();
        if question.is_empty() {
            return;
        }
        let entry = CalcEntry {
            question,
            answer: card.primary.clone(),
            copy: card.copy_value.clone(),
            badge: card.badge.to_owned(),
            at: self.current_now_secs(),
        };
        let data_dir = self.data_dir.clone();
        let persist = self.persist_prefs;
        self.calc.history.record(entry, &data_dir, persist);
    }

    pub(crate) fn enter_calc_history_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::CalcHistory;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.calc.reset_view();
        let data_dir = self.data_dir.clone();
        let persist = self.persist_prefs;
        self.calc.history.entries_mut(&data_dir, persist);
        self.calc.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("calc-query", false);
        }
    }

    pub(crate) fn exit_calc_history_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.calc.reset_view();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Back to the launcher with `text` in the search field, so the calculator card shows
    /// it again and it can be edited.
    fn fill_root_query(&mut self, text_value: &str, tx: &mut Tx) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.calc.reset_view();
        self.query = TextEdit::new(text_value);
        self.query.focused = true;
        self.recompute_filter_sync();
        self.sync_window_size(tx);
        tx.focus_when_shown("query", false);
    }

    /// Moves the picked entry to the top (it was just used) and returns it.
    fn use_picked_calc(&mut self) -> Option<CalcEntry> {
        let idx = picked_index(self)?;
        let now = self.current_now_secs();
        let data_dir = self.data_dir.clone();
        let persist = self.persist_prefs;
        let mut entry = self.calc.history.entries().get(idx)?.clone();
        entry.at = now;
        self.calc.history.record(entry.clone(), &data_dir, persist);
        Some(entry)
    }

    pub(crate) fn primary_calc_history_action(&mut self, tx: &mut Tx) {
        if let Some(entry) = self.use_picked_calc() {
            tx.copy(entry.copy);
            crate::reset_and_close(self, tx);
        }
    }

    fn paste_picked_calc(&mut self, tx: &mut Tx) {
        let Some(entry) = self.use_picked_calc() else {
            return;
        };
        let target_pid = self.paste_target_pid();
        if !cfg!(test) && !rune::is_headless() && self.ensure_post_paste_access() {
            crate::paste_rendered_after_hide(
                self,
                tx,
                launch_snippets::RenderedSnippet {
                    plain: entry.copy,
                    html: None,
                    cursor_rewind_chars: 0,
                },
                true,
                target_pid,
            );
        } else {
            tx.copy(entry.copy);
            crate::reset_and_close(self, tx);
        }
    }

    fn copy_picked_calc_question(&mut self, tx: &mut Tx) {
        if let Some(entry) = picked_entry(self) {
            tx.copy(entry.question.clone());
            self.calc.flash = Some(format!("Copied {}", entry.question));
        }
    }

    fn edit_picked_calc(&mut self, tx: &mut Tx) {
        if let Some(q) = picked_entry(self).map(|e| e.question.clone()) {
            self.fill_root_query(&q, tx);
        }
    }

    fn continue_from_picked_calc(&mut self, tx: &mut Tx) {
        if let Some(a) = picked_entry(self).map(|e| e.copy.clone()) {
            self.fill_root_query(&a, tx);
        }
    }

    fn delete_picked_calc(&mut self) {
        let Some(idx) = picked_index(self) else {
            return;
        };
        let data_dir = self.data_dir.clone();
        let persist = self.persist_prefs;
        let list = self.calc.history.entries_mut(&data_dir, persist);
        let removed = list.remove(idx);
        self.calc.history.save(&data_dir, persist);
        self.calc.flash = Some(format!("Deleted {}", removed.question));
        let n = visible(self).len();
        self.calc.picked = self.calc.picked.min(n.saturating_sub(1));
    }

    fn clear_calc_history(&mut self) {
        let data_dir = self.data_dir.clone();
        let persist = self.persist_prefs;
        self.calc.history.entries_mut(&data_dir, persist).clear();
        self.calc.history.save(&data_dir, persist);
        self.calc.picked = 0;
        self.calc.flash = Some("Cleared calculator history".to_owned());
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::CalcHistory`.
pub(crate) fn calc_history_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let picked = picked_entry(s);
    if picked.is_some() {
        let items: [(PanelActionId, u8, &str, &'static [&'static str], bool); 7] = [
            (PanelActionId::CalcCopy, 0, "Copy Answer", &["↵"], false),
            (
                PanelActionId::CalcPaste,
                0,
                "Paste Answer",
                &["⌘", "↵"],
                false,
            ),
            (
                PanelActionId::CalcEdit,
                1,
                "Edit Expression",
                &["Tab"],
                false,
            ),
            (
                PanelActionId::CalcContinue,
                1,
                "Calculate with Answer",
                &["⇧", "↵"],
                false,
            ),
            (
                PanelActionId::CalcCopyQuestion,
                1,
                "Copy Expression",
                &["⌘", "⇧", "C"],
                false,
            ),
            (
                PanelActionId::CalcDelete,
                2,
                "Delete Entry",
                &["⌘", "⌫"],
                true,
            ),
            (
                PanelActionId::CalcClear,
                2,
                "Clear History",
                &["⌘", "⇧", "⌫"],
                true,
            ),
        ];
        for (id, group, label, keycaps, destructive) in items {
            actions.push(PanelActionItem {
                id,
                group,
                label: label.to_owned(),
                keycaps,
                destructive,
            });
        }
    }
    let title = picked.map_or_else(
        || "Calculator History".to_owned(),
        |e| format!("{} = {}", e.question, e.answer),
    );
    (title, actions)
}

/// Runs a Calculator History ⌘K panel action.
pub(crate) fn execute_calc_history_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::CalcCopy => return s.primary_calc_history_action(tx),
        PanelActionId::CalcPaste => return s.paste_picked_calc(tx),
        PanelActionId::CalcEdit => return s.edit_picked_calc(tx),
        PanelActionId::CalcContinue => return s.continue_from_picked_calc(tx),
        PanelActionId::CalcCopyQuestion => s.copy_picked_calc_question(tx),
        PanelActionId::CalcDelete => s.delete_picked_calc(),
        PanelActionId::CalcClear => s.clear_calc_history(),
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_calc_history_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_key(ev, Key::Enter) {
        s.paste_picked_calc(tx);
        return true;
    }
    if ev.key == Key::Enter && plain && ev.mods.shift {
        s.continue_from_picked_calc(tx);
        return true;
    }
    if ev.key == Key::Tab && plain && !ev.mods.shift {
        s.edit_picked_calc(tx);
        return true;
    }
    if crate::is_cmd_shift_char(ev, 'c') {
        s.copy_picked_calc_question(tx);
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd && !ev.mods.alt {
        if ev.mods.shift {
            s.clear_calc_history();
        } else {
            s.delete_picked_calc();
        }
        return true;
    }
    let step = if crate::is_nav_down(ev, s.prefs.nav_style) {
        Some(1)
    } else if crate::is_nav_up(ev, s.prefs.nav_style) {
        Some(-1)
    } else {
        None
    };
    if let Some(step) = step {
        let n = visible(s).len();
        if n > 0 {
            s.calc.picked = (s.calc.picked as isize + step).rem_euclid(n as isize) as usize;
            tx.scroll_into_view(format!("calc-row-{}", s.calc.picked));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.calc.query.text.is_empty() {
            s.exit_calc_history_mode(Some(tx));
        } else {
            s.calc.query.clear();
            s.calc.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

/// Renders the `LauncherMode::CalcHistory` screen.
pub(crate) fn render_calc_history_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.calc.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("calc-query")
    .label("Filter calculator history")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Filter calculations…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.calc.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.calc.picked = 0;
        s.calc.flash = None;
    })
    .on_input_key(handle_calc_history_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_calc_history_action(tx));

    let header = row()
        .key("calc-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "calc-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_calc_history_mode(Some(tx)),
        ))
        .child(query);

    let rows = visible(s);
    let picked = s.calc.picked.min(rows.len().saturating_sub(1));
    let now = s.current_now_secs();
    let entries = s.calc.history.entries();

    let body = if rows.is_empty() {
        let message = if entries.is_empty() {
            "No calculations yet. Copy an answer from the calculator to keep it here."
        } else {
            "No matching calculation"
        };
        el().key("calc-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(message)
                    .font(TextStyle::new(13.0 * scale, 400.0))
                    .color(p.text_muted),
            )
    } else {
        let mut list = col()
            .key("calc-results")
            .role("listbox")
            .label("Calculator history")
            .w_full()
            .px(8.0)
            .child(crate::render_section_header(
                "Recent Calculations",
                scale,
                p,
            ));
        let (tile_bg, tile_fg) = p.tile_pair(CALC_HISTORY_TILE);
        for (i, &idx) in rows.iter().enumerate() {
            let e = &entries[idx];
            let selected = i == picked;
            let line = row()
                .key(format!("calc-row-{i}"))
                .role("option")
                .label(format!("{} = {}", e.question, e.answer))
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.row_hover(selected))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.calc.picked = i;
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    s.calc.picked = i;
                    s.primary_calc_history_action(tx);
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.calc.picked = i;
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(render_tile_glyph(
                    Glyph::Grid,
                    tile_size,
                    6.0,
                    tile_bg,
                    tile_fg,
                ))
                .child(
                    text(e.question.clone())
                        .font(TextStyle::new(13.5 * scale, 400.0))
                        .color(p.text_muted)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    text("=")
                        .font(TextStyle::new(13.5 * scale, 400.0))
                        .color(p.text_faint),
                )
                .child(
                    text(e.answer.clone())
                        .font(TextStyle::new(14.0 * scale, 600.0))
                        .color(p.text)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(spacer())
                .child(
                    text(age_label(now, e.at))
                        .font(TextStyle::new(12.0 * scale, 400.0))
                        .color(p.text_faint),
                );
            list = list.child(line);
        }
        col()
            .key("calc-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let context = s.calc.flash.clone().unwrap_or_else(|| match entries.len() {
        0 => "Calculator History".to_owned(),
        1 => "1 calculation · Tab to edit".to_owned(),
        n => format!("{n} calculations · Tab to edit"),
    });
    let footer = crate::render_action_bar(
        context,
        "Copy Answer",
        |s, tx| s.primary_calc_history_action(tx),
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

// ----- headless scene ------------------------------------------------------------------------

/// Headless scene: Calculator History with a few sample calculations.
pub(crate) fn load_calc_history_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    let now = s.current_now_secs();
    let samples = [
        ("(12*7)+15%", "96.6", "MATH", 40),
        ("5 km in mi", "3.106856 mi", "UNIT", 900),
        ("0xff in dec", "255", "BASE", 7_200),
        ("1920/1080", "1.777778", "MATH", 90_000),
    ];
    s.calc.history.entries = Some(
        samples
            .iter()
            .map(|(q, a, b, ago)| CalcEntry {
                question: (*q).to_owned(),
                answer: (*a).to_owned(),
                copy: a.split(' ').next().unwrap_or(a).to_owned(),
                badge: (*b).to_owned(),
                at: now - ago,
            })
            .collect(),
    );
    s.enter_calc_history_mode(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_labels() {
        assert_eq!(age_label(1_000, 990), "just now");
        assert_eq!(age_label(10_000, 10_000 - 300), "5m ago");
        assert_eq!(age_label(100_000, 100_000 - 7_200), "2h ago");
        assert_eq!(age_label(200_000, 200_000 - 100_000), "Yesterday");
        assert_eq!(age_label(1_000_000, 1_000_000 - 3 * 86_400), "3d ago");
    }

    #[test]
    fn record_dedupes_caps_and_persists() {
        let dir = std::env::temp_dir().join(format!("launch-calc-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = CalcHistory::default();
        let entry = |q: &str, at| CalcEntry {
            question: q.to_owned(),
            answer: "1".to_owned(),
            copy: "1".to_owned(),
            badge: "MATH".to_owned(),
            at,
        };
        h.record(entry("1+1", 1), &dir, true);
        h.record(entry("2+2", 2), &dir, true);
        h.record(entry("1+1", 3), &dir, true);
        let qs: Vec<_> = h.entries().iter().map(|e| e.question.as_str()).collect();
        assert_eq!(qs, ["1+1", "2+2"]);

        let mut reloaded = CalcHistory::default();
        assert_eq!(reloaded.entries_mut(&dir, true).len(), 2);

        for i in 0..(MAX_ENTRIES + 5) {
            h.record(entry(&format!("{i}"), i as i64), &dir, true);
        }
        assert_eq!(h.entries().len(), MAX_ENTRIES);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
