mod answer_card;
mod clipboard_view;
mod settings;
mod shortcut_ui;
mod snippets_view;
mod theme;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use jiff::ZonedDateTime;
use launch_clipboard::{
    ClipboardConfig, ClipboardFilter, ClipboardItem, ClipboardKind, ClipboardStore,
    ClipboardWatcher, now_unix_secs, post_cmd_v_delayed, write_gif_to_pasteboard,
};
use launch_core::{
    Action, AnswerCard, AnswerKind, ClipboardOpGuard, DataDir, IconRef, ItemId, ItemKind,
    SearchItem, ThemeRef, UserPrefs, load_prefs, save_prefs,
};
use launch_search::{AppCatalog, SearchOutput, apps, evaluate_answer_at};
use launch_snippets::{
    ExpansionStatus, KeywordExpander, Snippet, SnippetDraft, SnippetFilter, SnippetStore,
    TemplateContext, extract_arguments, has_input_monitoring_access, has_post_event_access,
    parse_tags_csv, paste_rendered_delayed, read_clipboard_text, render_template, sample_snippets,
    write_expanded_to_pasteboard,
};
use nucleo_matcher::{Config, Matcher};
use rune::tok::{self, type_};
use rune::{
    Align, AnyWindowSpec, App, AppHandle, AppSpec, ClipboardContent, ClipboardImage, Color, Cx,
    DisplayTarget, El, GpuMemoryPolicy, GrowthSpec, Image, ImageCache, Key, KeyEvent, Latest,
    OverlayPlacement, RunOptions, ScreenEdge, ScrollSpec, Shortcut, SurfaceFit, TextEdit,
    TextStyle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, Waker, WindowOptions, WindowSpec,
    col, el, row, spacer, text, text_input,
};

use settings::{SettingsState, SettingsUiState, settings_view};
use shortcut_ui::{AppShortcutSlot, ShortcutRecorderModel, ShortcutRegistry, format_shortcut_hint};
use snippets_view::{SnippetArgPrompt, SnippetEditorState, SnippetSubview};
use theme::{Palette, ThemeCache, list_available_themes};

pub(crate) const LAUNCHER_WIDTH: f32 = 750.0;
pub(crate) const LAUNCHER_HEIGHT: f32 = 474.0;
pub(crate) const SETTINGS_WIDTH: f32 = 860.0;
pub(crate) const SETTINGS_HEIGHT: f32 = 680.0;
const ICON_LRU_CAP: usize = 128;
const CLIP_IMAGE_LRU_CAP: usize = 24;
const ROW_HEIGHT: f32 = 40.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LauncherMode {
    #[default]
    Root,
    Clipboard,
    Snippets,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ActionPanelState {
    pub(crate) open: bool,
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
}

impl ActionPanelState {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.query.focused = false;
        self.picked = 0;
    }
}

struct ImageLru<K> {
    cap: usize,
    order: VecDeque<K>,
    entries: HashMap<K, Image>,
}

impl<K: Eq + Hash + Clone> ImageLru<K> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    fn get_or_load(&mut self, key: K, load_fn: impl FnOnce(&K) -> Image) -> Image {
        if let Some(img) = self.entries.get(&key) {
            let img = img.clone();
            if let Some(pos) = self.order.iter().position(|k| k == &key)
                && let Some(moved) = self.order.remove(pos)
            {
                self.order.push_back(moved);
            }
            return img;
        }
        let img = load_fn(&key);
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
    mode: LauncherMode,
    query: TextEdit,
    root_apps: Vec<SearchItem>,
    items: Arc<Vec<SearchItem>>,
    app_count: usize,
    filtered: Vec<usize>,
    answer: Option<AnswerCard>,
    filter_version: u64,
    picked: usize,
    me: AppHandle<Launcher>,
    settings: AppHandle<SettingsState>,
    icon_cache: Option<ImageCache>,
    icon_lru: RefCell<ImageLru<PathBuf>>,
    clip_image_lru: RefCell<ImageLru<PathBuf>>,
    search: Latest<SearchOutput>,
    use_latest: bool,
    fixed_now: Option<ZonedDateTime>,
    prefs: UserPrefs,
    data_dir: PathBuf,
    persist_prefs: bool,
    pub(crate) theme_cache: RefCell<ThemeCache>,
    last_system_dark: Cell<bool>,
    pub(crate) clipboard_query: TextEdit,
    pub(crate) clipboard_store: Arc<Mutex<ClipboardStore>>,
    pub(crate) clipboard_revision: Arc<AtomicU64>,
    seen_clipboard_revision: u64,
    pub(crate) clipboard_filter: ClipboardFilter,
    pub(crate) clipboard_filter_open: bool,
    pub(crate) clipboard_filtered: Vec<usize>,
    pub(crate) clipboard_filter_version: u64,
    pub(crate) clipboard_picked: usize,
    watcher: ClipboardWatcher,
    watcher_waker: Option<Waker>,
    pub(crate) snippet_query: TextEdit,
    pub(crate) snippet_store: Arc<Mutex<SnippetStore>>,
    pub(crate) snippet_revision: Arc<AtomicU64>,
    seen_snippet_revision: u64,
    pub(crate) snippet_filter: SnippetFilter,
    pub(crate) snippet_filter_open: bool,
    pub(crate) snippet_filtered: Vec<usize>,
    pub(crate) snippet_filter_version: u64,
    pub(crate) snippet_picked: usize,
    pub(crate) snippet_subview: SnippetSubview,
    pub(crate) expansion_status: ExpansionStatus,
    keyword_expander: KeywordExpander,
    shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
    pub(crate) action_panel: ActionPanelState,
}

fn builtin_command_items(data_dir: &Path) -> Vec<SearchItem> {
    let mut items: Vec<SearchItem> = list_available_themes(data_dir)
        .into_iter()
        .map(|entry| {
            let id_lower = entry.id.to_ascii_lowercase();
            let label_lower = entry.label.to_ascii_lowercase();
            let subtitle = if entry.bundled {
                "Bundled".to_owned()
            } else {
                "Custom".to_owned()
            };
            SearchItem {
                id: ItemId(format!("theme:{id_lower}")),
                kind: ItemKind::App,
                title: format!("Theme: {}", entry.label),
                subtitle,
                icon: IconRef::Symbol("T"),
                keywords: vec![
                    "theme".to_owned(),
                    id_lower,
                    label_lower,
                    "appearance".to_owned(),
                ],
                actions: vec![Action::SetTheme(ThemeRef::new(entry.id))],
            }
        })
        .collect();
    items.push(SearchItem {
        id: ItemId("builtin:clipboard".to_owned()),
        kind: ItemKind::Builtin,
        title: "Clipboard History".to_owned(),
        subtitle: "Search copied text, links, images & files".to_owned(),
        icon: IconRef::Symbol("C"),
        keywords: vec![
            "clipboard".to_owned(),
            "history".to_owned(),
            "paste".to_owned(),
            "copy".to_owned(),
        ],
        actions: vec![Action::OpenClipboardHistory],
    });
    items.push(SearchItem {
        id: ItemId("builtin:snippets".to_owned()),
        kind: ItemKind::Builtin,
        title: "Snippets".to_owned(),
        subtitle: "Search, create & expand text snippets".to_owned(),
        icon: IconRef::Symbol("S"),
        keywords: vec![
            "snippets".to_owned(),
            "snippet".to_owned(),
            "expand".to_owned(),
            "template".to_owned(),
        ],
        actions: vec![Action::OpenSnippets],
    });
    items.push(SearchItem {
        id: ItemId("builtin:new-snippet".to_owned()),
        kind: ItemKind::Builtin,
        title: "New Snippet".to_owned(),
        subtitle: "Create a snippet with keyword & shortcut".to_owned(),
        icon: IconRef::Symbol("+"),
        keywords: vec![
            "new snippet".to_owned(),
            "create snippet".to_owned(),
            "add snippet".to_owned(),
        ],
        actions: vec![Action::CreateSnippet],
    });
    items
}

fn snippet_search_items(store: &Arc<Mutex<SnippetStore>>) -> Vec<SearchItem> {
    let guard = store.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .items()
        .iter()
        .map(|s| {
            let mut kws = Vec::new();
            if !s.keyword.is_empty() {
                kws.push(s.keyword.clone());
            }
            kws.extend(s.tags.iter().cloned());

            let subtitle = match (
                (!s.keyword.is_empty()).then_some(s.keyword.as_str()),
                s.shortcut.as_deref().filter(|sc| !sc.is_empty()),
            ) {
                (Some(kw), Some(sc)) => {
                    format!("Snippet · {kw} · {}", format_shortcut_hint(sc))
                }
                (Some(kw), None) => format!("Snippet · {kw}"),
                (None, Some(sc)) => format!("Snippet · {}", format_shortcut_hint(sc)),
                (None, None) => "Snippet".to_owned(),
            };

            SearchItem {
                id: ItemId(format!("snippet:{}", s.id)),
                kind: ItemKind::Snippet,
                title: s.title.clone(),
                subtitle,
                icon: IconRef::Symbol("S"),
                keywords: kws,
                actions: vec![Action::RunSnippet(s.id.clone())],
            }
        })
        .collect()
}

fn merge_items(
    apps: &[SearchItem],
    snippet_store: &Arc<Mutex<SnippetStore>>,
    data_dir: &Path,
) -> (usize, Arc<Vec<SearchItem>>) {
    let app_count = apps.len();
    let mut combined = apps.to_vec();
    combined.extend(builtin_command_items(data_dir));
    combined.extend(snippet_search_items(snippet_store));
    (app_count, Arc::new(combined))
}

impl Launcher {
    #[expect(clippy::too_many_arguments)]
    fn new(
        apps_items: Vec<SearchItem>,
        me: AppHandle<Launcher>,
        settings: AppHandle<SettingsState>,
        prefs: UserPrefs,
        data_dir: PathBuf,
        persist_prefs: bool,
        clipboard_store: Arc<Mutex<ClipboardStore>>,
        clipboard_revision: Arc<AtomicU64>,
        snippet_store: Arc<Mutex<SnippetStore>>,
        snippet_revision: Arc<AtomicU64>,
        shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
        tray_slot: Arc<Mutex<Option<Tray>>>,
    ) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        let (app_count, items) = merge_items(&apps_items, &snippet_store, &data_dir);
        let initial_clip_indices = {
            let store = clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
            (0..store.items().len()).collect()
        };
        let initial_snip_indices = {
            let store = snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            (0..store.items().len()).collect()
        };
        let seen_clip_rev = clipboard_revision.load(Ordering::Acquire);
        let seen_snip_rev = snippet_revision.load(Ordering::Acquire);
        Self {
            mode: LauncherMode::Root,
            query,
            root_apps: apps_items,
            items,
            app_count,
            filtered: (0..app_count).collect(),
            answer: None,
            filter_version: 1,
            picked: 0,
            me,
            settings,
            icon_cache: None,
            icon_lru: RefCell::new(ImageLru::new(ICON_LRU_CAP)),
            clip_image_lru: RefCell::new(ImageLru::new(CLIP_IMAGE_LRU_CAP)),
            search: Latest::default(),
            use_latest: false,
            fixed_now: None,
            prefs,
            data_dir,
            persist_prefs,
            theme_cache: RefCell::new(ThemeCache::default()),
            last_system_dark: Cell::new(true),
            clipboard_query: TextEdit::new(""),
            clipboard_store,
            clipboard_revision,
            seen_clipboard_revision: seen_clip_rev,
            clipboard_filter: ClipboardFilter::All,
            clipboard_filter_open: false,
            clipboard_filtered: initial_clip_indices,
            clipboard_filter_version: 1,
            clipboard_picked: 0,
            watcher: ClipboardWatcher::new(),
            watcher_waker: None,
            snippet_query: TextEdit::new(""),
            snippet_store,
            snippet_revision,
            seen_snippet_revision: seen_snip_rev,
            snippet_filter: SnippetFilter::All,
            snippet_filter_open: false,
            snippet_filtered: initial_snip_indices,
            snippet_filter_version: 1,
            snippet_picked: 0,
            snippet_subview: SnippetSubview::Browse,
            expansion_status: ExpansionStatus::IdleNoKeywords,
            keyword_expander: KeywordExpander::new(),
            shortcut_registry,
            tray_slot,
            action_panel: ActionPanelState::default(),
        }
    }

    pub(crate) fn recheck_theme_on_show(&self) {
        self.theme_cache.borrow_mut().recheck_on_show(
            &self.prefs,
            &self.data_dir,
            self.last_system_dark.get(),
        );
    }

    pub(crate) fn toggle_action_panel(&mut self, tx: &mut Tx) {
        if self.action_panel.open {
            self.close_action_panel(Some(tx));
            return;
        }
        if matches!(self.mode, LauncherMode::Snippets)
            && !matches!(self.snippet_subview, SnippetSubview::Browse)
        {
            return;
        }
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.action_panel.open = true;
        self.action_panel.query.clear();
        self.action_panel.query.focused = true;
        self.action_panel.picked = 0;
        tx.focus_when_shown("action-panel-query", false);
    }

    pub(crate) fn close_action_panel(&mut self, tx: Option<&mut Tx>) {
        let was_open = self.action_panel.open;
        self.action_panel.close();
        if !was_open {
            return;
        }
        self.clear_all_field_focus();
        let focus_key = match self.mode {
            LauncherMode::Root => {
                self.query.focused = true;
                Some("query")
            }
            LauncherMode::Clipboard => {
                self.clipboard_query.focused = true;
                Some("clip-query")
            }
            LauncherMode::Snippets => match self.snippet_subview {
                SnippetSubview::Browse => {
                    self.snippet_query.focused = true;
                    Some("snip-query")
                }
                _ => None,
            },
        };
        if let (Some(tx), Some(key)) = (tx, focus_key) {
            tx.focus_when_shown(key, false);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_action_panel_open(&self) -> bool {
        self.action_panel.open
    }

    #[allow(dead_code)]
    pub(crate) fn apply_prefs_from_settings(&mut self, prefs: UserPrefs, tx: &mut Tx) {
        let clip_enabled_changed = self.prefs.clipboard_enabled != prefs.clipboard_enabled;
        let clip_cfg_changed = clip_enabled_changed
            || self.prefs.clipboard_max_items != prefs.clipboard_max_items
            || self.prefs.clipboard_retention_days != prefs.clipboard_retention_days;
        let snip_exp_changed =
            self.prefs.snippets_expansion_enabled != prefs.snippets_expansion_enabled;
        self.prefs = prefs;
        tx.color_motion(tok::motion::CALM);
        self.refresh_tray_menu();
        if clip_cfg_changed {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut cfg = store.config().clone();
            cfg.enabled = self.prefs.clipboard_enabled;
            cfg.max_items = self.prefs.clipboard_max_items;
            cfg.retention_days = self.prefs.clipboard_retention_days;
            store.update_config(cfg, now_unix_secs());
        }
        if clip_enabled_changed && !rune::is_headless() {
            if self.prefs.clipboard_enabled {
                self.start_watcher_if_ready();
            } else {
                self.watcher.stop();
            }
        }
        if snip_exp_changed {
            self.sync_keyword_expander();
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_theme_from_settings(&mut self, theme: ThemeRef, tx: &mut Tx) {
        self.prefs.theme = theme;
        tx.color_motion(tok::motion::CALM);
    }

    #[allow(dead_code)]
    pub(crate) fn update_prefs_from_settings(&mut self, prefs: UserPrefs) {
        self.prefs = prefs;
        self.refresh_tray_menu();
    }

    #[allow(dead_code)]
    pub(crate) fn set_clipboard_enabled(&mut self, enabled: bool) {
        self.prefs.clipboard_enabled = enabled;
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut cfg = store.config().clone();
            cfg.enabled = enabled;
            store.update_config(cfg, now_unix_secs());
        }
        if !rune::is_headless() {
            if enabled {
                self.start_watcher_if_ready();
            } else {
                self.watcher.stop();
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_snippets_expansion_enabled(&mut self, enabled: bool) {
        self.prefs.snippets_expansion_enabled = enabled;
        self.sync_keyword_expander();
    }

    pub(crate) fn enter_clipboard_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Clipboard;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.clipboard_query.clear();
        self.clipboard_query.focused = true;
        self.clipboard_filter = ClipboardFilter::All;
        self.clipboard_picked = 0;
        self.recompute_clipboard_filter();
        if let Some(tx) = tx {
            tx.focus_when_shown("clip-query", false);
        }
    }

    pub(crate) fn exit_clipboard_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.clipboard_query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn enter_snippets_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Snippets;
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.clear();
        self.snippet_query.focused = true;
        self.snippet_filter = SnippetFilter::All;
        self.snippet_picked = 0;
        self.recompute_snippet_filter();
        if let Some(tx) = tx {
            tx.focus_when_shown("snip-query", false);
        }
    }

    pub(crate) fn exit_snippets_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            tx.focus_when_shown("query", false);
        }
    }

    fn clear_all_field_focus(&mut self) {
        self.query.focused = false;
        self.clipboard_query.focused = false;
        self.snippet_query.focused = false;
        self.action_panel.query.focused = false;
        match &mut self.snippet_subview {
            SnippetSubview::Browse => {}
            SnippetSubview::Edit(ed) => {
                ed.title.focused = false;
                ed.keyword.focused = false;
                ed.tags.focused = false;
                ed.content.focused = false;
            }
            SnippetSubview::PromptArgs(prompt) => {
                for input in &mut prompt.inputs {
                    input.focused = false;
                }
            }
        }
    }

    pub(crate) fn open_new_snippet_editor(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Snippets;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        let mut ed = SnippetEditorState::from_snippet(None);
        ed.focus_field(snippets_view::SnippetEditorField::Title, tx);
        self.snippet_subview = SnippetSubview::Edit(Box::new(ed));
    }

    pub(crate) fn open_selected_snippet_editor(&mut self, tx: Option<&mut Tx>) {
        let Some(selected) = self.selected_snippet() else {
            return;
        };
        self.mode = LauncherMode::Snippets;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        let mut ed = SnippetEditorState::from_snippet(Some(&selected));
        ed.focus_field(snippets_view::SnippetEditorField::Title, tx);
        self.snippet_subview = SnippetSubview::Edit(Box::new(ed));
    }

    pub(crate) fn cancel_snippet_subview(&mut self, tx: Option<&mut Tx>) {
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.focused = true;
        self.recompute_snippet_filter();
        if let Some(tx) = tx {
            tx.focus_when_shown("snip-query", false);
        }
    }

    pub(crate) fn save_snippet_editor(&mut self, tx: &mut Tx) {
        let SnippetSubview::Edit(ed) = self.snippet_subview.clone() else {
            return;
        };
        let editing_id = ed.editing_id.clone();
        let proposed_sc = ed.shortcut.shortcut.clone();

        if let Some(sc) = proposed_sc.as_ref()
            && let Some(msg) = self.check_app_shortcut_conflict(sc)
        {
            if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                cur.error = Some(msg.clone());
                cur.shortcut.error = Some(msg);
            }
            return;
        }

        let canon_sc = ed.shortcut.canonical();
        let draft = SnippetDraft {
            title: ed.title.text.clone(),
            keyword: ed.keyword.text.clone(),
            content: ed.content.text.clone(),
            shortcut: (!canon_sc.is_empty()).then_some(canon_sc),
            tags: parse_tags_csv(&ed.tags.text),
            pinned: ed.pinned,
        };

        let prev_snapshot = editing_id.as_deref().and_then(|id| {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        });

        let now = launch_snippets::now_unix_secs();
        let saved_res = {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(id) = editing_id.as_deref() {
                store.update(id, draft, now)
            } else {
                store.create(draft, now)
            }
        };

        let saved = match saved_res {
            Ok(s) => s,
            Err(err) => {
                if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                    cur.error = Some(err);
                }
                return;
            }
        };

        let bind_res = {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.rebind_snippet(&self.me, &saved.id, proposed_sc.as_ref())
        };

        if let Err(err) = bind_res {
            {
                let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(old) = prev_snapshot {
                    let _ = store.update(
                        &old.id,
                        SnippetDraft {
                            title: old.title,
                            keyword: old.keyword,
                            content: old.content,
                            shortcut: old.shortcut,
                            tags: old.tags,
                            pinned: old.pinned,
                        },
                        old.updated_at_secs,
                    );
                } else {
                    let _ = store.delete(&saved.id);
                }
            }
            if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                cur.error = Some(err.clone());
                cur.shortcut.error = Some(err);
            }
            return;
        }

        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.snippet_subview = SnippetSubview::Browse;
        self.clear_all_field_focus();
        self.snippet_query.focused = true;
        self.recompute_snippet_filter();
        if let Some(pos) = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            self.snippet_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == saved.id)
        } {
            self.snippet_picked = pos;
        }
        tx.focus_when_shown("snip-query", false);
    }

    fn check_app_shortcut_conflict(&self, sc: &Shortcut) -> Option<String> {
        let canon = sc.to_string();
        let caps = sc.keycaps().join("");
        if self.prefs.launcher_shortcut == canon {
            return Some(format!("{caps} is already used by Open Launcher."));
        }
        if self.prefs.clipboard_shortcut == canon {
            return Some(format!("{caps} is already used by Clipboard History."));
        }
        if self.prefs.snippets_shortcut == canon {
            return Some(format!("{caps} is already used by Snippets."));
        }
        None
    }

    pub(crate) fn set_snippet_filter(&mut self, filter: SnippetFilter) {
        self.snippet_filter = filter;
        self.snippet_filter_open = false;
        self.action_panel.close();
        self.recompute_snippet_filter_inner(false);
    }

    pub(crate) fn recompute_snippet_filter(&mut self) {
        self.recompute_snippet_filter_inner(true);
    }

    fn recompute_snippet_filter_inner(&mut self, preserve_selected: bool) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let prev_id = if preserve_selected {
            self.selected_snippet().map(|i| i.id)
        } else {
            None
        };
        let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        self.snippet_filtered =
            store.search(&mut matcher, &self.snippet_query.text, self.snippet_filter);
        self.snippet_filter_version = self.snippet_filter_version.wrapping_add(1);
        if self.snippet_filtered.is_empty() || !preserve_selected {
            self.snippet_picked = 0;
        } else if let Some(prev) = prev_id
            && let Some(pos) = self
                .snippet_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == prev)
        {
            self.snippet_picked = pos;
        } else {
            self.snippet_picked = self.snippet_picked.min(self.snippet_filtered.len() - 1);
        }
    }

    pub(crate) fn selected_snippet(&self) -> Option<Snippet> {
        let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        let &idx = self.snippet_filtered.get(self.snippet_picked)?;
        store.get(idx).cloned()
    }

    pub(crate) fn toggle_pin_selected_snippet(&mut self) {
        let Some(id) = self.selected_snippet().map(|s| s.id) else {
            return;
        };
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.toggle_pin(&id, launch_snippets::now_unix_secs());
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.recompute_snippet_filter();
    }

    pub(crate) fn delete_selected_snippet(&mut self) {
        let Some(id) = self.selected_snippet().map(|s| s.id) else {
            return;
        };
        let prev_pos = self.snippet_picked;
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.delete(&id);
        }
        {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.unregister_snippet(&self.me, &id);
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.recompute_snippet_filter();
        if !self.snippet_filtered.is_empty() {
            self.snippet_picked = prev_pos.min(self.snippet_filtered.len() - 1);
        }
    }

    pub(crate) fn trigger_snippet_by_shortcut(&mut self, id: &str, tx: &mut Tx) {
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        };
        let Some(snippet) = snippet else {
            return;
        };
        let specs = extract_arguments(&snippet.content);
        if specs.is_empty() {
            self.deliver_snippet(&snippet, &HashMap::new(), tx, true);
        } else {
            self.mode = LauncherMode::Snippets;
            self.clear_all_field_focus();
            let mut prompt = SnippetArgPrompt::new(&snippet, specs, true);
            prompt.focus_idx(0, Some(tx));
            self.snippet_subview = SnippetSubview::PromptArgs(prompt);
            self.me
                .place(DisplayTarget::UnderPointer, launcher_placement());
            self.me.open();
        }
    }

    pub(crate) fn execute_snippet_by_id(&mut self, id: &str, tx: &mut Tx, paste: bool) -> bool {
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        };
        let Some(snippet) = snippet else {
            return false;
        };
        let specs = extract_arguments(&snippet.content);
        if specs.is_empty() {
            self.deliver_snippet(&snippet, &HashMap::new(), tx, paste);
            return true;
        }
        self.mode = LauncherMode::Snippets;
        self.clear_all_field_focus();
        let mut prompt = SnippetArgPrompt::new(&snippet, specs, paste);
        prompt.focus_idx(0, Some(tx));
        self.snippet_subview = SnippetSubview::PromptArgs(prompt);
        true
    }

    pub(crate) fn confirm_snippet_arg_prompt(&mut self, tx: &mut Tx) {
        let SnippetSubview::PromptArgs(prompt) = self.snippet_subview.clone() else {
            return;
        };
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(&prompt.snippet_id).cloned()
        };
        let Some(snippet) = snippet else {
            self.cancel_snippet_subview(Some(tx));
            return;
        };
        let arg_map = prompt.collect_map();
        self.deliver_snippet(&snippet, &arg_map, tx, prompt.paste);
    }

    fn deliver_snippet(
        &mut self,
        snippet: &Snippet,
        args: &HashMap<String, String>,
        tx: &mut Tx,
        paste: bool,
    ) {
        let now = self.current_now();
        let clipboard = if cfg!(test) || rune::is_headless() {
            None
        } else {
            read_clipboard_text()
        };
        let rendered = render_template(
            &snippet.content,
            &TemplateContext {
                now: &now,
                clipboard: clipboard.as_deref(),
                arguments: args,
            },
        );
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.record_use(&snippet.id, launch_snippets::now_unix_secs());
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();

        if paste && !cfg!(test) && !rune::is_headless() {
            reset_and_close(self, tx);
            paste_rendered_delayed(rendered);
        } else {
            if let Some(html) = &rendered.html
                && !cfg!(test)
                && !rune::is_headless()
                && write_expanded_to_pasteboard(&rendered.plain, Some(html), false)
            {
                reset_and_close(self, tx);
                return;
            }
            tx.copy(&rendered.plain);
            reset_and_close(self, tx);
        }
    }

    fn on_snippets_changed(&mut self) {
        self.seen_snippet_revision = self.snippet_revision.load(Ordering::Acquire);
        let (app_count, combined) =
            merge_items(&self.root_apps, &self.snippet_store, &self.data_dir);
        self.app_count = app_count;
        self.items = combined;
        self.sync_keyword_expander();
    }

    pub(crate) fn sync_keyword_expander(&mut self) {
        if rune::is_headless() || cfg!(test) {
            return;
        }
        let snippets = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.items().to_vec()
        };
        let store_ref = Arc::clone(&self.snippet_store);
        let rev_ref = Arc::clone(&self.snippet_revision);
        let waker_opt = self.watcher_waker.clone();
        self.keyword_expander.sync(
            &snippets,
            self.prefs.snippets_expansion_enabled,
            Arc::new(move |snippet_id| {
                if let Ok(mut store) = store_ref.lock() {
                    let _ = store.record_use(snippet_id, launch_snippets::now_unix_secs());
                }
                rev_ref.fetch_add(1, Ordering::AcqRel);
                if let Some(w) = &waker_opt {
                    w();
                }
            }),
        );
        self.expansion_status = self.keyword_expander.status();
        let status = self.expansion_status;
        let post_ok = has_post_event_access();
        let input_ok = has_input_monitoring_access();
        self.settings.update(move |st, _| {
            st.expansion_status = status;
            st.post_access_granted = post_ok;
            st.input_access_granted = input_ok;
        });
    }

    fn register_startup_shortcuts(&mut self) {
        let mut init_errors: HashMap<AppShortcutSlot, String> = HashMap::new();
        {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            for (slot, raw) in [
                (
                    AppShortcutSlot::Launcher,
                    self.prefs.launcher_shortcut.as_str(),
                ),
                (
                    AppShortcutSlot::Clipboard,
                    self.prefs.clipboard_shortcut.as_str(),
                ),
                (
                    AppShortcutSlot::Snippets,
                    self.prefs.snippets_shortcut.as_str(),
                ),
            ] {
                let parsed = raw.trim().parse::<Shortcut>().ok();
                if let Some(sc) = parsed
                    && let Err(err) = reg.rebind_app_slot(&self.me, slot, Some(&sc))
                {
                    init_errors.insert(slot, err);
                }
            }

            let snippet_bindings: Vec<(String, Shortcut)> = {
                let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                store
                    .items()
                    .iter()
                    .filter_map(|s| {
                        let raw = s.shortcut.as_deref()?.trim();
                        let sc = raw.parse::<Shortcut>().ok()?;
                        Some((s.id.clone(), sc))
                    })
                    .collect()
            };
            for (id, sc) in snippet_bindings {
                let _ = reg.rebind_snippet(&self.me, &id, Some(&sc));
            }
        }

        if !init_errors.is_empty() {
            self.settings.update(move |st, _| {
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Launcher) {
                    st.launcher_recorder.error = Some(err);
                    st.launcher_recorder.unregistered = true;
                }
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Clipboard) {
                    st.clipboard_recorder.error = Some(err);
                    st.clipboard_recorder.unregistered = true;
                }
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Snippets) {
                    st.snippets_recorder.error = Some(err);
                    st.snippets_recorder.unregistered = true;
                }
            });
        }
    }

    fn refresh_tray_menu(&self) {
        if let Ok(guard) = self.tray_slot.lock()
            && let Some(tray) = guard.as_ref()
        {
            tray.set_menu(build_tray_menu(&self.prefs));
            tray.set_tooltip(format!(
                "Launch — {}",
                format_shortcut_hint(&self.prefs.launcher_shortcut)
            ));
        }
    }

    pub(crate) fn sync_clipboard_view(&mut self) {
        self.seen_clipboard_revision = self.clipboard_revision.load(Ordering::Acquire);
        self.recompute_clipboard_filter();
    }

    pub(crate) fn set_clipboard_filter(&mut self, filter: ClipboardFilter) {
        self.clipboard_filter = filter;
        self.clipboard_filter_open = false;
        self.action_panel.close();
        self.recompute_clipboard_filter_inner(false);
    }

    pub(crate) fn recompute_clipboard_filter(&mut self) {
        self.recompute_clipboard_filter_inner(true);
    }

    fn recompute_clipboard_filter_inner(&mut self, preserve_selected: bool) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let prev_id = if preserve_selected {
            self.selected_clipboard_item().map(|i| i.id)
        } else {
            None
        };
        let store = self
            .clipboard_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.clipboard_filtered = store.search(
            &mut matcher,
            &self.clipboard_query.text,
            self.clipboard_filter,
        );
        self.clipboard_filter_version = self.clipboard_filter_version.wrapping_add(1);
        if self.clipboard_filtered.is_empty() || !preserve_selected {
            self.clipboard_picked = 0;
        } else if let Some(prev) = prev_id
            && let Some(pos) = self
                .clipboard_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == prev)
        {
            self.clipboard_picked = pos;
        } else {
            self.clipboard_picked = self.clipboard_picked.min(self.clipboard_filtered.len() - 1);
        }
    }

    pub(crate) fn selected_clipboard_item(&self) -> Option<ClipboardItem> {
        let store = self
            .clipboard_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let &idx = self.clipboard_filtered.get(self.clipboard_picked)?;
        store.get(idx).cloned()
    }

    pub(crate) fn toggle_pin_selected_clipboard(&mut self) {
        let Some(id) = self.selected_clipboard_item().map(|i| i.id) else {
            return;
        };
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.toggle_pin(&id, now_unix_secs());
        }
        self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
        self.sync_clipboard_view();
    }

    pub(crate) fn delete_selected_clipboard(&mut self) {
        let Some(id) = self.selected_clipboard_item().map(|i| i.id) else {
            return;
        };
        let prev_pos = self.clipboard_picked;
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.delete(&id);
        }
        self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
        self.sync_clipboard_view();
        if !self.clipboard_filtered.is_empty() {
            self.clipboard_picked = prev_pos.min(self.clipboard_filtered.len() - 1);
        }
    }

    pub(crate) fn clear_unpinned_clipboard(&mut self) {
        let removed = {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.clear_unpinned()
        };
        if removed > 0 {
            self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
            self.sync_clipboard_view();
        }
    }

    pub(crate) fn clip_image_for(&self, item: &ClipboardItem) -> Option<Image> {
        let abs_path = {
            let store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.resolve_image_path(item)?
        };
        let cache = self.icon_cache.as_ref()?;
        Some(self.clip_image_lru.borrow_mut().get_or_load(abs_path, |p| {
            let img = cache.file(p, 260.0, 2.0);
            if rune::is_headless() {
                let _ = img.wait();
            }
            img
        }))
    }

    fn apply_theme(&mut self, theme: ThemeRef, tx: &mut Tx) {
        self.prefs.theme = theme.clone();
        tx.color_motion(tok::motion::CALM);
        if self.persist_prefs {
            let _ = save_prefs(&self.data_dir, &self.prefs);
        }
        self.settings.update(move |st, st_tx| {
            st.prefs.theme = theme;
            st_tx.color_motion(tok::motion::CALM);
        });
    }

    fn cycle_theme(&mut self, tx: &mut Tx) {
        let themes = list_available_themes(&self.data_dir);
        if themes.is_empty() {
            return;
        }
        let next_idx = themes
            .iter()
            .position(|entry| entry.id.eq_ignore_ascii_case(self.prefs.theme.as_str()))
            .map_or(0, |idx| (idx + 1) % themes.len());
        self.apply_theme(ThemeRef::new(themes[next_idx].id.clone()), tx);
    }

    fn setup(&mut self, waker: Waker) {
        self.icon_cache = Some(ImageCache::new(waker.clone()));
        self.search.set_waker(waker.clone());
        self.watcher_waker = Some(waker);
        self.use_latest = !rune::is_headless();
        if self.use_latest {
            if self.prefs.clipboard_enabled {
                self.start_watcher_if_ready();
            }
            self.sync_keyword_expander();
        }
    }

    fn start_watcher_if_ready(&mut self) {
        let Some(waker) = self.watcher_waker.clone() else {
            return;
        };
        let store = Arc::clone(&self.clipboard_store);
        let rev = Arc::clone(&self.clipboard_revision);
        self.watcher.start(store, rev, move || {
            waker();
        });
    }

    fn current_now(&self) -> ZonedDateTime {
        self.fixed_now.clone().unwrap_or_else(ZonedDateTime::now)
    }

    fn icon_for(&self, item: &SearchItem) -> Option<Image> {
        let IconRef::AppBundle(path) = &item.icon else {
            return None;
        };
        let cache = self.icon_cache.as_ref()?;
        Some(
            self.icon_lru
                .borrow_mut()
                .get_or_load(path.clone(), |p| cache.app_icon_scaled(p, 22.0, 2.0)),
        )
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
        self.root_apps = items;
        let (app_count, combined) =
            merge_items(&self.root_apps, &self.snippet_store, &self.data_dir);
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

pub(crate) fn toggle_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() {
        s.me.hide();
    } else {
        s.recheck_theme_on_show();
        s.exit_clipboard_mode(Some(tx));
        s.query.clear();
        s.search.cancel();
        s.recompute_filter_sync();
        s.me.place(DisplayTarget::UnderPointer, launcher_placement());
        s.me.open();
    }
}

pub(crate) fn open_clipboard_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() && s.mode == LauncherMode::Clipboard {
        s.me.hide();
    } else {
        s.recheck_theme_on_show();
        s.enter_clipboard_mode(Some(tx));
        s.me.place(DisplayTarget::UnderPointer, launcher_placement());
        s.me.open();
    }
}

pub(crate) fn open_snippets_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() && s.mode == LauncherMode::Snippets {
        s.me.hide();
    } else {
        s.recheck_theme_on_show();
        s.enter_snippets_mode(Some(tx));
        s.me.place(DisplayTarget::UnderPointer, launcher_placement());
        s.me.open();
    }
}

fn reset_and_close(s: &mut Launcher, tx: &mut Tx) {
    s.action_panel.close();
    s.clipboard_filter_open = false;
    s.snippet_filter_open = false;
    s.exit_snippets_mode(Some(tx));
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
        Some(Action::SetTheme(theme)) => {
            s.apply_theme(theme.clone(), tx);
            s.query.clear();
            s.recompute_filter_sync();
        }
        Some(Action::OpenClipboardHistory) => {
            s.enter_clipboard_mode(Some(tx));
        }
        Some(Action::OpenSnippets) => {
            s.enter_snippets_mode(Some(tx));
        }
        Some(Action::CreateSnippet) => {
            s.open_new_snippet_editor(Some(tx));
        }
        Some(Action::RunSnippet(snippet_id)) => {
            let id = snippet_id.clone();
            s.execute_snippet_by_id(&id, tx, alt);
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

pub(crate) fn is_cmd_char(ev: &KeyEvent, ch: char) -> bool {
    !ev.mods.shift
        && !ev.mods.alt
        && !ev.mods.ctrl
        && (ev.is_command(ch)
            || (ev.mods.cmd
                && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()))))
}

fn digit_slot(ev: &KeyEvent) -> Option<usize> {
    if ev.mods.alt || ev.mods.ctrl {
        return None;
    }
    for (idx, digit) in ('1'..='9').enumerate() {
        let matched = ev.is_command(digit)
            || (ev.mods.cmd && matches!(&ev.key, Key::Text(t) if t == &digit.to_string()));
        if matched {
            return Some(idx);
        }
    }
    None
}

pub(crate) fn copy_or_paste_clipboard_picked(s: &mut Launcher, tx: &mut Tx, paste: bool) -> bool {
    let Some(item) = s.selected_clipboard_item() else {
        return false;
    };
    let abs_image_path = {
        let mut store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        let path = store.resolve_image_path(&item);
        let _ = store.touch_used(&item.id, now_unix_secs());
        path
    };
    s.clipboard_revision.fetch_add(1, Ordering::AcqRel);
    s.watcher.suppress_fingerprint(&item.fingerprint);

    match item.kind {
        ClipboardKind::Text | ClipboardKind::Link => {
            tx.copy(item.content.clone());
        }
        ClipboardKind::File => {
            tx.copy_rich(ClipboardContent::new(&item.content).with_files(item.file_paths()));
        }
        ClipboardKind::Image => {
            let mut wrote = false;
            if let Some(path) = abs_image_path
                && let Ok(bytes) = std::fs::read(&path)
            {
                let is_gif = path.extension().is_some_and(|e| e == "gif");
                if is_gif && !cfg!(test) && !rune::is_headless() {
                    let _guard = ClipboardOpGuard::acquire();
                    wrote = write_gif_to_pasteboard(&path, &bytes, None);
                } else if let Some(clip_img) = ClipboardImage::from_png(bytes) {
                    tx.copy_rich(ClipboardContent::default().with_image(clip_img));
                    wrote = true;
                }
            }
            if !wrote {
                tx.copy(item.preview.clone());
            }
        }
    }

    reset_and_close(s, tx);
    if paste && !cfg!(test) && !rune::is_headless() {
        post_cmd_v_delayed();
    }
    true
}

pub(crate) fn run_selected_snippet(s: &mut Launcher, tx: &mut Tx, paste: bool) -> bool {
    let Some(item) = s.selected_snippet() else {
        return false;
    };
    s.execute_snippet_by_id(&item.id, tx, paste)
}

fn move_clipboard_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.clipboard_filtered.len();
    if n == 0 {
        return;
    }
    s.clipboard_picked = ((s.clipboard_picked as isize + delta).rem_euclid(n as isize)) as usize;
    if let Some(item) = s.selected_clipboard_item() {
        tx.scroll_into_view(item.id);
    }
}

fn move_snippet_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.snippet_filtered.len();
    if n == 0 {
        return;
    }
    s.snippet_picked = ((s.snippet_picked as isize + delta).rem_euclid(n as isize)) as usize;
    if let Some(item) = s.selected_snippet() {
        tx.scroll_into_view(item.id);
    }
}

pub(crate) fn handle_clipboard_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if ev.key == Key::Down || is_ctrl_char(ev, 'n', "\u{000e}") {
        move_clipboard_selection(s, 1, tx);
        return true;
    }
    if ev.key == Key::Up || is_ctrl_char(ev, 'p', "\u{0010}") {
        move_clipboard_selection(s, -1, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        s.set_clipboard_filter(s.clipboard_filter.next());
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'v') {
        s.exit_clipboard_mode(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 's') {
        s.enter_snippets_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_selected_clipboard();
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_selected_clipboard();
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift {
        return copy_or_paste_clipboard_picked(s, tx, true);
    }
    if let Some(slot) = digit_slot(ev) {
        if slot < s.clipboard_filtered.len() {
            s.clipboard_picked = slot;
            return copy_or_paste_clipboard_picked(s, tx, ev.mods.shift);
        }
        return true;
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    if ev.key == Key::Escape {
        if s.clipboard_filter_open {
            s.clipboard_filter_open = false;
        } else if !s.clipboard_query.text.is_empty() {
            s.clipboard_query.clear();
            s.recompute_clipboard_filter();
        } else {
            s.exit_clipboard_mode(Some(tx));
        }
        return true;
    }
    false
}

pub(crate) fn handle_snippet_browse_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if ev.key == Key::Down || is_ctrl_char(ev, 'n', "\u{000e}") {
        move_snippet_selection(s, 1, tx);
        return true;
    }
    if ev.key == Key::Up || is_ctrl_char(ev, 'p', "\u{0010}") {
        move_snippet_selection(s, -1, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        s.set_snippet_filter(s.snippet_filter.next());
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 's') {
        s.exit_snippets_mode(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 'v') {
        s.enter_clipboard_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.open_new_snippet_editor(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'e') {
        s.open_selected_snippet_editor(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_selected_snippet();
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_selected_snippet();
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift {
        return run_selected_snippet(s, tx, true);
    }
    if let Some(slot) = digit_slot(ev) {
        if slot < s.snippet_filtered.len() {
            s.snippet_picked = slot;
            return run_selected_snippet(s, tx, ev.mods.shift);
        }
        return true;
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    if ev.key == Key::Escape {
        if s.snippet_filter_open {
            s.snippet_filter_open = false;
        } else if !s.snippet_query.text.is_empty() {
            s.snippet_query.clear();
            s.recompute_snippet_filter();
        } else {
            s.exit_snippets_mode(Some(tx));
        }
        return true;
    }
    false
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

pub(crate) fn is_cmd_shift_char(ev: &KeyEvent, ch: char) -> bool {
    ev.mods.shift
        && (ev.is_command(ch)
            || (ev.mods.cmd
                && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()))))
}

pub(crate) fn render_keycap(label: &str, p: &Palette) -> El {
    el().min_w(20.0)
        .h(20.0)
        .px(6.0)
        .radius(5.0)
        .fill(p.badge_bg)
        .center()
        .child(
            text(label)
                .font(TextStyle::new(11.0, 500.0))
                .color(p.text_muted),
        )
}

#[allow(dead_code)]
pub(crate) fn render_back_button(
    key: &'static str,
    label: &'static str,
    p: &Palette,
    on_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(6.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .hover(p.hover)
        .role("button")
        .label(label)
        .center()
        .on_press_tx(on_press)
        .child(
            text("‹")
                .font(TextStyle::new(15.0, 600.0))
                .color(p.text_muted),
        )
}

pub(crate) fn render_section_header(title: &str, p: &Palette) -> El {
    row().h(28.0).px(12.0).center_y().child(
        text(title)
            .font(TextStyle::new(12.0, 500.0))
            .color(p.text_muted),
    )
}

pub(crate) fn render_action_bar(
    context: impl Into<String>,
    primary_label: &str,
    primary_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
    p: &Palette,
) -> El {
    let primary_label_owned = primary_label.to_owned();
    col()
        .w_full()
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            row()
                .key("footer")
                .h(40.0)
                .w_full()
                .px(14.0)
                .gap(10.0)
                .center_y()
                .fill(p.surface)
                .child(
                    text(context.into())
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.text_muted)
                        .truncate(),
                )
                .child(spacer())
                .child(
                    row()
                        .key("action-bar-primary")
                        .role("button")
                        .label(primary_label_owned.clone())
                        .px(6.0)
                        .py(3.0)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .hover(p.hover)
                        .on_press_tx(primary_press)
                        .child(
                            text(primary_label_owned)
                                .font(TextStyle::new(12.0, 500.0))
                                .color(p.text),
                        )
                        .child(render_keycap("↵", p)),
                )
                .child(el().w(1.0).h(14.0).fill(p.separator))
                .child(
                    row()
                        .key("action-bar-actions")
                        .role("button")
                        .label("Actions")
                        .px(6.0)
                        .py(3.0)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .hover(p.hover)
                        .on_press_tx(|s: &mut Launcher, tx| s.toggle_action_panel(tx))
                        .child(
                            text("Actions")
                                .font(TextStyle::new(12.0, 500.0))
                                .color(p.text_muted),
                        )
                        .child(
                            row()
                                .gap(3.0)
                                .center_y()
                                .child(render_keycap("⌘", p))
                                .child(render_keycap("K", p)),
                        ),
                ),
        )
}

#[derive(Clone, Debug)]
enum PanelActionId {
    RootCopyAnswer { alt: bool },
    RootExecutePicked { alt: bool },
    RootRevealInFinder(PathBuf),
    RootCopyPath(PathBuf),
    CycleTheme,
    OpenClipboardHistory,
    OpenSnippets,
    OpenSettings,
    ClipCopy,
    ClipPaste,
    ClipTogglePin,
    ClipOpenUrl(String),
    ClipRevealInFinder(PathBuf),
    ClipDelete,
    ClipClearUnpinned,
    SnipCopy,
    SnipPaste,
    SnipEdit,
    SnipTogglePin,
    SnipNew,
    SnipDelete,
}

#[derive(Clone, Debug)]
struct PanelActionItem {
    id: PanelActionId,
    group: u8,
    label: String,
    keycaps: &'static [&'static str],
    destructive: bool,
}

fn root_primary_action_label(s: &Launcher) -> &'static str {
    if s.answer.is_some() && s.picked == 0 {
        return "Copy Answer";
    }
    match s.picked_app_item().and_then(|item| item.actions.first()) {
        Some(Action::OpenPath(_)) => "Open Application",
        Some(Action::SetTheme(_)) => "Apply Theme",
        Some(Action::OpenClipboardHistory) => "Open Clipboard",
        Some(Action::OpenSnippets) => "Open Snippets",
        Some(Action::CreateSnippet) => "New Snippet",
        Some(Action::RunSnippet(_)) => "Copy Snippet",
        Some(Action::OpenSettings) => "Open Settings",
        Some(Action::CopyText(_)) => "Copy",
        _ => "Open",
    }
}

fn build_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    match s.mode {
        LauncherMode::Root => {
            if let Some(card) = s.answer.as_ref()
                && s.picked == 0
            {
                actions.push(PanelActionItem {
                    id: PanelActionId::RootCopyAnswer { alt: false },
                    group: 0,
                    label: "Copy Answer".to_owned(),
                    keycaps: &["↵"],
                    destructive: false,
                });
                if card.alt_copy_value.is_some() {
                    actions.push(PanelActionItem {
                        id: PanelActionId::RootCopyAnswer { alt: true },
                        group: 0,
                        label: "Copy ISO / Alt".to_owned(),
                        keycaps: &["⇧", "↵"],
                        destructive: false,
                    });
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::CycleTheme,
                    group: 1,
                    label: "Cycle Theme".to_owned(),
                    keycaps: &["⌘", "⇧", "T"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 1,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                return (card.primary.clone(), actions);
            }

            if let Some(item) = s.picked_app_item() {
                match item.actions.first() {
                    Some(Action::OpenPath(path)) => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: "Open Application".to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootRevealInFinder(path.clone()),
                            group: 0,
                            label: "Reveal in Finder".to_owned(),
                            keycaps: &["⌘", "↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootCopyPath(path.clone()),
                            group: 0,
                            label: "Copy Path".to_owned(),
                            keycaps: &["⌘", "⇧", "C"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenClipboardHistory,
                            group: 1,
                            label: "Clipboard History".to_owned(),
                            keycaps: &["⌘", "⇧", "V"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSnippets,
                            group: 1,
                            label: "Snippets".to_owned(),
                            keycaps: &["⌘", "⇧", "S"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                    Some(Action::RunSnippet(_)) => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: "Copy Snippet".to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: true },
                            group: 0,
                            label: "Paste Snippet".to_owned(),
                            keycaps: &["⇧", "↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSnippets,
                            group: 1,
                            label: "Edit Snippets".to_owned(),
                            keycaps: &["⌘", "⇧", "S"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                    _ => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: root_primary_action_label(s).to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::CycleTheme,
                            group: 1,
                            label: "Cycle Theme".to_owned(),
                            keycaps: &["⌘", "⇧", "T"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                }
                (item.title.clone(), actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::CycleTheme,
                    group: 0,
                    label: "Cycle Theme".to_owned(),
                    keycaps: &["⌘", "⇧", "T"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 0,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Actions".to_owned(), actions)
            }
        }
        LauncherMode::Clipboard => {
            if let Some(item) = s.selected_clipboard_item() {
                let title = item
                    .preview
                    .lines()
                    .next()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .unwrap_or("Clipboard Entry")
                    .to_owned();
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipCopy,
                    group: 0,
                    label: "Copy to Clipboard".to_owned(),
                    keycaps: &["↵"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipPaste,
                    group: 0,
                    label: "Paste to Active App".to_owned(),
                    keycaps: &["⇧", "↵"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipTogglePin,
                    group: 1,
                    label: if item.pinned {
                        "Unpin".to_owned()
                    } else {
                        "Pin".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
                if item.kind == ClipboardKind::Link {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipOpenUrl(item.content.clone()),
                        group: 1,
                        label: "Open URL".to_owned(),
                        keycaps: &[],
                        destructive: false,
                    });
                } else if item.kind == ClipboardKind::File
                    && let Some(first_path) = item.file_paths().into_iter().next()
                {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipRevealInFinder(first_path),
                        group: 1,
                        label: "Reveal in Finder".to_owned(),
                        keycaps: &[],
                        destructive: false,
                    });
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipDelete,
                    group: 2,
                    label: "Delete Entry".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipClearUnpinned,
                    group: 2,
                    label: "Clear Unpinned".to_owned(),
                    keycaps: &[],
                    destructive: true,
                });
                (title, actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 0,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Clipboard History".to_owned(), actions)
            }
        }
        LauncherMode::Snippets => {
            if let Some(item) = s.selected_snippet() {
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipCopy,
                    group: 0,
                    label: "Copy Snippet".to_owned(),
                    keycaps: &["↵"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipPaste,
                    group: 0,
                    label: "Paste Snippet".to_owned(),
                    keycaps: &["⇧", "↵"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipEdit,
                    group: 1,
                    label: "Edit Snippet".to_owned(),
                    keycaps: &["⌘", "E"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipTogglePin,
                    group: 1,
                    label: if item.pinned {
                        "Unpin".to_owned()
                    } else {
                        "Pin".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipNew,
                    group: 1,
                    label: "New Snippet".to_owned(),
                    keycaps: &["⌘", "N"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipDelete,
                    group: 2,
                    label: "Delete Snippet".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
                (item.title, actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipNew,
                    group: 0,
                    label: "New Snippet".to_owned(),
                    keycaps: &["⌘", "N"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 1,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Snippets".to_owned(), actions)
            }
        }
    }
}

fn filtered_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let (title, all) = build_panel_actions(s);
    let q = s.action_panel.query.text.trim().to_ascii_lowercase();
    if q.is_empty() {
        return (title, all);
    }
    let filtered = all
        .into_iter()
        .filter(|a| a.label.to_ascii_lowercase().contains(&q))
        .collect();
    (title, filtered)
}

fn move_action_panel_selection(s: &mut Launcher, delta: isize) {
    let n = filtered_panel_actions(s).1.len();
    if n == 0 {
        s.action_panel.picked = 0;
        return;
    }
    s.action_panel.picked =
        ((s.action_panel.picked as isize + delta).rem_euclid(n as isize)) as usize;
}

fn execute_panel_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    s.close_action_panel(Some(tx));
    match action {
        PanelActionId::RootCopyAnswer { alt } => {
            copy_answer(s, tx, alt);
        }
        PanelActionId::RootExecutePicked { alt } => {
            execute_picked(s, tx, alt);
        }
        PanelActionId::RootRevealInFinder(path) => {
            let _ = tx.reveal_path(&path);
            reset_and_close(s, tx);
        }
        PanelActionId::RootCopyPath(path) => {
            tx.copy(path.display().to_string());
            reset_and_close(s, tx);
        }
        PanelActionId::CycleTheme => {
            s.cycle_theme(tx);
        }
        PanelActionId::OpenClipboardHistory => {
            s.enter_clipboard_mode(Some(tx));
        }
        PanelActionId::OpenSnippets => {
            s.enter_snippets_mode(Some(tx));
        }
        PanelActionId::OpenSettings => {
            s.settings.open();
            s.settings.focus();
        }
        PanelActionId::ClipCopy => {
            copy_or_paste_clipboard_picked(s, tx, false);
        }
        PanelActionId::ClipPaste => {
            copy_or_paste_clipboard_picked(s, tx, true);
        }
        PanelActionId::ClipTogglePin => {
            s.toggle_pin_selected_clipboard();
        }
        PanelActionId::ClipOpenUrl(url) => {
            let _ = tx.open_url(&url);
            reset_and_close(s, tx);
        }
        PanelActionId::ClipRevealInFinder(path) => {
            let _ = tx.reveal_path(&path);
            reset_and_close(s, tx);
        }
        PanelActionId::ClipDelete => {
            s.delete_selected_clipboard();
        }
        PanelActionId::ClipClearUnpinned => {
            s.clear_unpinned_clipboard();
        }
        PanelActionId::SnipCopy => {
            run_selected_snippet(s, tx, false);
        }
        PanelActionId::SnipPaste => {
            run_selected_snippet(s, tx, true);
        }
        PanelActionId::SnipEdit => {
            s.open_selected_snippet_editor(Some(tx));
        }
        PanelActionId::SnipTogglePin => {
            s.toggle_pin_selected_snippet();
        }
        PanelActionId::SnipNew => {
            s.open_new_snippet_editor(Some(tx));
        }
        PanelActionId::SnipDelete => {
            s.delete_selected_snippet();
        }
    }
}

fn execute_picked_panel_action(s: &mut Launcher, tx: &mut Tx) {
    let (_, actions) = filtered_panel_actions(s);
    if actions.is_empty() {
        return;
    }
    let idx = s.action_panel.picked.min(actions.len() - 1);
    let action_id = actions[idx].id.clone();
    execute_panel_action(s, action_id, tx);
}

fn render_action_panel_overlay(s: &Launcher, p: &Palette) -> Option<El> {
    if !s.action_panel.open {
        return None;
    }
    let (target_title, actions) = filtered_panel_actions(s);
    let picked = if actions.is_empty() {
        0
    } else {
        s.action_panel.picked.min(actions.len() - 1)
    };

    let header = row().w_full().px(12.0).py(10.0).center_y().child(
        text(target_title)
            .font(TextStyle::new(12.0, 600.0))
            .color(p.text_muted)
            .truncate(),
    );

    let mut list_content = col().w_full().padding(6.0).gap(2.0);
    if actions.is_empty() {
        list_content = list_content.child(
            el().h(40.0).w_full().center().child(
                text("No matching actions")
                    .font(TextStyle::new(12.5, 400.0))
                    .color(p.text_faint),
            ),
        );
    } else {
        let mut prev_group: Option<u8> = None;
        for (idx, item) in actions.into_iter().enumerate() {
            if let Some(pg) = prev_group
                && pg != item.group
            {
                list_content = list_content.child(
                    col()
                        .w_full()
                        .py(4.0)
                        .child(el().h(1.0).w_full().fill(p.separator)),
                );
            }
            prev_group = Some(item.group);

            let selected = idx == picked;
            let action_id = item.id.clone();
            let mut action_row = row()
                .key(format!("action-panel-row-{idx}"))
                .role("option")
                .label(item.label.clone())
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
                .on_press_tx(move |s: &mut Launcher, tx| {
                    execute_panel_action(s, action_id.clone(), tx);
                })
                .child(
                    text(item.label)
                        .font(TextStyle::new(13.0, 400.0))
                        .color(if item.destructive { p.danger } else { p.text })
                        .truncate(),
                )
                .child(spacer());

            if !item.keycaps.is_empty() {
                let mut caps = row().gap(3.0).center_y();
                for cap in item.keycaps {
                    caps = caps.child(render_keycap(cap, p));
                }
                action_row = action_row.child(caps);
            }
            list_content = list_content.child(action_row);
        }
    }

    let list_scroll = col()
        .key("action-panel-scroll")
        .w_full()
        .shrink()
        .max_h(232.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list_content);

    let search_input = text_input(&s.action_panel.query, TextStyle::new(13.0, 400.0))
        .key("action-panel-query")
        .label("Search for actions")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Search for actions…", p.text_faint)
        .on_edit(|s: &mut Launcher| &mut s.action_panel.query)
        .on_input_change(|s: &mut Launcher, _| {
            s.action_panel.picked = 0;
        })
        .on_input_key(|s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Down
                || is_ctrl_char(ev, 'n', "\u{000e}")
                || is_ctrl_char(ev, 'j', "\u{000a}")
            {
                move_action_panel_selection(s, 1);
                return true;
            }
            if ev.key == Key::Up
                || is_ctrl_char(ev, 'p', "\u{0010}")
                || is_ctrl_char(ev, 'k', "\u{000b}")
            {
                move_action_panel_selection(s, -1);
                return true;
            }
            if ev.key == Key::Escape || is_cmd_char(ev, 'k') {
                s.close_action_panel(Some(tx));
                return true;
            }
            false
        })
        .on_submit(|s: &mut Launcher, tx| {
            execute_picked_panel_action(s, tx);
        });

    let search_row = row()
        .h(36.0)
        .w_full()
        .px(12.0)
        .center_y()
        .child(search_input);

    Some(
        col()
            .key("action-panel")
            .role("dialog")
            .label("Actions")
            .w(300.0)
            .max_h(320.0)
            .pin(None, None, Some(10.0), Some(46.0))
            .paint_order(100)
            .radius(10.0)
            .fill(p.surface)
            .border(1.0, p.border)
            .shadow(
                8.0,
                24.0,
                Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 }),
            )
            .modal_tx(true, |s: &mut Launcher, tx| s.close_action_panel(Some(tx)))
            .child(header)
            .child(el().h(1.0).w_full().fill(p.separator))
            .child(list_scroll)
            .child(el().h(1.0).w_full().fill(p.separator))
            .child(search_row),
    )
}

fn row_subtitle(item: &SearchItem, is_active_theme: bool) -> String {
    if matches!(item.actions.first(), Some(Action::SetTheme(_))) {
        return if is_active_theme {
            "Active".to_owned()
        } else {
            String::new()
        };
    }
    if item.kind == ItemKind::App
        && let Some(Action::OpenPath(path)) = item.actions.first()
    {
        return path
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("Application")
            .to_owned();
    }
    if item.kind == ItemKind::Snippet {
        return item
            .subtitle
            .strip_prefix("Snippet · ")
            .unwrap_or(if item.subtitle == "Snippet" {
                ""
            } else {
                &item.subtitle
            })
            .to_owned();
    }
    item.subtitle.clone()
}

fn row_accessory(item: &SearchItem) -> &'static str {
    if matches!(item.actions.first(), Some(Action::SetTheme(_))) {
        return "Theme";
    }
    match item.kind {
        ItemKind::App => "Application",
        ItemKind::Builtin => "Command",
        ItemKind::Snippet => "Snippet",
        _ => "Result",
    }
}

fn item_icon(
    s: &Launcher,
    icon: Option<Image>,
    item: &SearchItem,
    item_idx: usize,
    p: &Palette,
) -> El {
    if let Some(Action::SetTheme(theme_ref)) = item.actions.first() {
        let preview = s.theme_cache.borrow_mut().preview_palette(
            theme_ref.as_str(),
            &s.data_dir,
            s.prefs.accent_slot,
        );
        return el()
            .size(22.0, 22.0)
            .radius(6.0)
            .fill(preview.bg)
            .border(1.0, p.border)
            .center()
            .child(el().size(9.0, 9.0).radius(4.5).fill(preview.accent));
    }
    if let Some(img) = icon.as_ref().filter(|i| i.size().is_some()) {
        return el()
            .size(22.0, 22.0)
            .radius(6.0)
            .clip_rounded(6.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit);
    }
    let symbol = match item.icon {
        IconRef::Symbol(sym) => {
            if sym.chars().count() == 1 {
                sym.to_owned()
            } else {
                sym.chars().next().unwrap_or('•').to_uppercase().to_string()
            }
        }
        _ => item
            .title
            .chars()
            .next()
            .unwrap_or('•')
            .to_uppercase()
            .to_string(),
    };
    el().size(22.0, 22.0)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(p.tile(item_idx))
        .center()
        .child(
            text(symbol)
                .font(TextStyle::new(11.5, 600.0))
                .color(p.accent_text),
        )
}

fn launcher_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let system_dark = cx.system_dark();
    s.last_system_dark.set(system_dark);
    let p = s
        .theme_cache
        .borrow_mut()
        .palette(&s.prefs, &s.data_dir, system_dark);

    let base = match s.mode {
        LauncherMode::Clipboard => clipboard_view::render_clipboard_view(s, system_dark, &p),
        LauncherMode::Snippets => snippets_view::render_snippets_view(s, system_dark, &p),
        LauncherMode::Root => render_root_launcher_view(s, &p),
    };

    let mut root = el().key("launcher-root").w_full().h_full().child(base);
    if let Some(overlay) = render_action_panel_overlay(s, &p) {
        root = root.child(overlay);
    }
    root
}

fn render_root_launcher_view(s: &Launcher, p: &Palette) -> El {
    let p = *p;
    let field = text_input(&s.query, TextStyle::new(17.0, 400.0).lh(24.0))
        .key("query")
        .label("Search apps, snippets, math, or dates")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Search apps, snippets, math, or dates…", p.text_faint)
        .on_edit(|s: &mut Launcher| &mut s.query)
        .on_input_change(|s: &mut Launcher, _| s.request_filter())
        .on_input_key(|s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx| {
            if is_cmd_char(ev, 'k') {
                s.toggle_action_panel(tx);
                return true;
            }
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
            if is_cmd_shift_char(ev, 'v') {
                s.enter_clipboard_mode(Some(tx));
                return true;
            }
            if is_cmd_shift_char(ev, 's') {
                s.enter_snippets_mode(Some(tx));
                return true;
            }
            if ev.key == Key::Enter
                && ev.mods.cmd
                && !ev.mods.shift
                && let Some(Action::OpenPath(path)) = s
                    .picked_app_item()
                    .and_then(|it| it.actions.first())
                    .cloned()
            {
                let _ = tx.reveal_path(&path);
                reset_and_close(s, tx);
                return true;
            }
            if ev.key == Key::Enter && ev.mods.shift {
                if s.answer.is_some() && s.picked == 0 {
                    return copy_answer(s, tx, true);
                }
                if s.picked_app_item()
                    .is_some_and(|it| matches!(it.actions.first(), Some(Action::RunSnippet(_))))
                {
                    execute_picked(s, tx, true);
                    return true;
                }
            }
            if is_cmd_shift_char(ev, 'c') {
                if s.answer.is_some() {
                    return copy_answer(s, tx, true);
                }
                if let Some(Action::OpenPath(path)) = s
                    .picked_app_item()
                    .and_then(|it| it.actions.first())
                    .cloned()
                {
                    tx.copy(path.display().to_string());
                    reset_and_close(s, tx);
                    return true;
                }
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
                s.action_panel.close();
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

    let mut header = row()
        .key("header")
        .h(56.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(field);

    if let Some(card) = &s.answer {
        let context_tag = match card.kind {
            AnswerKind::Math | AnswerKind::Unit | AnswerKind::Base => "Calculator",
            AnswerKind::Date
            | AnswerKind::Duration
            | AnswerKind::TimeZone
            | AnswerKind::CalendarMonth => "Calendar",
        };
        header = header.child(
            text(context_tag)
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_faint),
        );
    }

    let answer_slot = s.answer_slots();
    let active_theme = s.prefs.theme.clone();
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
                                let is_active_theme = matches!(
                                    item.actions.first(),
                                    Some(Action::SetTheme(theme))
                                        if theme.as_str().eq_ignore_ascii_case(active_theme.as_str())
                                );
                                let subtitle = row_subtitle(item, is_active_theme);
                                let accessory = row_accessory(item);

                                let mut r = row()
                                    .key(item.id.0.as_str())
                                    .role("option")
                                    .label(item.title.clone())
                                    .h(ROW_HEIGHT)
                                    .px(10.0)
                                    .gap(10.0)
                                    .radius(8.0)
                                    .center_y()
                                    .fill(if on { p.hover } else { Color::TRANSPARENT })
                                    .hover(p.hover)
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
                                    .child(item_icon(s, icon, item, item_idx, &p))
                                    .child(
                                        text(item.title.clone())
                                            .font(TextStyle::new(14.0, 500.0))
                                            .color(p.text)
                                            .truncate(),
                                    );
                                if !subtitle.is_empty() {
                                    r = r.child(
                                        text(subtitle)
                                            .font(TextStyle::new(13.0, 400.0))
                                            .color(p.text_faint)
                                            .truncate(),
                                    );
                                }
                                r.child(spacer()).child(
                                    text(accessory)
                                        .font(TextStyle::new(13.0, 400.0))
                                        .color(p.text_faint),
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
        .gap(6.0);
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
    if !s.filtered.is_empty() {
        let section_title = if s.query.text.trim().is_empty() {
            "Suggestions"
        } else if s.filtered.iter().all(|&idx| {
            matches!(s.items[idx].kind, ItemKind::Builtin)
                || matches!(s.items[idx].actions.first(), Some(Action::SetTheme(_)))
        }) {
            "Commands"
        } else {
            "Results"
        };
        body = body.child(render_section_header(section_title, &p));
    }
    if let Some(list) = app_list {
        body = body.child(list);
    } else {
        body = body.child(spacer());
    }

    let context_left = match (&s.answer, s.filtered.len()) {
        (Some(card), 0) => match card.kind {
            AnswerKind::Math | AnswerKind::Unit | AnswerKind::Base => "Calculator".to_owned(),
            _ => "Calendar".to_owned(),
        },
        (Some(_), n) => format!("1 answer · {n} results"),
        (None, n) if s.query.text.trim().is_empty() => format!("{n} applications"),
        (None, 1) => "1 result".to_owned(),
        (None, n) => format!("{n} results"),
    };

    let footer = render_action_bar(
        context_left,
        root_primary_action_label(s),
        |s: &mut Launcher, tx| execute_picked(s, tx, false),
        &p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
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

fn build_tray_menu(prefs: &UserPrefs) -> Vec<TrayItem> {
    vec![
        TrayItem::action(
            "open",
            format!(
                "Open Launch ({})",
                format_shortcut_hint(&prefs.launcher_shortcut)
            ),
        ),
        TrayItem::action(
            "clipboard",
            format!(
                "Clipboard History ({})",
                format_shortcut_hint(&prefs.clipboard_shortcut)
            ),
        ),
        TrayItem::action(
            "snippets",
            format!(
                "Snippets ({})",
                format_shortcut_hint(&prefs.snippets_shortcut)
            ),
        ),
        TrayItem::action("cycle_theme", "Cycle Theme"),
        TrayItem::action("settings", "Settings…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Launch"),
    ]
}

fn set_scene_query(s: &mut Launcher, text: &str, pin_clock: bool) {
    s.action_panel.close();
    s.clipboard_filter_open = false;
    s.snippet_filter_open = false;
    s.fixed_now = pin_clock.then(scene_fixed_now);
    s.query = TextEdit::new(text);
    s.query.focused = true;
    s.recompute_filter_sync();
}

fn load_clipboard_scene(s: &mut Launcher, theme: ThemeRef, picked: usize) {
    let scene_dir =
        std::env::temp_dir().join(format!("launch-clipboard-scene-{}", std::process::id()));
    let img_dir = scene_dir.join("clipboard-images");
    let items = launch_clipboard::sample_items(Some(&img_dir));
    {
        let mut store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        *store = ClipboardStore::in_memory(items, Some(img_dir), ClipboardConfig::default());
    }
    s.prefs.theme = theme;
    s.fixed_now = Some(scene_fixed_now());
    s.enter_clipboard_mode(None);
    if !s.clipboard_filtered.is_empty() {
        s.clipboard_picked = picked.min(s.clipboard_filtered.len() - 1);
    }
}

fn load_snippets_scene(s: &mut Launcher, theme: ThemeRef, picked: usize, editing: bool) {
    {
        let mut store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        *store = SnippetStore::in_memory(sample_snippets());
    }
    s.prefs.theme = theme;
    s.fixed_now = Some(scene_fixed_now());
    s.expansion_status = ExpansionStatus::Active;
    s.enter_snippets_mode(None);
    if !s.snippet_filtered.is_empty() {
        s.snippet_picked = picked.min(s.snippet_filtered.len() - 1);
    }
    if editing {
        s.open_selected_snippet_editor(None);
    }
}

fn main() {
    let headless = rune::is_headless();
    let data_dir = DataDir::resolve();
    let clipboard_dir = DataDir::resolve_clipboard();
    let initial_prefs = if headless {
        UserPrefs::default()
    } else {
        load_prefs(&data_dir)
    };
    let persist_prefs = !headless;

    let clip_cfg = ClipboardConfig {
        enabled: initial_prefs.clipboard_enabled,
        max_items: initial_prefs.clipboard_max_items,
        retention_days: initial_prefs.clipboard_retention_days,
        ..ClipboardConfig::default()
    };
    let initial_clip_store = if headless {
        ClipboardStore::in_memory(Vec::new(), None, clip_cfg)
    } else {
        ClipboardStore::open(clipboard_dir, clip_cfg)
    };
    let clipboard_store = Arc::new(Mutex::new(initial_clip_store));
    let clipboard_revision = Arc::new(AtomicU64::new(1));

    let initial_snip_store = if headless {
        SnippetStore::in_memory(Vec::new())
    } else {
        SnippetStore::open(data_dir.clone())
    };
    let snippet_store = Arc::new(Mutex::new(initial_snip_store));
    let snippet_revision = Arc::new(AtomicU64::new(1));
    let shortcut_registry = Arc::new(Mutex::new(ShortcutRegistry::default()));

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
                let mut changed = false;
                if let Some(out) = s.search.take()
                    && out.query == s.query.text
                {
                    s.answer = out.answer;
                    s.filtered = out.indices;
                    s.filter_version = s.filter_version.wrapping_add(1);
                    s.picked = 0;
                    tx.instant();
                    changed = true;
                }
                let clip_rev = s.clipboard_revision.load(Ordering::Acquire);
                if clip_rev != s.seen_clipboard_revision {
                    s.seen_clipboard_revision = clip_rev;
                    s.recompute_clipboard_filter();
                    tx.instant();
                    changed = true;
                }
                let snip_rev = s.snippet_revision.load(Ordering::Acquire);
                if snip_rev != s.seen_snippet_revision {
                    s.seen_snippet_revision = snip_rev;
                    let (app_count, combined) =
                        merge_items(&s.root_apps, &s.snippet_store, &s.data_dir);
                    s.app_count = app_count;
                    s.items = combined;
                    s.recompute_snippet_filter();
                    tx.instant();
                    changed = true;
                }
                changed
            }),
            scenes: &[
                ("root", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    s.fixed_now = None;
                    s.query.clear();
                    s.recompute_filter_sync();
                }),
                ("query", |s| {
                    s.mode = LauncherMode::Root;
                    let seeded = apps::seeded_query_apps(&s.root_apps);
                    s.apply_items(seeded);
                    set_scene_query(s, "saf", false);
                }),
                ("calc", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("unit", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "10 km in miles", false);
                }),
                ("calendar", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "next week", true);
                }),
                ("calendar-month", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "december 2026", true);
                }),
                ("countdown", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "days until dec 25", true);
                }),
                ("light", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::light();
                    set_scene_query(s, "next week", true);
                }),
                ("graphite", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::graphite();
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("adventure", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::adventure();
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("actions", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    let seeded = apps::seeded_query_apps(&s.root_apps);
                    s.apply_items(seeded);
                    set_scene_query(s, "saf", false);
                    s.action_panel.open = true;
                    s.action_panel.query.clear();
                    s.action_panel.query.focused = true;
                    s.action_panel.picked = 0;
                }),
                ("theme-search", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    set_scene_query(s, "theme", false);
                }),
                ("clipboard", |s| {
                    load_clipboard_scene(s, ThemeRef::tokyo_night(), 0);
                }),
                ("clipboard-light", |s| {
                    load_clipboard_scene(s, ThemeRef::light(), 2);
                }),
                ("snippets", |s| {
                    load_snippets_scene(s, ThemeRef::tokyo_night(), 0, false);
                }),
                ("snippets-light", |s| {
                    load_snippets_scene(s, ThemeRef::light(), 2, false);
                }),
                ("snippet-edit", |s| {
                    load_snippets_scene(s, ThemeRef::tokyo_night(), 0, true);
                }),
                ("stress", |s| {
                    s.mode = LauncherMode::Root;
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
        let s_clip_store = Arc::clone(&clipboard_store);
        let l_clip_store = clipboard_store;
        let s_clip_rev = Arc::clone(&clipboard_revision);
        let l_clip_rev = clipboard_revision;
        let s_snip_store = Arc::clone(&snippet_store);
        let l_snip_store = snippet_store;
        let l_snip_rev = snippet_revision;
        let s_reg = Arc::clone(&shortcut_registry);
        let l_reg = shortcut_registry;
        let l_tray_slot = Arc::clone(&tray_holder);
        let s_prefs = initial_prefs.clone();
        let l_prefs = initial_prefs.clone();

        let settings_app = settings_app.init(move || SettingsState {
            app_count,
            discovery_ms,
            launcher: l_for_s,
            launcher_placement: launcher_placement(),
            launcher_recorder: ShortcutRecorderModel::from_accel(&s_prefs.launcher_shortcut),
            clipboard_recorder: ShortcutRecorderModel::from_accel(&s_prefs.clipboard_shortcut),
            snippets_recorder: ShortcutRecorderModel::from_accel(&s_prefs.snippets_shortcut),
            prefs: s_prefs,
            data_dir: s_dir,
            persist_prefs,
            theme_cache: RefCell::new(ThemeCache::default()),
            ui: SettingsUiState::default(),
            clipboard_store: s_clip_store,
            clipboard_revision: s_clip_rev,
            snippet_store: s_snip_store,
            shortcut_registry: s_reg,
            expansion_status: ExpansionStatus::IdleNoKeywords,
            post_access_granted: has_post_event_access(),
            input_access_granted: has_input_monitoring_access(),
        });

        let launcher_app = launcher_app
            .init(move || {
                Launcher::new(
                    root_items,
                    l_for_l,
                    s_for_l,
                    l_prefs,
                    l_dir,
                    persist_prefs,
                    l_clip_store,
                    l_clip_rev,
                    l_snip_store,
                    l_snip_rev,
                    l_reg,
                    l_tray_slot,
                )
            })
            .on_focus(|s, focused, tx| {
                if focused {
                    s.recheck_theme_on_show();
                } else {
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

        if !headless {
            let l_tray = launcher_handle.clone();
            let clip_tray = launcher_handle.clone();
            let snip_tray = launcher_handle.clone();
            let c_tray = launcher_handle.clone();
            let s_tray = settings_handle.clone();
            let q_tray = launcher_handle.clone();
            let spec = TraySpec::new("dev.launch.app", "Launch", tray_icon())
                .tooltip(format!(
                    "Launch — {}",
                    format_shortcut_hint(&initial_prefs.launcher_shortcut)
                ))
                .menu(build_tray_menu(&initial_prefs));
            match Tray::new(spec, move |event| match event {
                TrayEvent::Activate { .. } => {
                    if l_tray.is_visible() {
                        l_tray.hide();
                    } else {
                        l_tray.update(|s, tx| {
                            s.recheck_theme_on_show();
                            s.exit_clipboard_mode(Some(tx));
                        });
                        l_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        l_tray.open();
                    }
                }
                TrayEvent::Menu(id) => match id.as_str() {
                    "open" => {
                        l_tray.update(|s, tx| {
                            s.recheck_theme_on_show();
                            s.exit_clipboard_mode(Some(tx));
                        });
                        l_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        l_tray.open();
                    }
                    "clipboard" => {
                        clip_tray.update(|s, tx| {
                            s.recheck_theme_on_show();
                            s.enter_clipboard_mode(Some(tx));
                        });
                        clip_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        clip_tray.open();
                    }
                    "snippets" => {
                        snip_tray.update(|s, tx| {
                            s.recheck_theme_on_show();
                            s.enter_snippets_mode(Some(tx));
                        });
                        snip_tray.place(DisplayTarget::UnderPointer, launcher_placement());
                        snip_tray.open();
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

            launcher_handle.update(|s, _| {
                s.register_startup_shortcuts();
            });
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
    use rune::{Env, Mods, PhysicalInput, PhysicalKeyCode, Runtime, Shell};
    use std::time::Instant;

    fn test_launcher_with_dirs(
        items: Vec<SearchItem>,
        query_text: &str,
        snippet_dir: Option<PathBuf>,
    ) -> Launcher {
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
        let clip_store = Arc::new(Mutex::new(ClipboardStore::in_memory(
            launch_clipboard::sample_items(None),
            None,
            ClipboardConfig::default(),
        )));
        let clip_rev = Arc::new(AtomicU64::new(1));
        let snip_store = Arc::new(Mutex::new(match snippet_dir {
            Some(dir) => SnippetStore::open(dir),
            None => SnippetStore::in_memory(sample_snippets()),
        }));
        let snip_rev = Arc::new(AtomicU64::new(1));
        let reg = Arc::new(Mutex::new(ShortcutRegistry::default()));
        let tray = Arc::new(Mutex::new(None));
        let mut state = Launcher::new(
            items,
            l_app.handle(),
            s_app.handle(),
            UserPrefs::default(),
            PathBuf::new(),
            false,
            clip_store,
            clip_rev,
            snip_store,
            snip_rev,
            reg,
            tray,
        );
        state.fixed_now = Some(scene_fixed_now());
        state.query = TextEdit::new(query_text);
        state.query.focused = true;
        state.recompute_filter_sync();
        state
    }

    fn test_launcher(items: Vec<SearchItem>, query_text: &str) -> Launcher {
        test_launcher_with_dirs(items, query_text, None)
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
        let state = test_launcher(apps::sample_apps(), "adventure");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);

        assert_eq!(rt.state.prefs.theme, ThemeRef::tokyo_night());
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Theme: Adventure"),
            "expected 'adventure' query to select Theme: Adventure"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.prefs.theme, ThemeRef::adventure());
        assert_eq!(rt.shell_request, None);
        assert!(rt.state.query.text.is_empty());

        rt.key(KeyEvent {
            key: Key::Command('t'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.032);
        assert_eq!(rt.state.prefs.theme, ThemeRef::graphite());

        let temp_dir =
            std::env::temp_dir().join(format!("launch-app-theme-{}", std::process::id()));
        let l_app = App::new(AppSpec::<Launcher>::new(
            "Launch",
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            || unreachable!(),
            launcher_view,
        ));
        let prefs = UserPrefs::default();
        let settings_state = SettingsState {
            app_count: 6,
            discovery_ms: 0.4,
            launcher: l_app.handle(),
            launcher_placement: launcher_placement(),
            launcher_recorder: ShortcutRecorderModel::from_accel(&prefs.launcher_shortcut),
            clipboard_recorder: ShortcutRecorderModel::from_accel(&prefs.clipboard_shortcut),
            snippets_recorder: ShortcutRecorderModel::from_accel(&prefs.snippets_shortcut),
            prefs,
            data_dir: temp_dir.clone(),
            persist_prefs: true,
            theme_cache: RefCell::new(ThemeCache::default()),
            ui: SettingsUiState::default(),
            clipboard_store: Arc::new(Mutex::new(ClipboardStore::in_memory(
                Vec::new(),
                None,
                ClipboardConfig::default(),
            ))),
            clipboard_revision: Arc::new(AtomicU64::new(1)),
            snippet_store: Arc::new(Mutex::new(SnippetStore::in_memory(Vec::new()))),
            shortcut_registry: Arc::new(Mutex::new(ShortcutRegistry::default())),
            expansion_status: ExpansionStatus::IdleNoKeywords,
            post_access_granted: true,
            input_access_granted: true,
        };
        let mut s_rt = Runtime::new(
            settings_state,
            settings_view,
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            Env::new(true, 2.0),
        );
        s_rt.frame(0.0);
        assert!(
            s_rt.accessibility_action("settings-nav-themes", rune::accesskit::Action::Click, None),
            "expected Themes sidebar button accessibility click to fire"
        );
        s_rt.frame(0.008);
        let s_tree = s_rt.accessibility_tree();
        assert!(
            s_tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Button && n.label() == Some("Light")),
            "expected Light theme button in Settings accessibility tree"
        );
        assert!(
            s_rt.accessibility_action("theme-light", rune::accesskit::Action::Click, None),
            "expected Light theme button accessibility click to fire"
        );
        s_rt.frame(0.016);
        assert_eq!(s_rt.state.prefs.theme, ThemeRef::light());
        assert_eq!(load_prefs(&temp_dir).theme, ThemeRef::light());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn action_panel_opens_filters_executes_and_escapes() {
        let state = test_launcher(apps::seeded_query_apps(&[]), "saf");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        assert!(!rt.state.is_action_panel_open());
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Safari"),
            "expected 'saf' query to pick Safari"
        );

        // Open action panel via Cmd+K
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert!(rt.state.is_action_panel_open());
        assert!(
            rt.presented("action-panel-row-0")
                .is_some_and(|(rect, _)| rect[3] >= 30.0),
            "expected action panel rows to lay out with non-zero height"
        );

        // Escape closes action panel without closing launcher window
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert!(!rt.state.is_action_panel_open());
        assert_eq!(rt.shell_request, None);

        // Re-open with Cmd+K, filter to "Copy Path", and execute with Enter
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert!(rt.state.is_action_panel_open());

        rt.key(KeyEvent {
            key: Key::Text("Copy Path".into()),
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert_eq!(rt.state.action_panel.query.text, "Copy Path");
        let (_, filtered) = filtered_panel_actions(&rt.state);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].label, "Copy Path");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.080);
        assert!(!rt.state.is_action_panel_open());
        assert!(
            board
                .text()
                .as_deref()
                .is_some_and(|text| text.ends_with("Safari.app")),
            "expected Copy Path action to copy Safari.app path, got {:?}",
            board.text()
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn clipboard_view_filters_pins_deletes_and_copies() {
        let state = test_launcher(apps::sample_apps(), "clipboard");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Clipboard History"),
            "expected 'clipboard' query to select Clipboard History command"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        assert_eq!(rt.shell_request, None);
        assert_eq!(rt.state.clipboard_filtered.len(), 5);

        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.clipboard_filter, ClipboardFilter::Pinned);
        assert_eq!(rt.state.clipboard_filtered.len(), 1);

        for i in 0..5 {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(0.048 + (i as f64) * 0.016);
        }
        assert_eq!(rt.state.clipboard_filter, ClipboardFilter::All);
        assert_eq!(rt.state.clipboard_filtered.len(), 5);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.14);
        assert_eq!(
            rt.state.selected_clipboard_item().map(|i| i.kind),
            Some(ClipboardKind::Link)
        );
        rt.key(KeyEvent {
            key: Key::Command('p'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.16);
        assert!(
            rt.state.selected_clipboard_item().is_some_and(|i| i.pinned),
            "expected Cmd+P to pin the selected link item"
        );

        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.18);
        assert_eq!(rt.state.clipboard_filtered.len(), 4);

        let expected_first = rt.state.selected_clipboard_item().unwrap().content;
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.20);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some(expected_first.as_str())
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));

        rt.shell_request = None;
        rt.update(|s, tx| s.enter_clipboard_mode(Some(tx)));
        rt.frame(0.22);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.24);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_eq!(rt.shell_request, None);

        rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.26);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        rt.key(KeyEvent {
            key: Key::Command('2'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.28);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn snippets_view_create_edit_filter_and_run_with_arguments() {
        let dir = std::env::temp_dir().join(format!("launch-app-snips-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = test_launcher_with_dirs(apps::sample_apps(), "", Some(dir.clone()));
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        // Open Snippets via Cmd+Shift+S
        rt.key(KeyEvent {
            key: Key::Command('s'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Snippets);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));

        // Open New Snippet editor via Cmd+N
        rt.key(KeyEvent {
            key: Key::Command('n'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.032);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Edit(_)));

        // Populate fields & save via Cmd+S
        rt.update(|s, _| {
            if let SnippetSubview::Edit(ed) = &mut s.snippet_subview {
                ed.title.text = "Hello Greeting".to_owned();
                ed.keyword.text = ";hello".to_owned();
                ed.tags.text = "greeting, team".to_owned();
                ed.content.text = "Hello {argument name=\"who\" default=\"World\"}!".to_owned();
                ed.shortcut.shortcut = "alt+shift+h".parse().ok();
            }
        });
        rt.frame(0.048);
        rt.key(KeyEvent {
            key: Key::Command('s'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.064);

        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));
        let persisted = SnippetStore::open(dir.clone());
        assert_eq!(persisted.items().len(), 1);
        assert_eq!(persisted.items()[0].keyword, ";hello");
        assert_eq!(
            persisted.items()[0].shortcut.as_deref(),
            Some("alt+shift+h")
        );

        // Also test finding the snippet in Root search by keyword `;hello`.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.08);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        rt.update(|s, _| {
            s.query.text = ";hello".to_owned();
            s.recompute_filter_sync();
        });
        rt.frame(0.096);
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|i| i.title == "Hello Greeting"),
            "expected ';hello' in Root search to match Hello Greeting snippet"
        );

        // Press Enter -> opens PromptArgs subview with default "World"
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.112);
        assert_eq!(rt.state.mode, LauncherMode::Snippets);
        assert!(matches!(
            rt.state.snippet_subview,
            SnippetSubview::PromptArgs(_)
        ));

        // Replace argument with "Launch" and press Enter -> copies resolved string!
        rt.update(|s, _| {
            if let SnippetSubview::PromptArgs(prompt) = &mut s.snippet_subview {
                prompt.inputs[0].text = "Launch".to_owned();
            }
        });
        rt.frame(0.128);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.144);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some("Hello Launch!")
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortcut_recorder_state_captures_validates_clears_and_cancels() {
        let key_ev = |key: PhysicalKeyCode, mods: Mods, pressed: bool| PhysicalInput::Key {
            key,
            mods,
            consumed_mods: Mods::default(),
            pressed,
            repeat: false,
            text: None,
        };
        let mut model = ShortcutRecorderModel::from_accel("alt+space");
        assert_eq!(model.canonical(), "alt+space");

        model.begin();
        assert!(model.recording);

        // Reject unmodified key press cleanly.
        let step = model.handle_physical(&key_ev(PhysicalKeyCode::KeyA, Mods::default(), true));
        assert_eq!(step, shortcut_ui::RecorderStep::Consumed);
        assert!(model.error.is_some());
        assert!(model.recording);

        // Release KeyA (swallowed)
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::KeyA, Mods::default(), false));

        // Escape cancels recording and keeps prior chord.
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::Escape, Mods::default(), true));
        assert!(!model.recording);
        assert_eq!(model.canonical(), "alt+space");
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::Escape, Mods::default(), false));

        // Record Cmd+Shift+K.
        model.begin();
        let mods = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        let proposed = model.handle_physical(&key_ev(PhysicalKeyCode::KeyK, mods, true));
        let shortcut = match proposed {
            shortcut_ui::RecorderStep::Propose(Some(sc)) => sc,
            other => panic!("expected Propose(Some(_)), got {other:?}"),
        };
        assert_eq!(shortcut.to_string(), "shift+super+k");
        model.finish(Some(shortcut), Ok(()));
        assert_eq!(model.canonical(), "shift+super+k");
        assert!(!model.recording);

        // Release KeyK, then Backspace clears.
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::KeyK, mods, false));
        model.begin();
        let clear =
            model.handle_physical(&key_ev(PhysicalKeyCode::Backspace, Mods::default(), true));
        assert_eq!(clear, shortcut_ui::RecorderStep::Propose(None));
        model.finish(None, Ok(()));
        assert_eq!(model.canonical(), "");
    }
}
