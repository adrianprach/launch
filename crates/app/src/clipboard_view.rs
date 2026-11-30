use launch_clipboard::{
    ClipboardFilter, ClipboardItem, ClipboardKind, format_bytes, format_relative_age,
};
use launch_core::ClipboardPrimaryAction;
use rune::{
    Color, El, Family, GrowthSpec, ScrollSpec, SurfaceFit, TextStyle, col, el, row, text,
    text_input,
};

use crate::Launcher;
use crate::icons::{Glyph, render_tile_glyph};
use crate::theme::{MONO_FAMILY, Palette};

const CLIP_ROW_HEIGHT: f32 = 40.0;
const PREVIEW_TEXT_MAX_CHARS: usize = 4_000;

pub fn render_clipboard_view(s: &Launcher, _system_dark: bool, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (CLIP_ROW_HEIGHT * scale).round();

    let query_input = text_input(
        &s.clipboard_query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("clip-query")
    .label("Search clipboard history")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search copied text, links, images, files…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.clipboard_query)
    .on_input_change(|s: &mut Launcher, _| s.recompute_clipboard_filter())
    .on_input_key(crate::handle_clipboard_key)
    .on_submit(|s: &mut Launcher, tx| {
        let paste = crate::clipboard_paste_on_enter(s, false);
        crate::copy_or_paste_clipboard_picked(s, tx, paste);
    });

    let active_filter_label = clipboard_filter_label(s.clipboard_filter);
    let filter_trigger = row()
        .key("clip-filter-dropdown")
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
            if s.clipboard_filter_open {
                p.accent
            } else {
                p.border
            },
        )
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, _| {
            s.clipboard_filter_open = !s.clipboard_filter_open;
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
        .key("clip-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "clip-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_clipboard_mode(Some(tx)),
        ))
        .child(query_input)
        .child(filter_trigger);

    let total_count = {
        let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        store.items().len()
    };

    let now_secs = if s.fixed_now.is_some() {
        1_795_820_400_i64
    } else {
        launch_clipboard::now_unix_secs()
    };

    let section_title = match s.clipboard_filter {
        ClipboardFilter::All => "History",
        ClipboardFilter::Pinned => "Pinned",
        ClipboardFilter::Text => "Text",
        ClipboardFilter::Link => "Links",
        ClipboardFilter::Image => "Images",
        ClipboardFilter::File => "Files",
    };

    let list_body = if s.clipboard_filtered.is_empty() {
        let empty_msg = if !s.prefs.clipboard_enabled && total_count == 0 {
            "Clipboard capture is paused in Settings"
        } else if total_count == 0 {
            "Clipboard history is empty — copy anything to start"
        } else {
            "No matching clipboard items"
        };
        el().key("clip-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(empty_msg)
                    .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                    .color(p.text_muted)
                    .wrap(),
            )
    } else {
        let p_row = *p;
        col()
            .key("clip-list-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("clip-results")
                    .role("listbox")
                    .label("Clipboard history")
                    .px(8.0)
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        s.clipboard_filtered.len(),
                        row_h,
                        |s: &Launcher, i| {
                            let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
                            let idx = s.clipboard_filtered[i];
                            std::borrow::Cow::Owned(store.items()[idx].id.clone())
                        },
                        move |s: &Launcher, i| {
                            let item = {
                                let store =
                                    s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
                                let idx = s.clipboard_filtered[i];
                                store.items()[idx].clone()
                            };
                            let on = i == s.clipboard_picked;
                            render_clip_row(item, i, on, scale, &p_row)
                        },
                    )
                    .virtual_rows_version(s.clipboard_filter_version),
            )
    };

    let list_pane = col()
        .w(290.0)
        .h_full()
        .min_h(0.0)
        .child(crate::render_section_header(section_title, scale, p))
        .child(list_body);

    let selected_item = s.selected_clipboard_item();
    let preview_pane = render_preview_pane(s, selected_item.as_ref(), now_secs, scale, p);

    let split_body = row()
        .key("clip-body")
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(preview_pane);

    let context = if s.prefs.clipboard_enabled {
        format!("Clipboard History · {total_count} items")
    } else {
        format!("Clipboard Paused · {total_count} items")
    };

    let primary_label = match s.prefs.clipboard_primary {
        ClipboardPrimaryAction::Paste => "Paste to Active App",
        ClipboardPrimaryAction::Copy => "Copy to Clipboard",
    };

    let footer = crate::render_action_bar(
        context,
        primary_label,
        |s, tx| {
            let paste = crate::clipboard_paste_on_enter(s, false);
            crate::copy_or_paste_clipboard_picked(s, tx, paste);
        },
        scale,
        p,
    );

    let mut panel = col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(split_body)
        .child(footer);

    if s.clipboard_filter_open {
        panel = panel.child(render_filter_popover(s.clipboard_filter, scale, p));
    }

    panel
}

fn clipboard_filter_label(filter: ClipboardFilter) -> &'static str {
    match filter {
        ClipboardFilter::All => "All Types",
        ClipboardFilter::Pinned => "Pinned",
        ClipboardFilter::Text => "Text",
        ClipboardFilter::Link => "Links",
        ClipboardFilter::Image => "Images",
        ClipboardFilter::File => "Files",
    }
}

fn render_filter_popover(current: ClipboardFilter, scale: f32, p: &Palette) -> El {
    let shadow_color = Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 });
    let top_pin = (56.0 * scale).round() - 4.0;
    let mut popover = col()
        .key("clip-filter-popover")
        .w(168.0)
        .pin(None, Some(top_pin), Some(18.0), None)
        .paint_order(90)
        .radius(8.0)
        .padding(4.0)
        .gap(2.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(8.0, 24.0, shadow_color)
        .modal_tx(true, |s: &mut Launcher, _| {
            s.clipboard_filter_open = false;
        });

    for filter in ClipboardFilter::ALL {
        let active = current == filter;
        let label = clipboard_filter_label(filter);
        let mut option = row()
            .key(format!("clip-filter-opt-{}", filter.label()))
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
            .on_press_tx(move |s: &mut Launcher, _| {
                s.set_clipboard_filter(filter);
                s.clipboard_filter_open = false;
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

fn render_clip_row(item: ClipboardItem, row_index: usize, on: bool, scale: f32, p: &Palette) -> El {
    let item_id = item.id.clone();
    let row_h = (CLIP_ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();
    let (tile_idx, glyph) = match item.kind {
        ClipboardKind::Text => (0, Glyph::TextLines),
        ClipboardKind::Link => (2, Glyph::Link),
        ClipboardKind::Image => (4, Glyph::Image),
        ClipboardKind::File => (1, Glyph::Document),
    };

    let tile = render_tile_glyph(glyph, tile_size, 6.0, p.tile(tile_idx), p.accent_text);

    let mut row_el = row()
        .key(item.id.as_str())
        .role("option")
        .label(item.preview.clone())
        .w_full()
        .h(row_h)
        .px(10.0)
        .radius(8.0)
        .gap(10.0)
        .center_y()
        .fill(if on { p.hover } else { Color::TRANSPARENT })
        .hover(p.hover)
        .on_press_tx(move |s: &mut Launcher, tx| {
            let target_pos = {
                let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
                s.clipboard_filtered
                    .iter()
                    .position(|&idx| store.items()[idx].id == item_id)
            };
            if let Some(pos) = target_pos {
                s.clipboard_picked = pos;
                let paste = crate::clipboard_paste_on_enter(s, false);
                crate::copy_or_paste_clipboard_picked(s, tx, paste);
            }
        })
        .child(tile)
        .child(
            text(item.preview)
                .font(TextStyle::new(13.5 * scale, 500.0))
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );

    if item.pinned {
        row_el = row_el.child(
            text("●")
                .font(TextStyle::new(9.0 * scale, 600.0))
                .color(p.accent),
        );
    } else if row_index < 9 {
        row_el = row_el.child(
            text(format!("⌘{}", row_index + 1))
                .font(TextStyle::new(11.0 * scale, 500.0))
                .color(p.text_faint),
        );
    }

    row_el
}

fn render_preview_pane(
    s: &Launcher,
    item: Option<&ClipboardItem>,
    now_secs: i64,
    scale: f32,
    p: &Palette,
) -> El {
    let container = col()
        .key("clip-preview")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);

    let Some(item) = item else {
        return container.center().px(18.0).child(
            text("Select a clipboard item to preview")
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_muted),
        );
    };

    let mono_body = TextStyle::new(12.5 * scale, 400.0)
        .lh(19.0 * scale)
        .family(MONO_FAMILY);
    let prose_body = TextStyle::new(13.5 * scale, 400.0)
        .lh(20.0 * scale)
        .family(Family::Sans);

    let preview_area = match item.kind {
        ClipboardKind::Image => {
            if let Some(img) = s.clip_image_for(item).filter(|i| i.size().is_some()) {
                col()
                    .key("clip-image-preview")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(18.0)
                    .child(
                        el().w_full()
                            .grow(1.0)
                            .min_h(120.0)
                            .radius(8.0)
                            .fill(p.surface)
                            .border(1.0, p.border)
                            .padding(8.0)
                            .center()
                            .child(
                                el().w_full()
                                    .h_full()
                                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
                            ),
                    )
            } else {
                col()
                    .key("clip-image-fallback")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(18.0)
                    .center()
                    .child(
                        text(item.preview.clone())
                            .font(TextStyle::new(13.0 * scale, 400.0))
                            .color(p.text_muted),
                    )
            }
        }
        ClipboardKind::File => {
            let paths = item.file_paths();
            let display = if paths.is_empty() {
                item.content.clone()
            } else {
                paths
                    .iter()
                    .map(|p_item| p_item.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            col()
                .key("clip-preview-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(18.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(display).font(mono_body).color(p.text).wrap())
        }
        ClipboardKind::Text | ClipboardKind::Link => {
            let display = truncate_preview_text(&item.content);
            let body_style =
                if item.kind == ClipboardKind::Link || looks_like_code_or_url(&item.content) {
                    mono_body
                } else {
                    prose_body
                };
            col()
                .key("clip-preview-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(18.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(display).font(body_style).color(p.text).wrap())
        }
    };

    let source_name = item
        .source_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or("Local")
        .to_owned();

    let content_type = match item.kind {
        ClipboardKind::Text => "Plain Text",
        ClipboardKind::Link => "Link",
        ClipboardKind::Image => "Image",
        ClipboardKind::File => "File",
    };

    let (metric_label, metric_value) = match item.kind {
        ClipboardKind::Image => match (item.image_width, item.image_height) {
            (Some(w), Some(h)) => (
                "Dimensions",
                format!("{w} × {h} · {}", format_bytes(item.byte_size)),
            ),
            _ => ("Size", format_bytes(item.byte_size)),
        },
        ClipboardKind::File => {
            let count = item.file_paths().len();
            let unit = if count == 1 { "file" } else { "files" };
            (
                "Files",
                format!("{count} {unit} · {}", format_bytes(item.byte_size)),
            )
        }
        ClipboardKind::Text | ClipboardKind::Link => (
            "Characters",
            format!("{} chars", item.content.chars().count()),
        ),
    };

    let copied_age = format_relative_age(now_secs, item.updated_at_secs);

    let info_block = col()
        .key("clip-info")
        .w_full()
        .px(18.0)
        .py(12.0)
        .gap(6.0)
        .child(
            text("Information")
                .font(TextStyle::new(12.0 * scale, 600.0))
                .color(p.text_muted),
        )
        .child(info_row("Application", source_name, scale, p))
        .child(info_row("Content type", content_type.to_owned(), scale, p))
        .child(info_row(metric_label, metric_value, scale, p))
        .child(info_row("Copied", copied_age, scale, p));

    container
        .child(preview_area)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(info_block)
}

fn info_row(label: &'static str, value: String, scale: f32, p: &Palette) -> El {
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
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text)
                .truncate(),
        )
}

fn looks_like_code_or_url(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return false;
    }
    let prefixes = [
        "http://", "https://", "ssh://", "file://", "{", "[", "<", "fn ", "pub ", "const ", "let ",
        "import ", "export ", "SELECT ", "curl ", "cargo ", "git ", "/", "~/",
    ];
    if prefixes.iter().any(|prefix| trimmed.starts_with(prefix)) {
        return true;
    }
    let code_tokens = ["=>", "::", "->", "==", "!=", "();", "```", "</"];
    code_tokens.iter().any(|tok| trimmed.contains(tok))
}

fn truncate_preview_text(s: &str) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(PREVIEW_TEXT_MAX_CHARS).collect();
    let remaining = chars.count();
    if remaining == 0 {
        collected
    } else {
        format!("{collected}\n\n… (+{remaining} more characters)")
    }
}
