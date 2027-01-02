//! Displays: brightness, contrast, gamma and colour temperature of every connected display.
//! ↑↓ pick a slider, ←→ move it (⇧ for small steps), or type a value and press ↵. Only
//! brightness shows until ⌘E brings in the other settings.

use launch_macos_ffi::displays::Hardware;
use rune::{
    Color, Drag, El, Key, KeyEvent, Phase, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row,
    spacer, text, text_input,
};

use crate::displays::{Display, DisplaysModel, Method, Route, Setting};
use crate::icons::{Glyph, render_tile_glyph};
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char};

pub(crate) const COMMAND_ID: &str = "builtin:displays";
/// Tile colour slot for Displays.
pub(crate) const DISPLAYS_TILE: usize = 3;

/// Launcher-side state for the Displays screen (lives in `Launcher::displays`).
#[derive(Default)]
pub(crate) struct DisplaysUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) model: DisplaysModel,
    /// Footer message after an action, or the error it hit.
    pub(crate) flash: Option<String>,
}

impl DisplaysUi {
    pub(crate) fn reset(&mut self) {
        self.query.clear();
        self.query.focused = false;
        self.picked = 0;
        self.flash = None;
    }
}

/// One slider on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slider {
    /// Brightness of every display together.
    All,
    One(usize, Setting),
}

impl Slider {
    fn setting(self) -> Setting {
        match self {
            Slider::All => Setting::Brightness,
            Slider::One(_, setting) => setting,
        }
    }
}

/// The sliders on screen.
fn sliders(m: &DisplaysModel) -> Vec<Slider> {
    let mut out = Vec::new();
    if m.has_group() {
        out.push(Slider::All);
    }
    for (i, d) in m.list.iter().enumerate() {
        out.extend(
            Setting::ALL
                .into_iter()
                .filter(|s| m.show_all || *s == Setting::Brightness)
                .filter(|s| d.route(*s) != Route::Nothing)
                .map(|s| Slider::One(i, s)),
        );
    }
    out
}

/// Whether any display has more settings than brightness.
fn has_more_settings(m: &DisplaysModel) -> bool {
    let more = |d: &Display| {
        Setting::ALL
            .into_iter()
            .any(|s| s != Setting::Brightness && d.route(s) != Route::Nothing)
    };
    m.list.iter().any(more)
}

fn toggle_label(m: &DisplaysModel) -> &'static str {
    if m.show_all {
        "Show Only Brightness"
    } else {
        "Show All Settings"
    }
}

fn picked(s: &Launcher) -> Option<Slider> {
    let all = sliders(&s.displays.model);
    all.get(s.displays.picked.min(all.len().checked_sub(1)?))
        .copied()
}

fn position(m: &DisplaysModel, slider: Slider) -> Option<f32> {
    match slider {
        Slider::All => m.group_position(),
        Slider::One(i, setting) => m.list.get(i)?.position(setting),
    }
}

/// The display the picked slider belongs to.
fn picked_display(s: &Launcher) -> Option<(usize, &Display)> {
    match picked(s)? {
        Slider::All => None,
        Slider::One(i, _) => Some((i, s.displays.model.list.get(i)?)),
    }
}

impl Launcher {
    pub(crate) fn enter_displays_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Displays;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.displays.reset();
        self.displays.model.refresh();
        self.displays.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("displays-query", false);
        }
    }

    pub(crate) fn exit_displays_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.displays.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Poll hook: takes what the displays answered.
    pub(crate) fn poll_displays(&mut self) -> bool {
        let Some(problem) = self.displays.model.poll() else {
            return false;
        };
        if problem.is_some() {
            self.displays.flash = problem;
        }
        true
    }

    fn set_slider(&mut self, slider: Slider, at: f32) {
        self.displays.flash = None;
        match slider {
            Slider::All => self.displays.model.set_group(at),
            Slider::One(i, setting) => self.displays.model.set(i, setting, at),
        }
    }

    fn save_displays(&mut self) {
        if !self.persist_prefs {
            return;
        }
        if let Err(err) = self.displays.model.save(&self.data_dir) {
            self.displays.flash = Some(format!("Couldn't save the display settings: {err}"));
        }
    }

    fn step_picked_slider(&mut self, up: bool, fine: bool) {
        let Some(slider) = picked(self) else {
            return;
        };
        let Some(at) = position(&self.displays.model, slider) else {
            return;
        };
        self.set_slider(slider, slider.setting().stepped(at, up, fine));
        self.save_displays();
    }

    /// ↵: sets the picked slider to the typed value.
    pub(crate) fn apply_typed_display_value(&mut self) {
        let Some(slider) = picked(self) else {
            return;
        };
        let setting = slider.setting();
        let typed = self.displays.query.text.trim().to_owned();
        match setting.parse(&typed) {
            Some(at) => {
                self.set_slider(slider, at);
                self.save_displays();
                self.displays.query.clear();
            }
            None => {
                let range = format!("{} to {}", setting.format(0.0), setting.format(1.0));
                self.displays.flash = Some(format!("{}: type {range}", setting.label()));
            }
        }
    }

    /// Shows or hides the settings other than brightness, staying on the same display.
    fn toggle_display_settings(&mut self, tx: &mut Tx) {
        if !has_more_settings(&self.displays.model) {
            return;
        }
        let before = picked(self);
        self.displays.model.show_all = !self.displays.model.show_all;
        let all = sliders(&self.displays.model);
        let same = all.iter().position(|s| Some(*s) == before);
        let brightness = || match before? {
            Slider::All => None,
            Slider::One(i, _) => all
                .iter()
                .position(|s| matches!(s, Slider::One(of, _) if *of == i)),
        };
        self.displays.picked = same.or_else(brightness).unwrap_or(0);
        self.displays.flash = None;
        self.save_displays();
        tx.scroll_into_view(format!("display-row-{}", self.displays.picked));
    }

    fn set_picked_method(&mut self, method: Method) {
        if let Some((i, _)) = picked_display(self) {
            self.displays.flash = None;
            self.displays.model.set_method(i, method);
            self.save_displays();
        }
    }

    fn reset_picked_display(&mut self) {
        if let Some((i, d)) = picked_display(self) {
            self.displays.flash = Some(format!("{}: software adjustments removed", d.info.name));
            self.displays.model.reset(i);
            self.save_displays();
        }
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::Displays`.
pub(crate) fn displays_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let display = picked_display(s).map(|(_, d)| d);
    if let Some(d) = display {
        let own = match d.info.hardware {
            Hardware::None(_) => None,
            _ => Some((Method::Monitor, "Use the Monitor's Own Controls")),
        };
        let choices = [
            Some((Method::Auto, "Choose Automatically")),
            own,
            (d.info.ramp).then_some((Method::Software, "Dim in Software")),
            (d.info.shade).then_some((Method::Overlay, "Dim with an Overlay")),
        ];
        for (method, label) in choices.into_iter().flatten() {
            let current = d.saved.method == method;
            actions.push(PanelActionItem {
                id: PanelActionId::DisplayMethod(method),
                group: 0,
                label: format!("{label}{}", if current { "  ✓" } else { "" }),
                keycaps: &[],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::DisplayReset,
            group: 1,
            label: "Remove Software Adjustments".to_owned(),
            keycaps: &["⌘", "0"],
            destructive: false,
        });
    }
    if has_more_settings(&s.displays.model) {
        actions.push(PanelActionItem {
            id: PanelActionId::DisplayToggleSettings,
            group: 1,
            label: toggle_label(&s.displays.model).to_owned(),
            keycaps: &["⌘", "E"],
            destructive: false,
        });
    }
    actions.push(PanelActionItem {
        id: PanelActionId::DisplayReload,
        group: 1,
        label: "Look for Displays Again".to_owned(),
        keycaps: &["⌘", "R"],
        destructive: false,
    });
    let title = display.map_or_else(|| "Displays".to_owned(), |d| d.info.name.clone());
    (title, actions)
}

/// Runs a Displays ⌘K panel action.
pub(crate) fn execute_displays_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::DisplayMethod(method) => s.set_picked_method(method),
        PanelActionId::DisplayToggleSettings => s.toggle_display_settings(tx),
        PanelActionId::DisplayReset => s.reset_picked_display(),
        PanelActionId::DisplayReload => s.displays.model.refresh(),
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_displays_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'r') {
        s.displays.model.refresh();
        return true;
    }
    if is_cmd_char(ev, 'e') {
        s.toggle_display_settings(tx);
        return true;
    }
    if is_cmd_char(ev, '0') {
        s.reset_picked_display();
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
        let n = sliders(&s.displays.model).len();
        if n > 0 {
            let now = s.displays.picked.min(n - 1) as isize;
            s.displays.picked = (now + step).rem_euclid(n as isize) as usize;
            s.reveal_selection(tx);
        }
        return true;
    }
    // While a value is being typed, the arrows move the text cursor as usual.
    let plain = !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl;
    if matches!(ev.key, Key::Left | Key::Right) && plain && s.displays.query.text.is_empty() {
        s.step_picked_slider(ev.key == Key::Right, ev.mods.shift);
        tx.instant();
        return true;
    }
    if ev.key == Key::Escape {
        if s.displays.query.text.is_empty() {
            s.exit_displays_mode(Some(tx));
        } else {
            s.displays.query.clear();
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

/// How a display's brightness is changed, in a few words.
fn route_label(d: &Display) -> String {
    let route = match (d.route(Setting::Brightness), d.info.hardware) {
        (Route::Own, Hardware::Panel) => "Built-in backlight",
        (Route::Own, _) => "Monitor's own controls",
        (Route::Ramp, _) => "Dimmed in software",
        (Route::Shade, _) => "Dimmed with an overlay",
        (Route::Nothing, _) => "Can't be adjusted",
    };
    match d.info.hardware {
        Hardware::None(Some(why)) => format!("{route}: {why}"),
        _ => route.to_owned(),
    }
}

fn render_display_header(d: &Display, scale: f32, p: &Palette) -> El {
    let line = |label: String, weight: f32, color: Color| {
        text(label)
            .font(TextStyle::new(12.0 * scale, weight))
            .color(color)
            .truncate()
    };
    let mut header = row()
        .h((32.0 * scale).round())
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(line(d.info.name.clone(), 600.0, p.text));
    if !d.info.connection.is_empty() {
        header = header.child(line(d.info.connection.clone(), 400.0, p.text_faint));
    }
    header.child(spacer()).child(
        line(route_label(d), 400.0, p.text_muted)
            .shrink()
            .min_w(0.0),
    )
}

/// The header button that shows or hides the settings other than brightness.
fn render_settings_toggle(m: &DisplaysModel, scale: f32, p: &Palette) -> El {
    row()
        .key("displays-toggle-settings")
        .role("button")
        .label(toggle_label(m))
        .h((28.0 * scale).round())
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .preserve_focus_on_press(true)
        .on_press_tx(|s: &mut Launcher, tx| s.toggle_display_settings(tx))
        .child(
            text(toggle_label(m))
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(
            row()
                .gap(3.0)
                .child(crate::render_keycap("⌘", scale, p))
                .child(crate::render_keycap("E", scale, p)),
        )
}

fn render_slider_row(
    s: &Launcher,
    index: usize,
    slider: Slider,
    selected: bool,
    scale: f32,
    p: &Palette,
) -> El {
    let setting = slider.setting();
    let at = position(&s.displays.model, slider);
    let label = match slider {
        Slider::All => "All displays",
        Slider::One(..) => setting.label(),
    };
    let owner = match slider {
        Slider::All => String::new(),
        Slider::One(i, _) => s
            .displays
            .model
            .list
            .get(i)
            .map(|d| format!("{} ", d.info.name))
            .unwrap_or_default(),
    };
    let glyph = match setting {
        Setting::Brightness => Glyph::Sun,
        Setting::Contrast => Glyph::Sliders,
        Setting::Gamma => Glyph::Activity,
        Setting::Temperature => Glyph::Moon,
    };
    let (tile_bg, tile_fg) = p.tile_pair(DISPLAYS_TILE);

    let bar_h = (8.0 * scale).round();
    // Taller than the bar it shows, so it is easy to hit.
    let mut track = row()
        .key(format!("display-slider-{index}"))
        .role("slider")
        .label(format!("{owner}{label}"))
        .grow(1.0)
        .min_w(0.0)
        .h((24.0 * scale).round())
        .center_y();
    let mut bar = row()
        .w_full()
        .h(bar_h)
        .radius(bar_h / 2.0)
        .clip_rounded(bar_h / 2.0)
        .fill(p.badge_bg);
    if let Some(at) = at {
        bar = bar.child(el().w_frac(at).h_full().fill(p.accent));
        track = track
            .range_value(f64::from(at), 0.0, 1.0)
            .no_window_drag()
            .preserve_focus_on_press(true)
            .on_drag(move |s: &mut Launcher, d: &mut Drag, tx: &mut Tx| {
                s.displays.picked = index;
                if !d.cancelled() {
                    s.set_slider(slider, (d.x / d.w.max(1.0)).clamp(0.0, 1.0));
                }
                if d.phase == Phase::Up {
                    s.save_displays();
                }
                tx.instant();
            });
    }

    row()
        .key(format!("display-row-{index}"))
        .role("option")
        .label(format!("{owner}{label}"))
        .w_full()
        .h((crate::ROW_HEIGHT * scale).round())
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
        .on_press_tx(move |s: &mut Launcher, _| s.displays.picked = index)
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            s.displays.picked = index;
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(render_tile_glyph(
            glyph,
            (22.0 * scale).round(),
            6.0,
            tile_bg,
            tile_fg,
        ))
        .child(
            el().w((150.0 * scale).round()).child(
                text(label)
                    .font(TextStyle::new(14.0 * scale, 500.0))
                    .color(p.text)
                    .truncate(),
            ),
        )
        .child(track.child(bar))
        .child(
            row().w((58.0 * scale).round()).justify_end().child(
                text(at.map_or_else(|| "…".to_owned(), |at| setting.format(at)))
                    .font(TextStyle::new(13.0 * scale, 500.0))
                    .color(p.text_muted),
            ),
        )
}

/// Renders the `LauncherMode::Displays` screen.
pub(crate) fn render_displays_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let model = &s.displays.model;
    let all = sliders(model);
    let picked_index = s.displays.picked.min(all.len().saturating_sub(1));

    let query = text_input(
        &s.displays.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("displays-query")
    .label("Value for the selected slider")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("← → to adjust, or type a value…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.displays.query)
    .on_input_key(handle_displays_key)
    .on_submit(|s: &mut Launcher, _| s.apply_typed_display_value());

    let mut header = row()
        .key("displays-header")
        .h((56.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "displays-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_displays_mode(Some(tx)),
        ))
        .child(query);
    if has_more_settings(model) {
        header = header.child(render_settings_toggle(model, scale, p));
    }

    let body = if model.list.is_empty() {
        let message = if model.listed {
            "No display found"
        } else {
            "Looking for displays…"
        };
        el().key("displays-empty")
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
            .key("displays-results")
            .role("listbox")
            .label("Display settings")
            .w_full()
            .px(8.0);
        let slider_row = |list: El, wanted: &dyn Fn(Slider) -> bool| {
            all.iter()
                .enumerate()
                .filter(|(_, slider)| wanted(**slider))
                .fold(list, |list, (i, slider)| {
                    list.child(render_slider_row(
                        s,
                        i,
                        *slider,
                        i == picked_index,
                        scale,
                        p,
                    ))
                })
        };
        list = slider_row(list, &|slider| slider == Slider::All);
        for (i, d) in model.list.iter().enumerate() {
            list = list.child(render_display_header(d, scale, p));
            list = slider_row(
                list,
                &|slider| matches!(slider, Slider::One(of, _) if of == i),
            );
        }
        col()
            .key("displays-scroll")
            // Keeps the name of the display above the selected slider in view.
            .scroll_margin(crate::ROW_HEIGHT * scale)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let context = s.displays.flash.clone().unwrap_or_else(|| {
        let software = match picked(s) {
            Some(Slider::One(i, setting)) => model
                .list
                .get(i)
                .is_some_and(|d| d.route(setting) != Route::Own),
            _ => false,
        };
        match (software, model.list.len()) {
            (true, _) => "Software setting · lasts while Launch is running".to_owned(),
            (false, 1) => "1 display".to_owned(),
            (false, n) => format!("{n} displays"),
        }
    });
    let footer = crate::render_action_bar(
        context,
        "Set Value",
        |s, _| s.apply_typed_display_value(),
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

/// Headless scene: Displays with made-up monitors.
pub(crate) fn load_displays_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_displays_mode(None);
}
