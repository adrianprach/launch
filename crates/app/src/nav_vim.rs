//! Vim-style navigation for every launcher screen: Escape leaves the search field for Normal
//! mode, where letters move the selection instead of typing.
//!
//! Motions are replayed as arrow keys through [`Launcher::dispatch_key`], so each screen keeps
//! its own rules about what moving means.

use launch_core::NavStyle;
use rune::{El, Key, KeyEvent, Mods, Tx};

use crate::theme::Palette;
use crate::{AiSubview, Launcher, LauncherMode, SnippetSubview, is_ctrl_char};

/// Rows Ctrl+D and Ctrl+U move.
const HALF_PAGE: usize = 5;
const MAX_COUNT: usize = 999;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NavVim {
    normal: bool,
    /// Count typed so far; 0 when there is none.
    count: usize,
    /// A `g` waiting for its second one.
    g: bool,
}

impl NavVim {
    fn clear_keys(&mut self) {
        self.count = 0;
        self.g = false;
    }
}

impl Launcher {
    /// Whether letters move the selection rather than type.
    pub(crate) fn in_normal_mode(&self) -> bool {
        self.nav_vim.normal && self.prefs.nav_style == NavStyle::VimModes && !self.filling_form()
    }

    /// Screens made of text fields, where there is no list to move through.
    fn filling_form(&self) -> bool {
        match self.mode {
            LauncherMode::Root => self.ql.prompt.is_some(),
            LauncherMode::Quicklinks => self.ql.editor.is_some(),
            LauncherMode::Snippets => !matches!(self.snippet_subview, SnippetSubview::Browse),
            _ => false,
        }
    }

    /// Something Escape dismisses before it changes mode.
    fn escape_has_a_use(&self) -> bool {
        self.pending_system_confirm.is_some()
            || self.clip_zoom
            || (self.mode == LauncherMode::Clipboard && self.clipboard_filter_open)
            || (self.mode == LauncherMode::Snippets && self.snippet_filter_open)
            || (self.mode == LauncherMode::Emoji && self.emoji.category_open)
    }

    /// Index of the selected row, on screens that have one.
    fn picked_row(&mut self) -> Option<&mut usize> {
        if self.action_panel.open {
            return Some(&mut self.action_panel.picked);
        }
        Some(match self.mode {
            LauncherMode::Root => &mut self.picked,
            LauncherMode::Clipboard => &mut self.clipboard_picked,
            LauncherMode::Snippets => &mut self.snippet_picked,
            LauncherMode::Notes => &mut self.notes_search.picked,
            LauncherMode::Quicklinks => &mut self.ql.picked,
            LauncherMode::Caffeinate => &mut self.caff.picked,
            LauncherMode::Processes => &mut self.procs.picked,
            LauncherMode::Ports => &mut self.ports.picked,
            LauncherMode::Displays => &mut self.displays.picked,
            LauncherMode::Schedule => &mut self.schedule.picked,
            LauncherMode::Sleep => &mut self.bedtime.picked,
            LauncherMode::Emoji => &mut self.emoji.picked,
            LauncherMode::CalcHistory => &mut self.calc.picked,
            LauncherMode::QuickAi if self.ai.subview == AiSubview::History => {
                &mut self.ai.history_picked
            }
            LauncherMode::QuickAi | LauncherMode::Dictionary => return None,
            #[cfg(target_os = "linux")]
            LauncherMode::Hypr => &mut self.hypr.picked,
            #[cfg(target_os = "macos")]
            LauncherMode::Spaces => return None,
        })
    }

    fn row_index(&mut self) -> Option<usize> {
        self.picked_row().map(|row| *row)
    }

    fn press(&mut self, key: Key, tx: &mut Tx) {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        self.dispatch_key(&ev, tx);
    }

    /// Moves up to `n` rows, stopping at the end of the list rather than wrapping around.
    fn step_rows(&mut self, down: bool, n: usize, tx: &mut Tx) {
        let (ahead, behind) = if down {
            (Key::Down, Key::Up)
        } else {
            (Key::Up, Key::Down)
        };
        for _ in 0..n {
            let before = self.row_index();
            self.press(ahead.clone(), tx);
            let (Some(before), Some(after)) = (before, self.row_index()) else {
                continue;
            };
            if after == before {
                return;
            }
            if (after > before) != down {
                self.press(behind, tx);
                return;
            }
        }
    }

    fn jump_to_end(&mut self, last: bool, tx: &mut Tx) {
        let Some(at) = self.row_index() else {
            // A page of text. It has no known end, so only its start can be jumped to.
            if !last {
                self.step_rows(false, MAX_COUNT, tx);
            }
            return;
        };
        let grid = self.mode == LauncherMode::Emoji && !self.action_panel.open;
        #[cfg(target_os = "linux")]
        let grid = grid || (self.mode == LauncherMode::Hypr && !self.action_panel.open);
        if grid {
            self.step_rows(last, usize::MAX, tx);
            return;
        }
        // Lists wrap, so both ends are one step from the first row.
        if at > 1
            && let Some(row) = self.picked_row()
        {
            *row = 1;
        }
        if at > 0 {
            self.press(Key::Up, tx);
        }
        if last {
            self.press(Key::Up, tx);
        }
    }

    /// Handles `ev` when Vim navigation is on; `None` leaves it to the screen.
    pub(crate) fn nav_vim_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> Option<bool> {
        if self.prefs.nav_style != NavStyle::VimModes || self.filling_form() {
            return None;
        }
        if !self.nav_vim.normal {
            if ev.key != Key::Escape || self.escape_has_a_use() {
                return None;
            }
            self.nav_vim = NavVim {
                normal: true,
                ..NavVim::default()
            };
            return Some(true);
        }
        let typed = match &ev.key {
            Key::Text(t) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.logo => t.clone(),
            // Nothing edits the search in Normal mode.
            Key::Backspace | Key::Delete if ev.mods == Mods::default() => String::new(),
            _ => {
                self.nav_vim.clear_keys();
                if self.dispatch_key(ev, tx) {
                    return Some(true);
                }
                let down = is_ctrl_char(ev, 'd', "\u{4}");
                if down || is_ctrl_char(ev, 'u', "\u{15}") {
                    self.step_rows(down, HALF_PAGE, tx);
                    return Some(true);
                }
                return Some(false);
            }
        };
        for c in typed.chars() {
            if !self.nav_vim.normal {
                break;
            }
            self.normal_key(c, tx);
        }
        Some(true)
    }

    fn normal_key(&mut self, c: char, tx: &mut Tx) {
        if let Some(digit) = c.to_digit(10)
            && (digit > 0 || self.nav_vim.count > 0)
        {
            self.nav_vim.g = false;
            self.nav_vim.count = (self.nav_vim.count * 10 + digit as usize).min(MAX_COUNT);
            return;
        }
        let NavVim { count, g, .. } = self.nav_vim;
        self.nav_vim.clear_keys();
        match c {
            // A single step wraps around, as the arrow keys do; a count stops at the end.
            'j' if count == 0 => self.press(Key::Down, tx),
            'k' if count == 0 => self.press(Key::Up, tx),
            'j' => self.step_rows(true, count, tx),
            'k' => self.step_rows(false, count, tx),
            'h' => (0..count.max(1)).for_each(|_| self.press(Key::Left, tx)),
            'l' => (0..count.max(1)).for_each(|_| self.press(Key::Right, tx)),
            'g' if g => self.jump_to_end(false, tx),
            'g' => self.nav_vim.g = true,
            'G' => self.jump_to_end(true, tx),
            'i' | 'a' | '/' => {
                self.nav_vim = NavVim::default();
                self.refocus_active_input(Some(tx));
            }
            _ => {}
        }
    }

    /// The same keys seen before the focused search field gets them.
    pub(crate) fn preview_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        // Keys meant for a focused button or row are its own.
        let searching = tx
            .focused()
            .is_some_and(|key| key.ends_with("query") || key == "ai-input");
        searching && self.nav_vim_key(ev, tx).unwrap_or(false)
    }
}

/// Shown on the launcher while it is in Normal mode: a tab on the middle of its top edge, clear of
/// the search text on the left and the hints on the right.
pub(crate) fn render_badge(s: &Launcher, p: &Palette) -> El {
    const WIDTH: f32 = 56.0;
    let left = (s.target_launcher_size().0 - WIDTH) / 2.0;
    crate::notes_view::render_vim_badge("NORMAL", p)
        .w(WIDTH)
        .h(15.0)
        .center()
        .pin(Some(left), Some(0.0), None, None)
        .paint_order(60)
}

#[cfg(test)]
mod tests {
    use launch_search::apps;
    use rune::{Env, Runtime, TextEdit};

    use super::*;
    use crate::tests::test_launcher;
    use crate::{LAUNCHER_HEIGHT, LAUNCHER_WIDTH, launcher_view};

    fn launcher(style: NavStyle) -> Runtime<Launcher> {
        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.nav_style = style;
        state.query.focused = true;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Launcher>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.02);
    }

    fn keys(rt: &mut Runtime<Launcher>, keys: &str) {
        for c in keys.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    #[test]
    fn letters_type_until_escape_and_again_after_i() {
        let mut rt = launcher(NavStyle::VimModes);
        keys(&mut rt, "s");
        assert_eq!(rt.state.query.text, "s");
        press(&mut rt, Key::Escape);
        assert!(rt.state.in_normal_mode());
        assert_eq!(rt.state.query.text, "s", "Escape keeps the search");
        keys(&mut rt, "jxq ");
        press(&mut rt, Key::Backspace);
        assert_eq!(rt.state.query.text, "s");
        assert_eq!(rt.state.picked, 1);
        keys(&mut rt, "ia");
        assert!(!rt.state.in_normal_mode());
        assert_eq!(rt.state.query.text, "sa");
    }

    #[test]
    fn motions_move_the_selection() {
        let mut rt = launcher(NavStyle::VimModes);
        press(&mut rt, Key::Escape);
        let last = rt.state.total_slots() - 1;
        assert!(last > 4, "enough rows to move through");
        keys(&mut rt, "jjk");
        assert_eq!(rt.state.picked, 1);
        keys(&mut rt, "3j");
        assert_eq!(rt.state.picked, 4);
        keys(&mut rt, "G");
        assert_eq!(rt.state.picked, last);
        keys(&mut rt, "2k");
        assert_eq!(rt.state.picked, last - 2);
        keys(&mut rt, "99j");
        assert_eq!(rt.state.picked, last, "a count stops at the end");
        keys(&mut rt, "gg");
        assert_eq!(rt.state.picked, 0);
        keys(&mut rt, "k");
        assert_eq!(rt.state.picked, last, "one step wraps, like the arrow keys");
        keys(&mut rt, "gj");
        assert_eq!(rt.state.picked, 0, "an unfinished g is dropped");
    }

    #[test]
    fn works_in_the_actions_menu_and_other_screens() {
        let mut rt = launcher(NavStyle::VimModes);
        rt.update(|s, tx| s.toggle_action_panel(tx));
        rt.frame(0.02);
        press(&mut rt, Key::Escape);
        assert!(rt.state.action_panel.open, "Escape first leaves the search");
        keys(&mut rt, "j");
        assert_eq!(rt.state.action_panel.picked, 1);
        assert_eq!(rt.state.action_panel.query.text, "");
        press(&mut rt, Key::Escape);
        assert!(!rt.state.action_panel.open);

        rt.update(|s, tx| s.enter_emoji_mode(Some(tx)));
        rt.frame(0.04);
        keys(&mut rt, "l");
        assert_eq!(rt.state.emoji.picked, 1);
        keys(&mut rt, "G");
        let end = rt.state.emoji.picked;
        assert!(end > 500);
        keys(&mut rt, "gg");
        assert!(rt.state.emoji.picked < 20, "the first row");

        rt.update(|s, tx| s.enter_caffeinate_mode(Some(tx)));
        rt.frame(0.06);
        keys(&mut rt, "G");
        let end = rt.state.caff.picked;
        assert!(end > 1);
        keys(&mut rt, "j");
        assert_eq!(rt.state.caff.picked, 0);
    }

    #[test]
    fn other_styles_keep_escape_and_letters() {
        for style in [NavStyle::Arrows, NavStyle::Vim] {
            let mut rt = launcher(style);
            press(&mut rt, Key::Escape);
            assert!(!rt.state.in_normal_mode());
            keys(&mut rt, "j");
            assert_eq!(rt.state.query.text, "j");
        }
    }

    #[test]
    fn forms_and_reopening_start_in_the_text() {
        let mut rt = launcher(NavStyle::VimModes);
        press(&mut rt, Key::Escape);
        rt.update(|s, tx| s.open_new_snippet_editor(Some(tx)));
        assert!(!rt.state.in_normal_mode(), "a form is for typing");
        let mut rt = launcher(NavStyle::VimModes);
        press(&mut rt, Key::Escape);
        rt.update(|s, tx| s.open_me(tx));
        assert!(!rt.state.in_normal_mode());
        rt.update(|s, _| s.query = TextEdit::default());
    }
}
