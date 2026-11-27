mod answer_card;
mod settings;
mod theme;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::ZonedDateTime;
use launch_core::{
    Action, AnswerCard, DataDir, IconRef, ItemId, ItemKind, SearchItem, ThemePreset, UserPrefs,
    load_prefs, save_prefs,
};
use launch_search::{AppCatalog, SearchOutput, apps, evaluate_answer_at};
use nucleo_matcher::{Config, Matcher};
use rune::tok::{self, type_};
use rune::{
    Align, AnyWindowSpec, App, AppHandle, AppSpec, Color, Cx, DisplayTarget, El, Family,
    GpuMemoryPolicy, GrowthSpec, Image, ImageCache, Key, KeyEvent, Latest, OverlayPlacement,
    RunOptions, ScreenEdge, ScrollSpec, SurfaceFit, TextEdit, TextStyle, Tray, TrayEvent, TrayIcon,
    TrayItem, TraySpec, Tx, Waker, WindowOptions, WindowSpec, col, el, row, spacer, text,
    text_input,
};

use settings::{SettingsState, settings_view};
use theme::{Palette, blueprint_backdrop, palette, swatch_colors};

pub(crate) const LAUNCHER_WIDTH: f32 = 640.0;
pub(crate) const LAUNCHER_HEIGHT: f32 = 440.0;
pub(crate) const SETTINGS_WIDTH: f32 = 560.0;
pub(crate) const SETTINGS_HEIGHT: f32 = 430.0;
const ICON_LRU_CAP: usize = 128;
const ROW_HEIGHT: f32 = 38.0;

struct IconLru {
    cap: usize,
    order: VecDeque<PathBuf>,
    entries: HashMap<PathBuf, Image>,
}

impl IconLru {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    fn get_or_load(&mut self, cache: &ImageCache, path: &Path) -> Image {
        if let Some(img) = self.entries.get(path) {
            let img = img.clone();
            if let Some(pos) = self.order.iter().position(|p| p == path)
                && let Some(key) = self.order.remove(pos)
            {
                self.order.push_back(key);
            }
            return img;
        }
        let key = path.to_path_buf();
        let img = cache.app_icon_scaled(path, 22.0, 2.0);
        if self.order.len() >= self.cap
            && let Some(evicted) = self.order.pop_front()
        {
            self.entries.remove(&evicted);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, img.clone());
        img
    }
}

pub struct Launcher {
    query: TextEdit,
    items: Arc<Vec<SearchItem>>,
    app_count: usize,
    filtered: Vec<usize>,
    answer: Option<AnswerCard>,
    filter_version: u64,
    picked: usize,
    me: AppHandle<Launcher>,
    settings: AppHandle<SettingsState>,
    icon_cache: Option<ImageCache>,
    icon_lru: RefCell<IconLru>,
    search: Latest<SearchOutput>,
    use_latest: bool,
    fixed_now: Option<ZonedDateTime>,
    theme: ThemePreset,
    data_dir: PathBuf,
    persist_prefs: bool,
}

fn builtin_theme_items() -> Vec<SearchItem> {
    ThemePreset::ALL
        .into_iter()
        .map(|preset| SearchItem {
            id: ItemId(format!("theme:{}", preset.id())),
            kind: ItemKind::App,
            title: format!("Theme: {}", preset.label()),
            subtitle: format!("{} · Apply theme", preset.summary()),
            icon: IconRef::Symbol("T"),
            keywords: vec![
                "theme".to_owned(),
                preset.id().to_owned(),
                "appearance".to_owned(),
                "blueprint".to_owned(),
            ],
            actions: vec![Action::SetTheme(preset)],
        })
        .collect()
}

fn merge_items(apps: Vec<SearchItem>) -> (usize, Arc<Vec<SearchItem>>) {
    let app_count = apps.len();
    let mut combined = apps;
    combined.extend(builtin_theme_items());
    (app_count, Arc::new(combined))
}

impl Launcher {
    fn new(
        items: Vec<SearchItem>,
        me: AppHandle<Launcher>,
        settings: AppHandle<SettingsState>,
        theme: ThemePreset,
        data_dir: PathBuf,
        persist_prefs: bool,
    ) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        let (app_count, items) = merge_items(items);
        Self {
            query,
            items,
            app_count,
            filtered: (0..app_count).collect(),
            answer: None,
            filter_version: 1,
            picked: 0,
            me,
            settings,
            icon_cache: None,
            icon_lru: RefCell::new(IconLru::new(ICON_LRU_CAP)),
            search: Latest::default(),
            use_latest: false,
            fixed_now: None,
            theme,
            data_dir,
            persist_prefs,
        }
    }

    pub(crate) fn set_theme_from_settings(&mut self, preset: ThemePreset, tx: &mut Tx) {
        self.theme = preset;
        tx.color_motion(tok::motion::CALM);
    }

    fn apply_theme(&mut self, preset: ThemePreset, tx: &mut Tx) {
        self.theme = preset;
        tx.color_motion(tok::motion::CALM);
        if self.persist_prefs {
            let _ = save_prefs(&self.data_dir, &UserPrefs { theme: preset });
        }
        self.settings.update(move |st, st_tx| {
            st.theme = preset;
            st_tx.color_motion(tok::motion::CALM);
        });
    }

    fn cycle_theme(&mut self, tx: &mut Tx) {
        self.apply_theme(self.theme.next(), tx);
    }

    fn setup(&mut self, waker: Waker) {
        self.icon_cache = Some(ImageCache::new(waker.clone()));
        self.search.set_waker(waker);
        self.use_latest = !rune::is_headless();
    }

    fn current_now(&self) -> ZonedDateTime {
        self.fixed_now.clone().unwrap_or_else(ZonedDateTime::now)
    }

    fn icon_for(&self, item: &SearchItem) -> Option<Image> {
        let IconRef::AppBundle(path) = &item.icon else {
            return None;
        };
        let cache = self.icon_cache.as_ref()?;
        Some(self.icon_lru.borrow_mut().get_or_load(cache, path))
    }

    fn recompute_filter_sync(&mut self) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let now = self.current_now();
        self.answer = evaluate_answer_at(&self.query.text, &now);
        self.filtered = if self.query.text.trim().is_empty() {
            (0..self.app_count).collect()
        } else {
            apps::filter_items(&mut matcher, &self.items, &self.query.text)
        };
        self.filter_version = self.filter_version.wrapping_add(1);
        self.picked = 0;
    }

    fn request_filter(&mut self) {
        let q = self.query.text.clone();
        if !self.use_latest || q.trim().is_empty() {
            self.search.cancel();
            self.recompute_filter_sync();
            return;
        }
        let items = Arc::clone(&self.items);
        let now = self.current_now();
        self.search.request(q, move |query| {
            let mut matcher = Matcher::new(Config::DEFAULT);
            let answer = evaluate_answer_at(&query, &now);
            let indices = apps::filter_items(&mut matcher, &items, &query);
            SearchOutput {
                query,
                answer,
                indices,
            }
        });
    }

    fn apply_items(&mut self, items: Vec<SearchItem>) {
        let (app_count, combined) = merge_items(items);
        self.app_count = app_count;
        self.items = combined;
        self.recompute_filter_sync();
    }

    fn answer_slots(&self) -> usize {
        usize::from(self.answer.is_some())
    }

    fn total_slots(&self) -> usize {
        self.answer_slots() + self.filtered.len()
    }

    fn picked_app_item(&self) -> Option<&SearchItem> {
        let app_pos = self.picked.checked_sub(self.answer_slots())?;
        self.filtered
            .get(app_pos)
            .and_then(|&idx| self.items.get(idx))
    }

    fn current_scroll_key(&self) -> Option<String> {
        if self.answer.is_some() && self.picked == 0 {
            return None;
        }
        self.picked_app_item().map(|item| item.id.0.clone())
    }
}

fn scene_fixed_now() -> ZonedDateTime {
    jiff::civil::date(2026, 11, 27)
        .at(14, 30, 0, 0)
        .in_tz("Australia/Adelaide")
        .unwrap_or_else(|_| ZonedDateTime::now())
}

fn launcher_placement() -> OverlayPlacement {
    OverlayPlacement::Edge {
        edge: ScreenEdge::Top,
        margin: 140.0,
        align: Align::Center,
        inset: 0.0,
    }
}

fn toggle_launcher(s: &mut Launcher) {
    if s.me.is_visible() {
        s.me.hide();
    } else {
        s.query.clear();
        s.query.focused = true;
        s.search.cancel();
        s.recompute_filter_sync();
        s.me.place(DisplayTarget::UnderPointer, launcher_placement());
        s.me.open();
    }
}

fn reset_and_close(s: &mut Launcher, tx: &mut Tx) {
    s.query.clear();
    s.recompute_filter_sync();
    tx.close_window();
}

fn copy_answer(s: &mut Launcher, tx: &mut Tx, alt: bool) -> bool {
    let Some(card) = s.answer.as_ref() else {
        return false;
    };
    let text = if alt {
        card.alt_copy_value.as_deref().unwrap_or(&card.copy_value)
    } else {
        &card.copy_value
    };
    tx.copy(text);
    reset_and_close(s, tx);
    true
}

fn execute_picked(s: &mut Launcher, tx: &mut Tx, alt: bool) {
    if s.answer.is_some() && s.picked == 0 {
        copy_answer(s, tx, alt);
        return;
    }
    let Some(item) = s.picked_app_item().cloned() else {
        return;
    };
    match item.actions.first() {
        Some(Action::OpenPath(path)) => {
            let _ = tx.open_path(path);
            reset_and_close(s, tx);
        }
        Some(Action::SetTheme(preset)) => {
            s.apply_theme(*preset, tx);
            s.query.clear();
            s.recompute_filter_sync();
        }
        Some(Action::OpenSettings) => {
            s.settings.open();
            s.settings.focus();
        }
        Some(Action::CopyText(value)) => {
            tx.copy(value);
            reset_and_close(s, tx);
        }
        _ => {
            reset_and_close(s, tx);
        }
    }
}

fn move_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.total_slots();
    if n == 0 {
        return;
    }
    s.picked = ((s.picked as isize + delta).rem_euclid(n as isize)) as usize;
    if let Some(key) = s.current_scroll_key() {
        tx.scroll_into_view(key);
    }
}

fn is_ctrl_char(ev: &KeyEvent, ch: char, ctrl_byte: &str) -> bool {
    ev.mods.ctrl
        && !ev.mods.cmd
        && !ev.mods.alt
        && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()) || t == ctrl_byte)
}

fn is_cmd_shift_char(ev: &KeyEvent, ch: char) -> bool {
    ev.mods.shift
        && (ev.is_command(ch)
            || (ev.mods.cmd
                && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()))))
}

fn item_icon(
    icon: Option<Image>,
    item: &SearchItem,
    on: bool,
    system_dark: bool,
    p: &Palette,
) -> El {
    if let Some(Action::SetTheme(preset)) = item.actions.first() {
        let (sw_bg, sw_acc) = swatch_colors(*preset, system_dark);
        return el()
            .size(22.0, 22.0)
            .radius(5.0)
            .fill(sw_bg)
            .border(1.0, if on { p.accent } else { p.border_strong })
            .center()
            .child(el().size(9.0, 9.0).radius(2.0).fill(sw_acc));
    }
    if let Some(img) = icon.as_ref().filter(|i| i.size().is_some()) {
        return el()
            .size(22.0, 22.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit);
    }
    let initial = item
        .title
        .chars()
        .next()
        .unwrap_or('•')
        .to_uppercase()
        .to_string();
    let bg = if on { p.accent_fill } else { p.surface_alt };
    let border = if on { p.accent_border } else { p.border };
    let fg = if on { p.accent_text } else { p.text_muted };
    el().size(22.0, 22.0)
        .radius(5.0)
        .fill(bg)
        .border(1.0, border)
        .center()
        .child(text(initial).font(type_::LABEL).color(fg))
}

fn launcher_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let system_dark = cx.system_dark();
    let p = palette(s.theme, system_dark);
    let mono_sm = TextStyle::new(10.5, 600.0).family(Family::SystemMono);
    let mono_hint = TextStyle::new(11.0, 500.0).family(Family::SystemMono);

    let field = text_input(&s.query, TextStyle::new(16.0, 400.0).lh(24.0))
        .key("query")
        .label("Search apps, math, or dates")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder(
            "Search apps, math, dates, or theme (e.g. next week, vellum)…",
            p.text_muted,
        )
        .on_edit(|s: &mut Launcher| &mut s.query)
        .on_input_change(|s: &mut Launcher, _| s.request_filter())
        .on_input_key(|s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Down || is_ctrl_char(ev, 'n', "\u{000e}") {
                move_selection(s, 1, tx);
                return true;
            }
            if ev.key == Key::Up || is_ctrl_char(ev, 'p', "\u{0010}") {
                move_selection(s, -1, tx);
                return true;
            }
            if is_cmd_shift_char(ev, 't') {
                s.cycle_theme(tx);
                return true;
            }
            if ev.key == Key::Enter && ev.mods.shift && s.answer.is_some() && s.picked == 0 {
                return copy_answer(s, tx, true);
            }
            if ev.is_command('c') && ev.mods.shift && s.answer.is_some() {
                return copy_answer(s, tx, true);
            }
            if ev.is_command('c')
                && !ev.mods.shift
                && s.query.selected().is_empty()
                && s.answer.is_some()
                && s.picked == 0
            {
                return copy_answer(s, tx, false);
            }
            if ev.key == Key::Escape {
                tx.close_window();
                return true;
            }
            if ev.is_command(',') {
                s.settings.open();
                s.settings.focus();
                return true;
            }
            false
        })
        .on_submit(|s: &mut Launcher, tx| execute_picked(s, tx, false));

    let header = row()
        .key("header")
        .h(52.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(
            text(">")
                .font(TextStyle::new(17.0, 700.0).family(Family::SystemMono))
                .color(p.accent),
        )
        .child(field)
        .child(
            el().key("theme-pill")
                .role("button")
                .label("Cycle theme")
                .px(7.0)
                .py(3.0)
                .radius(4.0)
                .fill(p.badge_bg)
                .border(1.0, p.border)
                .hover(p.hover)
                .on_press_tx(|s: &mut Launcher, tx| s.cycle_theme(tx))
                .child(
                    text(format!("[{}]", p.preset.tag()))
                        .font(mono_sm)
                        .color(p.badge_fg),
                ),
        );

    let answer_slot = s.answer_slots();
    let active_theme = s.theme;
    let app_list = if !s.filtered.is_empty() {
        Some(
            col()
                .key("results-scroll")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .grow(1.0)
                .min_h(0.0)
                .child(
                    col()
                        .key("results")
                        .role("listbox")
                        .label("Search results")
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            s.filtered.len(),
                            ROW_HEIGHT,
                            |s: &Launcher, i| Cow::Borrowed(s.items[s.filtered[i]].id.0.as_str()),
                            move |s: &Launcher, i| {
                                let item_idx = s.filtered[i];
                                let item = &s.items[item_idx];
                                let item_id = item.id.0.clone();
                                let on = (i + answer_slot) == s.picked;
                                let icon = s.icon_for(item);
                                let fg = p.text;
                                let sub_fg = if on { p.accent_text } else { p.text_muted };
                                let is_active_theme = matches!(
                                    item.actions.first(),
                                    Some(Action::SetTheme(preset)) if *preset == active_theme
                                );
                                let subtitle = if is_active_theme {
                                    format!("{} [ACTIVE]", item.subtitle)
                                } else {
                                    item.subtitle.clone()
                                };
                                row()
                                    .key(item.id.0.as_str())
                                    .role("option")
                                    .label(item.title.clone())
                                    .h(ROW_HEIGHT)
                                    .px(10.0)
                                    .gap(8.0)
                                    .radius(6.0)
                                    .center_y()
                                    .fill(if on {
                                        p.accent_fill
                                    } else {
                                        Color::TRANSPARENT
                                    })
                                    .border(
                                        1.0,
                                        if on {
                                            p.accent_border
                                        } else {
                                            Color::TRANSPARENT
                                        },
                                    )
                                    .hover(if on { p.accent_fill } else { p.hover })
                                    .on_press_tx(move |s: &mut Launcher, tx| {
                                        if let Some(pos) = s
                                            .filtered
                                            .iter()
                                            .position(|&idx| s.items[idx].id.0 == item_id)
                                        {
                                            s.picked = pos + s.answer_slots();
                                            execute_picked(s, tx, false);
                                        }
                                    })
                                    .child(
                                        el().w(10.0).center().child(
                                            text(if on { ">" } else { " " })
                                                .font(mono_sm)
                                                .color(p.accent),
                                        ),
                                    )
                                    .child(item_icon(icon, item, on, system_dark, &p))
                                    .child(
                                        text(item.title.clone())
                                            .font(TextStyle::new(
                                                14.0,
                                                if on { 600.0 } else { 400.0 },
                                            ))
                                            .color(fg),
                                    )
                                    .child(spacer())
                                    .child(
                                        text(subtitle).font(type_::LABEL).color(sub_fg).truncate(),
                                    )
                            },
                        )
                        .virtual_rows_version(s.filter_version),
                ),
        )
    } else if s.answer.is_none() {
        Some(
            el().key("empty").grow(1.0).center().child(
                text(format!("No results for \"{}\"", s.query.text))
                    .font(type_::BODY)
                    .color(p.text_muted),
            ),
        )
    } else {
        None
    };

    let mut body = col()
        .key("body")
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .py(8.0)
        .gap(8.0);
    if let Some(card) = &s.answer {
        body = body.child(answer_card::render_answer_card(
            card,
            s.picked == 0,
            &p,
            |s: &mut Launcher, tx| {
                copy_answer(s, tx, false);
            },
        ));
    }
    if let Some(list) = app_list {
        body = body.child(list);
    } else {
        body = body.child(spacer());
    }

    let status_left = match (&s.answer, s.filtered.len()) {
        (Some(card), 0) => format!("[{}] ready", card.badge),
        (Some(_), n) => format!("1 answer · {n} matches"),
        (None, n) if s.query.text.trim().is_empty() => format!("{n} / {} apps", s.app_count),
        (None, 1) => "1 match".to_owned(),
        (None, n) => format!("{n} matches"),
    };

    let primary_hint = if s.answer.is_some() && s.picked == 0 {
        if s.answer
            .as_ref()
            .and_then(|c| c.alt_copy_value.as_ref())
            .is_some()
        {
            "↵ Copy · ⇧↵ Alt · ⌘⇧T Theme · ⌘, Settings"
        } else {
            "↵ Copy · ⌘⇧T Theme · ⌘, Settings · Esc Hide"
        }
    } else {
        "↵ Run · ⌘⇧T Theme · ⌘, Settings · Esc Hide"
    };

    let footer = row()
        .key("footer")
        .h(34.0)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .child(text(status_left).font(mono_hint).color(p.text_muted))
        .child(spacer())
        .child(text(primary_hint).font(mono_hint).color(p.text_muted));

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border_strong)
        .child(blueprint_backdrop(LAUNCHER_WIDTH, LAUNCHER_HEIGHT, &p))
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(footer)
}

fn tray_icon() -> TrayIcon {
    const SIZE: u32 = 44;
    let center = (SIZE as f32 - 1.0) * 0.5;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring = (1.5 - (dist - 12.5).abs()).clamp(0.0, 1.0);
            let dot = (4.0 - dist).clamp(0.0, 1.0);
            let alpha = (ring.max(dot) * 255.0).round() as u8;
            let idx = ((y * SIZE + x) * 4) as usize;
            pixels[idx..idx + 4].copy_from_slice(&[240, 240, 240, alpha]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels).template(true)
}

fn set_scene_query(s: &mut Launcher, text: &str, pin_clock: bool) {
    s.fixed_now = pin_clock.then(scene_fixed_now);
    s.query = TextEdit::new(text);
    s.query.focused = true;
    s.recompute_filter_sync();
}

fn main() {
    let headless = rune::is_headless();
    let data_dir = DataDir::resolve();
    let initial_prefs = if headless {
        UserPrefs::default()
    } else {
        load_prefs(&data_dir)
    };
    let initial_theme = initial_prefs.theme;
    let persist_prefs = !headless;

    let catalog = AppCatalog::discover();
    let app_count = catalog.items.len();
    let discovery_ms = catalog.discovery_ms;
    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    let tray_holder = Arc::clone(&tray_slot);

    rune::run_windows_with(RunOptions { accessory: true }, move |_displays| {
        let root_items = catalog.items;

        let settings_spec = AppSpec::new(
            "Launch Settings",
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            || unreachable!(),
            settings_view,
        );
        let settings_app = App::new(settings_spec)
            .windowless()
            .keep_running()
            .release_gpu_when_closed()
            .gpu_memory_policy(GpuMemoryPolicy::MemoryUsage);

        let launcher_spec = AppSpec::<Launcher> {
            setup: Some(Launcher::setup),
            poll: Some(|s, _, tx| {
                let Some(out) = s.search.take() else {
                    return false;
                };
                if out.query != s.query.text {
                    return false;
                }
                s.answer = out.answer;
                s.filtered = out.indices;
                s.filter_version = s.filter_version.wrapping_add(1);
                s.picked = 0;
                tx.instant();
                true
            }),
            scenes: &[
                ("root", |s| {
                    s.theme = ThemePreset::Blueprint;
                    s.fixed_now = None;
                    s.query.clear();
                    s.recompute_filter_sync();
                }),
                ("query", |s| {
                    let seeded = apps::seeded_query_apps(&s.items[..s.app_count]);
                    s.apply_items(seeded);
                    set_scene_query(s, "saf", false);
                }),
                ("calc", |s| {
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("unit", |s| {
                    set_scene_query(s, "10 km in miles", false);
                }),
                ("calendar", |s| {
                    set_scene_query(s, "next week", true);
                }),
                ("calendar-month", |s| {
                    set_scene_query(s, "december 2026", true);
                }),
                ("countdown", |s| {
                    set_scene_query(s, "days until dec 25", true);
                }),
                ("vellum", |s| {
                    s.theme = ThemePreset::Vellum;
                    set_scene_query(s, "next week", true);
                }),
                ("graphite", |s| {
                    s.theme = ThemePreset::Graphite;
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("theme-search", |s| {
                    s.theme = ThemePreset::Blueprint;
                    set_scene_query(s, "theme", false);
                }),
                ("stress", |s| {
                    s.fixed_now = None;
                    s.query.clear();
                    s.query.focused = true;
                    s.apply_items(apps::stress_apps(10_000));
                }),
            ],
            ..AppSpec::new(
                "Launch",
                (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
                || unreachable!(),
                launcher_view,
            )
        };

        let launcher_app = App::new(launcher_spec)
            .windowless()
            .keep_running()
            .gpu_memory_policy(GpuMemoryPolicy::MemoryUsage);

        let launcher_handle = launcher_app.handle();
        let settings_handle = settings_app.handle();
        let l_for_s = launcher_handle.clone();
        let s_for_l = settings_handle.clone();
        let l_for_l = launcher_handle.clone();
        let s_dir = data_dir.clone();
        let l_dir = data_dir;

        let settings_app = settings_app.init(move || SettingsState {
            app_count,
            discovery_ms,
            launcher: l_for_s,
            launcher_placement: launcher_placement(),
            theme: initial_theme,
            data_dir: s_dir,
            persist_prefs,
        });

        let launcher_app = launcher_app
            .init(move || {
                Launcher::new(
                    root_items,
                    l_for_l,
                    s_for_l,
                    initial_theme,
                    l_dir,
                    persist_prefs,
                )
            })
            .global_shortcut("alt+space", |s, _| toggle_launcher(s))
            .on_focus(|_, focused, tx| {
                if !focused {
                    tx.close_window();
                }
            });

        let launcher_opts = if cfg!(target_os = "macos") {
            WindowOptions::launcher_panel()
                .macos(|m| m.corner_radius(12.0).accepts_first_mouse(true))
        } else {
            WindowOptions {
                visible: false,
                borderless: true,
                transparent: true,
                resizable: false,
                min_size: Some((360.0, 140.0)),
                ..Default::default()
            }
            .into()
        };

        if !rune::is_headless() {
            let l_tray = launcher_handle.clone();
            let c_tray = launcher_handle.clone();
            let s_tray = settings_handle.clone();
            let q_tray = launcher_handle.clone();
            let spec = TraySpec::new("dev.launch.app", "Launch", tray_icon())
                .tooltip("Launch — Option+Space")
                .menu(vec![
                    TrayItem::action("open", "Open Launch (⌥Space)"),
                    TrayItem::action("cycle_theme", "Cycle Theme"),
                    TrayItem::action("settings", "Settings…"),
                    TrayItem::Separator,
                    TrayItem::action("quit", "Quit Launch"),
                ]);
            match Tray::new(spec, move |event| match event {
                TrayEvent::Activate { .. } => {
                    if l_tray.is_visible() {
                        l_tray.hide();
                    } else {
                        l_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        l_tray.open();
                    }
                }
                TrayEvent::Menu(id) => match id.as_str() {
                    "open" => {
                        l_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        l_tray.open();
                    }
                    "cycle_theme" => {
                        c_tray.update(|s, tx| s.cycle_theme(tx));
                    }
                    "settings" => {
                        s_tray.open();
                        s_tray.focus();
                    }
                    "quit" => q_tray.quit(),
                    _ => {}
                },
                _ => {}
            }) {
                Ok(tray) => {
                    if let Ok(mut guard) = tray_holder.lock() {
                        *guard = Some(tray);
                    }
                }
                Err(err) => eprintln!("launch: tray unavailable: {err}"),
            }
        }

        let windows: Vec<AnyWindowSpec> = vec![
            WindowSpec::from_app("launcher", launcher_app)
                .configured_options(launcher_opts)
                .into(),
            WindowSpec::from_app("settings", settings_app).into(),
        ];
        windows
    });

    if let Ok(mut guard) = tray_slot.lock() {
        drop(guard.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::ItemKind;
    use rune::accesskit::Role;
    use rune::{Env, Mods, Runtime, Shell};
    use std::time::Instant;

    fn test_launcher(items: Vec<SearchItem>, query_text: &str) -> Launcher {
        let l_app = App::new(AppSpec::<Launcher>::new(
            "Launch",
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            || unreachable!(),
            launcher_view,
        ));
        let s_app = App::new(AppSpec::<SettingsState>::new(
            "Launch Settings",
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            || unreachable!(),
            settings_view,
        ));
        let mut state = Launcher::new(
            items,
            l_app.handle(),
            s_app.handle(),
            ThemePreset::Blueprint,
            PathBuf::new(),
            false,
        );
        state.fixed_now = Some(scene_fixed_now());
        state.query = TextEdit::new(query_text);
        state.query.focused = true;
        state.recompute_filter_sync();
        state
    }

    #[test]
    fn filter_ranks_safari_first() {
        let items = apps::seeded_query_apps(&[]);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let matches = apps::filter_items(&mut matcher, &items, "saf");
        assert!(!matches.is_empty(), "expected at least one match for 'saf'");
        assert_eq!(items[matches[0]].title, "Safari");
    }

    #[test]
    fn calc_card_renders_and_copies_on_enter() {
        let state = test_launcher(apps::sample_apps(), "(12*7)+15%");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        let tree = rt.accessibility_tree();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.role() == Role::ListBoxOption && n.label() == Some("MATH: 96.6")
            }),
            "expected calculator AnswerCard option in accessibility tree"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(board.text().as_deref().map(String::as_str), Some("96.6"));
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn calendar_card_exposes_a11y_and_navigates_to_apps() {
        let mut items = apps::sample_apps();
        items.push(SearchItem {
            id: launch_core::ItemId("custom:next".to_owned()),
            kind: ItemKind::App,
            title: "Next Week Notes".to_owned(),
            subtitle: "/Applications/Next Week Notes.app".to_owned(),
            icon: IconRef::Symbol("N"),
            keywords: vec![],
            actions: vec![Action::OpenPath(PathBuf::from(
                "/Applications/Next Week Notes.app",
            ))],
        });

        let state = test_launcher(items, "next week");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        let tree = rt.accessibility_tree();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.role() == Role::ListBoxOption
                    && n.label() == Some("WEEK: Nov 30, 2026 – Dec 6, 2026")
            }),
            "expected WEEK AnswerCard in accessibility tree"
        );
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.picked, 1);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.picked, 0);

        // Shift+Enter copies alternate ISO start date when present.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some("2026-11-30")
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn stress_10k_filter_and_frame_budget() {
        let items = apps::stress_apps(10_000);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let started = Instant::now();
        let matches = apps::filter_items(&mut matcher, &items, "app 999");
        let filter_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "stress 10k filter('app 999') = {:.3} ms ({} hits)",
            filter_ms,
            matches.len()
        );
        assert!(
            filter_ms < 10.0,
            "10k filter took {filter_ms:.3} ms (>= 10 ms)"
        );
        assert!(!matches.is_empty());

        let state = test_launcher(items, "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        let frame_start = Instant::now();
        rt.frame(0.0);
        let first_frame_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        let second_start = Instant::now();
        rt.frame(0.016);
        let second_frame_ms = second_start.elapsed().as_secs_f64() * 1000.0;
        let element_count = rt.elements().len();
        println!(
            "stress 10k frame0={first_frame_ms:.3}ms frame1={second_frame_ms:.3}ms mounted_elements={element_count}"
        );
        assert!(
            element_count < 200,
            "expected virtual_rows to mount only visible rows, got {element_count} elements"
        );
    }

    #[test]
    fn keyboard_navigation_wraps_and_escapes() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.picked, 1);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.048);
        assert_eq!(rt.state.picked, apps::sample_apps().len() - 1);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn theme_command_switches_theme_and_cycles_with_shortcut() {
        let state = test_launcher(apps::sample_apps(), "vellum");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);

        assert_eq!(rt.state.theme, ThemePreset::Blueprint);
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Theme: Vellum"),
            "expected 'vellum' query to select Theme: Vellum"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.theme, ThemePreset::Vellum);
        assert_eq!(rt.shell_request, None);
        assert!(rt.state.query.text.is_empty());

        // Cmd+Shift+T cycles Vellum -> System -> Graphite -> Paper -> Blueprint
        rt.key(KeyEvent {
            key: Key::Command('t'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.032);
        assert_eq!(rt.state.theme, ThemePreset::System);

        // Verify clicking a theme preset button in Settings updates Settings + persists to temp dir.
        let temp_dir =
            std::env::temp_dir().join(format!("launch-app-theme-{}", std::process::id()));
        let l_app = App::new(AppSpec::<Launcher>::new(
            "Launch",
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            || unreachable!(),
            launcher_view,
        ));
        let settings_state = SettingsState {
            app_count: 6,
            discovery_ms: 0.4,
            launcher: l_app.handle(),
            launcher_placement: launcher_placement(),
            theme: ThemePreset::Blueprint,
            data_dir: temp_dir.clone(),
            persist_prefs: true,
        };
        let mut s_rt = Runtime::new(
            settings_state,
            settings_view,
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            Env::new(true, 2.0),
        );
        s_rt.frame(0.0);
        let s_tree = s_rt.accessibility_tree();
        assert!(
            s_tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Button && n.label() == Some("Paper")),
            "expected Paper theme button in Settings accessibility tree"
        );
        assert!(
            s_rt.accessibility_action("paper", rune::accesskit::Action::Click, None),
            "expected Paper theme button accessibility click to fire"
        );
        s_rt.frame(0.016);
        assert_eq!(s_rt.state.theme, ThemePreset::Paper);
        assert_eq!(load_prefs(&temp_dir).theme, ThemePreset::Paper);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
