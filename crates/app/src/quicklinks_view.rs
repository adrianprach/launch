//! Quicklinks and web search in the launcher.
//!
//! - Root search: quicklinks are ordinary `SearchItem`s (exact alias ranks first through the
//!   shared alias map); web search rows (`!bang` on top, "Search <engine> for …" last) are
//!   rebuilt from the query on every keystroke.
//! - Inline arguments: Tab (or Space after an exact name/alias) on a quicklink with
//!   `{argument}` placeholders turns the search bar into argument pills, like Raycast.
//! - Search Quicklinks: list + detail, with Create/Edit as a form view.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem};
use launch_quicklinks::{
    ExpandInput, OpenTarget, Quicklink, QuicklinkDraft, QuicklinkIcon, QuicklinkStore, WebRow,
    expand_url, resolve_target, uses_clipboard, uses_selection, web_rows,
};
use launch_snippets::ArgumentSpec;
use nucleo_matcher::{Config, Matcher};
use rune::{
    Color, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, edit_access, el, row,
    spacer, text, text_input,
};

use crate::icons::{Glyph, render_tile_glyph};
use crate::snippets_view::{
    footer_btn, info_row, info_row_mono, keycap_hint, keycap_pair_hint, labeled_input_box,
};
use crate::theme::{MONO_FAMILY, Palette};
use crate::{
    Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_shift_char,
};

/// Tile colour for the web search rows (palette tile 0 = blue in most themes).
pub(crate) const WEB_TILE: usize = 0;
/// Tile colour for the quicklinks commands and settings section.
pub(crate) const QUICKLINKS_TILE: usize = 1;
const ITEM_PREFIX: &str = "quicklink:";

// ----- shared store link ---------------------------------------------------------------------

/// The quicklink store shared by the launcher and Settings. `revision` is bumped on every
/// change so the other side can refresh (the launcher's poll rebuilds its items).
#[derive(Clone)]
pub(crate) struct QuicklinksLink {
    pub(crate) store: Arc<Mutex<QuicklinkStore>>,
    pub(crate) revision: Arc<AtomicU64>,
}

impl QuicklinksLink {
    pub(crate) fn new(store: QuicklinkStore) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            revision: Arc::new(AtomicU64::new(1)),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, QuicklinkStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn bump(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
}

/// Root search items for every quicklink.
pub(crate) fn quicklink_search_items(link: &QuicklinksLink) -> Vec<SearchItem> {
    link.lock()
        .items()
        .iter()
        .map(|q| SearchItem {
            id: ItemId(format!("{ITEM_PREFIX}{}", q.id)),
            kind: ItemKind::QuickLink,
            title: q.name.clone(),
            subtitle: display_template(&q.url_template),
            icon: IconRef::Symbol(icon_symbol(q.icon)),
            keywords: host_keywords(&q.url_template),
            actions: vec![Action::OpenQuicklink(q.id.clone())],
        })
        .collect()
}

/// `quicklink:<id>` → alias, merged into the launcher's alias map (exact alias ranks first).
pub(crate) fn quicklink_aliases(link: &QuicklinksLink) -> Vec<(String, String)> {
    link.lock()
        .items()
        .iter()
        .filter(|q| !q.alias.trim().is_empty())
        .map(|q| (format!("{ITEM_PREFIX}{}", q.id), q.alias.trim().to_owned()))
        .collect()
}

/// Compact template for subtitles: scheme dropped, `{argument name="query"}` → `{query}`.
pub(crate) fn display_template(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let body = template
        .trim()
        .strip_prefix("https://")
        .or_else(|| template.trim().strip_prefix("http://"))
        .unwrap_or(template.trim());
    let mut rest = body;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let inner = &rest[open + 1..open + close];
        let spec = launch_snippets::extract_arguments(&rest[open..=open + close]);
        if let Some(arg) = spec.first() {
            out.push('{');
            out.push_str(&arg.name);
            out.push('}');
        } else {
            out.push('{');
            out.push_str(inner.trim());
            out.push('}');
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn host_keywords(template: &str) -> Vec<String> {
    let t = template.trim();
    let after = t.split_once("://").map_or(t, |(_, r)| r);
    let host = after
        .split(['/', '?', '#', ':', '{'])
        .next()
        .unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        Vec::new()
    } else {
        vec![host.to_owned()]
    }
}

const fn icon_symbol(icon: QuicklinkIcon) -> &'static str {
    match icon {
        QuicklinkIcon::Auto => "ql:auto",
        QuicklinkIcon::Link => "ql:link",
        QuicklinkIcon::Search => "ql:search",
        QuicklinkIcon::Globe => "ql:globe",
        QuicklinkIcon::Code => "ql:code",
        QuicklinkIcon::Terminal => "ql:terminal",
        QuicklinkIcon::Document => "ql:document",
    }
}

fn icon_from_symbol(sym: &str) -> QuicklinkIcon {
    QuicklinkIcon::ALL
        .into_iter()
        .find(|i| icon_symbol(*i) == sym)
        .unwrap_or_default()
}

const fn icon_glyph(icon: QuicklinkIcon) -> Option<Glyph> {
    match icon {
        QuicklinkIcon::Auto => None,
        QuicklinkIcon::Link => Some(Glyph::Link),
        QuicklinkIcon::Search => Some(Glyph::Search),
        QuicklinkIcon::Globe => Some(Glyph::Globe),
        QuicklinkIcon::Code => Some(Glyph::Code),
        QuicklinkIcon::Terminal => Some(Glyph::Terminal),
        QuicklinkIcon::Document => Some(Glyph::Document),
    }
}

/// Stable tile colour from the name, so a quicklink keeps its colour across lists.
pub(crate) fn tile_idx_for(name: &str) -> usize {
    name.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    }) % 6
}

/// A quicklink's icon tile: its glyph, or the first letter of its name for `Auto`.
pub(crate) fn render_quicklink_tile(
    icon: QuicklinkIcon,
    name: &str,
    size: f32,
    radius: f32,
    p: &Palette,
) -> El {
    let (bg, fg) = p.tile_pair(tile_idx_for(name));
    if let Some(glyph) = icon_glyph(icon) {
        return render_tile_glyph(glyph, size, radius, bg, fg);
    }
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('•')
        .to_uppercase()
        .to_string();
    el().size(size, size)
        .shrink()
        .radius(radius)
        .fill(bg)
        .center()
        .child(
            text(letter)
                .font(TextStyle::new((size * 0.52).round(), 600.0))
                .color(fg),
        )
}

/// Root-list icon for quicklink and web rows (`None` for any other item).
pub(crate) fn root_item_tile(item: &SearchItem, size: f32, p: &Palette) -> Option<El> {
    match item.kind {
        ItemKind::QuickLink => {
            let icon = match item.icon {
                IconRef::Symbol(sym) => icon_from_symbol(sym),
                _ => QuicklinkIcon::Auto,
            };
            Some(render_quicklink_tile(icon, &item.title, size, 6.0, p))
        }
        ItemKind::WebSearch => {
            let (bg, fg) = p.tile_pair(WEB_TILE);
            Some(render_tile_glyph(Glyph::Globe, size, 6.0, bg, fg))
        }
        _ => None,
    }
}

fn web_item(row: &WebRow) -> SearchItem {
    let action = match row {
        WebRow::Suggestion { bang } => Action::CompleteQuery(format!("!{} ", bang.trigger)),
        _ => Action::OpenUrl(row.url().unwrap_or_default()),
    };
    SearchItem {
        id: ItemId(row.id()),
        kind: ItemKind::WebSearch,
        title: row.title(),
        subtitle: row.subtitle(),
        icon: IconRef::Symbol("web"),
        keywords: Vec::new(),
        actions: vec![action],
    }
}

// ----- launcher-side state -------------------------------------------------------------------

/// Inline argument pills for one quicklink (root search bar).
#[derive(Clone, Debug)]
pub(crate) struct ArgPrompt {
    pub(crate) id: String,
    pub(crate) specs: Vec<ArgumentSpec>,
    pub(crate) inputs: Vec<TextEdit>,
    pub(crate) active: usize,
}

impl ArgPrompt {
    fn new(q: &Quicklink) -> Self {
        let specs = q.arguments();
        let inputs = specs.iter().map(|_| TextEdit::new("")).collect();
        Self {
            id: q.id.clone(),
            specs,
            inputs,
            active: 0,
        }
    }

    pub(crate) fn focus(&mut self, idx: usize, tx: Option<&mut Tx>) {
        if self.inputs.is_empty() {
            return;
        }
        let target = idx % self.inputs.len();
        self.active = target;
        for (i, input) in self.inputs.iter_mut().enumerate() {
            input.focused = i == target;
        }
        if let Some(tx) = tx {
            tx.focus_when_shown(arg_key(target), false);
        }
    }

    /// Typed values only; empty pills fall back to the argument's default.
    pub(crate) fn values(&self) -> HashMap<String, String> {
        self.specs
            .iter()
            .zip(&self.inputs)
            .filter(|(_, input)| !input.text.trim().is_empty())
            .map(|(spec, input)| (spec.name.clone(), input.text.trim().to_owned()))
            .collect()
    }
}

fn arg_key(idx: usize) -> String {
    format!("ql-arg-{idx}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum EditField {
    #[default]
    Name,
    Url,
    Alias,
}

impl EditField {
    const fn next(self) -> Self {
        match self {
            EditField::Name => EditField::Url,
            EditField::Url => EditField::Alias,
            EditField::Alias => EditField::Name,
        }
    }

    const fn prev(self) -> Self {
        match self {
            EditField::Name => EditField::Alias,
            EditField::Url => EditField::Name,
            EditField::Alias => EditField::Url,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            EditField::Name => "ql-edit-name",
            EditField::Url => "ql-edit-url",
            EditField::Alias => "ql-edit-alias",
        }
    }
}

/// Create / edit form.
#[derive(Clone, Debug)]
pub(crate) struct QuicklinkEditor {
    pub(crate) editing_id: Option<String>,
    pub(crate) name: TextEdit,
    pub(crate) url: TextEdit,
    pub(crate) alias: TextEdit,
    /// `(bundle id or path, display name)`; `None` = default browser.
    pub(crate) open_with: Option<(String, String)>,
    pub(crate) icon: QuicklinkIcon,
    pub(crate) active: EditField,
    pub(crate) error: Option<String>,
    /// Cancel returns to root search instead of the quicklinks list.
    pub(crate) from_root: bool,
}

impl QuicklinkEditor {
    fn new(q: Option<&Quicklink>, from_root: bool) -> Self {
        let mut ed = match q {
            Some(q) => Self {
                editing_id: Some(q.id.clone()),
                name: TextEdit::new(&q.name),
                url: TextEdit::new(&q.url_template),
                alias: TextEdit::new(&q.alias),
                open_with: q.open_with.clone().map(|id| {
                    let label = q.open_with_label().unwrap_or_else(|| id.clone());
                    (id, label)
                }),
                icon: q.icon,
                active: EditField::Name,
                error: None,
                from_root,
            },
            None => Self {
                editing_id: None,
                name: TextEdit::new(""),
                url: TextEdit::new(""),
                alias: TextEdit::new(""),
                open_with: None,
                icon: QuicklinkIcon::Auto,
                active: EditField::Name,
                error: None,
                from_root,
            },
        };
        ed.name.focused = true;
        ed
    }

    pub(crate) fn focus(&mut self, field: EditField, tx: Option<&mut Tx>) {
        self.active = field;
        self.name.focused = field == EditField::Name;
        self.url.focused = field == EditField::Url;
        self.alias.focused = field == EditField::Alias;
        if let Some(tx) = tx {
            tx.focus_when_shown(field.key(), false);
        }
    }

    fn draft(&self) -> QuicklinkDraft {
        QuicklinkDraft {
            name: self.name.text.clone(),
            url_template: self.url.text.clone(),
            open_with: self.open_with.as_ref().map(|(id, _)| id.clone()),
            open_with_name: self.open_with.as_ref().map(|(_, name)| name.clone()),
            icon: self.icon,
            alias: self.alias.text.clone(),
        }
    }

    pub(crate) fn clear_focus(&mut self) {
        self.name.focused = false;
        self.url.focused = false;
        self.alias.focused = false;
    }
}

/// Launcher-side quicklinks UI state (lives in `Launcher::ql`).
pub(crate) struct QuicklinksUi {
    pub(crate) prompt: Option<ArgPrompt>,
    pub(crate) query: TextEdit,
    pub(crate) filtered: Vec<usize>,
    pub(crate) picked: usize,
    pub(crate) editor: Option<Box<QuicklinkEditor>>,
    /// One-line error shown in the action bar (e.g. a URL that couldn't be opened).
    pub(crate) flash: Option<String>,
    matcher: RefCell<Matcher>,
}

impl Default for QuicklinksUi {
    fn default() -> Self {
        Self {
            prompt: None,
            query: TextEdit::new(""),
            filtered: Vec::new(),
            picked: 0,
            editor: None,
            flash: None,
            matcher: RefCell::new(Matcher::new(Config::DEFAULT)),
        }
    }
}

impl QuicklinksUi {
    pub(crate) fn clear_focus(&mut self) {
        self.query.focused = false;
        if let Some(prompt) = &mut self.prompt {
            for input in &mut prompt.inputs {
                input.focused = false;
            }
        }
        if let Some(ed) = &mut self.editor {
            ed.clear_focus();
        }
    }
}

impl Launcher {
    pub(crate) fn quicklink(&self, id: &str) -> Option<Quicklink> {
        self.ql_link.lock().get_by_id(id).cloned()
    }

    /// Rebuilds the web rows for the current root query (cheap; runs on every keystroke).
    pub(crate) fn refresh_web_rows(&mut self) {
        let settings = self.ql_link.lock().settings().clone();
        let rows = web_rows(
            &self.query.text,
            settings.default_engine,
            &settings.custom_engine_url,
            settings.show_web_fallback,
        );
        self.web_top = rows.top.iter().map(web_item).collect();
        self.web_bottom = rows.fallback.iter().map(web_item).collect();
    }

    /// The quicklink the current selection refers to (prompt, root row or list row).
    pub(crate) fn selected_quicklink_id(&self) -> Option<String> {
        match self.mode {
            LauncherMode::Root => {
                if let Some(prompt) = &self.ql.prompt {
                    return Some(prompt.id.clone());
                }
                match self.picked_app_item()?.actions.first() {
                    Some(Action::OpenQuicklink(id)) => Some(id.clone()),
                    _ => None,
                }
            }
            LauncherMode::Quicklinks if self.ql.editor.is_none() => self
                .ql
                .filtered
                .get(self.ql.picked)
                .and_then(|&idx| self.ql_link.lock().get(idx).map(|q| q.id.clone())),
            _ => None,
        }
    }

    /// Enter on a quicklink: open it, or ask for its arguments inline first.
    pub(crate) fn begin_quicklink(&mut self, id: &str, tx: &mut Tx) {
        let Some(q) = self.quicklink(id) else {
            return;
        };
        if q.arguments().is_empty() {
            self.open_quicklink_now(&q, &HashMap::new(), None, tx);
        } else {
            self.enter_quicklink_prompt(&q, 0, Some(tx));
        }
    }

    pub(crate) fn enter_quicklink_prompt(
        &mut self,
        q: &Quicklink,
        idx: usize,
        tx: Option<&mut Tx>,
    ) {
        if self.mode != LauncherMode::Root {
            self.mode = LauncherMode::Root;
            self.query = TextEdit::new(&q.name);
            self.recompute_filter_sync();
        }
        self.action_panel.close();
        self.clear_all_field_focus();
        self.ql.prompt = Some(ArgPrompt::new(q));
        self.ql.flash = None;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            if let Some(prompt) = self.ql.prompt.as_mut() {
                prompt.focus(idx, Some(tx));
            }
        } else if let Some(prompt) = self.ql.prompt.as_mut() {
            prompt.focus(idx, None);
        }
    }

    pub(crate) fn exit_quicklink_prompt(&mut self, tx: Option<&mut Tx>) {
        self.ql.prompt = None;
        self.clear_all_field_focus();
        self.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn confirm_quicklink_prompt(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.ql.prompt.clone() else {
            return;
        };
        let Some(q) = self.quicklink(&prompt.id) else {
            self.exit_quicklink_prompt(Some(tx));
            return;
        };
        self.open_quicklink_now(&q, &prompt.values(), None, tx);
    }

    /// Expands `q`'s template. The clipboard is read only when the template uses it.
    /// `{selection}` is the text selected last on Linux (the primary selection); elsewhere it
    /// resolves to empty text: reading another app's selection needs the Accessibility API,
    /// whose Rust bindings are `unsafe`.
    pub(crate) fn expand_quicklink(&self, q: &Quicklink, args: &HashMap<String, String>) -> String {
        let now = self.current_now();
        let clipboard = if !uses_clipboard(&q.url_template) {
            None
        } else if cfg!(test) || rune::is_headless() {
            self.fixed_now.as_ref().map(|_| "clipboard".to_owned())
        } else {
            crate::clipboard_text()
        };
        let selection = (uses_selection(&q.url_template) && !cfg!(test) && !rune::is_headless())
            .then(selected_text)
            .flatten();
        let snippets = Arc::clone(&self.snippet_store);
        let lookup = move |name: &str| {
            let store = snippets.lock().unwrap_or_else(|e| e.into_inner());
            store.find_by_name(name).map(|s| s.content.clone())
        };
        expand_url(
            &q.url_template,
            &ExpandInput {
                now: &now,
                arguments: args,
                clipboard: clipboard.as_deref(),
                selection: selection.as_deref(),
                snippet_lookup: Some(&lookup),
            },
        )
    }

    pub(crate) fn open_quicklink_now(
        &mut self,
        q: &Quicklink,
        args: &HashMap<String, String>,
        app_override: Option<String>,
        tx: &mut Tx,
    ) {
        let expanded = self.expand_quicklink(q, args);
        let Some(target) = resolve_target(&expanded) else {
            self.ql.flash = Some(format!("Can't open \u{201c}{expanded}\u{201d}"));
            return;
        };
        let app = app_override.or_else(|| q.open_with.clone());
        match crate::url_open::open(&target, app.as_deref()) {
            Ok(()) => {
                self.record_recent(&format!("{ITEM_PREFIX}{}", q.id));
                self.ql.prompt = None;
                self.ql.flash = None;
                crate::reset_and_close_launching(self, tx);
            }
            Err(err) => self.ql.flash = Some(err),
        }
    }

    /// Opens a web search row's URL (explicit user action only).
    pub(crate) fn open_web_url(&mut self, url: &str, tx: &mut Tx) {
        match crate::url_open::open(&OpenTarget::Url(url.to_owned()), None) {
            Ok(()) => crate::reset_and_close_launching(self, tx),
            Err(err) => self.ql.flash = Some(err),
        }
    }

    pub(crate) fn complete_query(&mut self, text_value: &str, tx: &mut Tx) {
        self.query = TextEdit::new(text_value);
        self.query.focused = true;
        self.request_filter();
        tx.focus_when_shown("query", false);
    }

    pub(crate) fn open_quicklink_with_picker(&mut self, id: &str, tx: &mut Tx) {
        let Some(q) = self.quicklink(id) else {
            return;
        };
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            if cfg!(test) || rune::is_headless() {
                return;
            }
            self.picking_file = true;
            let options = crate::platform_dialogs::app_dialog("Open Quicklink With");
            tx.open_file(options, move |s: &mut Launcher, result, tx| {
                s.picking_file = false;
                if let Ok(Some(path)) = result {
                    let args =
                        s.ql.prompt
                            .as_ref()
                            .filter(|p| p.id == q.id)
                            .map(ArgPrompt::values)
                            .unwrap_or_default();
                    s.open_quicklink_now(&q, &args, Some(path.display().to_string()), tx);
                    return;
                }
                s.open_me(tx);
                s.refocus_active_input(Some(tx));
            });
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let Some((bundle_id, _name)) =
                crate::platform_dialogs::pick_application("Open Quicklink With")
            else {
                return;
            };
            let args = self
                .ql
                .prompt
                .as_ref()
                .filter(|p| p.id == q.id)
                .map(ArgPrompt::values)
                .unwrap_or_default();
            self.open_quicklink_now(&q, &args, Some(bundle_id), tx);
        }
    }

    pub(crate) fn copy_quicklink_url(&mut self, id: &str, tx: &mut Tx) {
        let Some(q) = self.quicklink(id) else {
            return;
        };
        let args = self
            .ql
            .prompt
            .as_ref()
            .filter(|p| p.id == q.id)
            .map(ArgPrompt::values)
            .unwrap_or_default();
        let url = self.expand_quicklink(&q, &args);
        tx.copy(url);
        self.ql.prompt = None;
        crate::reset_and_close(self, tx);
    }

    pub(crate) fn duplicate_quicklink(&mut self, id: &str) {
        let copy = self
            .ql_link
            .lock()
            .duplicate(id, launch_quicklinks::now_unix_secs());
        if let Some(copy) = copy {
            self.on_quicklinks_changed();
            self.select_browse_quicklink(&copy.id);
        }
    }

    pub(crate) fn delete_quicklink(&mut self, id: &str) {
        let prev = self.ql.picked;
        if self.ql_link.lock().delete(id) {
            if self.ql.prompt.as_ref().is_some_and(|p| p.id == id) {
                self.ql.prompt = None;
            }
            self.on_quicklinks_changed();
            self.ql.picked = prev.min(self.ql.filtered.len().saturating_sub(1));
        }
    }

    /// Rebuilds root items and the list after a store change, and tells Settings.
    pub(crate) fn on_quicklinks_changed(&mut self) {
        self.seen_quicklink_revision = self.ql_link.bump();
        self.refresh_items_from_prefs();
        self.recompute_quicklinks_filter();
        self.settings.update(|_, _| {});
    }

    // ----- Search Quicklinks mode ------------------------------------------------------------

    pub(crate) fn recompute_quicklinks_filter(&mut self) {
        let filtered = self
            .ql_link
            .lock()
            .search(&mut self.ql.matcher.borrow_mut(), &self.ql.query.text);
        self.ql.filtered = filtered;
        self.ql.picked = self.ql.picked.min(self.ql.filtered.len().saturating_sub(1));
    }

    fn select_browse_quicklink(&mut self, id: &str) {
        let pos = {
            let store = self.ql_link.lock();
            self.ql
                .filtered
                .iter()
                .position(|&idx| store.get(idx).is_some_and(|q| q.id == id))
        };
        if let Some(pos) = pos {
            self.ql.picked = pos;
        }
    }

    pub(crate) fn enter_quicklinks_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Quicklinks;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.ql.flash = None;
        self.clear_all_field_focus();
        self.ql.query.clear();
        self.ql.query.focused = true;
        self.ql.picked = 0;
        self.recompute_quicklinks_filter();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ql-query", false);
        }
    }

    pub(crate) fn exit_quicklinks_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.ql.editor = None;
        self.ql.flash = None;
        self.clear_all_field_focus();
        self.ql.query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn open_picked_browse_quicklink(&mut self, tx: &mut Tx) {
        if let Some(id) = self.selected_quicklink_id() {
            self.begin_quicklink(&id, tx);
        }
    }

    // ----- create / edit form ----------------------------------------------------------------

    pub(crate) fn open_quicklink_editor(&mut self, id: Option<&str>, tx: Option<&mut Tx>) {
        let from_root = self.mode == LauncherMode::Root;
        let existing = id.and_then(|id| self.quicklink(id));
        if id.is_some() && existing.is_none() {
            return;
        }
        if from_root {
            // Prepare the list so Save lands on it even when we came from root search.
            self.ql.query.clear();
            self.recompute_quicklinks_filter();
        }
        self.mode = LauncherMode::Quicklinks;
        self.action_panel.close();
        self.ql.prompt = None;
        self.ql.flash = None;
        self.clear_all_field_focus();
        let mut ed = QuicklinkEditor::new(existing.as_ref(), from_root);
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            ed.focus(EditField::Name, Some(tx));
        }
        self.ql.editor = Some(Box::new(ed));
    }

    pub(crate) fn cancel_quicklink_editor(&mut self, tx: Option<&mut Tx>) {
        let from_root = self.ql.editor.as_ref().is_some_and(|e| e.from_root);
        self.ql.editor = None;
        if from_root {
            self.exit_quicklinks_mode(tx);
        } else {
            self.clear_all_field_focus();
            self.ql.query.focused = true;
            if let Some(tx) = tx {
                tx.focus_when_shown("ql-query", false);
            }
        }
    }

    pub(crate) fn save_quicklink_editor(&mut self, tx: &mut Tx) {
        let Some(ed) = self.ql.editor.as_ref() else {
            return;
        };
        let draft = ed.draft();
        let now = launch_quicklinks::now_unix_secs();
        let result = {
            let mut store = self.ql_link.lock();
            match ed.editing_id.as_deref() {
                Some(id) => store.update(id, draft, now),
                None => store.create(draft, now),
            }
        };
        match result {
            Ok(saved) => {
                self.ql.editor = None;
                self.ql.query.clear();
                self.on_quicklinks_changed();
                self.select_browse_quicklink(&saved.id);
                self.clear_all_field_focus();
                self.ql.query.focused = true;
                tx.focus_when_shown("ql-query", false);
            }
            Err(err) => {
                if let Some(ed) = self.ql.editor.as_mut() {
                    ed.error = Some(err);
                }
            }
        }
    }

    pub(crate) fn pick_editor_app(&mut self, tx: &mut Tx) {
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = tx;
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            if cfg!(test) || rune::is_headless() {
                return;
            }
            self.picking_file = true;
            let options = crate::platform_dialogs::app_dialog("Open Quicklink With");
            tx.open_file(options, |s: &mut Launcher, result, tx| {
                s.picking_file = false;
                if let Ok(Some(path)) = result
                    && let Some(ed) = s.ql.editor.as_deref_mut()
                {
                    ed.open_with = Some(crate::platform_dialogs::picked_app(&path));
                }
                s.open_me(tx);
                s.refocus_active_input(Some(tx));
            });
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let Some((bundle_id, name)) =
                crate::platform_dialogs::pick_application("Open Quicklink With")
            else {
                return;
            };
            if let Some(ed) = self.ql.editor.as_mut() {
                ed.open_with = Some((bundle_id, name));
            }
        }
    }
}

/// The text selected in the app the user came from, where the desktop shares it.
fn selected_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        launch_clipboard::read_selected_text()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

// ----- ⌘K actions ----------------------------------------------------------------------------

/// Action panel entries for quicklink `id` (root row, prompt, or list).
pub(crate) fn quicklink_panel_actions(s: &Launcher, id: &str) -> (String, Vec<PanelActionItem>) {
    let title = s
        .quicklink(id)
        .map_or_else(|| "Quicklink".to_owned(), |q| q.name);
    let id = id.to_owned();
    let item = |pid: PanelActionId, group: u8, label: &str, keycaps: &'static [&'static str]| {
        PanelActionItem {
            id: pid,
            group,
            label: label.to_owned(),
            keycaps,
            destructive: false,
        }
    };
    let mut actions = vec![
        item(
            PanelActionId::QlOpen(id.clone()),
            0,
            "Open Quicklink",
            &["↵"],
        ),
        item(
            PanelActionId::QlOpenWith(id.clone()),
            0,
            "Open With…",
            &["⌘", "O"],
        ),
        item(
            PanelActionId::QlCopyUrl(id.clone()),
            0,
            "Copy URL",
            &["⌘", "⇧", "C"],
        ),
        item(
            PanelActionId::QlEdit(id.clone()),
            1,
            "Edit Quicklink",
            &["⌘", "E"],
        ),
        item(
            PanelActionId::QlDuplicate(id.clone()),
            1,
            "Duplicate Quicklink",
            &["⌘", "D"],
        ),
    ];
    if s.mode == LauncherMode::Quicklinks {
        actions.push(item(
            PanelActionId::QlNew,
            1,
            "Create Quicklink",
            &["⌘", "N"],
        ));
    }
    actions.push(PanelActionItem {
        id: PanelActionId::QlDelete(id),
        group: 2,
        label: "Delete Quicklink".to_owned(),
        keycaps: if s.mode == LauncherMode::Quicklinks {
            &["⌘", "⌫"]
        } else {
            &[]
        },
        destructive: true,
    });
    (title, actions)
}

/// Action panel entries for a web search row.
pub(crate) fn web_panel_actions(item: &SearchItem) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    match item.actions.first() {
        Some(Action::OpenUrl(url)) => {
            actions.push(PanelActionItem {
                id: PanelActionId::WebOpen(url.clone()),
                group: 0,
                label: "Open in Browser".to_owned(),
                keycaps: &["↵"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::WebCopyUrl(url.clone()),
                group: 0,
                label: "Copy URL".to_owned(),
                keycaps: &["⌘", "⇧", "C"],
                destructive: false,
            });
        }
        Some(Action::CompleteQuery(_)) => actions.push(PanelActionItem {
            id: PanelActionId::RootExecutePicked { alt: false },
            group: 0,
            label: "Use Bang".to_owned(),
            keycaps: &["↵"],
            destructive: false,
        }),
        _ => {}
    }
    actions.push(PanelActionItem {
        id: PanelActionId::OpenSettings,
        group: 1,
        label: "Web Search Settings".to_owned(),
        keycaps: &["⌘", ","],
        destructive: false,
    });
    (item.title.clone(), actions)
}

/// Runs a quicklink ⌘K action.
pub(crate) fn execute_quicklink_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::QlOpen(id) => {
            if s.ql.prompt.as_ref().is_some_and(|p| p.id == id) {
                s.confirm_quicklink_prompt(tx);
            } else {
                s.begin_quicklink(&id, tx);
            }
        }
        PanelActionId::QlOpenWith(id) => s.open_quicklink_with_picker(&id, tx),
        PanelActionId::QlCopyUrl(id) => s.copy_quicklink_url(&id, tx),
        PanelActionId::QlEdit(id) => s.open_quicklink_editor(Some(&id), Some(tx)),
        PanelActionId::QlDuplicate(id) => {
            if s.mode != LauncherMode::Quicklinks {
                s.enter_quicklinks_mode(Some(tx));
            }
            s.duplicate_quicklink(&id);
        }
        PanelActionId::QlDelete(id) => s.delete_quicklink(&id),
        PanelActionId::QlNew => s.open_quicklink_editor(None, Some(tx)),
        PanelActionId::WebOpen(url) => s.open_web_url(&url, tx),
        PanelActionId::WebCopyUrl(url) => {
            tx.copy(url);
            crate::reset_and_close(s, tx);
        }
        _ => {}
    }
}

// ----- keyboard ------------------------------------------------------------------------------

/// Quicklink shortcuts from the root query field. Returns true when handled.
pub(crate) fn handle_root_quicklink_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
    let picked_ql = s.selected_quicklink_id();
    if ev.key == Key::Tab && plain && !ev.mods.shift {
        if let Some(q) = picked_ql.as_deref().and_then(|id| s.quicklink(id))
            && !q.arguments().is_empty()
        {
            s.enter_quicklink_prompt(&q, 0, Some(tx));
            return true;
        }
        return false;
    }
    if plain && matches!(&ev.key, Key::Text(t) if t == " ") {
        let typed = s.query.text.trim().to_lowercase();
        if !typed.is_empty() && s.query.text.len() == s.query.text.trim_end().len() {
            let hit = s
                .ql_link
                .lock()
                .items()
                .iter()
                .find(|q| {
                    !q.arguments().is_empty()
                        && (q.alias.eq_ignore_ascii_case(&typed) || q.name.to_lowercase() == typed)
                })
                .cloned();
            if let Some(q) = hit {
                s.enter_quicklink_prompt(&q, 0, Some(tx));
                return true;
            }
        }
        return false;
    }
    let Some(id) = picked_ql else {
        if is_cmd_shift_char(ev, 'c')
            && let Some(Action::OpenUrl(url)) =
                s.picked_app_item().and_then(|i| i.actions.first()).cloned()
        {
            tx.copy(url);
            crate::reset_and_close(s, tx);
            return true;
        }
        return false;
    };
    if is_cmd_char(ev, 'e') {
        s.open_quicklink_editor(Some(&id), Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'd') {
        s.enter_quicklinks_mode(Some(tx));
        s.duplicate_quicklink(&id);
        return true;
    }
    if is_cmd_char(ev, 'o') {
        s.open_quicklink_with_picker(&id, tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_quicklink_url(&id, tx);
        return true;
    }
    false
}

pub(crate) fn handle_prompt_key(
    s: &mut Launcher,
    idx: Option<usize>,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    let plain = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if ev.key == Key::Tab && plain {
        if let Some(prompt) = s.ql.prompt.as_mut() {
            let n = prompt.inputs.len().max(1);
            let cur = idx.unwrap_or(prompt.active).min(n - 1);
            let next = if ev.mods.shift {
                (cur + n - 1) % n
            } else {
                (cur + 1) % n
            };
            prompt.focus(next, Some(tx));
        }
        return true;
    }
    if ev.key == Key::Escape {
        s.exit_quicklink_prompt(Some(tx));
        return true;
    }
    if let Some(idx) = idx
        && ev.key == Key::Backspace
        && plain
        && s.ql
            .prompt
            .as_ref()
            .and_then(|p| p.inputs.get(idx))
            .is_some_and(|input| input.text.is_empty())
    {
        if idx == 0 {
            s.exit_quicklink_prompt(Some(tx));
        } else if let Some(prompt) = s.ql.prompt.as_mut() {
            prompt.focus(idx - 1, Some(tx));
        }
        return true;
    }
    if let Some(id) = s.ql.prompt.as_ref().map(|p| p.id.clone()) {
        if is_cmd_char(ev, 'o') {
            s.open_quicklink_with_picker(&id, tx);
            return true;
        }
        if is_cmd_shift_char(ev, 'c') {
            s.copy_quicklink_url(&id, tx);
            return true;
        }
        if is_cmd_char(ev, 'e') {
            s.open_quicklink_editor(Some(&id), Some(tx));
            return true;
        }
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    false
}

pub(crate) fn handle_browse_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let n = s.ql.filtered.len();
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if crate::is_nav_down(ev, s.prefs.nav_style) {
        if n > 0 {
            s.ql.picked = (s.ql.picked + 1) % n;
            tx.scroll_into_view(format!("ql-row-{}", s.ql.picked));
        }
        return true;
    }
    if crate::is_nav_up(ev, s.prefs.nav_style) {
        if n > 0 {
            s.ql.picked = (s.ql.picked + n - 1) % n;
            tx.scroll_into_view(format!("ql-row-{}", s.ql.picked));
        }
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.open_quicklink_editor(None, Some(tx));
        return true;
    }
    if let Some(id) = s.selected_quicklink_id() {
        if is_cmd_char(ev, 'e') {
            s.open_quicklink_editor(Some(&id), Some(tx));
            return true;
        }
        if is_cmd_char(ev, 'd') {
            s.duplicate_quicklink(&id);
            return true;
        }
        if is_cmd_char(ev, 'o') {
            s.open_quicklink_with_picker(&id, tx);
            return true;
        }
        if is_cmd_shift_char(ev, 'c') {
            s.copy_quicklink_url(&id, tx);
            return true;
        }
        if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
            s.delete_quicklink(&id);
            return true;
        }
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    if ev.key == Key::Escape {
        if s.ql.query.text.is_empty() {
            s.exit_quicklinks_mode(Some(tx));
        } else {
            s.ql.query.clear();
            s.ql.picked = 0;
            s.recompute_quicklinks_filter();
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

pub(crate) fn handle_editor_key(
    s: &mut Launcher,
    field: Option<EditField>,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if is_cmd_char(ev, 's') {
        s.save_quicklink_editor(tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        if let Some(ed) = s.ql.editor.as_mut() {
            let cur = field.unwrap_or(ed.active);
            let next = if ev.mods.shift {
                cur.prev()
            } else {
                cur.next()
            };
            ed.focus(next, Some(tx));
        }
        return true;
    }
    if ev.key == Key::Escape {
        s.cancel_quicklink_editor(Some(tx));
        return true;
    }
    false
}

// ----- rendering: root search bar ------------------------------------------------------------

fn pill_box(focused: bool, scale: f32, p: &Palette) -> El {
    row()
        .h((28.0 * scale).round())
        .w((132.0 * scale).round())
        .px(10.0)
        .center_y()
        .radius(7.0)
        .fill(p.surface)
        .border(1.0, if focused { p.accent } else { p.border })
}

/// Faint argument pills to the right of the query when a quicklink with arguments is
/// highlighted. Clicking one starts filling that argument.
pub(crate) fn render_hint_pills(s: &Launcher, scale: f32, p: &Palette) -> Option<El> {
    if s.ql.prompt.is_some() {
        return None;
    }
    let id = s.selected_quicklink_id()?;
    let q = s.quicklink(&id)?;
    let specs = q.arguments();
    if specs.is_empty() {
        return None;
    }
    let mut pills = row().gap(6.0).center_y();
    for (idx, spec) in specs.iter().take(3).enumerate() {
        let qid = q.id.clone();
        pills = pills.child(
            pill_box(false, scale, p)
                .key(format!("ql-hint-pill-{idx}"))
                .role("button")
                .label(format!("Fill {}", spec.name))
                .hover(p.hover)
                .on_press_tx(move |s: &mut Launcher, tx| {
                    if let Some(q) = s.quicklink(&qid) {
                        s.enter_quicklink_prompt(&q, idx, Some(tx));
                    }
                })
                .child(
                    text(spec.name.clone())
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint)
                        .truncate(),
                ),
        );
    }
    Some(pills)
}

/// The search bar while filling arguments: quicklink chip, then one pill per argument.
pub(crate) fn render_prompt_header(
    s: &Launcher,
    prompt: &ArgPrompt,
    scale: f32,
    p: &Palette,
) -> El {
    let q = s.quicklink(&prompt.id);
    let name = q.as_ref().map_or_else(String::new, |q| q.name.clone());
    let icon = q.as_ref().map_or(QuicklinkIcon::Auto, |q| q.icon);
    let chip = row()
        .key("ql-prompt-chip")
        .role("button")
        .label(format!("{name}, back to search"))
        .h((30.0 * scale).round())
        .max_w((220.0 * scale).round())
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .fill(p.hover)
        .on_press_tx(|s: &mut Launcher, tx| s.exit_quicklink_prompt(Some(tx)))
        .child(render_quicklink_tile(
            icon,
            &name,
            (18.0 * scale).round(),
            5.0,
            p,
        ))
        .child(
            text(name)
                .font(TextStyle::new(14.0 * scale, 500.0))
                .color(p.text)
                .truncate(),
        );

    let mut header = row()
        .key("header")
        .h((56.0 * scale).round())
        .px(18.0)
        .gap(8.0)
        .center_y()
        .window_drag()
        .child(chip);

    let input_style = TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale);
    for (idx, (spec, input)) in prompt.specs.iter().zip(&prompt.inputs).enumerate() {
        let placeholder = match &spec.default {
            Some(d) if !d.is_empty() => format!("{} ({d})", spec.name),
            _ => spec.name.clone(),
        };
        header = header.child(
            pill_box(idx == prompt.active, scale, p).child(
                text_input(input, input_style)
                    .key(arg_key(idx))
                    .label(spec.name.clone())
                    .single_line()
                    .w_full()
                    .color(p.text)
                    .placeholder(placeholder, p.text_faint)
                    .on_edit(edit_access(move |s: &mut Launcher| {
                        match s.ql.prompt.as_mut().and_then(|pr| pr.inputs.get_mut(idx)) {
                            Some(input) => input,
                            None => &mut s.query,
                        }
                    }))
                    .on_input_key(move |s, ev, tx| handle_prompt_key(s, Some(idx), ev, tx))
                    .on_submit(|s: &mut Launcher, tx| s.confirm_quicklink_prompt(tx)),
            ),
        );
    }
    header.child(spacer())
}

/// Body under the argument pills: the quicklink and a live preview of the URL.
pub(crate) fn render_prompt_body(s: &Launcher, prompt: &ArgPrompt, scale: f32, p: &Palette) -> El {
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let Some(q) = s.quicklink(&prompt.id) else {
        return el().grow(1.0);
    };
    let expanded = s.expand_quicklink(&q, &prompt.values());
    let opens_with = q
        .open_with_label()
        .unwrap_or_else(|| "Default browser".to_owned());
    let ql_row = row()
        .key("ql-prompt-row")
        .role("option")
        .label(q.name.clone())
        .h(row_h)
        .w_full()
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .center_y()
        .fill(p.hover)
        .child(render_quicklink_tile(
            q.icon,
            &q.name,
            (22.0 * scale).round(),
            6.0,
            p,
        ))
        .child(
            text(q.name.clone())
                .font(TextStyle::new(14.0 * scale, 500.0))
                .color(p.text)
                .truncate(),
        )
        .child(
            text(display_template(&q.url_template))
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_faint)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(spacer())
        .child(
            text("Quicklink")
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_faint),
        );

    let preview = col()
        .key("ql-prompt-preview")
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Opens")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(spacer())
                .child(
                    text(opens_with)
                        .font(TextStyle::new(12.0 * scale, 400.0))
                        .color(p.text_faint),
                ),
        )
        .child(
            text(expanded)
                .font(
                    TextStyle::new(12.5 * scale, 400.0)
                        .lh(18.5 * scale)
                        .family(MONO_FAMILY),
                )
                .color(p.text)
                .wrap(),
        );

    let hints = row()
        .w_full()
        .px(4.0)
        .gap(14.0)
        .center_y()
        .child(keycap_hint("Tab", "Next argument", scale, p))
        .child(keycap_hint("↵", "Open", scale, p))
        .child(keycap_hint("Esc", "Back to search", scale, p));

    col()
        .key("body")
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .py(8.0)
        .gap(8.0)
        .child(crate::render_section_header("Quicklink", scale, p))
        .child(ql_row)
        .child(col().w_full().px(4.0).gap(10.0).child(preview).child(hints))
}

// ----- rendering: Search Quicklinks + form ---------------------------------------------------

pub(crate) fn render_quicklinks_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let body = match s.ql.editor.as_deref() {
        Some(ed) => render_editor(s, ed, scale, p),
        None => render_browse(s, scale, p),
    };
    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(body)
}

fn render_browse(s: &Launcher, scale: f32, p: &Palette) -> El {
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let query = text_input(
        &s.ql.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("ql-query")
    .label("Search quicklinks")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search quicklinks…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.ql.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.ql.picked = 0;
        s.recompute_quicklinks_filter();
    })
    .on_input_key(handle_browse_key)
    .on_submit(|s: &mut Launcher, tx| s.open_picked_browse_quicklink(tx));

    let new_btn = row()
        .key("ql-new-btn")
        .role("button")
        .label("Create quicklink")
        .h((28.0 * scale).round())
        .px(10.0)
        .radius(6.0)
        .center_y()
        .fill(p.surface)
        .border(1.0, p.border)
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, tx| s.open_quicklink_editor(None, Some(tx)))
        .child(
            text("+ New")
                .font(TextStyle::new(12.5 * scale, 500.0))
                .color(p.text),
        );

    let header = row()
        .key("ql-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "ql-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_quicklinks_mode(Some(tx)),
        ))
        .child(query)
        .child(new_btn);

    let rows: Vec<Quicklink> = {
        let store = s.ql_link.lock();
        s.ql.filtered
            .iter()
            .filter_map(|&i| store.get(i).cloned())
            .collect()
    };
    let total = s.ql_link.lock().len();
    let picked = rows.get(s.ql.picked).cloned();

    let list_body = if rows.is_empty() {
        el().key("ql-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(crate::shortcut_ui::key_text(if total == 0 {
                    "No quicklinks yet. Press ⌘N to create one."
                } else {
                    "No matching quicklinks"
                }))
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_muted)
                .wrap(),
            )
    } else {
        let mut list = col()
            .key("ql-results")
            .role("listbox")
            .label("Quicklinks")
            .w_full()
            .px(8.0);
        for (i, q) in rows.into_iter().enumerate() {
            let on = i == s.ql.picked;
            let press_id = q.id.clone();
            let double_id = q.id.clone();
            let secondary_id = q.id;
            let mut r = row()
                .key(format!("ql-row-{i}"))
                .role("option")
                .label(q.name.clone())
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
                    s.select_browse_quicklink(&press_id);
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    s.select_browse_quicklink(&double_id);
                    s.open_picked_browse_quicklink(tx);
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.select_browse_quicklink(&secondary_id);
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(render_quicklink_tile(
                    q.icon,
                    &q.name,
                    (22.0 * scale).round(),
                    6.0,
                    p,
                ))
                .child(
                    text(q.name.clone())
                        .font(TextStyle::new(13.5 * scale, 500.0))
                        .color(p.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
            if !q.alias.is_empty() {
                r = r.child(
                    text(q.alias.clone())
                        .font(TextStyle::new(11.5 * scale, 400.0).family(MONO_FAMILY))
                        .color(p.text_faint),
                );
            }
            list = list.child(r);
        }
        col()
            .key("ql-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let list_pane = col()
        .w(290.0)
        .h_full()
        .min_h(0.0)
        .child(crate::render_section_header(
            if s.ql.query.text.trim().is_empty() {
                "Quicklinks"
            } else {
                "Results"
            },
            scale,
            p,
        ))
        .child(list_body);

    let body = row()
        .key("ql-body")
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(render_detail(s, picked.as_ref(), scale, p));

    let context = s.ql.flash.clone().unwrap_or_else(|| {
        format!(
            "Quicklinks · {total} {}",
            if total == 1 {
                "quicklink"
            } else {
                "quicklinks"
            }
        )
    });
    let footer = crate::render_action_bar(
        context,
        "Open Quicklink",
        |s, tx| s.open_picked_browse_quicklink(tx),
        scale,
        p,
    );

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

fn render_detail(s: &Launcher, q: Option<&Quicklink>, scale: f32, p: &Palette) -> El {
    let container = col()
        .key("ql-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);
    let Some(q) = q else {
        return container.center().px(18.0).child(
            text(crate::shortcut_ui::key_text(
                "Select a quicklink or press ⌘N to create one",
            ))
            .font(TextStyle::new(13.0 * scale, 400.0))
            .color(p.text_muted),
        );
    };
    let mono = TextStyle::new(12.5 * scale, 400.0)
        .lh(18.5 * scale)
        .family(MONO_FAMILY);
    let expanded = s.expand_quicklink(q, &HashMap::new());
    let args = q.arguments();
    let args_label = if args.is_empty() {
        "None".to_owned()
    } else {
        args.iter()
            .map(|a| match &a.default {
                Some(d) if !d.is_empty() => format!("{} ({d})", a.name),
                _ => a.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    let top = col()
        .key("ql-detail-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(18.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(render_quicklink_tile(
                    q.icon,
                    &q.name,
                    (28.0 * scale).round(),
                    7.0,
                    p,
                ))
                .child(
                    text(q.name.clone())
                        .font(TextStyle::new(15.0 * scale, 600.0))
                        .color(p.text)
                        .truncate(),
                ),
        )
        .child(text(q.url_template.clone()).font(mono).color(p.text).wrap())
        .child(
            col()
                .w_full()
                .padding(12.0)
                .gap(6.0)
                .radius(8.0)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(
                    text("Preview")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(text(expanded).font(mono).color(p.text).wrap()),
        );

    let info = col()
        .key("ql-info")
        .w_full()
        .px(18.0)
        .py(12.0)
        .gap(6.0)
        .child(
            text("Information")
                .font(TextStyle::new(12.0 * scale, 600.0))
                .color(p.text_muted),
        )
        .child(info_row_mono(
            "Alias",
            (!q.alias.is_empty()).then_some(q.alias.as_str()),
            scale,
            p,
        ))
        .child(info_row(
            "Opens with",
            q.open_with_label()
                .unwrap_or_else(|| "Default browser".to_owned()),
            q.open_with.is_none(),
            scale,
            p,
        ))
        .child(info_row("Arguments", args_label, args.is_empty(), scale, p));

    container
        .on_secondary_press(|s: &mut Launcher, press, tx| {
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(top)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(info)
}

fn render_editor(s: &Launcher, ed: &QuicklinkEditor, scale: f32, p: &Palette) -> El {
    let sans = TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale);
    let mono = TextStyle::new(12.5 * scale, 400.0)
        .lh(18.5 * scale)
        .family(MONO_FAMILY);
    let title = if ed.editing_id.is_some() {
        "Edit Quicklink"
    } else {
        "Create Quicklink"
    };
    let header = row()
        .key("ql-edit-header")
        .h((56.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "ql-edit-back",
            "Cancel",
            scale,
            p,
            |s: &mut Launcher, tx| s.cancel_quicklink_editor(Some(tx)),
        ))
        .child(
            text(title)
                .font(TextStyle::new(16.0 * scale, 600.0))
                .color(p.text),
        );

    let field = |edit: &TextEdit, which: EditField, style: TextStyle, placeholder: &str| {
        text_input(edit, style)
            .key(which.key())
            .label(match which {
                EditField::Name => "Quicklink name",
                EditField::Url => "Quicklink URL",
                EditField::Alias => "Quicklink alias",
            })
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder(placeholder.to_owned(), p.text_faint)
            .on_edit(edit_access(move |s: &mut Launcher| {
                match s.ql.editor.as_deref_mut() {
                    Some(ed) => match which {
                        EditField::Name => &mut ed.name,
                        EditField::Url => &mut ed.url,
                        EditField::Alias => &mut ed.alias,
                    },
                    None => &mut s.ql.query,
                }
            }))
            .on_input_change(|s: &mut Launcher, _| {
                if let Some(ed) = s.ql.editor.as_deref_mut() {
                    ed.error = None;
                }
            })
            .on_input_key(move |s, ev, tx| handle_editor_key(s, Some(which), ev, tx))
            .on_submit(|s: &mut Launcher, tx| s.save_quicklink_editor(tx))
    };

    let name_box = labeled_input_box(
        "Name",
        scale,
        p,
        ed.active == EditField::Name,
        field(&ed.name, EditField::Name, sans, "Search GitHub"),
    );
    let url_box = col()
        .w_full()
        .gap(5.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("URL")
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.text_muted),
                )
                .child(spacer())
                .child(
                    text("{argument name=\"query\"} · {clipboard} · {date} · {snippet:name}")
                        .font(TextStyle::new(11.0 * scale, 400.0).family(MONO_FAMILY))
                        .color(p.text_faint),
                ),
        )
        .child(
            el().w_full()
                .h((32.0 * scale).round())
                .px(10.0)
                .center_y()
                .radius(8.0)
                .fill(p.surface)
                .border(
                    1.0,
                    if ed.active == EditField::Url {
                        p.accent
                    } else {
                        p.border
                    },
                )
                .child(field(
                    &ed.url,
                    EditField::Url,
                    mono,
                    "https://github.com/search?q={argument name=\"query\"}",
                )),
        );
    let alias_box = labeled_input_box(
        "Alias (optional)",
        scale,
        p,
        ed.active == EditField::Alias,
        field(&ed.alias, EditField::Alias, mono, "gh"),
    );

    let app_label = ed
        .open_with
        .as_ref()
        .map_or_else(|| "Default browser".to_owned(), |(_, name)| name.clone());
    let mut app_row = row().w_full().gap(6.0).center_y().child(
        row()
            .key("ql-edit-app")
            .role("button")
            .label(format!("Open with: {app_label}"))
            .grow(1.0)
            .min_w(0.0)
            .h((32.0 * scale).round())
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .fill(p.surface)
            .border(1.0, p.border)
            .hover(p.hover)
            .on_press_tx(|s: &mut Launcher, tx| s.pick_editor_app(tx))
            .child(
                text(app_label)
                    .font(sans)
                    .color(if ed.open_with.is_some() {
                        p.text
                    } else {
                        p.text_muted
                    })
                    .truncate()
                    .grow(1.0),
            )
            .child(
                text("Choose…")
                    .font(TextStyle::new(12.0 * scale, 500.0))
                    .color(p.text_faint),
            ),
    );
    if ed.open_with.is_some() {
        app_row = app_row.child(
            row()
                .key("ql-edit-app-clear")
                .role("button")
                .label("Use default browser")
                .h((32.0 * scale).round())
                .px(10.0)
                .center_y()
                .radius(8.0)
                .hover(p.hover)
                .on_press(|s: &mut Launcher| {
                    if let Some(ed) = s.ql.editor.as_deref_mut() {
                        ed.open_with = None;
                    }
                })
                .child(
                    text("Clear")
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.text_muted),
                ),
        );
    }
    let app_box = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(5.0)
        .child(
            text("Open with")
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(app_row);

    let tile = (24.0 * scale).round();
    let name_for_tile = if ed.name.text.trim().is_empty() {
        "Q".to_owned()
    } else {
        ed.name.text.clone()
    };
    let mut icons_row = row().gap(6.0).center_y();
    for icon in QuicklinkIcon::ALL {
        let selected = icon == ed.icon;
        icons_row = icons_row.child(
            el().key(format!(
                "ql-edit-icon-{}",
                icon.label().to_ascii_lowercase()
            ))
            .role("radio")
            .label(format!("Icon: {}", icon.label()))
            .checked(selected)
            .padding(2.0)
            .radius(8.0)
            .border(
                1.5,
                if selected {
                    p.accent
                } else {
                    Color::TRANSPARENT
                },
            )
            .on_press(move |s: &mut Launcher| {
                if let Some(ed) = s.ql.editor.as_deref_mut() {
                    ed.icon = icon;
                }
            })
            .child(render_quicklink_tile(icon, &name_for_tile, tile, 6.0, p)),
        );
    }
    let icon_box = col()
        .gap(5.0)
        .child(
            text("Icon")
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(icons_row);

    let preview_q = Quicklink {
        id: String::new(),
        name: ed.name.text.clone(),
        url_template: ed.url.text.clone(),
        open_with: None,
        open_with_name: None,
        icon: ed.icon,
        alias: String::new(),
        created_at_secs: 0,
        updated_at_secs: 0,
    };
    let expanded = if ed.url.text.trim().is_empty() {
        "The expanded URL appears here as you type.".to_owned()
    } else {
        s.expand_quicklink(&preview_q, &HashMap::new())
    };
    let arg_names: Vec<String> = preview_q.arguments().into_iter().map(|a| a.name).collect();
    let preview = col()
        .key("ql-edit-preview")
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Live Preview")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(spacer())
                .child(
                    text(if arg_names.is_empty() {
                        "No arguments".to_owned()
                    } else {
                        format!("Arguments: {}", arg_names.join(", "))
                    })
                    .font(TextStyle::new(11.5 * scale, 400.0))
                    .color(p.text_faint),
                ),
        )
        .child(
            text(expanded)
                .font(mono)
                .color(if ed.url.text.trim().is_empty() {
                    p.text_faint
                } else {
                    p.text
                })
                .wrap(),
        );

    let mut form = col()
        .key("ql-edit-form")
        .grow(1.0)
        .min_h(0.0)
        .px(18.0)
        .py(12.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(name_box.grow(1.0).min_w(0.0))
                .child(alias_box.w((150.0 * scale).round())),
        )
        .child(url_box)
        .child(row().w_full().gap(12.0).child(app_box).child(icon_box))
        .child(preview);
    if let Some(err) = &ed.error {
        form = form.child(
            row()
                .key("ql-edit-error")
                .w_full()
                .px(10.0)
                .py(7.0)
                .radius(8.0)
                .fill(p.danger.alpha(0.12))
                .border(1.0, p.danger)
                .child(
                    text(err.clone())
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.danger)
                        .wrap(),
                ),
        );
    }

    let footer = row()
        .key("ql-edit-footer")
        .h((40.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(p.surface)
        .child(keycap_hint("Tab", "Next", scale, p))
        .child(keycap_pair_hint("⌘", "S", "Save", scale, p))
        .child(keycap_hint("Esc", "Cancel", scale, p))
        .child(spacer())
        .child(footer_btn(
            "ql-edit-cancel",
            "Cancel",
            false,
            scale,
            p,
            |s, tx| s.cancel_quicklink_editor(Some(tx)),
        ))
        .child(footer_btn(
            "ql-edit-save",
            "Save Quicklink",
            true,
            scale,
            p,
            |s, tx| s.save_quicklink_editor(tx),
        ));

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(form)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(footer)
}

// ----- headless scenes -----------------------------------------------------------------------

pub(crate) fn load_sample_store(s: &mut Launcher) {
    *s.ql_link.lock() = QuicklinkStore::in_memory(launch_quicklinks::sample_quicklinks());
    s.seen_quicklink_revision = s.ql_link.bump();
    s.refresh_items_from_prefs();
}

pub(crate) fn load_browse_scene(s: &mut Launcher, theme: launch_core::ThemeRef) {
    load_sample_store(s);
    s.prefs.theme = theme;
    s.fixed_now = Some(crate::scene_fixed_now());
    s.enter_quicklinks_mode(None);
}

pub(crate) fn load_prompt_scene(s: &mut Launcher) {
    load_sample_store(s);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    crate::set_scene_query(s, "gh", true);
    if let Some(q) = s.quicklink("ql-default-github") {
        s.enter_quicklink_prompt(&q, 0, None);
        if let Some(prompt) = s.ql.prompt.as_mut() {
            prompt.inputs[0] = TextEdit::new("rune layout");
            prompt.inputs[0].focused = true;
        }
    }
}

pub(crate) fn load_edit_scene(s: &mut Launcher) {
    load_browse_scene(s, launch_core::ThemeRef::tokyo_night());
    s.open_quicklink_editor(Some("ql-sample-docs"), None);
    if let Some(ed) = s.ql.editor.as_deref_mut() {
        ed.focus(EditField::Url, None);
    }
}

pub(crate) fn load_websearch_scene(s: &mut Launcher, query: &str) {
    load_sample_store(s);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    let seeded = launch_search::apps::seeded_query_apps(&s.root_apps);
    s.apply_items(seeded);
    crate::set_scene_query(s, query, false);
}
