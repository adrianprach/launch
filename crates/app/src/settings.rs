use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use launch_clipboard::{ClipboardStore, now_unix_secs};
use launch_core::{DataDir, ThemeRef, ThemeSource, UserPrefs, save_prefs};
use launch_snippets::{
    ExpansionStatus, SnippetStore, has_input_monitoring_access, has_post_event_access,
    request_input_monitoring_access, request_post_event_access,
};
use rune::tok;
use rune::{
    Align, AppHandle, Color, Cx, DisplayTarget, El, OverlayPlacement, ScrollSpec, Shortcut, Side,
    TextEdit, TextStyle, Tx, col, el, row, spacer, text, text_input,
};

use crate::Launcher;
use crate::shortcut_ui::{
    AppShortcutSlot, ShortcutRecorderModel, ShortcutRegistry, render_shortcut_recorder,
};
use crate::theme::{
    MONO_FAMILY, Palette, ThemeCache, ThemeEntry, ghostty_detected_theme, list_available_themes,
};

const RETENTION_OPTIONS: &[(u32, &str)] = &[
    (1, "1 day"),
    (7, "7 days"),
    (30, "30 days"),
    (90, "90 days"),
    (0, "Unlimited"),
];

const MAX_ITEMS_OPTIONS: &[(usize, &str)] = &[
    (50, "50 items"),
    (100, "100 items"),
    (250, "250 items"),
    (500, "500 items"),
];

const ACCENT_SLOT_LABELS: [(u8, &str); 6] = [
    (1, "Red"),
    (2, "Green"),
    (3, "Yellow"),
    (4, "Blue"),
    (5, "Magenta"),
    (6, "Cyan"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    General,
    Themes,
    Clipboard,
    Snippets,
    Commands,
    Advanced,
    About,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 7] = [
        SettingsSection::General,
        SettingsSection::Themes,
        SettingsSection::Clipboard,
        SettingsSection::Snippets,
        SettingsSection::Commands,
        SettingsSection::Advanced,
        SettingsSection::About,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            SettingsSection::General => "settings-nav-general",
            SettingsSection::Themes => "settings-nav-themes",
            SettingsSection::Clipboard => "settings-nav-clipboard",
            SettingsSection::Snippets => "settings-nav-snippets",
            SettingsSection::Commands => "settings-nav-commands",
            SettingsSection::Advanced => "settings-nav-advanced",
            SettingsSection::About => "settings-nav-about",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Themes => "Themes",
            SettingsSection::Clipboard => "Clipboard History",
            SettingsSection::Snippets => "Snippets",
            SettingsSection::Commands => "Commands",
            SettingsSection::Advanced => "Advanced",
            SettingsSection::About => "About",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            SettingsSection::General => "Startup, global launcher hotkey, and window behavior.",
            SettingsSection::Themes => {
                "Ghostty-compatible color themes, system appearance, and accent."
            }
            SettingsSection::Clipboard => "Local clipboard capture, retention limits, and storage.",
            SettingsSection::Snippets => "Text expansion, keyword triggers, and shortcut bindings.",
            SettingsSection::Commands => "Application search scope, command aliases, and hotkeys.",
            SettingsSection::Advanced => {
                "Search tuning, formatting preferences, and data management."
            }
            SettingsSection::About => {
                "Version details, local-only privacy guarantees, and theme credits."
            }
        }
    }

    pub const fn tile_index(self) -> usize {
        match self {
            SettingsSection::General => 0,
            SettingsSection::Themes => 2,
            SettingsSection::Clipboard => 1,
            SettingsSection::Snippets => 4,
            SettingsSection::Commands => 3,
            SettingsSection::Advanced => 5,
            SettingsSection::About => 0,
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            SettingsSection::General => "⚙",
            SettingsSection::Themes => "T",
            SettingsSection::Clipboard => "C",
            SettingsSection::Snippets => "S",
            SettingsSection::Commands => "⌘",
            SettingsSection::Advanced => "≡",
            SettingsSection::About => "i",
        }
    }

    const fn keywords(self) -> &'static [&'static str] {
        match self {
            SettingsSection::General => &[
                "general",
                "startup",
                "hotkey",
                "shortcut",
                "login",
                "menu bar",
                "text size",
                "window",
                "position",
                "vim",
                "navigation",
            ],
            SettingsSection::Themes => &[
                "themes",
                "theme",
                "appearance",
                "dark",
                "light",
                "ghostty",
                "accent",
                "color",
                "colour",
                "tokyo night",
                "adventure",
                "graphite",
            ],
            SettingsSection::Clipboard => &[
                "clipboard",
                "history",
                "copy",
                "paste",
                "retention",
                "maximum",
                "items",
                "pinned",
                "concealed",
                "clear",
            ],
            SettingsSection::Snippets => &[
                "snippets",
                "snippet",
                "expansion",
                "keyword",
                "delimiter",
                "input monitoring",
                "shortcut",
            ],
            SettingsSection::Commands => &[
                "commands",
                "command",
                "alias",
                "aliases",
                "application",
                "scope",
                "hotkey",
                "paths",
            ],
            SettingsSection::Advanced => &[
                "advanced",
                "search",
                "sensitivity",
                "suggestions",
                "answer cards",
                "week",
                "time format",
                "decimal",
                "import",
                "export",
                "reset",
            ],
            SettingsSection::About => &[
                "about", "version", "privacy", "local", "license", "licenses", "credits", "quit",
            ],
        }
    }

    fn matches_query(self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        if self.title().to_ascii_lowercase().contains(&q) {
            return true;
        }
        self.keywords().iter().any(|kw| kw.contains(&q))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsDropdown {
    ThemeDark,
    ThemeLight,
    Retention,
    MaxItems,
}

pub struct SettingsUiState {
    pub section: SettingsSection,
    pub sidebar_query: TextEdit,
    pub open_dropdown: Option<SettingsDropdown>,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            section: SettingsSection::default(),
            sidebar_query: TextEdit::new(""),
            open_dropdown: None,
        }
    }
}

pub struct SettingsState {
    pub app_count: usize,
    pub discovery_ms: f64,
    pub launcher: AppHandle<Launcher>,
    pub launcher_placement: OverlayPlacement,
    pub prefs: UserPrefs,
    pub data_dir: std::path::PathBuf,
    pub persist_prefs: bool,
    pub(crate) theme_cache: RefCell<ThemeCache>,
    pub ui: SettingsUiState,
    pub clipboard_store: Arc<Mutex<ClipboardStore>>,
    pub clipboard_revision: Arc<AtomicU64>,
    pub snippet_store: Arc<Mutex<SnippetStore>>,
    pub shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
    pub expansion_status: ExpansionStatus,
    pub post_access_granted: bool,
    pub input_access_granted: bool,
    pub launcher_recorder: ShortcutRecorderModel,
    pub clipboard_recorder: ShortcutRecorderModel,
    pub snippets_recorder: ShortcutRecorderModel,
}

fn persist_settings_prefs(st: &SettingsState) {
    if st.persist_prefs {
        let _ = save_prefs(&st.data_dir, &st.prefs);
    }
}

fn sync_prefs_and_launcher(st: &mut SettingsState, tx: &mut Tx) {
    persist_settings_prefs(st);
    tx.color_motion(tok::motion::CALM);
    let prefs_copy = st.prefs.clone();
    st.launcher.update(move |launcher, l_tx| {
        launcher.apply_prefs_from_settings(prefs_copy, l_tx);
    });
}

fn update_clipboard_store_config(st: &mut SettingsState, tx: &mut Tx) {
    {
        let mut store = st.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = store.config().clone();
        cfg.enabled = st.prefs.clipboard_enabled;
        cfg.max_items = st.prefs.clipboard_max_items;
        cfg.retention_days = st.prefs.clipboard_retention_days;
        store.update_config(cfg, now_unix_secs());
    }
    st.clipboard_revision.fetch_add(1, Ordering::AcqRel);
    sync_prefs_and_launcher(st, tx);
    st.launcher.update(|launcher, _| {
        launcher.sync_clipboard_view();
    });
}

fn check_app_shortcut_collision(
    st: &SettingsState,
    slot: AppShortcutSlot,
    next: &Shortcut,
) -> Result<(), String> {
    let next_canon = next.to_string();
    let caps = next.keycaps().join("");
    if slot != AppShortcutSlot::Launcher && st.prefs.launcher_shortcut == next_canon {
        return Err(format!("{caps} is already used by Open Launcher."));
    }
    if slot != AppShortcutSlot::Clipboard && st.prefs.clipboard_shortcut == next_canon {
        return Err(format!("{caps} is already used by Clipboard History."));
    }
    if slot != AppShortcutSlot::Snippets && st.prefs.snippets_shortcut == next_canon {
        return Err(format!("{caps} is already used by Snippets."));
    }
    let store = st.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(conflict) = store
        .items()
        .iter()
        .find(|s| s.shortcut.as_deref() == Some(next_canon.as_str()))
    {
        return Err(format!(
            "{caps} is already used by snippet \"{}\".",
            conflict.title
        ));
    }
    Ok(())
}

fn handle_app_shortcut_change(
    st: &mut SettingsState,
    slot: AppShortcutSlot,
    next: Option<&Shortcut>,
    tx: &mut Tx,
) -> Result<(), String> {
    if let Some(sc) = next {
        check_app_shortcut_collision(st, slot, sc)?;
    }
    {
        let mut reg = st
            .shortcut_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.rebind_app_slot(&st.launcher, slot, next)?;
    }

    let canon = next.map(ToString::to_string).unwrap_or_default();
    match slot {
        AppShortcutSlot::Launcher => st.prefs.launcher_shortcut = canon,
        AppShortcutSlot::Clipboard => st.prefs.clipboard_shortcut = canon,
        AppShortcutSlot::Snippets => st.prefs.snippets_shortcut = canon,
    }
    sync_prefs_and_launcher(st, tx);
    Ok(())
}

fn section_label(title: &'static str, p: &Palette) -> El {
    text(title)
        .font(TextStyle::new(12.0, 500.0))
        .color(p.text_muted)
        .px(2.0)
}

fn settings_card(key: &'static str, rows: Vec<El>, p: &Palette) -> El {
    let mut card = col()
        .key(key)
        .w_full()
        .radius(10.0)
        .fill(p.surface)
        .border(1.0, p.border);
    for (idx, row_el) in rows.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(el().h(1.0).w_full().fill(p.separator));
        }
        card = card.child(row_el);
    }
    card
}

fn setting_row(
    label: impl Into<String>,
    hint: Option<String>,
    control: El,
    enabled: bool,
    p: &Palette,
) -> El {
    setting_row_styled_hint(label, hint, false, control, enabled, p)
}

fn setting_row_styled_hint(
    label: impl Into<String>,
    hint: Option<String>,
    mono_hint: bool,
    control: El,
    enabled: bool,
    p: &Palette,
) -> El {
    let mut left = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(label.into())
            .font(TextStyle::new(13.5, 500.0))
            .color(p.text),
    );
    if let Some(hint_text) = hint {
        let mut style = TextStyle::new(11.5, 400.0);
        if mono_hint {
            style = style.family(MONO_FAMILY);
        }
        left = left.child(text(hint_text).font(style).color(p.text_faint).wrap());
    }

    let r = row()
        .w_full()
        .min_h(44.0)
        .px(16.0)
        .py(10.0)
        .gap(16.0)
        .center_y()
        .child(left)
        .child(control);
    if enabled { r } else { r.dim(0.45) }
}

fn toggle_switch(
    key: &'static str,
    a11y_label: &'static str,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    let knob = el()
        .w(14.0)
        .h(14.0)
        .radius(7.0)
        .fill(if on { p.accent_text } else { p.text });

    let mut sw = row()
        .key(key)
        .role("switch")
        .label(a11y_label)
        .checked(on)
        .focusable(enabled)
        .disabled(!enabled)
        .w(32.0)
        .h(18.0)
        .px(2.0)
        .center_y()
        .radius(9.0)
        .fill(if on { p.accent } else { p.badge_bg })
        .border(1.0, if on { p.accent } else { p.border });

    sw = if on {
        sw.child(spacer()).child(knob)
    } else {
        sw.child(knob).child(spacer())
    };

    if enabled {
        sw.on_press_tx(on_press)
    } else {
        sw
    }
}

fn segmented_control(
    key_prefix: &'static str,
    options: &[&'static str],
    active_idx: usize,
    enabled: bool,
    p: &Palette,
    on_select: impl Fn(&mut SettingsState, usize, &mut Tx) + 'static,
) -> El {
    let callback = std::rc::Rc::new(on_select);
    let mut bar = row()
        .key(key_prefix)
        .h(28.0)
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border);

    for (idx, &opt) in options.iter().enumerate() {
        let active = idx == active_idx;
        let mut seg = row()
            .key(format!("{key_prefix}-{idx}"))
            .role("button")
            .label(opt)
            .focusable(enabled)
            .disabled(!enabled)
            .h(22.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(if active { p.hover } else { Color::TRANSPARENT })
            .child(
                text(opt)
                    .font(TextStyle::new(12.0, if active { 600.0 } else { 400.0 }))
                    .color(if active { p.text } else { p.text_muted }),
            );
        if enabled {
            let cb = std::rc::Rc::clone(&callback);
            seg = seg
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.ui.open_dropdown = None;
                    cb(st, idx, tx);
                });
        }
        bar = bar.child(seg);
    }

    bar
}

fn dropdown_trigger(
    key: &'static str,
    a11y_label: &'static str,
    value_text: String,
    is_open: bool,
    dropdown_id: Option<SettingsDropdown>,
    enabled: bool,
    p: &Palette,
) -> El {
    let mut btn = row()
        .key(key)
        .role("button")
        .label(format!("{a11y_label}: {value_text}"))
        .focusable(enabled)
        .disabled(!enabled)
        .h(28.0)
        .min_w(130.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, if is_open { p.accent } else { p.border })
        .child(
            text(value_text)
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text)
                .grow(1.0),
        )
        .child(
            text("▾")
                .font(TextStyle::new(11.0, 500.0))
                .color(p.text_muted),
        );

    if enabled && let Some(id) = dropdown_id {
        btn = btn.hover(p.hover).on_press(move |st: &mut SettingsState| {
            st.ui.open_dropdown = if st.ui.open_dropdown == Some(id) {
                None
            } else {
                Some(id)
            };
        });
    }
    btn
}

fn dropdown_popover(
    menu_key: &'static str,
    trigger_key: &'static str,
    menu_label: &'static str,
    options: Vec<(String, bool)>,
    p: &Palette,
    on_select: impl Fn(&mut SettingsState, usize, &mut Tx) + 'static,
) -> El {
    let callback = std::rc::Rc::new(on_select);
    let mut list = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(2.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });

    for (idx, (label, selected)) in options.into_iter().enumerate() {
        let cb = std::rc::Rc::clone(&callback);
        let check = if selected { "✓" } else { "" };
        list = list.child(
            row()
                .key(format!("{menu_key}-opt-{idx}"))
                .role("button")
                .label(label.clone())
                .focusable(true)
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.ui.open_dropdown = None;
                    cb(st, idx, tx);
                })
                .child(
                    text(check)
                        .w(12.0)
                        .font(TextStyle::new(11.5, 600.0))
                        .color(p.accent),
                )
                .child(
                    text(label)
                        .font(TextStyle::new(12.5, if selected { 500.0 } else { 400.0 }))
                        .color(p.text),
                ),
        );
    }

    col()
        .key(menu_key)
        .role("menu")
        .label(menu_label)
        .min_w(168.0)
        .max_h(240.0)
        .padding(4.0)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(
            8.0,
            20.0,
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.32,
            },
        )
        .anchored_fit(trigger_key, Side::Bottom, Align::End, 4.0)
        .modal_tx(true, |st: &mut SettingsState, _| {
            st.ui.open_dropdown = None;
        })
        .child(list)
}

fn secondary_button(
    key: &'static str,
    label: &'static str,
    destructive: bool,
    enabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(enabled)
        .disabled(!enabled)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            text(label)
                .font(TextStyle::new(12.5, 500.0))
                .color(if destructive { p.danger } else { p.text }),
        );

    if enabled {
        btn = btn.hover(p.hover).on_press_tx(on_press);
    } else {
        btn = btn.dim(0.45);
    }
    btn
}

fn status_pill(label: &'static str, color: Color, p: &Palette) -> El {
    row()
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(5.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(el().w(6.0).h(6.0).radius(3.0).fill(color))
        .child(text(label).font(TextStyle::new(11.5, 500.0)).color(color))
}

fn format_retention_label(days: u32) -> String {
    for &(value, label) in RETENTION_OPTIONS {
        if value == days {
            return label.to_owned();
        }
    }
    if days == 1 {
        "1 day".to_owned()
    } else {
        format!("{days} days")
    }
}

fn format_max_items_label(max_items: usize) -> String {
    for &(value, label) in MAX_ITEMS_OPTIONS {
        if value == max_items {
            return label.to_owned();
        }
    }
    format!("{max_items} items")
}

fn accent_swatch_color(slot: u8, p: &Palette) -> Color {
    match slot {
        1 => p.danger,
        2 => p.success,
        3 => p.warning,
        4 => p.tiles[0],
        5 => p.tiles[2],
        6 => p.tiles[5],
        _ => p.accent,
    }
}

fn theme_card(entry: &ThemeEntry, preview: Palette, active: bool, p: &Palette) -> El {
    let theme_id = entry.id.clone();
    let mode_label = if preview.dark { "Dark" } else { "Light" };

    let preview_box = col()
        .w_full()
        .h(58.0)
        .padding(7.0)
        .gap(5.0)
        .radius(6.0)
        .fill(preview.bg)
        .border(1.0, preview.border)
        .child(
            row()
                .w_full()
                .h(14.0)
                .px(5.0)
                .gap(4.0)
                .center_y()
                .radius(4.0)
                .fill(preview.surface)
                .child(el().w(18.0).h(5.0).radius(2.5).fill(preview.accent))
                .child(el().w(34.0).h(4.0).radius(2.0).fill(preview.text_faint)),
        )
        .child(
            row()
                .w_full()
                .h(12.0)
                .px(4.0)
                .gap(4.0)
                .center_y()
                .radius(3.0)
                .fill(preview.hover)
                .child(el().w(6.0).h(6.0).radius(2.0).fill(preview.tiles[0]))
                .child(el().w(46.0).h(4.0).radius(2.0).fill(preview.text)),
        )
        .child(
            row()
                .w_full()
                .h(10.0)
                .px(4.0)
                .gap(4.0)
                .center_y()
                .child(el().w(6.0).h(6.0).radius(2.0).fill(preview.tiles[1]))
                .child(el().w(36.0).h(4.0).radius(2.0).fill(preview.text_faint)),
        );

    let mut meta_row = row()
        .w_full()
        .center_y()
        .child(
            text(mode_label)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.text_faint),
        )
        .child(spacer());

    if active {
        meta_row = meta_row.child(
            el().px(6.0).py(1.5).radius(4.0).fill(p.accent).child(
                text("Active")
                    .font(TextStyle::new(10.0, 600.0))
                    .color(p.accent_text),
            ),
        );
    }

    col()
        .key(format!("theme-{}", entry.id.to_ascii_lowercase()))
        .role("button")
        .label(entry.label.clone())
        .focusable(true)
        .w(136.0)
        .padding(10.0)
        .gap(8.0)
        .radius(8.0)
        .fill(if active { p.hover } else { p.bg })
        .border(
            if active { 1.5 } else { 1.0 },
            if active { p.accent } else { p.border },
        )
        .hover(p.hover)
        .on_press_tx(move |st: &mut SettingsState, tx| {
            st.prefs.theme = ThemeRef::new(theme_id.clone());
            st.prefs.theme_source = ThemeSource::Launch;
            st.prefs.match_system_appearance = false;
            st.ui.open_dropdown = None;
            sync_prefs_and_launcher(st, tx);
        })
        .child(preview_box)
        .child(
            col()
                .w_full()
                .gap(3.0)
                .child(
                    text(entry.label.clone())
                        .font(TextStyle::new(12.5, 600.0))
                        .color(p.text),
                )
                .child(meta_row),
        )
}

fn render_sidebar(s: &SettingsState, p: &Palette) -> El {
    let query = s.ui.sidebar_query.text.as_str();
    let search_box = row()
        .key("settings-search-box")
        .w_full()
        .h(32.0)
        .px(10.0)
        .mb(8.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            text_input(&s.ui.sidebar_query, TextStyle::new(12.5, 400.0))
                .key("settings-search")
                .label("Search settings")
                .single_line()
                .w_full()
                .color(p.text)
                .placeholder("Search settings…", p.text_faint)
                .on_edit(|st: &mut SettingsState| &mut st.ui.sidebar_query)
                .on_input_change(|st: &mut SettingsState, _| {
                    st.ui.open_dropdown = None;
                }),
        );

    let mut nav = col()
        .key("settings-sidebar")
        .w(210.0)
        .h_full()
        .fill(p.surface)
        .px(10.0)
        .py(14.0)
        .gap(4.0)
        .child(search_box);

    let mut matched = 0usize;
    for section in SettingsSection::ALL {
        if !section.matches_query(query) {
            continue;
        }
        matched += 1;
        let selected = s.ui.section == section;
        nav = nav.child(
            row()
                .key(section.key())
                .role("button")
                .label(section.title())
                .focusable(true)
                .w_full()
                .h(34.0)
                .px(8.0)
                .gap(10.0)
                .radius(7.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press(move |st: &mut SettingsState| {
                    st.ui.section = section;
                    st.ui.open_dropdown = None;
                })
                .child(
                    el().w(20.0)
                        .h(20.0)
                        .radius(5.0)
                        .fill(p.tile(section.tile_index()))
                        .center()
                        .child(
                            text(section.glyph())
                                .font(TextStyle::new(11.0, 600.0))
                                .color(p.accent_text),
                        ),
                )
                .child(
                    text(section.title())
                        .font(TextStyle::new(13.0, if selected { 600.0 } else { 400.0 }))
                        .color(p.text),
                ),
        );
    }

    if matched == 0 {
        nav = nav.child(
            text("No matching settings")
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_faint)
                .px(8.0)
                .py(6.0),
        );
    }

    nav
}

fn render_header(section: SettingsSection, right_control: Option<El>, p: &Palette) -> El {
    let left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(section.title())
                .key("settings-section-title")
                .role("heading")
                .font(TextStyle::new(20.0, 600.0))
                .color(p.text),
        )
        .child(
            text(section.description())
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text_muted),
        );

    let mut header = row().w_full().center_y().gap(16.0).child(left);
    if let Some(ctrl) = right_control {
        header = header.child(ctrl);
    }
    header
}

fn render_general_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let startup_card = settings_card(
        "general-startup-card",
        vec![
            setting_row(
                "Launch hotkey",
                Some("Global shortcut to toggle Launch anywhere".to_owned()),
                render_shortcut_recorder(
                    "shortcut-launcher",
                    "Launch hotkey",
                    &s.launcher_recorder,
                    180.0,
                    p,
                    |st: &mut SettingsState| &mut st.launcher_recorder,
                    |st: &mut SettingsState, next, tx| {
                        handle_app_shortcut_change(st, AppShortcutSlot::Launcher, next, tx)
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Launch at login",
                Some("Available in a future update".to_owned()),
                toggle_switch(
                    "toggle-launch-at-login",
                    "Launch at login",
                    false,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Show in menu bar",
                Some("Hide menu bar icon; open via hotkey or ⌘,".to_owned()),
                toggle_switch(
                    "toggle-show-menu-bar",
                    "Show in menu bar",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    let behavior_card = settings_card(
        "general-behavior-card",
        vec![
            setting_row(
                "Text size",
                Some("Adjust typography and row density".to_owned()),
                segmented_control(
                    "seg-text-size",
                    &["Default", "Large"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Window mode",
                Some("Compact shows only the search bar until you type".to_owned()),
                segmented_control(
                    "seg-window-mode",
                    &["Default", "Compact"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Window position",
                Some("Choose where the launcher panel opens".to_owned()),
                segmented_control(
                    "seg-window-position",
                    &["Cursor", "Center", "Top"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Pop to root search after",
                Some("Return to root search when reopening after inactivity".to_owned()),
                dropdown_trigger(
                    "dropdown-pop-to-root",
                    "Pop to root search after",
                    "Never".to_owned(),
                    false,
                    None,
                    false,
                    p,
                ),
                false,
                p,
            ),
            setting_row(
                "Navigation keys",
                Some("Optionally enable ⌃J / ⌃K / ⌃N / ⌃P navigation".to_owned()),
                segmented_control(
                    "seg-nav-keys",
                    &["Arrows", "+ Vim"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    let utility_row = row().w_full().center_y().gap(8.0).child(secondary_button(
        "open-launcher",
        "Open Launcher",
        false,
        true,
        p,
        |st, _| {
            st.launcher
                .place(DisplayTarget::UnderPointer, st.launcher_placement);
            st.launcher.open();
        },
    ));

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Startup & Shortcut", p))
            .child(startup_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Appearance & Behavior", p))
            .child(behavior_card),
        utility_row,
    ]
}

fn render_themes_section(
    s: &SettingsState,
    available_themes: &[ThemeEntry],
    system_dark: bool,
    p: &Palette,
) -> Vec<El> {
    let source_idx = if s.prefs.theme_source == ThemeSource::Ghostty {
        1
    } else {
        0
    };
    let source_hint = if s.prefs.theme_source == ThemeSource::Ghostty {
        match ghostty_detected_theme(system_dark) {
            Some(name) => format!("Detected: {name}"),
            None => "No ~/.config/ghostty/config theme set".to_owned(),
        }
    } else {
        "Use Launch's bundled and custom Ghostty-format themes".to_owned()
    };

    let active_slot = s.prefs.accent_slot.clamp(1, 6);
    let mut swatches = row().key("accent-swatches").gap(6.0).center_y();
    for (slot, name) in ACCENT_SLOT_LABELS {
        let is_selected = slot == active_slot;
        let color = accent_swatch_color(slot, p);
        swatches = swatches.child(
            el().key(format!("accent-slot-{slot}"))
                .role("button")
                .label(format!("Accent {name}"))
                .focusable(true)
                .w(24.0)
                .h(24.0)
                .radius(12.0)
                .center()
                .border(
                    if is_selected { 1.5 } else { 0.0 },
                    if is_selected {
                        p.text
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.prefs.accent_slot = slot;
                    st.ui.open_dropdown = None;
                    sync_prefs_and_launcher(st, tx);
                })
                .child(el().w(18.0).h(18.0).radius(9.0).fill(color)),
        );
    }

    let mut source_rows = vec![
        setting_row(
            "Theme source",
            Some(source_hint),
            segmented_control(
                "seg-theme-source",
                &["Launch", "Ghostty"],
                source_idx,
                true,
                p,
                |st, idx, tx| {
                    st.prefs.theme_source = if idx == 1 {
                        ThemeSource::Ghostty
                    } else {
                        ThemeSource::Launch
                    };
                    sync_prefs_and_launcher(st, tx);
                },
            ),
            true,
            p,
        ),
        setting_row(
            "Match system appearance",
            Some("Switch automatically between your Dark and Light themes".to_owned()),
            toggle_switch(
                "toggle-match-system",
                "Match system appearance",
                s.prefs.match_system_appearance,
                true,
                p,
                |st, tx| {
                    st.prefs.match_system_appearance = !st.prefs.match_system_appearance;
                    st.ui.open_dropdown = None;
                    sync_prefs_and_launcher(st, tx);
                },
            ),
            true,
            p,
        ),
    ];

    if s.prefs.match_system_appearance {
        source_rows.push(setting_row(
            "Dark appearance theme",
            Some("Used when macOS is in Dark Mode".to_owned()),
            dropdown_trigger(
                "dropdown-theme-dark",
                "Dark appearance theme",
                s.prefs.theme_dark.display_name().to_owned(),
                s.ui.open_dropdown == Some(SettingsDropdown::ThemeDark),
                Some(SettingsDropdown::ThemeDark),
                true,
                p,
            ),
            true,
            p,
        ));
        source_rows.push(setting_row(
            "Light appearance theme",
            Some("Used when macOS is in Light Mode".to_owned()),
            dropdown_trigger(
                "dropdown-theme-light",
                "Light appearance theme",
                s.prefs.theme_light.display_name().to_owned(),
                s.ui.open_dropdown == Some(SettingsDropdown::ThemeLight),
                Some(SettingsDropdown::ThemeLight),
                true,
                p,
            ),
            true,
            p,
        ));
    }

    source_rows.push(setting_row(
        "Accent colour",
        Some("ANSI palette slot used for active highlights and controls".to_owned()),
        swatches,
        true,
        p,
    ));

    let source_card = settings_card("themes-source-card", source_rows, p);

    let resolved_name =
        s.theme_cache
            .borrow_mut()
            .resolved_name(&s.prefs, &s.data_dir, system_dark);
    let mut grid = row().key("theme-picker").w_full().flex_wrap().gap(10.0);
    for entry in available_themes {
        let preview =
            s.theme_cache
                .borrow_mut()
                .preview_palette(&entry.id, &s.data_dir, s.prefs.accent_slot);
        let active = resolved_name.eq_ignore_ascii_case(&entry.id);
        grid = grid.child(theme_card(entry, preview, active, p));
    }

    let library_card = col()
        .key("themes-library-card")
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(10.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Press ⌘⇧T anywhere or search \"theme\" to switch on the fly")
                        .font(TextStyle::new(11.5, 400.0))
                        .color(p.text_faint),
                )
                .child(spacer())
                .child(
                    text(format!("{} available", available_themes.len()))
                        .font(TextStyle::new(11.5, 500.0))
                        .color(p.text_muted),
                ),
        )
        .child(grid);

    let themes_dir_display = s.data_dir.join("themes").display().to_string();
    let folder_card = settings_card(
        "themes-folder-card",
        vec![setting_row_styled_hint(
            "Themes folder",
            Some(themes_dir_display),
            true,
            secondary_button(
                "reveal-themes-folder",
                "Reveal Folder",
                false,
                true,
                p,
                |st, tx| {
                    let dir = st.data_dir.join("themes");
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = tx.reveal_path(dir);
                },
            ),
            true,
            p,
        )],
        p,
    );

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Source & System Appearance", p))
            .child(source_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Theme Library", p))
            .child(library_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Custom Themes", p))
            .child(folder_card),
    ]
}

fn render_clipboard_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let (clip_total, clip_pinned) = {
        let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        (store.items().len(), store.pinned_count())
    };

    let limits_card = settings_card(
        "clipboard-limits-card",
        vec![
            setting_row(
                "Hotkey",
                Some("Global shortcut to open Clipboard History".to_owned()),
                render_shortcut_recorder(
                    "shortcut-clipboard",
                    "Clipboard History hotkey",
                    &s.clipboard_recorder,
                    180.0,
                    p,
                    |st: &mut SettingsState| &mut st.clipboard_recorder,
                    |st: &mut SettingsState, next, tx| {
                        handle_app_shortcut_change(st, AppShortcutSlot::Clipboard, next, tx)
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Keep history for",
                Some("Pinned entries are never expired automatically".to_owned()),
                dropdown_trigger(
                    "dropdown-clip-retention",
                    "Keep history for",
                    format_retention_label(s.prefs.clipboard_retention_days),
                    s.ui.open_dropdown == Some(SettingsDropdown::Retention),
                    Some(SettingsDropdown::Retention),
                    true,
                    p,
                ),
                true,
                p,
            ),
            setting_row(
                "Maximum items",
                Some("Oldest unpinned items are pruned past this limit".to_owned()),
                dropdown_trigger(
                    "dropdown-clip-max-items",
                    "Maximum items",
                    format_max_items_label(s.prefs.clipboard_max_items),
                    s.ui.open_dropdown == Some(SettingsDropdown::MaxItems),
                    Some(SettingsDropdown::MaxItems),
                    true,
                    p,
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let behavior_card = settings_card(
        "clipboard-behavior-card",
        vec![
            setting_row(
                "Primary action",
                Some("Swaps ↵ and ⇧↵ when activating a clipboard item".to_owned()),
                segmented_control(
                    "seg-clip-primary",
                    &["Copy", "Paste"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Move item to top after use",
                Some("Bring recently pasted entries back to the top".to_owned()),
                toggle_switch(
                    "toggle-clip-bump",
                    "Move item to top after use",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Skip concealed & transient items",
                Some("Ignore password managers and temporary pasteboard entries".to_owned()),
                toggle_switch(
                    "toggle-clip-concealed",
                    "Skip concealed & transient items",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    let storage_controls = row()
        .gap(8.0)
        .center_y()
        .child(secondary_button(
            "open-clipboard-btn",
            "Open Clipboard",
            false,
            true,
            p,
            |st, _| {
                st.launcher.update(|launcher, tx| {
                    launcher.enter_clipboard_mode(Some(tx));
                });
                st.launcher
                    .place(DisplayTarget::UnderPointer, st.launcher_placement);
                st.launcher.open();
            },
        ))
        .child(secondary_button(
            "reveal-clipboard-folder",
            "Reveal Folder",
            false,
            true,
            p,
            |_, tx| {
                let _ = tx.reveal_path(DataDir::resolve_clipboard());
            },
        ))
        .child(secondary_button(
            "clear-clipboard-btn",
            "Clear Unpinned",
            true,
            true,
            p,
            |st, _| {
                let removed = {
                    let mut store = st.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
                    store.clear_unpinned()
                };
                if removed > 0 {
                    st.clipboard_revision.fetch_add(1, Ordering::AcqRel);
                    st.launcher.update(|launcher, _| {
                        launcher.sync_clipboard_view();
                    });
                }
            },
        ));

    let storage_card = settings_card(
        "clipboard-storage-card",
        vec![setting_row(
            "Local history",
            Some(format!("{clip_total} saved · {clip_pinned} pinned")),
            storage_controls,
            true,
            p,
        )],
        p,
    );

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Capture & Limits", p))
            .child(limits_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Behavior", p))
            .child(behavior_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Storage & Actions", p))
            .child(storage_card),
    ]
}

fn render_snippets_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let (snip_total, snip_kw, snip_sc) = {
        let store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        (
            store.items().len(),
            store.keyword_count(),
            store.shortcut_count(),
        )
    };

    let (status_label, status_color) = match s.expansion_status {
        ExpansionStatus::Active => ("Active", p.success),
        ExpansionStatus::Paused => ("Paused", p.text_muted),
        ExpansionStatus::IdleNoKeywords => ("Idle", p.text_muted),
        ExpansionStatus::NeedsInputMonitoring => ("Needs Input Monitoring", p.warning),
    };

    let access_needed = !s.post_access_granted
        || (snip_kw > 0 && !s.input_access_granted)
        || s.expansion_status == ExpansionStatus::NeedsInputMonitoring;

    let mut status_controls = row()
        .gap(8.0)
        .center_y()
        .child(status_pill(status_label, status_color, p))
        .child(secondary_button(
            "open-snippets-btn",
            "Open Snippets",
            false,
            true,
            p,
            |st, _| {
                st.launcher.update(|launcher, tx| {
                    launcher.enter_snippets_mode(Some(tx));
                });
                st.launcher
                    .place(DisplayTarget::UnderPointer, st.launcher_placement);
                st.launcher.open();
            },
        ));

    if access_needed {
        status_controls = status_controls.child(secondary_button(
            "grant-snippet-access",
            "Grant Access",
            false,
            true,
            p,
            |st, _| {
                let input_ok = request_input_monitoring_access() || has_input_monitoring_access();
                let post_ok = request_post_event_access() || has_post_event_access();
                st.input_access_granted = input_ok;
                st.post_access_granted = post_ok;
                st.launcher.update(|launcher, _| {
                    launcher.sync_keyword_expander();
                });
            },
        ));
    }

    let main_card = settings_card(
        "snippets-main-card",
        vec![
            setting_row(
                "Hotkey",
                Some("Global shortcut to open Snippets".to_owned()),
                render_shortcut_recorder(
                    "shortcut-snippets",
                    "Snippets hotkey",
                    &s.snippets_recorder,
                    180.0,
                    p,
                    |st: &mut SettingsState| &mut st.snippets_recorder,
                    |st: &mut SettingsState, next, tx| {
                        handle_app_shortcut_change(st, AppShortcutSlot::Snippets, next, tx)
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Keyword expansion",
                Some("Automatically expand typed snippet keywords in any app".to_owned()),
                toggle_switch(
                    "toggle-snippet-expansion",
                    "Keyword expansion",
                    s.prefs.snippets_expansion_enabled,
                    true,
                    p,
                    |st, _| {
                        st.prefs.snippets_expansion_enabled = !st.prefs.snippets_expansion_enabled;
                        let enabled = st.prefs.snippets_expansion_enabled;
                        persist_settings_prefs(st);
                        st.launcher.update(move |launcher, _| {
                            launcher.set_snippets_expansion_enabled(enabled);
                        });
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Expansion status",
                Some(format!(
                    "{snip_total} snippets · {snip_kw} keywords · {snip_sc} shortcuts"
                )),
                status_controls,
                true,
                p,
            ),
        ],
        p,
    );

    let behavior_card = settings_card(
        "snippets-behavior-card",
        vec![
            setting_row(
                "Expand when",
                Some("Trigger expansion immediately or after whitespace/punctuation".to_owned()),
                segmented_control(
                    "seg-snip-trigger",
                    &["As typed", "After delimiter"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Restore clipboard after expanding",
                Some(
                    "Put your previous clipboard contents back after pasting a snippet".to_owned(),
                ),
                toggle_switch(
                    "toggle-snip-restore-clip",
                    "Restore clipboard after expanding",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Expansion & Shortcut", p))
            .child(main_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Behavior", p))
            .child(behavior_card),
    ]
}

fn render_commands_section(p: &Palette) -> Vec<El> {
    let scope_card = settings_card(
        "commands-scope-card",
        vec![setting_row_styled_hint(
            "Application search scope",
            Some("/Applications · /System/Applications · ~/Applications".to_owned()),
            true,
            secondary_button(
                "commands-scope-edit",
                "Manage Paths…",
                false,
                false,
                p,
                |_, _| {},
            ),
            false,
            p,
        )],
        p,
    );

    let aliases_card = settings_card(
        "commands-aliases-card",
        vec![
            setting_row(
                "Enable or disable commands",
                Some("Toggle built-in commands individually from root search".to_owned()),
                toggle_switch(
                    "toggle-cmd-builtin",
                    "Enable built-in commands",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Command aliases",
                Some("Exact alias matches rank first in launcher results".to_owned()),
                secondary_button("cmd-alias-btn", "Add Alias…", false, false, p, |_, _| {}),
                false,
                p,
            ),
            setting_row(
                "Hotkey per command",
                Some("Bind a direct global hotkey to any built-in command".to_owned()),
                secondary_button(
                    "cmd-hotkey-btn",
                    "Record Hotkey…",
                    false,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Application Catalog", p))
            .child(scope_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Command Aliases & Hotkeys", p))
            .child(aliases_card),
    ]
}

fn render_advanced_section(p: &Palette) -> Vec<El> {
    let search_card = settings_card(
        "advanced-search-card",
        vec![
            setting_row(
                "Search sensitivity",
                Some("Controls fuzzy matching strictness across apps and commands".to_owned()),
                segmented_control(
                    "seg-search-sensitivity",
                    &["Low", "Medium", "High"],
                    1,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Suggestions on empty search",
                Some("Show frequently used apps and commands before you type".to_owned()),
                toggle_switch(
                    "toggle-suggestions",
                    "Suggestions on empty search",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Answer cards",
                Some("Inline calculator, unit conversions, and natural-language dates".to_owned()),
                toggle_switch(
                    "toggle-answer-cards",
                    "Answer cards",
                    true,
                    false,
                    p,
                    |_, _| {},
                ),
                false,
                p,
            ),
        ],
        p,
    );

    let locale_card = settings_card(
        "advanced-locale-card",
        vec![
            setting_row(
                "Week starts on",
                Some("First column used in inline calendar previews".to_owned()),
                segmented_control(
                    "seg-week-start",
                    &["Monday", "Sunday"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Time format",
                Some("Format used by world clock and date answer cards".to_owned()),
                segmented_control(
                    "seg-time-format",
                    &["24-hour", "12-hour"],
                    0,
                    false,
                    p,
                    |_, _, _| {},
                ),
                false,
                p,
            ),
            setting_row(
                "Decimal separator",
                Some("Character accepted and displayed by the calculator".to_owned()),
                segmented_control("seg-decimal-sep", &[".", ","], 0, false, p, |_, _, _| {}),
                false,
                p,
            ),
        ],
        p,
    );

    let data_card = settings_card(
        "advanced-data-card",
        vec![setting_row(
            "Settings & snippets backup",
            Some("Import, export, or reset your local Launch configuration".to_owned()),
            row()
                .gap(8.0)
                .center_y()
                .child(secondary_button(
                    "adv-import-btn",
                    "Import…",
                    false,
                    false,
                    p,
                    |_, _| {},
                ))
                .child(secondary_button(
                    "adv-export-btn",
                    "Export…",
                    false,
                    false,
                    p,
                    |_, _| {},
                ))
                .child(secondary_button(
                    "adv-reset-btn",
                    "Reset…",
                    true,
                    false,
                    p,
                    |_, _| {},
                )),
            false,
            p,
        )],
        p,
    );

    vec![
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Search & Answer Cards", p))
            .child(search_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Calendar & Calculator", p))
            .child(locale_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Import, Export & Reset", p))
            .child(data_card),
    ]
}

fn render_about_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let app_card = row()
        .key("about-app-card")
        .w_full()
        .padding(16.0)
        .gap(14.0)
        .center_y()
        .radius(10.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            el().w(42.0)
                .h(42.0)
                .radius(10.0)
                .fill(p.accent)
                .center()
                .child(
                    text("⌘")
                        .font(TextStyle::new(20.0, 600.0))
                        .color(p.accent_text),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("Launch")
                                .font(TextStyle::new(16.0, 600.0))
                                .color(p.text),
                        )
                        .child(
                            el().px(6.0).py(2.0).radius(5.0).fill(p.badge_bg).child(
                                text("v0.1.0")
                                    .font(TextStyle::new(11.0, 500.0).family(MONO_FAMILY))
                                    .color(p.text_muted),
                            ),
                        ),
                )
                .child(
                    text("Pure-Rust + Rune macOS Launcher")
                        .font(TextStyle::new(12.5, 400.0))
                        .color(p.text_muted),
                ),
        );

    let privacy_card = settings_card(
        "about-privacy-card",
        vec![
            setting_row(
                "Privacy guarantee",
                Some(
                    "100% local · Zero child processes · Zero telemetry · Zero cloud sync"
                        .to_owned(),
                ),
                status_pill("Local Only", p.success, p),
                true,
                p,
            ),
            setting_row(
                "Application catalog",
                Some(format!(
                    "{} apps indexed in {:.2} ms",
                    s.app_count, s.discovery_ms
                )),
                secondary_button(
                    "about-open-launcher",
                    "Open Launcher",
                    false,
                    true,
                    p,
                    |st, _| {
                        st.launcher
                            .place(DisplayTarget::UnderPointer, st.launcher_placement);
                        st.launcher.open();
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let license_tag = |license: &'static str| {
        el().px(7.0).py(2.5).radius(5.0).fill(p.badge_bg).child(
            text(license)
                .font(TextStyle::new(11.0, 500.0).family(MONO_FAMILY))
                .color(p.text_muted),
        )
    };

    let credits_card = settings_card(
        "about-credits-card",
        vec![
            setting_row(
                "Tokyo Night",
                Some("Bundled default dark theme".to_owned()),
                license_tag("MIT"),
                true,
                p,
            ),
            setting_row(
                "Adventure",
                Some("Bundled warm dark terminal theme".to_owned()),
                license_tag("MIT"),
                true,
                p,
            ),
            setting_row(
                "Graphite",
                Some("Bundled neutral dark Launch theme".to_owned()),
                license_tag("MIT"),
                true,
                p,
            ),
            setting_row(
                "Light",
                Some("Bundled daylight theme".to_owned()),
                license_tag("MIT"),
                true,
                p,
            ),
            setting_row(
                "Ghostty theme format",
                Some("Compatible key = value palette parser and lookup".to_owned()),
                license_tag("MIT"),
                true,
                p,
            ),
        ],
        p,
    );

    let footer = row()
        .w_full()
        .center_y()
        .child(spacer())
        .child(secondary_button(
            "quit-app",
            "Quit Launch",
            true,
            true,
            p,
            |_, tx| tx.quit(),
        ));

    vec![
        app_card,
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Privacy & Runtime", p))
            .child(privacy_card),
        col()
            .w_full()
            .gap(8.0)
            .child(section_label("Theme Credits & Licenses", p))
            .child(credits_card),
        footer,
    ]
}

fn render_open_dropdown(
    s: &SettingsState,
    available_themes: &[ThemeEntry],
    p: &Palette,
) -> Option<El> {
    match (s.ui.section, s.ui.open_dropdown) {
        (SettingsSection::Themes, Some(SettingsDropdown::ThemeDark))
            if s.prefs.match_system_appearance =>
        {
            let ids: Vec<String> = available_themes.iter().map(|e| e.id.clone()).collect();
            let options = available_themes
                .iter()
                .map(|e| {
                    (
                        e.label.clone(),
                        s.prefs.theme_dark.as_str().eq_ignore_ascii_case(&e.id),
                    )
                })
                .collect();
            Some(dropdown_popover(
                "menu-theme-dark",
                "dropdown-theme-dark",
                "Dark appearance theme",
                options,
                p,
                move |st, idx, tx| {
                    if let Some(id) = ids.get(idx) {
                        st.prefs.theme_dark = ThemeRef::new(id.clone());
                        st.prefs.theme_source = ThemeSource::Launch;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Themes, Some(SettingsDropdown::ThemeLight))
            if s.prefs.match_system_appearance =>
        {
            let ids: Vec<String> = available_themes.iter().map(|e| e.id.clone()).collect();
            let options = available_themes
                .iter()
                .map(|e| {
                    (
                        e.label.clone(),
                        s.prefs.theme_light.as_str().eq_ignore_ascii_case(&e.id),
                    )
                })
                .collect();
            Some(dropdown_popover(
                "menu-theme-light",
                "dropdown-theme-light",
                "Light appearance theme",
                options,
                p,
                move |st, idx, tx| {
                    if let Some(id) = ids.get(idx) {
                        st.prefs.theme_light = ThemeRef::new(id.clone());
                        st.prefs.theme_source = ThemeSource::Launch;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Clipboard, Some(SettingsDropdown::Retention)) => {
            let options = RETENTION_OPTIONS
                .iter()
                .map(|&(days, label)| (label.to_owned(), s.prefs.clipboard_retention_days == days))
                .collect();
            Some(dropdown_popover(
                "menu-clip-retention",
                "dropdown-clip-retention",
                "Keep history for",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(days, _)) = RETENTION_OPTIONS.get(idx) {
                        st.prefs.clipboard_retention_days = days;
                        update_clipboard_store_config(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Clipboard, Some(SettingsDropdown::MaxItems)) => {
            let options = MAX_ITEMS_OPTIONS
                .iter()
                .map(|&(count, label)| (label.to_owned(), s.prefs.clipboard_max_items == count))
                .collect();
            Some(dropdown_popover(
                "menu-clip-max-items",
                "dropdown-clip-max-items",
                "Maximum items",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(count, _)) = MAX_ITEMS_OPTIONS.get(idx) {
                        st.prefs.clipboard_max_items = count;
                        update_clipboard_store_config(st, tx);
                    }
                },
            ))
        }
        _ => None,
    }
}

pub fn settings_view(s: &SettingsState, cx: &mut Cx<SettingsState>) -> El {
    let system_dark = cx.system_dark();
    let p = s
        .theme_cache
        .borrow_mut()
        .palette(&s.prefs, &s.data_dir, system_dark);

    let available_themes = if s.ui.section == SettingsSection::Themes {
        list_available_themes(&s.data_dir)
    } else {
        Vec::new()
    };

    let header_control = match s.ui.section {
        SettingsSection::Clipboard => Some(toggle_switch(
            "toggle-clipboard-capture",
            "Enable clipboard history",
            s.prefs.clipboard_enabled,
            true,
            &p,
            |st, _| {
                st.prefs.clipboard_enabled = !st.prefs.clipboard_enabled;
                let enabled = st.prefs.clipboard_enabled;
                persist_settings_prefs(st);
                st.launcher.update(move |launcher, _| {
                    launcher.set_clipboard_enabled(enabled);
                });
            },
        )),
        _ => None,
    };

    let section_blocks = match s.ui.section {
        SettingsSection::General => render_general_section(s, &p),
        SettingsSection::Themes => render_themes_section(s, &available_themes, system_dark, &p),
        SettingsSection::Clipboard => render_clipboard_section(s, &p),
        SettingsSection::Snippets => render_snippets_section(s, &p),
        SettingsSection::Commands => render_commands_section(&p),
        SettingsSection::Advanced => render_advanced_section(&p),
        SettingsSection::About => render_about_section(s, &p),
    };

    let mut content = col()
        .key("settings-content")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .px(28.0)
        .py(24.0)
        .gap(18.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(render_header(s.ui.section, header_control, &p));

    for block in section_blocks {
        content = content.child(block);
    }

    let mut root = row()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .child(render_sidebar(s, &p))
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(content);

    if let Some(popover) = render_open_dropdown(s, &available_themes, &p) {
        root = root.child(popover);
    }

    root
}
