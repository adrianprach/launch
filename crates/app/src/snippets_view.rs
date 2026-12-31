use std::collections::HashMap;

use launch_snippets::{ArgumentSpec, Snippet, SnippetFilter, TemplateContext, render_template};
use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, edit_access,
    el, row, spacer, text, text_input,
};

use crate::icons::{Glyph, render_tile_glyph};
use crate::shortcut_ui::{ShortcutRecorderModel, format_shortcut_hint, render_shortcut_recorder};
use crate::theme::{MONO_FAMILY, Palette};
use crate::{Launcher, is_cmd_char, is_cmd_shift_char};

const SNIP_ROW_HEIGHT: f32 = 40.0;
const PREVIEW_MAX_CHARS: usize = 3_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnippetEditorField {
    #[default]
    Title,
    Keyword,
    Tags,
    Content,
}

impl SnippetEditorField {
    pub const fn next(self) -> Self {
        match self {
            SnippetEditorField::Title => SnippetEditorField::Keyword,
            SnippetEditorField::Keyword => SnippetEditorField::Tags,
            SnippetEditorField::Tags => SnippetEditorField::Content,
            SnippetEditorField::Content => SnippetEditorField::Title,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            SnippetEditorField::Title => SnippetEditorField::Content,
            SnippetEditorField::Keyword => SnippetEditorField::Title,
            SnippetEditorField::Tags => SnippetEditorField::Keyword,
            SnippetEditorField::Content => SnippetEditorField::Tags,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnippetEditorState {
    pub editing_id: Option<String>,
    pub title: TextEdit,
    pub keyword: TextEdit,
    pub tags: TextEdit,
    pub content: TextEdit,
    pub shortcut: ShortcutRecorderModel,
    pub pinned: bool,
    pub active_field: SnippetEditorField,
    pub error: Option<String>,
}

impl SnippetEditorState {
    pub fn from_snippet(snippet: Option<&Snippet>) -> Self {
        match snippet {
            Some(s) => {
                let mut title = TextEdit::new(&s.title);
                title.focused = true;
                Self {
                    editing_id: Some(s.id.clone()),
                    title,
                    keyword: TextEdit::new(&s.keyword),
                    tags: TextEdit::new(s.tags.join(", ")),
                    content: TextEdit::new(&s.content),
                    shortcut: ShortcutRecorderModel::from_accel(
                        s.shortcut.as_deref().unwrap_or_default(),
                    ),
                    pinned: s.pinned,
                    active_field: SnippetEditorField::Title,
                    error: None,
                }
            }
            None => {
                let mut title = TextEdit::new("");
                title.focused = true;
                Self {
                    editing_id: None,
                    title,
                    keyword: TextEdit::new(""),
                    tags: TextEdit::new(""),
                    content: TextEdit::new(""),
                    shortcut: ShortcutRecorderModel::new(None),
                    pinned: false,
                    active_field: SnippetEditorField::Title,
                    error: None,
                }
            }
        }
    }

    pub fn focus_field(&mut self, field: SnippetEditorField, tx: Option<&mut Tx>) {
        self.active_field = field;
        self.title.focused = field == SnippetEditorField::Title;
        self.keyword.focused = field == SnippetEditorField::Keyword;
        self.tags.focused = field == SnippetEditorField::Tags;
        self.content.focused = field == SnippetEditorField::Content;
        if let Some(tx) = tx {
            let key = match field {
                SnippetEditorField::Title => "snip-edit-title",
                SnippetEditorField::Keyword => "snip-edit-keyword",
                SnippetEditorField::Tags => "snip-edit-tags",
                SnippetEditorField::Content => "snip-edit-content",
            };
            tx.focus_when_shown(key, false);
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnippetArgPrompt {
    pub snippet_id: String,
    pub title: String,
    pub content: String,
    pub paste: bool,
    pub specs: Vec<ArgumentSpec>,
    pub inputs: Vec<TextEdit>,
    pub active_idx: usize,
}

impl SnippetArgPrompt {
    pub fn new(snippet: &Snippet, specs: Vec<ArgumentSpec>, paste: bool) -> Self {
        let mut inputs: Vec<TextEdit> = specs
            .iter()
            .map(|spec| TextEdit::new(spec.default.as_deref().unwrap_or_default()))
            .collect();
        if let Some(first) = inputs.first_mut() {
            first.focused = true;
        }
        Self {
            snippet_id: snippet.id.clone(),
            title: snippet.title.clone(),
            content: snippet.content.clone(),
            paste,
            specs,
            inputs,
            active_idx: 0,
        }
    }

    pub fn focus_idx(&mut self, idx: usize, tx: Option<&mut Tx>) {
        if self.inputs.is_empty() {
            return;
        }
        let target = idx % self.inputs.len();
        self.active_idx = target;
        for (i, edit) in self.inputs.iter_mut().enumerate() {
            edit.focused = i == target;
        }
        if let Some(tx) = tx {
            tx.focus_when_shown(arg_field_key(target), false);
        }
    }

    pub fn collect_map(&self) -> HashMap<String, String> {
        self.specs
            .iter()
            .zip(self.inputs.iter())
            .map(|(spec, edit)| (spec.name.clone(), edit.text.clone()))
            .collect()
    }
}

#[derive(Clone, Debug, Default)]
pub enum SnippetSubview {
    #[default]
    Browse,
    Edit(Box<SnippetEditorState>),
    PromptArgs(SnippetArgPrompt),
}

fn arg_field_key(idx: usize) -> String {
    format!("snip-arg-{idx}")
}

pub fn render_snippets_view(s: &Launcher, _system_dark: bool, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let body = match &s.snippet_subview {
        SnippetSubview::Browse => render_browse(s, scale, p),
        SnippetSubview::Edit(ed) => render_editor(s, ed, scale, p),
        SnippetSubview::PromptArgs(prompt) => render_arg_prompt(s, prompt, scale, p),
    };

    let mut panel = col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(body);

    if matches!(s.snippet_subview, SnippetSubview::Browse) && s.snippet_filter_open {
        panel = panel.child(render_filter_popover(s.snippet_filter, scale, p));
    }

    panel
}

fn snippet_filter_label(filter: SnippetFilter) -> &'static str {
    match filter {
        SnippetFilter::All => "All Snippets",
        SnippetFilter::Pinned => "Pinned",
        SnippetFilter::Keywords => "Keywords",
        SnippetFilter::Shortcuts => "Shortcuts",
    }
}

fn render_filter_popover(current: SnippetFilter, scale: f32, p: &Palette) -> El {
    let shadow_color = Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 });
    let top_pin = (56.0 * scale).round() - 4.0;
    let mut popover = col()
        .key("snip-filter-popover")
        .w(168.0)
        .pin(None, Some(top_pin), Some(18.0), None)
        .paint_order(90)
        .radius(8.0)
        .padding(4.0)
        .gap(2.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(8.0, 24.0, shadow_color)
        .modal_tx(true, |s: &mut Launcher, tx| {
            s.snippet_filter_open = false;
            s.refocus_active_input(Some(tx));
        });

    for filter in SnippetFilter::ALL {
        let active = current == filter;
        let label = snippet_filter_label(filter);
        let mut option = row()
            .key(format!("snip-filter-opt-{}", filter.label()))
            .role("option")
            .label(label)
            .w_full()
            .h((30.0 * scale).round())
            .px(10.0)
            .radius(6.0)
            .center_y()
            .justify_between()
            .fill(if active { p.hover } else { Color::TRANSPARENT })
            .hover(p.hover)
            .on_press_tx(move |s: &mut Launcher, tx| {
                s.set_snippet_filter(filter);
                s.snippet_filter_open = false;
                s.refocus_active_input(Some(tx));
            })
            .child(
                text(label)
                    .font(TextStyle::new(
                        13.0 * scale,
                        if active { 500.0 } else { 400.0 },
                    ))
                    .color(p.text),
            );

        if active {
            option = option.child(
                text("✓")
                    .font(TextStyle::new(12.5 * scale, 600.0))
                    .color(p.accent),
            );
        }

        popover = popover.child(option);
    }

    popover
}

fn render_browse(s: &Launcher, scale: f32, p: &Palette) -> El {
    let header_h = (56.0 * scale).round();
    let row_h = (SNIP_ROW_HEIGHT * scale).round();

    let query_input = text_input(
        &s.snippet_query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("snip-query")
    .label("Search snippets")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search snippets, ;keywords, or tags…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.snippet_query)
    .on_input_change(|s: &mut Launcher, _| s.recompute_snippet_filter())
    .on_input_key(crate::handle_snippet_browse_key)
    .on_submit(|s: &mut Launcher, tx| {
        let paste = crate::snippet_paste_on_enter(s, false);
        crate::run_selected_snippet(s, tx, paste);
    });

    let new_btn = row()
        .key("snip-new-btn")
        .role("button")
        .label("New snippet")
        .h((28.0 * scale).round())
        .px(10.0)
        .radius(6.0)
        .center_y()
        .fill(p.surface)
        .border(1.0, p.border)
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, tx| s.open_new_snippet_editor(Some(tx)))
        .child(
            text("+ New")
                .font(TextStyle::new(12.5 * scale, 500.0))
                .color(p.text),
        );

    let active_filter_label = snippet_filter_label(s.snippet_filter);
    let filter_trigger = row()
        .key("snip-filter-dropdown")
        .role("button")
        .label(format!("Filter: {active_filter_label}"))
        .h((28.0 * scale).round())
        .px(10.0)
        .gap(6.0)
        .radius(6.0)
        .center_y()
        .fill(p.surface)
        .border(
            1.0,
            if s.snippet_filter_open {
                p.accent
            } else {
                p.border
            },
        )
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, _| {
            s.snippet_filter_open = !s.snippet_filter_open;
        })
        .child(
            text(active_filter_label)
                .font(TextStyle::new(12.5 * scale, 500.0))
                .color(p.text),
        )
        .child(
            text("▾")
                .font(TextStyle::new(11.0 * scale, 500.0))
                .color(p.text_muted),
        );

    let header = row()
        .key("snip-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "snip-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_snippets_mode(Some(tx)),
        ))
        .child(query_input)
        .child(new_btn)
        .child(filter_trigger);

    let total_count = {
        let store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        store.items().len()
    };

    let section_title = match s.snippet_filter {
        SnippetFilter::All => "Snippets",
        SnippetFilter::Pinned => "Pinned",
        SnippetFilter::Keywords => "Keywords",
        SnippetFilter::Shortcuts => "Shortcuts",
    };

    let list_body = if s.snippet_filtered.is_empty() {
        let msg = if total_count == 0 {
            "No snippets yet — press ⌘N to create one"
        } else {
            "No matching snippets"
        };
        let msg = crate::shortcut_ui::key_text(msg);
        el().key("snip-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(msg)
                    .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                    .color(p.text_muted)
                    .wrap(),
            )
    } else {
        let p_row = *p;
        col()
            .key("snip-list-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("snip-results")
                    .role("listbox")
                    .label("Snippets")
                    .px(8.0)
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        s.snippet_filtered.len(),
                        row_h,
                        |s: &Launcher, i| {
                            let store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                            let idx = s.snippet_filtered[i];
                            std::borrow::Cow::Owned(store.items()[idx].id.clone())
                        },
                        move |s: &Launcher, i| {
                            let item = {
                                let store =
                                    s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                                let idx = s.snippet_filtered[i];
                                store.items()[idx].clone()
                            };
                            let on = i == s.snippet_picked;
                            render_snippet_row(item, i, on, scale, &p_row)
                        },
                    )
                    .virtual_rows_version(s.snippet_filter_version),
            )
    };

    let list_pane = col()
        .w(290.0)
        .h_full()
        .min_h(0.0)
        .child(crate::render_section_header(section_title, scale, p))
        .child(list_body);

    let selected = s.selected_snippet();
    let preview_pane = render_preview_pane(s, selected.as_ref(), scale, p);

    let split_body = row()
        .key("snip-body")
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(preview_pane);

    let primary_label = if crate::snippet_paste_on_enter(s, false) {
        "Paste to Active App"
    } else {
        "Copy Snippet"
    };
    let footer = crate::render_action_bar(
        format!("Snippets · {total_count} items"),
        primary_label,
        |s, tx| {
            let paste = crate::snippet_paste_on_enter(s, false);
            crate::run_selected_snippet(s, tx, paste);
        },
        scale,
        p,
    );

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(split_body)
        .child(footer)
}

fn render_snippet_row(item: Snippet, row_index: usize, on: bool, scale: f32, p: &Palette) -> El {
    let press_id = item.id.clone();
    let double_id = item.id.clone();
    let secondary_id = item.id.clone();
    let row_h = (SNIP_ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let tile_idx = item
        .title
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_add(usize::from(b)))
        % 6;

    let (tile_bg, tile_fg) = p.tile_pair(tile_idx);
    let tile = render_tile_glyph(Glyph::Code, tile_size, 6.0, tile_bg, tile_fg);

    let shortcut_hint = item
        .shortcut
        .as_deref()
        .filter(|sc| !sc.is_empty())
        .map(format_shortcut_hint)
        .or_else(|| {
            (item.keyword.is_empty() && row_index < 9)
                .then(|| crate::shortcut_ui::key_text(&format!("⌘{}", row_index + 1)).into_owned())
        });

    let mut row_el = row()
        .key(item.id.as_str())
        .role("option")
        .label(item.title.clone())
        .w_full()
        .h(row_h)
        .px(10.0)
        .radius(8.0)
        .gap(10.0)
        .center_y()
        .fill(if on { p.hover } else { Color::TRANSPARENT })
        .hover(p.row_hover(on))
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut Launcher, _| {
            s.select_snippet_by_id(&press_id);
        })
        .on_double_press_tx(move |s: &mut Launcher, tx| {
            if s.select_snippet_by_id(&double_id) {
                let paste = crate::snippet_paste_on_enter(s, false);
                crate::run_selected_snippet(s, tx, paste);
            }
        })
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            if s.select_snippet_by_id(&secondary_id) {
                s.open_action_panel_at(Some([press.x, press.y]), tx);
            }
        })
        .child(tile)
        .child(
            text(item.title)
                .font(TextStyle::new(13.5 * scale, 500.0))
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );

    if !item.keyword.is_empty() {
        row_el = row_el.child(
            text(item.keyword)
                .font(TextStyle::new(11.5 * scale, 400.0).family(MONO_FAMILY))
                .color(p.text_faint),
        );
    }

    if item.pinned {
        row_el = row_el.child(
            text("●")
                .font(TextStyle::new(9.0 * scale, 600.0))
                .color(p.accent),
        );
    } else if let Some(hint) = shortcut_hint {
        row_el = row_el.child(
            text(hint)
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(p.text_faint),
        );
    }

    row_el
}

fn render_preview_pane(s: &Launcher, item: Option<&Snippet>, scale: f32, p: &Palette) -> El {
    let mono_body = TextStyle::new(12.5 * scale, 400.0)
        .lh(18.5 * scale)
        .family(MONO_FAMILY);

    let container = col()
        .key("snip-preview")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);

    let Some(item) = item else {
        return container.center().px(18.0).child(
            text(crate::shortcut_ui::key_text(
                "Select a snippet or press ⌘N to create one",
            ))
            .font(TextStyle::new(13.0 * scale, 400.0))
            .color(p.text_muted),
        );
    };

    let now = s.current_now();
    let empty_args = HashMap::new();
    let clip_sample = if s.fixed_now.is_some() {
        Some("sample clipboard text")
    } else {
        None
    };
    let rendered = render_template(
        &item.content,
        &TemplateContext {
            now: &now,
            clipboard: clip_sample,
            arguments: &empty_args,
        },
    );
    let show_resolved = rendered.plain != item.content && item.content.contains('{');

    let mut body_col = col()
        .key("snip-preview-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(18.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text(item.title.clone())
                .font(TextStyle::new(15.0 * scale, 600.0))
                .color(p.text)
                .wrap(),
        )
        .child(
            text(truncate_preview(&item.content))
                .font(mono_body)
                .color(p.text)
                .wrap(),
        );

    if show_resolved {
        body_col = body_col.child(
            col()
                .w_full()
                .padding(12.0)
                .gap(6.0)
                .radius(8.0)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(
                    text("Resolved Preview")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(
                    text(truncate_preview(&rendered.plain))
                        .font(mono_body)
                        .color(p.text)
                        .wrap(),
                ),
        );
    }

    let keyword_display = if item.keyword.is_empty() {
        None
    } else {
        Some(item.keyword.clone())
    };
    let shortcut_display = item
        .shortcut
        .as_deref()
        .filter(|sc| !sc.is_empty())
        .map(format_shortcut_hint);
    let tags_display = if item.tags.is_empty() {
        "None".to_owned()
    } else {
        item.tags.join(", ")
    };

    let info_block = col()
        .key("snip-info")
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
            "Keyword",
            keyword_display.as_deref(),
            scale,
            p,
        ))
        .child(info_row(
            "Shortcut",
            shortcut_display.unwrap_or_else(|| "None".to_owned()),
            item.shortcut.as_deref().is_none_or(str::is_empty),
            scale,
            p,
        ))
        .child(info_row(
            "Tags",
            tags_display,
            item.tags.is_empty(),
            scale,
            p,
        ))
        .child(info_row(
            "Uses",
            item.use_count.to_string(),
            false,
            scale,
            p,
        ));

    container
        .on_secondary_press(|s: &mut Launcher, press, tx| {
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(body_col)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(info_block)
}

pub(crate) fn info_row(
    label: &'static str,
    value: String,
    muted: bool,
    scale: f32,
    p: &Palette,
) -> El {
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        )
        .child(
            text(value)
                .font(TextStyle::new(
                    12.0 * scale,
                    if muted { 400.0 } else { 500.0 },
                ))
                .color(if muted { p.text_faint } else { p.text })
                .truncate(),
        )
}

pub(crate) fn info_row_mono(
    label: &'static str,
    value: Option<&str>,
    scale: f32,
    p: &Palette,
) -> El {
    let val_el = match value {
        Some(v) => text(v.to_owned())
            .font(TextStyle::new(12.0 * scale, 500.0).family(MONO_FAMILY))
            .color(p.text)
            .truncate(),
        None => text("None")
            .font(TextStyle::new(12.0 * scale, 400.0))
            .color(p.text_faint),
    };
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        )
        .child(val_el)
}

fn render_editor(s: &Launcher, ed: &SnippetEditorState, scale: f32, p: &Palette) -> El {
    let sans_input = TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale);
    let mono_input = TextStyle::new(12.5 * scale, 400.0)
        .lh(18.5 * scale)
        .family(MONO_FAMILY);
    let title_label = if ed.editing_id.is_some() {
        "Edit Snippet"
    } else {
        "New Snippet"
    };

    let header = row()
        .key("snip-edit-header")
        .h((56.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "snip-edit-back",
            "Cancel edit",
            scale,
            p,
            |s: &mut Launcher, tx| s.cancel_snippet_subview(Some(tx)),
        ))
        .child(
            text(title_label)
                .font(TextStyle::new(16.0 * scale, 600.0))
                .color(p.text),
        );

    let title_box = labeled_input_box(
        "Title",
        scale,
        p,
        ed.active_field == SnippetEditorField::Title,
        text_input(&ed.title, sans_input)
            .key("snip-edit-title")
            .label("Snippet title")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("Work Email Signature", p.text_faint)
            .on_edit(|s: &mut Launcher| match &mut s.snippet_subview {
                SnippetSubview::Edit(ed) => &mut ed.title,
                _ => &mut s.snippet_query,
            })
            .on_input_key(|s, ev, tx| {
                handle_snippet_editor_key(s, Some(SnippetEditorField::Title), ev, tx)
            })
            .on_submit(|s: &mut Launcher, tx| s.save_snippet_editor(tx)),
    );

    let keyword_box = labeled_input_box(
        "Keyword (auto-expand trigger)",
        scale,
        p,
        ed.active_field == SnippetEditorField::Keyword,
        text_input(&ed.keyword, mono_input)
            .key("snip-edit-keyword")
            .label("Snippet keyword")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder(";email", p.text_faint)
            .on_edit(|s: &mut Launcher| match &mut s.snippet_subview {
                SnippetSubview::Edit(ed) => &mut ed.keyword,
                _ => &mut s.snippet_query,
            })
            .on_input_key(|s, ev, tx| {
                handle_snippet_editor_key(s, Some(SnippetEditorField::Keyword), ev, tx)
            })
            .on_submit(|s: &mut Launcher, tx| s.save_snippet_editor(tx)),
    );

    let shortcut_recorder = render_shortcut_recorder(
        "snip-edit-shortcut",
        "Snippet global shortcut",
        &ed.shortcut,
        296.0,
        p,
        |s: &mut Launcher| match &mut s.snippet_subview {
            SnippetSubview::Edit(ed) => &mut ed.shortcut,
            _ => unreachable!("shortcut recorder only mounted inside Edit subview"),
        },
        |_s: &mut Launcher, _next, _tx| Ok(()),
    );
    let shortcut_box = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(5.0)
        .child(
            text("Shortcut (optional)")
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(shortcut_recorder);

    let tags_box = labeled_input_box(
        "Tags (comma-separated)",
        scale,
        p,
        ed.active_field == SnippetEditorField::Tags,
        text_input(&ed.tags, sans_input)
            .key("snip-edit-tags")
            .label("Snippet tags")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("work, email", p.text_faint)
            .on_edit(|s: &mut Launcher| match &mut s.snippet_subview {
                SnippetSubview::Edit(ed) => &mut ed.tags,
                _ => &mut s.snippet_query,
            })
            .on_input_key(|s, ev, tx| {
                handle_snippet_editor_key(s, Some(SnippetEditorField::Tags), ev, tx)
            })
            .on_submit(|s: &mut Launcher, tx| s.save_snippet_editor(tx)),
    );

    let meta_grid = col()
        .w_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(title_box.grow(1.0).min_w(0.0))
                .child(keyword_box.grow(1.0).min_w(0.0)),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(shortcut_box)
                .child(tags_box.grow(1.0).min_w(0.0)),
        );

    let content_field = text_input(&ed.content, mono_input)
        .key("snip-edit-content")
        .label("Snippet content")
        .line_home_end(true)
        .reveal_caret_on_focus(true)
        .w_full()
        .min_h(96.0)
        .color(p.text)
        .placeholder(
            "Type snippet body… Supports {date}, {time}, {clipboard}, {cursor}, {argument name=\"topic\"}",
            p.text_faint,
        )
        .on_edit(|s: &mut Launcher| match &mut s.snippet_subview {
            SnippetSubview::Edit(ed) => &mut ed.content,
            _ => &mut s.snippet_query,
        })
        .on_input_key(|s, ev, tx| {
            handle_snippet_editor_key(s, Some(SnippetEditorField::Content), ev, tx)
        })
        .on_submit(|s: &mut Launcher, _| {
            if let SnippetSubview::Edit(ed) = &mut s.snippet_subview {
                ed.content.insert("\n");
            }
        });

    let content_box = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(5.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Content")
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.text_muted),
                )
                .child(spacer())
                .child(
                    text("{date} · {time} · {clipboard} · {cursor} · {argument} · {link}")
                        .font(TextStyle::new(11.0 * scale, 400.0).family(MONO_FAMILY))
                        .color(p.text_faint),
                ),
        )
        .child(
            col()
                .key("snip-edit-content-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(10.0)
                .radius(8.0)
                .fill(p.surface)
                .border(
                    1.0,
                    if ed.active_field == SnippetEditorField::Content {
                        p.accent
                    } else {
                        p.border
                    },
                )
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(content_field),
        );

    let mut form = col()
        .key("snip-edit-form")
        .grow(1.0)
        .min_h(0.0)
        .px(18.0)
        .py(12.0)
        .gap(10.0)
        .child(meta_grid)
        .child(content_box);

    if let Some(err) = &ed.error {
        form = form.child(
            row()
                .key("snip-edit-error")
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

    let _ = s;
    let footer = row()
        .key("snip-edit-footer")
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
            "snip-edit-cancel-btn",
            "Cancel",
            false,
            scale,
            p,
            |s, tx| s.cancel_snippet_subview(Some(tx)),
        ))
        .child(footer_btn(
            "snip-edit-save-btn",
            "Save Snippet",
            true,
            scale,
            p,
            |s, tx| s.save_snippet_editor(tx),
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

fn render_arg_prompt(s: &Launcher, prompt: &SnippetArgPrompt, scale: f32, p: &Palette) -> El {
    let sans_input = TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale);
    let mono_body = TextStyle::new(12.5 * scale, 400.0)
        .lh(18.5 * scale)
        .family(MONO_FAMILY);

    let header = row()
        .key("snip-arg-header")
        .h((56.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "snip-arg-back",
            "Back to snippets",
            scale,
            p,
            |s: &mut Launcher, tx| s.cancel_snippet_subview(Some(tx)),
        ))
        .child(
            text(prompt.title.clone())
                .font(TextStyle::new(16.0 * scale, 600.0))
                .color(p.text)
                .truncate(),
        );

    let mut fields_col = col().w_full().gap(10.0);
    for (idx, (spec, edit)) in prompt.specs.iter().zip(prompt.inputs.iter()).enumerate() {
        let placeholder = spec.default.as_deref().unwrap_or("Enter value…").to_owned();
        let focused = idx == prompt.active_idx;
        fields_col = fields_col.child(
            col()
                .w_full()
                .gap(5.0)
                .child(
                    text(spec.name.clone())
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.text_muted),
                )
                .child(
                    el().w_full()
                        .h((34.0 * scale).round())
                        .px(10.0)
                        .center_y()
                        .radius(8.0)
                        .fill(p.surface)
                        .border(1.0, if focused { p.accent } else { p.border })
                        .child(
                            text_input(edit, sans_input)
                                .key(arg_field_key(idx))
                                .label(spec.name.clone())
                                .single_line()
                                .w_full()
                                .color(p.text)
                                .placeholder(placeholder, p.text_faint)
                                .on_edit(edit_access(move |s: &mut Launcher| {
                                    if let SnippetSubview::PromptArgs(p_state) =
                                        &mut s.snippet_subview
                                        && let Some(input) = p_state.inputs.get_mut(idx)
                                    {
                                        input
                                    } else {
                                        &mut s.snippet_query
                                    }
                                }))
                                .on_input_key(move |s, ev, tx| {
                                    handle_snippet_arg_key(s, Some(idx), ev, tx)
                                })
                                .on_submit(|s: &mut Launcher, tx| s.confirm_snippet_arg_prompt(tx)),
                        ),
                ),
        );
    }

    let now = s.current_now();
    let arg_map = prompt.collect_map();
    let rendered = render_template(
        &prompt.content,
        &TemplateContext {
            now: &now,
            clipboard: None,
            arguments: &arg_map,
        },
    );

    let body = col()
        .key("snip-arg-body")
        .grow(1.0)
        .min_h(0.0)
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(fields_col)
        .child(
            col()
                .w_full()
                .padding(12.0)
                .gap(6.0)
                .radius(8.0)
                .fill(p.surface)
                .border(1.0, p.border)
                .child(
                    text("Live Preview")
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text_muted),
                )
                .child(
                    text(truncate_preview(&rendered.plain))
                        .font(mono_body)
                        .color(p.text)
                        .wrap(),
                ),
        );

    let run_label = if prompt.paste {
        "Paste Now"
    } else {
        "Copy Now"
    };
    let footer = row()
        .key("snip-arg-footer")
        .h((40.0 * scale).round())
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(p.surface)
        .child(keycap_hint("Tab", "Next", scale, p))
        .child(keycap_hint("↵", "Run", scale, p))
        .child(keycap_hint("Esc", "Cancel", scale, p))
        .child(spacer())
        .child(footer_btn(
            "snip-arg-cancel",
            "Cancel",
            false,
            scale,
            p,
            |s, tx| {
                s.cancel_snippet_subview(Some(tx));
            },
        ))
        .child(footer_btn(
            "snip-arg-run",
            run_label,
            true,
            scale,
            p,
            |s, tx| {
                s.confirm_snippet_arg_prompt(tx);
            },
        ));

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(footer)
}

pub(crate) fn handle_snippet_editor_key(
    s: &mut Launcher,
    field: Option<SnippetEditorField>,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_char(ev, 's') {
        s.save_snippet_editor(tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        if let SnippetSubview::Edit(ed) = &mut s.snippet_subview {
            let cur = field.unwrap_or(ed.active_field);
            let next = if ev.mods.shift {
                cur.prev()
            } else {
                cur.next()
            };
            ed.focus_field(next, Some(tx));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if let SnippetSubview::Edit(ed) = &mut s.snippet_subview
            && ed.shortcut.recording
        {
            ed.shortcut.cancel();
            return true;
        }
        s.cancel_snippet_subview(Some(tx));
        return true;
    }
    false
}

pub(crate) fn handle_snippet_arg_key(
    s: &mut Launcher,
    idx: Option<usize>,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        if let SnippetSubview::PromptArgs(prompt) = &mut s.snippet_subview
            && !prompt.inputs.is_empty()
        {
            let cur = idx.unwrap_or(prompt.active_idx) % prompt.inputs.len();
            let next = if ev.mods.shift {
                (cur + prompt.inputs.len() - 1) % prompt.inputs.len()
            } else {
                (cur + 1) % prompt.inputs.len()
            };
            prompt.focus_idx(next, Some(tx));
        }
        return true;
    }
    if ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        let alternate_paste = crate::snippet_paste_on_enter(s, true);
        if let SnippetSubview::PromptArgs(prompt) = &mut s.snippet_subview {
            if ev.mods.shift {
                prompt.paste = alternate_paste;
            }
            if idx.is_none() || ev.mods.shift {
                s.confirm_snippet_arg_prompt(tx);
                return true;
            }
        }
        return false;
    }
    if ev.key == Key::Escape {
        s.cancel_snippet_subview(Some(tx));
        return true;
    }
    false
}

pub(crate) fn labeled_input_box(
    label: &str,
    scale: f32,
    p: &Palette,
    focused: bool,
    input: El,
) -> El {
    col()
        .gap(5.0)
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(
            el().w_full()
                .h((32.0 * scale).round())
                .px(10.0)
                .center_y()
                .radius(8.0)
                .fill(p.surface)
                .border(1.0, if focused { p.accent } else { p.border })
                .child(input),
        )
}

pub(crate) fn keycap_hint(key: &str, label: &str, scale: f32, p: &Palette) -> El {
    row()
        .gap(5.0)
        .center_y()
        .child(crate::render_keycap(key, scale, p))
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_muted),
        )
}

pub(crate) fn keycap_pair_hint(k1: &str, k2: &str, label: &str, scale: f32, p: &Palette) -> El {
    row()
        .gap(4.0)
        .center_y()
        .child(crate::render_keycap(k1, scale, p))
        .child(crate::render_keycap(k2, scale, p))
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_muted),
        )
}

pub(crate) fn footer_btn(
    key: &'static str,
    label: &str,
    primary: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label)
        .h((28.0 * scale).round())
        .px(12.0)
        .radius(6.0)
        .center_y()
        .fill(if primary { p.accent } else { p.bg })
        .on_press_tx(on_press)
        .child(
            text(label)
                .font(TextStyle::new(
                    12.5 * scale,
                    if primary { 600.0 } else { 500.0 },
                ))
                .color(if primary { p.accent_text } else { p.text }),
        );

    if !primary {
        btn = btn.border(1.0, p.border).hover(p.hover);
    }

    btn
}

fn truncate_preview(s: &str) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(PREVIEW_MAX_CHARS).collect();
    let remaining = chars.count();
    if remaining == 0 {
        collected
    } else {
        format!("{collected}\n\n… (+{remaining} more characters)")
    }
}
