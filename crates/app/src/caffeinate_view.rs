//! Caffeinate duration picker, root-query commands, ⌘K actions, and headless scenes.

use jiff::ZonedDateTime;
use launch_core::{Action, CaffeinateDuration, IconRef, ItemId, ItemKind, SearchItem, TimeFormat};
use rune::{
    Color, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, spacer, text,
    text_input,
};

use crate::caffeinate::{
    CaffeinateMode, CaffeinateState, format_clock_time, format_duration_minutes, now_unix_secs,
    parse_caffeinate_expr, parse_caffeinate_query, target_time_from_secs,
};
use crate::icons::{Glyph, render_tile_glyph};
use crate::theme::Palette;
use crate::{
    Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_shift_char,
};

/// Tile colour slot for Caffeinate commands and duration rows.
pub(crate) const CAFFEINATE_TILE: usize = 4;

/// Launcher-side Caffeinate picker UI state (lives in `Launcher::caff`).
#[derive(Default)]
pub(crate) struct CaffeinateUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
}

impl CaffeinateUi {
    #[allow(dead_code)]
    pub(crate) fn clear_focus(&mut self) {
        self.query.focused = false;
    }
}

/// Synthesises a runnable root-search item when the user types a natural-language Caffeinate query
/// such as `"caffeinate 45m"`, `"caffeinate until 5pm"`, `"caff indefinitely"`, or `"caffeinate stop"`.
pub(crate) fn query_search_item(
    query: &str,
    now: &ZonedDateTime,
    fmt: TimeFormat,
) -> Option<SearchItem> {
    let matched = parse_caffeinate_query(query, now, fmt)?;
    Some(SearchItem {
        id: ItemId("caffeinate:query".to_owned()),
        kind: ItemKind::Builtin,
        title: matched.title,
        subtitle: matched.subtitle,
        icon: IconRef::Symbol("caff"),
        keywords: Vec::new(),
        actions: vec![matched.action],
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionSection {
    CurrentSession,
    ChooseDuration,
    Filtered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CaffeinateOption {
    section: OptionSection,
    title: String,
    subtitle: String,
    accessory: &'static str,
    action: Action,
    destructive: bool,
}

fn caffeinate_options(s: &Launcher) -> Vec<CaffeinateOption> {
    let now = s.current_now();
    let now_secs = now.timestamp().as_second();
    let fmt = s.prefs.time_format;
    let state = s.caffeine.state_at(now_secs);
    let is_active = state.is_active_at(now_secs);
    let raw_query = s.caff.query.text.trim();
    let query_lower = raw_query.to_ascii_lowercase();
    let filtering = !query_lower.is_empty();

    let custom_match = if filtering {
        parse_caffeinate_query(raw_query, &now, fmt)
            .or_else(|| parse_caffeinate_expr(raw_query, &now, fmt))
    } else {
        None
    };

    let mut presets = Vec::with_capacity(CaffeinateDuration::ALL.len());
    for dur in CaffeinateDuration::ALL {
        let subtitle = match dur.minutes() {
            None => format!("Keep {} awake until stopped", launch_core::DEVICE),
            Some(mins) => {
                let target_secs = now_secs.saturating_add(i64::from(mins) * 60);
                match target_time_from_secs(target_secs, &now) {
                    Some(target) => format!("Until {}", format_clock_time(&target, fmt)),
                    None => format!("Keep {} awake", launch_core::DEVICE),
                }
            }
        };
        let action = Action::CaffeinateFor(dur.minutes());
        let matches_query = !filtering
            || dur.label().to_ascii_lowercase().contains(&query_lower)
            || dur
                .short_label()
                .to_ascii_lowercase()
                .contains(&query_lower)
            || dur.id().to_ascii_lowercase().contains(&query_lower)
            || subtitle.to_ascii_lowercase().contains(&query_lower)
            || custom_match.as_ref().is_some_and(|m| m.action == action);

        if matches_query {
            presets.push(CaffeinateOption {
                section: if filtering {
                    OptionSection::Filtered
                } else {
                    OptionSection::ChooseDuration
                },
                title: dur.label().to_owned(),
                subtitle,
                accessory: if dur == s.prefs.caffeinate_default_duration {
                    "Default"
                } else {
                    "Duration"
                },
                action,
                destructive: false,
            });
        }
    }

    let stop_option = if is_active {
        let status = state
            .status_label(now_secs)
            .unwrap_or_else(|| "Awake".to_owned());
        let subtitle = format!("{status} — stop keeping awake");
        let matches_stop = !filtering
            || "decaffeinate".contains(&query_lower)
            || "stop".contains(&query_lower)
            || "off".contains(&query_lower)
            || subtitle.to_ascii_lowercase().contains(&query_lower)
            || custom_match
                .as_ref()
                .is_some_and(|m| m.action == Action::Decaffeinate);
        matches_stop.then(|| CaffeinateOption {
            section: if filtering {
                OptionSection::Filtered
            } else {
                OptionSection::CurrentSession
            },
            title: "Decaffeinate".to_owned(),
            subtitle,
            accessory: "Stop",
            action: Action::Decaffeinate,
            destructive: true,
        })
    } else {
        None
    };

    let mut out = Vec::with_capacity(presets.len() + 2);

    if filtering {
        if let Some(matched) = custom_match {
            let duplicate_preset = presets.iter().any(|p| p.action == matched.action);
            let skip_stop = matched.action == Action::Decaffeinate;
            if !duplicate_preset && !skip_stop {
                let accessory = match matched.action {
                    Action::CaffeinateUntil(_) => "Until",
                    _ => "Custom",
                };
                out.push(CaffeinateOption {
                    section: OptionSection::Filtered,
                    title: matched.title,
                    subtitle: matched.subtitle,
                    accessory,
                    action: matched.action,
                    destructive: false,
                });
            }
        }
        out.extend(presets);
        if let Some(stop) = stop_option {
            out.push(stop);
        }
    } else {
        if let Some(stop) = stop_option {
            out.push(stop);
        }
        out.extend(presets);
    }

    out
}

// ----- Launcher helpers ----------------------------------------------------------------------

impl Launcher {
    /// Current Unix timestamp in seconds, respecting `fixed_now` in headless scenes and tests.
    pub(crate) fn current_now_secs(&self) -> i64 {
        self.fixed_now
            .as_ref()
            .map_or_else(now_unix_secs, |zdt| zdt.timestamp().as_second())
    }

    pub(crate) fn enter_caffeinate_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Caffeinate;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.caff.query.clear();
        self.caff.query.focused = true;
        self.caff.picked = 0;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("caff-query", false);
        }
    }

    pub(crate) fn exit_caffeinate_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.caff.query.clear();
        self.caff.picked = 0;
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn execute_picked_caffeinate_option(&mut self, tx: &mut Tx) {
        let options = caffeinate_options(self);
        if options.is_empty() {
            return;
        }
        let idx = self.caff.picked.min(options.len() - 1);
        match options[idx].action {
            Action::CaffeinateFor(minutes) => self.start_caffeinate_for(minutes, tx),
            Action::CaffeinateUntil(deadline) => self.start_caffeinate_until(deadline, tx),
            Action::Decaffeinate => self.stop_caffeinate(tx),
            _ => {}
        }
    }

    pub(crate) fn start_caffeinate_for(&mut self, minutes: Option<u32>, tx: &mut Tx) {
        let now_secs = self.current_now_secs();
        self.caffeine
            .start(minutes, self.prefs.caffeinate_keep_display_awake, now_secs);
        self.on_caffeinate_changed();
        crate::reset_and_close(self, tx);
    }

    pub(crate) fn start_caffeinate_until(&mut self, deadline_secs: i64, tx: &mut Tx) {
        let now_secs = self.current_now_secs();
        self.caffeine.start_until(
            deadline_secs,
            self.prefs.caffeinate_keep_display_awake,
            now_secs,
        );
        self.on_caffeinate_changed();
        crate::reset_and_close(self, tx);
    }

    pub(crate) fn stop_caffeinate(&mut self, tx: &mut Tx) {
        self.caffeine.stop();
        self.on_caffeinate_changed();
        crate::reset_and_close(self, tx);
    }

    #[allow(dead_code)]
    pub(crate) fn toggle_caffeinate(&mut self, tx: &mut Tx) {
        let now_secs = self.current_now_secs();
        self.caffeine.toggle(
            self.prefs.caffeinate_default_duration,
            self.prefs.caffeinate_keep_display_awake,
            now_secs,
        );
        self.on_caffeinate_changed();
        crate::reset_and_close(self, tx);
    }

    pub(crate) fn toggle_caffeinate_keep_display(&mut self) {
        let next = !self.prefs.caffeinate_keep_display_awake;
        self.prefs.caffeinate_keep_display_awake = next;
        let now_secs = self.current_now_secs();
        self.caffeine.set_keep_display(next, now_secs);
        if self.persist_prefs {
            let _ = launch_core::save_prefs(&self.data_dir, &self.prefs);
        }
        let prefs = self.prefs.clone();
        self.settings.update(move |st, _| {
            st.prefs = prefs;
        });
        self.refresh_tray_menu();
    }

    pub(crate) fn on_caffeinate_changed(&mut self) {
        self.refresh_tray_menu();
        self.settings.update(|_, _| {});
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::Caffeinate`.
pub(crate) fn caffeinate_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let options = caffeinate_options(s);
    let picked = (!options.is_empty()).then(|| &options[s.caff.picked.min(options.len() - 1)]);
    let now_secs = s.current_now_secs();
    let is_active = s.caffeine.state_at(now_secs).is_active_at(now_secs);

    let title = picked.map_or_else(|| "Caffeinate".to_owned(), |opt| opt.title.clone());
    let mut actions = Vec::new();

    if let Some(opt) = picked {
        match opt.action {
            Action::CaffeinateFor(None) => actions.push(PanelActionItem {
                id: PanelActionId::CaffStart(None),
                group: 0,
                label: "Keep Awake Indefinitely".to_owned(),
                keycaps: &["↵"],
                destructive: false,
            }),
            Action::CaffeinateFor(Some(mins)) => actions.push(PanelActionItem {
                id: PanelActionId::CaffStart(Some(mins)),
                group: 0,
                label: format!("Keep Awake for {}", format_duration_minutes(mins)),
                keycaps: &["↵"],
                destructive: false,
            }),
            Action::CaffeinateUntil(ts) => actions.push(PanelActionItem {
                id: PanelActionId::CaffUntil(ts),
                group: 0,
                label: opt.title.clone(),
                keycaps: &["↵"],
                destructive: false,
            }),
            Action::Decaffeinate => actions.push(PanelActionItem {
                id: PanelActionId::CaffStop,
                group: 0,
                label: "Decaffeinate".to_owned(),
                keycaps: &["↵"],
                destructive: true,
            }),
            _ => {}
        }
    }

    actions.push(PanelActionItem {
        id: PanelActionId::CaffToggleDisplay,
        group: 1,
        label: if s.prefs.caffeinate_keep_display_awake {
            "Allow Display to Sleep".to_owned()
        } else {
            "Keep Display Awake".to_owned()
        },
        keycaps: &["⌘", "D"],
        destructive: false,
    });
    actions.push(PanelActionItem {
        id: PanelActionId::OpenSettings,
        group: 1,
        label: "Caffeinate Settings".to_owned(),
        keycaps: &["⌘", ","],
        destructive: false,
    });

    if is_active && !matches!(picked.map(|o| &o.action), Some(Action::Decaffeinate)) {
        actions.push(PanelActionItem {
            id: PanelActionId::CaffStop,
            group: 2,
            label: "Decaffeinate".to_owned(),
            keycaps: &[],
            destructive: true,
        });
    }

    (title, actions)
}

/// Runs a Caffeinate ⌘K panel action.
pub(crate) fn execute_caffeinate_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::CaffStart(minutes) => s.start_caffeinate_for(minutes, tx),
        PanelActionId::CaffUntil(deadline) => s.start_caffeinate_until(deadline, tx),
        PanelActionId::CaffToggleDisplay => s.toggle_caffeinate_keep_display(),
        PanelActionId::CaffStop => s.stop_caffeinate(tx),
        _ => {}
    }
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_caffeinate_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if crate::is_nav_down(ev, s.prefs.nav_style) {
        let n = caffeinate_options(s).len();
        if n > 0 {
            s.caff.picked = (s.caff.picked + 1) % n;
            tx.scroll_into_view(format!("caff-row-{}", s.caff.picked));
        }
        return true;
    }
    if crate::is_nav_up(ev, s.prefs.nav_style) {
        let n = caffeinate_options(s).len();
        if n > 0 {
            s.caff.picked = (s.caff.picked + n - 1) % n;
            tx.scroll_into_view(format!("caff-row-{}", s.caff.picked));
        }
        return true;
    }
    if is_cmd_char(ev, 'd') {
        s.toggle_caffeinate_keep_display();
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    if ev.key == Key::Escape {
        if s.caff.query.text.is_empty() {
            s.exit_caffeinate_mode(Some(tx));
        } else {
            s.caff.query.clear();
            s.caff.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

/// Renders the `LauncherMode::Caffeinate` ("Caffeinate for…") duration picker panel.
pub(crate) fn render_caffeinate_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.caff.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("caff-query")
    .label("Filter caffeinate durations")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder(
        "Filter durations or type e.g. 45m, until 5pm…",
        p.text_faint,
    )
    .on_edit(|s: &mut Launcher| &mut s.caff.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.caff.picked = 0;
    })
    .on_input_key(handle_caffeinate_key)
    .on_submit(|s: &mut Launcher, tx| s.execute_picked_caffeinate_option(tx));

    let header = row()
        .key("caff-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "caff-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_caffeinate_mode(Some(tx)),
        ))
        .child(query);

    let options = caffeinate_options(s);
    let picked_idx = if options.is_empty() {
        0
    } else {
        s.caff.picked.min(options.len() - 1)
    };
    let primary_label = match options.get(picked_idx).map(|opt| &opt.action) {
        Some(Action::Decaffeinate) => "Decaffeinate",
        _ => "Keep Awake",
    };

    let body = if options.is_empty() {
        el().key("caff-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text("No matching duration — try e.g. 45m, 1h 30m, or until 5pm")
                    .font(TextStyle::new(13.0 * scale, 400.0))
                    .color(p.text_muted)
                    .wrap(),
            )
    } else {
        let mut list = col()
            .key("caff-results")
            .role("listbox")
            .label("Caffeinate durations")
            .w_full()
            .px(8.0);
        let mut last_section: Option<OptionSection> = None;

        for (i, opt) in options.into_iter().enumerate() {
            if last_section != Some(opt.section) {
                let heading = match opt.section {
                    OptionSection::CurrentSession => "Current session",
                    OptionSection::ChooseDuration => "Choose duration",
                    OptionSection::Filtered => "Caffeinate",
                };
                list = list.child(crate::render_section_header(heading, scale, p));
                last_section = Some(opt.section);
            }

            let selected = i == picked_idx;
            let (tile_bg, tile_fg) = if opt.destructive {
                (p.danger, p.accent_text)
            } else {
                p.tile_pair(CAFFEINATE_TILE)
            };
            let title_color = if opt.destructive { p.danger } else { p.text };

            let r = row()
                .key(format!("caff-row-{i}"))
                .role("option")
                .label(opt.title.clone())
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
                    s.caff.picked = i;
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    s.caff.picked = i;
                    s.execute_picked_caffeinate_option(tx);
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.caff.picked = i;
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(render_tile_glyph(
                    Glyph::Cup,
                    tile_size,
                    6.0,
                    tile_bg,
                    tile_fg,
                ))
                .child(
                    text(opt.title)
                        .font(TextStyle::new(14.0 * scale, 500.0))
                        .color(title_color)
                        .truncate(),
                )
                .child(
                    text(opt.subtitle)
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(spacer())
                .child(
                    text(opt.accessory)
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint),
                );
            list = list.child(r);
        }

        col()
            .key("caff-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let now_secs = s.current_now_secs();
    let state = s.caffeine.state_at(now_secs);
    let context = if let Some(status) = state.status_label(now_secs) {
        format!("Caffeinate · {status}")
    } else if s.prefs.caffeinate_keep_display_awake {
        "Caffeinate · Keeps display awake".to_owned()
    } else {
        "Caffeinate · System sleep only".to_owned()
    };

    let footer = crate::render_action_bar(
        context,
        primary_label,
        |s, tx| s.execute_picked_caffeinate_option(tx),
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

// ----- headless scenes -----------------------------------------------------------------------

/// Headless scene: root launcher showing active Caffeinate commands (`Awake · 42 min left`).
pub(crate) fn load_caffeinate_on_scene(s: &mut Launcher) {
    s.fixed_now = Some(crate::scene_fixed_now());
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    let now_secs = s.current_now_secs();
    s.caffeine.set_scene_state(CaffeinateState {
        active: true,
        mode: CaffeinateMode::Timed,
        started_at: Some(now_secs - 18 * 60),
        deadline: Some(now_secs + 42 * 60),
        keep_display: true,
    });
    let seeded = launch_search::apps::seeded_query_apps(&s.root_apps);
    s.apply_items(seeded);
    crate::set_scene_query(s, "caffeinate", true);
}

/// Headless scene: `LauncherMode::Caffeinate` ("Caffeinate for…") duration picker.
pub(crate) fn load_caffeinate_durations_scene(s: &mut Launcher) {
    s.fixed_now = Some(crate::scene_fixed_now());
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.caffeine.set_scene_state(CaffeinateState::inactive(true));
    s.enter_caffeinate_mode(None);
}
