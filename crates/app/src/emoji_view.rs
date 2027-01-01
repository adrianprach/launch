//! Emoji & Symbols picker: Raycast-style 8-column virtualized grid of color emojis and
//! monochrome Unicode symbols, with category dropdown, 2D keyboard navigation, skin tones,
//! pinning, frequently-used frecency, `⌘K` actions, and paste-to-active-app / copy support.

use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

use launch_core::ClipboardPrimaryAction;
use launch_search::emoji::{EmojiCatalog, EmojiCategory, EmojiEntry, EmojiStore, SkinTonePref};
use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text,
    text_input,
};

use crate::icons::{self, Glyph};
use crate::theme::Palette;
use crate::{
    Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_shift_char,
    is_nav_down, is_nav_up,
};

/// Tile colour slot for Search Emoji & Symbols.
pub(crate) const EMOJI_TILE: usize = 2;

const GRID_COLS: usize = 8;
const TILE_HEIGHT: f32 = 78.0;
const ROW_GAP: f32 = 8.0;

static EMOJI_CATALOG: OnceLock<EmojiCatalog> = OnceLock::new();

fn catalog() -> &'static EmojiCatalog {
    EMOJI_CATALOG.get_or_init(|| {
        let (major, minor) = detected_max_emoji_version();
        EmojiCatalog::new(major, minor)
    })
}

fn detected_max_emoji_version() -> (u32, u32) {
    #[cfg(target_os = "macos")]
    {
        if cfg!(test) || rune::is_headless() {
            return (17, 0);
        }
        let ver = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
        let major = ver.majorVersion;
        let minor = ver.minorVersion;
        if major >= 26 {
            return (17, 0);
        }
        if major > 15 || (major == 15 && minor >= 4) {
            return (16, 0);
        }
        if major == 15 || (major == 14 && minor >= 4) {
            return (15, 1);
        }
        (15, 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (17, 0)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FlatSlot {
    pub(crate) catalog_idx: usize,
    pub(crate) row_idx: usize,
    pub(crate) col: usize,
    pub(crate) tile_row_ord: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum GridRow {
    Header {
        key: String,
        title: &'static str,
    },
    Tiles {
        key: String,
        flat_start: usize,
        len: usize,
    },
}

impl GridRow {
    fn key(&self) -> &str {
        match self {
            GridRow::Header { key, .. } | GridRow::Tiles { key, .. } => key.as_str(),
        }
    }
}

/// Launcher-side state for the Emoji & Symbols screen (lives in `Launcher::emoji`).
#[derive(Default)]
pub(crate) struct EmojiUi {
    pub(crate) query: TextEdit,
    pub(crate) category: EmojiCategory,
    pub(crate) category_open: bool,
    pub(crate) picked: usize,
    preferred_col: Option<usize>,
    pub(crate) flat_items: Vec<FlatSlot>,
    pub(crate) rows: Vec<GridRow>,
    tile_row_indices: Vec<usize>,
    search_epoch: u64,
    pub(crate) grid_version: u64,
    store: Option<EmojiStore>,
    pub(crate) flash: Option<String>,
}

impl EmojiUi {
    /// Resets transient view state while keeping the lazily loaded `EmojiStore` and `EmojiCatalog`.
    pub(crate) fn reset_view(&mut self) {
        self.query = TextEdit::default();
        self.category = EmojiCategory::All;
        self.category_open = false;
        self.picked = 0;
        self.preferred_col = None;
        self.flash = None;
    }

    fn ensure_store(&mut self, data_dir: &Path) -> &mut EmojiStore {
        self.store.get_or_insert_with(|| EmojiStore::load(data_dir))
    }

    fn store_ref(&self) -> Option<&EmojiStore> {
        self.store.as_ref()
    }

    pub(crate) fn picked_slot(&self) -> Option<FlatSlot> {
        if self.flat_items.is_empty() {
            return None;
        }
        let idx = self.picked.min(self.flat_items.len() - 1);
        Some(self.flat_items[idx])
    }

    pub(crate) fn picked_entry(&self) -> Option<&'static EmojiEntry> {
        let slot = self.picked_slot()?;
        catalog().entry(slot.catalog_idx)
    }

    pub(crate) fn skin_tone(&self) -> SkinTonePref {
        self.store
            .as_ref()
            .map_or(SkinTonePref::Default, |st| st.skin_tone)
    }

    pub(crate) fn primary_action(&self) -> ClipboardPrimaryAction {
        self.store
            .as_ref()
            .map_or(ClipboardPrimaryAction::Paste, |st| st.primary_action)
    }

    fn is_pinned(&self, id: &str) -> bool {
        self.store.as_ref().is_some_and(|st| st.is_pinned(id))
    }
}

impl Launcher {
    pub(crate) fn enter_emoji_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Emoji;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.emoji.reset_view();
        self.emoji.ensure_store(&self.data_dir);
        self.emoji.query.focused = true;
        self.rebuild_emoji_grid(true);
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("emoji-query", false);
        }
    }

    pub(crate) fn exit_emoji_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.emoji.reset_view();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn rebuild_emoji_grid(&mut self, new_search: bool) {
        if new_search {
            self.emoji.search_epoch = self.emoji.search_epoch.wrapping_add(1);
            self.emoji.picked = 0;
            self.emoji.preferred_col = None;
        }
        let now_secs = self.current_now_secs();
        let data_dir = self.data_dir.clone();
        let query = self.emoji.query.text.trim().to_owned();
        let category = self.emoji.category;
        let epoch = self.emoji.search_epoch;
        let store = self.emoji.ensure_store(&data_dir).clone();
        let cat = catalog();

        let mut flat_items = Vec::new();
        let mut rows = Vec::new();
        let mut tile_row_indices = Vec::new();

        let mut push_section = |title: &'static str, indices: &[usize]| {
            if indices.is_empty() {
                return;
            }
            let hdr_idx = rows.len();
            rows.push(GridRow::Header {
                key: format!("eh-{epoch}-{hdr_idx}"),
                title,
            });
            for chunk in indices.chunks(GRID_COLS) {
                let row_idx = rows.len();
                let tile_row_ord = tile_row_indices.len();
                let flat_start = flat_items.len();
                for (col, &catalog_idx) in chunk.iter().enumerate() {
                    flat_items.push(FlatSlot {
                        catalog_idx,
                        row_idx,
                        col,
                        tile_row_ord,
                    });
                }
                rows.push(GridRow::Tiles {
                    key: format!("et-{epoch}-{row_idx}"),
                    flat_start,
                    len: chunk.len(),
                });
                tile_row_indices.push(row_idx);
            }
        };

        if query.is_empty() {
            for section in cat.browse_sections(category, &store, now_secs) {
                push_section(section.title, &section.indices);
            }
        } else {
            let matches = cat.search(&query, category, &store, now_secs);
            if !matches.is_empty() {
                push_section("Results", &matches);
            }
        }

        if flat_items.is_empty() {
            self.emoji.picked = 0;
        } else {
            self.emoji.picked = self.emoji.picked.min(flat_items.len() - 1);
        }
        self.emoji.flat_items = flat_items;
        self.emoji.rows = rows;
        self.emoji.tile_row_indices = tile_row_indices;
        self.emoji.grid_version = self.emoji.grid_version.wrapping_add(1);
    }

    pub(crate) fn set_emoji_category(&mut self, category: EmojiCategory) {
        self.emoji.category = category;
        self.emoji.flash = None;
        self.rebuild_emoji_grid(true);
    }

    pub(crate) fn emoji_primary_paste(&self, shift: bool) -> bool {
        (self.emoji.primary_action() == ClipboardPrimaryAction::Paste) ^ shift
    }

    fn select_emoji_slot(&mut self, flat_idx: usize, catalog_idx: usize) {
        let resolved = if self
            .emoji
            .flat_items
            .get(flat_idx)
            .is_some_and(|s| s.catalog_idx == catalog_idx)
        {
            Some(flat_idx)
        } else {
            self.emoji
                .flat_items
                .iter()
                .position(|s| s.catalog_idx == catalog_idx)
        };
        if let Some(idx) = resolved {
            self.emoji.picked = idx;
            self.emoji.preferred_col = None;
            self.emoji.flash = None;
        }
    }

    fn scroll_picked_emoji_into_view(&self, tx: &mut Tx, reveal_header: bool) {
        let Some(slot) = self.emoji.picked_slot() else {
            return;
        };
        if reveal_header
            && slot.row_idx > 0
            && let Some(prev @ GridRow::Header { .. }) = self.emoji.rows.get(slot.row_idx - 1)
        {
            tx.scroll_into_view(prev.key());
        } else if slot.row_idx == 1
            && let Some(hdr @ GridRow::Header { .. }) = self.emoji.rows.first()
        {
            tx.scroll_into_view(hdr.key());
        }
        if let Some(row) = self.emoji.rows.get(slot.row_idx) {
            tx.scroll_into_view(row.key());
        }
    }

    fn move_emoji_horizontal(&mut self, delta: isize, tx: &mut Tx) {
        let n = self.emoji.flat_items.len();
        if n == 0 {
            return;
        }
        let next = (self.emoji.picked as isize + delta).clamp(0, n as isize - 1) as usize;
        self.emoji.picked = next;
        self.emoji.preferred_col = None;
        self.emoji.flash = None;
        self.scroll_picked_emoji_into_view(tx, delta < 0);
    }

    fn move_emoji_vertical(&mut self, delta_rows: isize, tx: &mut Tx) {
        let num_tile_rows = self.emoji.tile_row_indices.len();
        if num_tile_rows == 0 {
            return;
        }
        let Some(current) = self.emoji.picked_slot() else {
            return;
        };
        let target_ord = (current.tile_row_ord as isize + delta_rows)
            .clamp(0, num_tile_rows as isize - 1) as usize;
        if target_ord == current.tile_row_ord {
            return;
        }
        let col = *self.emoji.preferred_col.get_or_insert(current.col);
        let target_row_idx = self.emoji.tile_row_indices[target_ord];
        if let Some(GridRow::Tiles {
            flat_start, len, ..
        }) = self.emoji.rows.get(target_row_idx)
        {
            let target_col = col.min(len.saturating_sub(1));
            self.emoji.picked = flat_start + target_col;
            self.emoji.flash = None;
            self.scroll_picked_emoji_into_view(tx, delta_rows < 0);
        }
    }

    pub(crate) fn primary_emoji_action(&mut self, tx: &mut Tx) {
        let paste = self.emoji_primary_paste(false);
        self.deliver_picked_emoji(tx, paste);
    }

    fn deliver_picked_emoji(&mut self, tx: &mut Tx, paste: bool) {
        let Some(entry) = self.emoji.picked_entry() else {
            return;
        };
        let tone = self.emoji.skin_tone();
        let glyph = entry.glyph_for(tone).to_owned();
        let id = entry.id.to_owned();
        let now_secs = self.current_now_secs();
        let data_dir = self.data_dir.clone();
        self.emoji.ensure_store(&data_dir).record_use(&id, now_secs);

        let target_pid = self.paste_target_pid();
        if paste && !cfg!(test) && !rune::is_headless() && self.ensure_post_paste_access() {
            crate::paste_rendered_after_hide(
                self,
                tx,
                launch_snippets::RenderedSnippet {
                    plain: glyph,
                    html: None,
                    cursor_rewind_chars: 0,
                },
                true,
                target_pid,
            );
        } else {
            tx.copy(glyph);
            crate::reset_and_close(self, tx);
        }
    }

    fn copy_emoji_name(&mut self, tx: &mut Tx) {
        let Some(entry) = self.emoji.picked_entry() else {
            return;
        };
        tx.copy(entry.display_name.clone());
        self.emoji.flash = Some(format!("Copied “{}”", entry.display_name));
    }

    fn copy_emoji_shortcode(&mut self, tx: &mut Tx) {
        let Some(entry) = self.emoji.picked_entry() else {
            return;
        };
        let Some(sc) = entry.primary_shortcode() else {
            return;
        };
        tx.copy(sc.clone());
        self.emoji.flash = Some(format!("Copied {sc}"));
    }

    fn copy_emoji_unicode(&mut self, tx: &mut Tx) {
        let Some(entry) = self.emoji.picked_entry() else {
            return;
        };
        let code = entry.unicode_codepoints(self.emoji.skin_tone());
        tx.copy(code.clone());
        self.emoji.flash = Some(format!("Copied {code}"));
    }

    fn toggle_pin_picked_emoji(&mut self) {
        let Some(entry) = self.emoji.picked_entry() else {
            return;
        };
        let id = entry.id;
        let name = entry.display_name.clone();
        let Some(prev_slot) = self.emoji.picked_slot() else {
            return;
        };
        let data_dir = self.data_dir.clone();
        let pinned = self.emoji.ensure_store(&data_dir).toggle_pin(id);
        self.rebuild_emoji_grid(false);
        // Keep selection on the toggled entry when still present in the view.
        if let Some(pos) = self
            .emoji
            .flat_items
            .iter()
            .position(|s| s.catalog_idx == prev_slot.catalog_idx)
        {
            self.emoji.picked = pos;
        }
        self.emoji.flash = Some(if pinned {
            format!("Pinned {name}")
        } else {
            format!("Unpinned {name}")
        });
    }

    fn set_emoji_skin_tone(&mut self, tone: SkinTonePref) {
        let data_dir = self.data_dir.clone();
        self.emoji.ensure_store(&data_dir).set_skin_tone(tone);
        // Keep `search_epoch` unchanged so mounted virtual rows preserve scroll position.
        self.rebuild_emoji_grid(false);
        self.emoji.flash = Some(format!("Skin tone: {} {}", tone.label(), tone.swatch()));
    }

    fn cycle_emoji_skin_tone(&mut self) {
        let next = self.emoji.skin_tone().next();
        self.set_emoji_skin_tone(next);
    }

    fn toggle_emoji_primary_action(&mut self) {
        let next = match self.emoji.primary_action() {
            ClipboardPrimaryAction::Paste => ClipboardPrimaryAction::Copy,
            ClipboardPrimaryAction::Copy => ClipboardPrimaryAction::Paste,
        };
        let data_dir = self.data_dir.clone();
        self.emoji.ensure_store(&data_dir).set_primary_action(next);
        self.emoji.flash = Some(match next {
            ClipboardPrimaryAction::Paste => "Default action: Paste to Active App".to_owned(),
            ClipboardPrimaryAction::Copy => "Default action: Copy to Clipboard".to_owned(),
        });
    }

    fn reset_frequently_used_emojis(&mut self) {
        let data_dir = self.data_dir.clone();
        self.emoji.ensure_store(&data_dir).reset_frequently_used();
        self.rebuild_emoji_grid(false);
        self.emoji.flash = Some("Cleared frequently used".to_owned());
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

pub(crate) fn emoji_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let entry = s.emoji.picked_entry();
    let paste_primary = s.emoji.primary_action() == ClipboardPrimaryAction::Paste;
    let tone = s.emoji.skin_tone();

    if let Some(e) = entry {
        if paste_primary {
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiPaste,
                group: 0,
                label: "Paste to Active App".to_owned(),
                keycaps: &["↵"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiCopy,
                group: 0,
                label: "Copy to Clipboard".to_owned(),
                keycaps: &["⇧", "↵"],
                destructive: false,
            });
        } else {
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiCopy,
                group: 0,
                label: "Copy to Clipboard".to_owned(),
                keycaps: &["↵"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiPaste,
                group: 0,
                label: "Paste to Active App".to_owned(),
                keycaps: &["⇧", "↵"],
                destructive: false,
            });
        }

        actions.push(PanelActionItem {
            id: PanelActionId::EmojiCopyName,
            group: 1,
            label: "Copy Name".to_owned(),
            keycaps: &["⌘", "⇧", "C"],
            destructive: false,
        });
        if let Some(sc) = e.primary_shortcode() {
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiCopyShortcode,
                group: 1,
                label: format!("Copy Shortcode ({sc})"),
                keycaps: &[],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::EmojiCopyUnicode,
            group: 1,
            label: format!("Copy Unicode ({})", e.unicode_codepoints(tone)),
            keycaps: &[],
            destructive: false,
        });

        let kind_word = if e.is_unicode_symbol {
            "Symbol"
        } else {
            "Emoji"
        };
        let pin_label = if s.emoji.is_pinned(e.id) {
            format!("Unpin {kind_word}")
        } else {
            format!("Pin {kind_word}")
        };
        actions.push(PanelActionItem {
            id: PanelActionId::EmojiTogglePin,
            group: 2,
            label: pin_label,
            keycaps: &["⌘", "P"],
            destructive: false,
        });
    }

    actions.push(PanelActionItem {
        id: PanelActionId::EmojiTogglePrimary,
        group: 2,
        label: if paste_primary {
            "Switch Default Action to Copy".to_owned()
        } else {
            "Switch Default Action to Paste".to_owned()
        },
        keycaps: &[],
        destructive: false,
    });

    actions.push(PanelActionItem {
        id: PanelActionId::EmojiCycleSkinTone,
        group: 2,
        label: format!("Cycle Skin Tone ({} {})", tone.label(), tone.swatch()),
        keycaps: &["⌘", "T"],
        destructive: false,
    });

    if entry.is_some_and(EmojiEntry::supports_skin_tone) {
        for pref in SkinTonePref::ALL {
            let active = pref == tone;
            actions.push(PanelActionItem {
                id: PanelActionId::EmojiSetSkinTone(pref),
                group: 2,
                label: if active {
                    format!("Skin Tone: {} {} (Active)", pref.label(), pref.swatch())
                } else {
                    format!("Skin Tone: {} {}", pref.label(), pref.swatch())
                },
                keycaps: &[],
                destructive: false,
            });
        }
    }

    if s.emoji.store_ref().is_some_and(EmojiStore::has_usage) {
        actions.push(PanelActionItem {
            id: PanelActionId::EmojiResetFrequent,
            group: 3,
            label: "Reset Frequently Used".to_owned(),
            keycaps: &[],
            destructive: true,
        });
    }

    let title = entry.map_or_else(
        || "Emoji & Symbols".to_owned(),
        |e| format!("{}  {}", e.glyph_for(tone), e.display_name),
    );
    (title, actions)
}

pub(crate) fn execute_emoji_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::EmojiPaste => return s.deliver_picked_emoji(tx, true),
        PanelActionId::EmojiCopy => return s.deliver_picked_emoji(tx, false),
        PanelActionId::EmojiCopyName => s.copy_emoji_name(tx),
        PanelActionId::EmojiCopyShortcode => s.copy_emoji_shortcode(tx),
        PanelActionId::EmojiCopyUnicode => s.copy_emoji_unicode(tx),
        PanelActionId::EmojiTogglePin => s.toggle_pin_picked_emoji(),
        PanelActionId::EmojiTogglePrimary => s.toggle_emoji_primary_action(),
        PanelActionId::EmojiCycleSkinTone => s.cycle_emoji_skin_tone(),
        PanelActionId::EmojiSetSkinTone(tone) => s.set_emoji_skin_tone(tone),
        PanelActionId::EmojiResetFrequent => s.reset_frequently_used_emojis(),
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_emoji_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.emoji.category_open = false;
        s.toggle_action_panel(tx);
        return true;
    }
    if ev.key == Key::Right && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift {
        s.move_emoji_horizontal(1, tx);
        return true;
    }
    if ev.key == Key::Left && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift {
        s.move_emoji_horizontal(-1, tx);
        return true;
    }
    if is_nav_down(ev, s.prefs.nav_style) {
        s.move_emoji_vertical(1, tx);
        return true;
    }
    if is_nav_up(ev, s.prefs.nav_style) {
        s.move_emoji_vertical(-1, tx);
        return true;
    }
    if ev.key == Key::PageDown && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl {
        s.move_emoji_vertical(4, tx);
        return true;
    }
    if ev.key == Key::PageUp && !ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl {
        s.move_emoji_vertical(-4, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        let next = if ev.mods.shift {
            s.emoji.category.prev()
        } else {
            s.emoji.category.next()
        };
        s.set_emoji_category(next);
        tx.scroll_to("emoji-scroll", 0.0, 0.0);
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_emoji_name(tx);
        return true;
    }
    let no_selection = s.emoji.query.anchor == s.emoji.query.focus;
    if is_cmd_char(ev, 'c') && no_selection {
        s.deliver_picked_emoji(tx, false);
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_picked_emoji();
        return true;
    }
    if is_cmd_char(ev, 't') {
        s.cycle_emoji_skin_tone();
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        let paste = s.emoji_primary_paste(true);
        s.deliver_picked_emoji(tx, paste);
        return true;
    }
    if ev.is_command(',') {
        s.settings.open();
        s.settings.focus();
        return true;
    }
    if ev.key == Key::Escape {
        if s.emoji.category_open {
            s.emoji.category_open = false;
            s.refocus_active_input(Some(tx));
        } else if !s.emoji.query.text.is_empty() {
            s.emoji.query.clear();
            s.emoji.flash = None;
            s.rebuild_emoji_grid(true);
            s.refocus_active_input(Some(tx));
        } else if s.emoji.category != EmojiCategory::All {
            s.set_emoji_category(EmojiCategory::All);
            s.refocus_active_input(Some(tx));
        } else {
            s.exit_emoji_mode(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

pub(crate) fn render_emoji_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();

    let query_input = text_input(
        &s.emoji.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("emoji-query")
    .label("Search Emoji & Symbols")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search Emoji & Symbols…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.emoji.query)
    .on_input_change(|s: &mut Launcher, tx| {
        s.emoji.flash = None;
        s.rebuild_emoji_grid(true);
        tx.scroll_to("emoji-scroll", 0.0, 0.0);
    })
    .on_input_key(handle_emoji_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_emoji_action(tx));

    let active_cat_label = s.emoji.category.label();
    let category_trigger = row()
        .key("emoji-category-dropdown")
        .role("button")
        .label(format!("Category: {active_cat_label}"))
        .h((28.0 * scale).round())
        .px(10.0)
        .gap(6.0)
        .radius(6.0)
        .center_y()
        .preserve_focus_on_press(true)
        .fill(p.surface)
        .border(
            1.0,
            if s.emoji.category_open {
                p.accent
            } else {
                p.border
            },
        )
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, _| {
            s.emoji.category_open = !s.emoji.category_open;
        })
        .child(icons::render_glyph(
            Glyph::Grid,
            (13.0 * scale).round(),
            p.text_muted,
        ))
        .child(
            text(active_cat_label)
                .font(TextStyle::new(12.5 * scale, 500.0))
                .color(p.text),
        )
        .child(
            text("▾")
                .font(TextStyle::new(11.0 * scale, 500.0))
                .color(p.text_muted),
        );

    let header = row()
        .key("emoji-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "emoji-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_emoji_mode(Some(tx)),
        ))
        .child(query_input)
        .child(category_trigger);

    let body = if s.emoji.rows.is_empty() {
        let msg = match s.emoji.category {
            EmojiCategory::Pinned if s.emoji.query.text.trim().is_empty() => {
                "No pinned emojis or symbols — press ⌘P on any tile to pin it"
            }
            EmojiCategory::FrequentlyUsed if s.emoji.query.text.trim().is_empty() => {
                "No frequently used emojis or symbols yet"
            }
            _ => "No matching emojis or symbols",
        };
        el().key("emoji-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(24.0)
            .child(
                text(msg)
                    .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                    .color(p.text_muted)
                    .wrap(),
            )
    } else {
        let est_row_h = ((TILE_HEIGHT + ROW_GAP) * scale).round();
        let p_row = *p;
        col()
            .key("emoji-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_margin(8.0)
            .child(
                col()
                    .key("emoji-grid")
                    .role("grid")
                    .label("Emoji & Symbols")
                    .px(16.0)
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        s.emoji.rows.len(),
                        est_row_h,
                        |s: &Launcher, i| Cow::Borrowed(s.emoji.rows[i].key()),
                        move |s: &Launcher, i| render_grid_row(s, i, scale, &p_row),
                    )
                    .virtual_rows_version(s.emoji.grid_version),
            )
    };

    let picked_entry = s.emoji.picked_entry();
    let context = s.emoji.flash.clone().unwrap_or_else(|| match picked_entry {
        Some(entry) => format!("Search Emoji & Symbols – {}", entry.display_name),
        None => "Search Emoji & Symbols · No results".to_owned(),
    });
    let primary_label = match s.emoji.primary_action() {
        ClipboardPrimaryAction::Paste => "Paste to Active App",
        ClipboardPrimaryAction::Copy => "Copy to Clipboard",
    };

    let (tile_bg, tile_fg) = p.tile_pair(EMOJI_TILE);
    let icon_sz = (18.0 * scale).round();
    let leading_icon =
        icons::render_tile_glyph(Glyph::Smile, icon_sz, 5.0, tile_bg, tile_fg).min_w(icon_sz);

    let footer = crate::render_action_bar_with_icon(
        Some(leading_icon),
        context,
        primary_label,
        |s, tx| s.primary_emoji_action(tx),
        scale,
        p,
    );

    let mut panel = col()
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
        .child(footer);

    if s.emoji.category_open {
        panel = panel.child(render_category_popover(s.emoji.category, scale, p));
    }

    panel
}

fn render_grid_row(s: &Launcher, row_idx: usize, scale: f32, p: &Palette) -> El {
    let Some(grid_row) = s.emoji.rows.get(row_idx) else {
        return el();
    };
    match grid_row {
        GridRow::Header { key, title } => row()
            .key(key.as_str())
            .h((28.0 * scale).round())
            .w_full()
            .px(2.0)
            .center_y()
            .child(
                text(*title)
                    .font(TextStyle::new(12.0 * scale, 500.0))
                    .color(p.text_muted),
            ),
        GridRow::Tiles {
            key,
            flat_start,
            len,
        } => {
            let tile_h = (TILE_HEIGHT * scale).round();
            let gap = (ROW_GAP * scale).round();
            let cat = catalog();
            let tone = s.emoji.skin_tone();
            let picked_flat = if s.emoji.flat_items.is_empty() {
                None
            } else {
                Some(s.emoji.picked.min(s.emoji.flat_items.len() - 1))
            };

            let mut r = row().key(key.as_str()).w_full().pb(gap).gap(gap);
            for offset in 0..*len {
                let flat_idx = flat_start + offset;
                let slot = s.emoji.flat_items[flat_idx];
                let Some(entry) = cat.entry(slot.catalog_idx) else {
                    continue;
                };
                let selected = picked_flat == Some(flat_idx);
                let pinned = s.emoji.is_pinned(entry.id);
                r = r.child(render_tile(
                    entry,
                    flat_idx,
                    slot.catalog_idx,
                    tone,
                    selected,
                    pinned,
                    tile_h,
                    scale,
                    p,
                ));
            }
            for empty_col in *len..GRID_COLS {
                r = r.child(
                    el().key(format!("{key}-pad-{empty_col}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .h(tile_h),
                );
            }
            r
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn render_tile(
    entry: &'static EmojiEntry,
    flat_idx: usize,
    catalog_idx: usize,
    tone: SkinTonePref,
    selected: bool,
    pinned: bool,
    tile_h: f32,
    scale: f32,
    p: &Palette,
) -> El {
    let glyph = entry.glyph_for(tone);
    let glow = p.accent.alpha(if p.dark { 0.28 } else { 0.18 });
    let border_color = if selected {
        if p.dark { p.text.alpha(0.88) } else { p.accent }
    } else {
        p.border.alpha(0.55)
    };
    let border_w = if selected { 1.5 } else { 1.0 };

    let glyph_el = if entry.is_unicode_symbol {
        text(glyph)
            .font(TextStyle::new(30.0 * scale, 400.0).lh(36.0 * scale))
            .color(p.text)
    } else {
        text(glyph).font(TextStyle::new(38.0 * scale, 400.0).lh(44.0 * scale))
    };

    let mut tile = el()
        .key(format!("emoji-tile-{flat_idx}-{catalog_idx}"))
        .role("gridcell")
        .label(entry.display_name.clone())
        .grow(1.0)
        .min_w(0.0)
        .h(tile_h)
        .radius(10.0)
        .fill(p.surface)
        .border(border_w, border_color)
        .preserve_focus_on_press(true);

    if selected {
        tile = tile.radial_gradient(
            [0.5, 0.72],
            tile_h * 0.85,
            [(0.0, glow), (1.0, Color::TRANSPARENT)],
        );
    } else {
        tile = tile.hover(p.hover.alpha(0.65));
    }

    tile = tile
        .on_press_tx(move |s: &mut Launcher, tx| {
            s.select_emoji_slot(flat_idx, catalog_idx);
            s.refocus_active_input(Some(tx));
        })
        .on_double_press_tx(move |s: &mut Launcher, tx| {
            s.select_emoji_slot(flat_idx, catalog_idx);
            s.primary_emoji_action(tx);
        })
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            s.select_emoji_slot(flat_idx, catalog_idx);
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(el().w_full().h_full().center().child(glyph_el));

    if pinned {
        tile = tile.child(el().size(4.0, 4.0).radius(2.0).fill(p.accent).pin(
            None,
            Some(6.0),
            Some(6.0),
            None,
        ));
    }

    tile
}

fn render_category_popover(current: EmojiCategory, scale: f32, p: &Palette) -> El {
    let shadow_color = Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 });
    let top_pin = (56.0 * scale).round() - 4.0;
    let mut list = col().w_full().padding(4.0).gap(2.0);

    for cat in EmojiCategory::ALL {
        let active = current == cat;
        let label = cat.label();
        let mut option = row()
            .key(format!("emoji-cat-opt-{}", cat.id()))
            .role("option")
            .label(label)
            .w_full()
            .h((28.0 * scale).round())
            .px(10.0)
            .radius(6.0)
            .center_y()
            .justify_between()
            .preserve_focus_on_press(true)
            .fill(if active { p.hover } else { Color::TRANSPARENT })
            .hover(p.hover)
            .on_press_tx(move |s: &mut Launcher, tx| {
                s.set_emoji_category(cat);
                s.emoji.category_open = false;
                s.refocus_active_input(Some(tx));
            })
            .child(
                text(label)
                    .font(TextStyle::new(
                        12.5 * scale,
                        if active { 500.0 } else { 400.0 },
                    ))
                    .color(p.text),
            );
        if active {
            option = option.child(
                text("✓")
                    .font(TextStyle::new(12.0 * scale, 600.0))
                    .color(p.accent),
            );
        }
        list = list.child(option);
    }

    col()
        .key("emoji-category-popover")
        .w(212.0)
        .pin(None, Some(top_pin), Some(18.0), None)
        .paint_order(90)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(8.0, 24.0, shadow_color)
        .modal_tx(true, |s: &mut Launcher, tx| {
            s.emoji.category_open = false;
            s.refocus_active_input(Some(tx));
        })
        .child(
            col()
                .key("emoji-category-scroll")
                .w_full()
                .shrink()
                .max_h(340.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

// ----- headless scenes -----------------------------------------------------------------------

fn load_sample_in_memory_store(s: &mut Launcher) {
    let mut store = EmojiStore::in_memory();
    for id in ["🚀", "🔥", "❤️"] {
        store.toggle_pin(id);
    }
    for (idx, id) in ["🎉", "✨", "👍", "😂", "💯", "👀", "🧠", "☕"]
        .iter()
        .enumerate()
    {
        store.record_use(id, 1_795_820_400 - (idx as i64 * 60));
    }
    s.emoji.store = Some(store);
}

/// Headless scene: All Categories with sample pinned + frequently used emojis (no disk writes).
#[allow(dead_code)]
pub(crate) fn load_emoji_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.mode = LauncherMode::Emoji;
    s.action_panel.close();
    s.emoji.reset_view();
    load_sample_in_memory_store(s);
    s.emoji.query.focused = true;
    s.rebuild_emoji_grid(true);
}

/// Headless scene: query `"point"` with `🫵` ("Index Pointing At The Viewer") selected.
#[allow(dead_code)]
pub(crate) fn load_emoji_search_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.mode = LauncherMode::Emoji;
    s.action_panel.close();
    s.emoji.reset_view();
    s.emoji.store = Some(EmojiStore::in_memory());
    s.emoji.query = TextEdit::new("point");
    s.emoji.query.focused = true;
    s.rebuild_emoji_grid(true);
    let cat = catalog();
    if let Some(target_idx) = cat.index_of("🫵")
        && let Some(pos) = s
            .emoji
            .flat_items
            .iter()
            .position(|slot| slot.catalog_idx == target_idx)
    {
        s.emoji.picked = pos;
    }
}
