use crate::theme::{MONO_FAMILY, Palette};
use launch_core::{AnswerCard, CalendarPreview, DefinitionPreview, WeekStart, ZoneClock};
use rune::{El, PointerPress, TextStyle, col, el, row, spacer, text};

const WEEKDAY_HEADERS_MON: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
const WEEKDAY_HEADERS_SUN: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

pub fn render_answer_card<S: 'static>(
    card: &AnswerCard,
    selected: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_double_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_secondary_press: impl Fn(&mut S, PointerPress, &mut rune::Tx) + 'static,
) -> El {
    if let Some(cal) = &card.calendar {
        render_calendar_card(
            card,
            cal,
            selected,
            scale,
            p,
            on_press,
            on_double_press,
            on_secondary_press,
        )
    } else if !card.zones.is_empty() {
        render_zones_card(
            card,
            selected,
            scale,
            p,
            on_press,
            on_double_press,
            on_secondary_press,
        )
    } else if let Some(def) = &card.definition {
        render_definition_card(
            card,
            def,
            selected,
            scale,
            p,
            on_press,
            on_double_press,
            on_secondary_press,
        )
    } else {
        render_compact_card(
            card,
            selected,
            scale,
            p,
            on_press,
            on_double_press,
            on_secondary_press,
        )
    }
}

fn format_category_label(badge: &str) -> String {
    match badge.to_ascii_uppercase().as_str() {
        "MATH" => "Calculator".to_owned(),
        "UNIT" => "Unit Conversion".to_owned(),
        "BASE" => "Base Conversion".to_owned(),
        "DATE" => "Date".to_owned(),
        "WEEK" => "Week".to_owned(),
        "MONTH" => "Month".to_owned(),
        "DURATION" => "Duration".to_owned(),
        "COUNTDOWN" => "Countdown".to_owned(),
        "TZ" | "TIME" | "TIMEZONE" => "Time Zone".to_owned(),
        "CLOCK" => "Time".to_owned(),
        "DICT" => "Dictionary".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => {
                    format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
                }
                None => "Result".to_owned(),
            }
        }
    }
}

fn render_compact_card<S: 'static>(
    card: &AnswerCard,
    selected: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_double_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_secondary_press: impl Fn(&mut S, PointerPress, &mut rune::Tx) + 'static,
) -> El {
    let bg = if selected { p.hover } else { p.surface };

    let expr_len = card.input_echo.chars().count();
    let expr_size = if expr_len > 24 {
        17.0
    } else if expr_len > 16 {
        20.0
    } else {
        26.0
    } * scale;
    let expr_style = TextStyle::new(expr_size, 500.0)
        .family(MONO_FAMILY)
        .features("'tnum' 1")
        .lh(expr_size + 6.0 * scale);

    let ans_len = card.primary.chars().count();
    let ans_size = if ans_len > 18 {
        20.0
    } else if ans_len > 10 {
        26.0
    } else {
        34.0
    } * scale;
    let ans_style = TextStyle::new(ans_size, 600.0)
        .family(MONO_FAMILY)
        .features("'tnum' 1")
        .lh(ans_size + 6.0 * scale);

    let sub_style = TextStyle::new(12.0 * scale, 400.0);

    row()
        .key("answer-card")
        .role("option")
        .label(format!("{}: {}", card.badge, card.primary))
        .w_full()
        .px(20.0)
        .py(18.0)
        .gap(16.0)
        .center_y()
        .radius(10.0)
        .fill(bg)
        .border(1.0, p.border)
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(on_press)
        .on_double_press_tx(on_double_press)
        .on_secondary_press(on_secondary_press)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .items_center()
                .gap(6.0)
                .child(
                    text(card.input_echo.clone())
                        .font(expr_style)
                        .color(p.text)
                        .truncate(),
                )
                .child(text("Expression").font(sub_style).color(p.text_muted)),
        )
        .child(
            text("→")
                .font(TextStyle::new(20.0 * scale, 400.0))
                .color(p.text_faint),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .items_center()
                .gap(6.0)
                .child(
                    text(card.primary.clone())
                        .font(ans_style)
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(card.secondary.clone())
                        .font(sub_style)
                        .color(p.text_muted)
                        .truncate(),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_calendar_card<S: 'static>(
    card: &AnswerCard,
    cal: &CalendarPreview,
    selected: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_double_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_secondary_press: impl Fn(&mut S, PointerPress, &mut rune::Tx) + 'static,
) -> El {
    let bg = if selected { p.hover } else { p.surface };
    let category = format_category_label(card.badge);
    let header_label = if card.input_echo.trim().is_empty() {
        category
    } else {
        format!("{category} · {}", card.input_echo)
    };

    let mut left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(7.0)
        .items_start()
        .child(
            text(header_label)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.accent)
                .truncate(),
        )
        .child(
            text(card.primary.clone())
                .font(TextStyle::new(24.0 * scale, 600.0).lh(30.0 * scale))
                .color(p.text)
                .wrap(),
        );

    if !card.secondary.is_empty() {
        left = left.child(
            text(card.secondary.clone())
                .font(TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale))
                .color(p.text_muted)
                .wrap(),
        );
    }

    left = left.child(spacer());

    if let Some(alt) = &card.alt_copy_value {
        left = left.child(
            el().px(8.0).py(3.0).radius(5.0).fill(p.badge_bg).child(
                text(alt.clone())
                    .font(
                        TextStyle::new(11.5 * scale, 500.0)
                            .family(MONO_FAMILY)
                            .features("'tnum' 1"),
                    )
                    .color(p.text_muted),
            ),
        );
    }

    let grid = render_mini_calendar(cal, p);

    row()
        .key("answer-card")
        .role("option")
        .label(format!("{}: {}", card.badge, card.primary))
        .w_full()
        .padding(16.0)
        .gap(16.0)
        .radius(10.0)
        .fill(bg)
        .border(1.0, p.border)
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(on_press)
        .on_double_press_tx(on_double_press)
        .on_secondary_press(on_secondary_press)
        .child(left)
        .child(grid)
}

/// World clock for a country on several offsets: the country and its span on top, then one
/// tile per zone (city, local time, offset and difference) in two columns.
fn render_zones_card<S: 'static>(
    card: &AnswerCard,
    selected: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_double_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_secondary_press: impl Fn(&mut S, PointerPress, &mut rune::Tx) + 'static,
) -> El {
    let bg = if selected { p.hover } else { p.surface };
    let header_label = format!(
        "{} · {}",
        format_category_label(card.badge),
        card.input_echo
    );

    let header = col()
        .w_full()
        .gap(4.0)
        .items_start()
        .child(
            text(header_label)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.accent)
                .truncate(),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    text(card.primary.clone())
                        .font(TextStyle::new(22.0 * scale, 600.0).lh(27.0 * scale))
                        .color(p.text)
                        .truncate(),
                )
                .child(spacer())
                .child(
                    text(card.secondary.clone())
                        .font(TextStyle::new(12.5 * scale, 400.0))
                        .color(p.text_muted)
                        .truncate(),
                ),
        );

    let columns = if card.zones.len() > 3 { 2 } else { 1 };
    let per_column = card.zones.len().div_ceil(columns);
    let mut grid = row().w_full().gap(8.0).items_start();
    for chunk in card.zones.chunks(per_column) {
        let mut column = col().grow(1.0).w(0.0).min_w(0.0).gap(6.0);
        for zone in chunk {
            column = column.child(render_zone_tile(zone, scale, p));
        }
        grid = grid.child(column);
    }

    col()
        .key("answer-card")
        .role("option")
        .label(format!(
            "{}: {}",
            card.badge,
            card.copy_value.replace('\n', ", ")
        ))
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(10.0)
        .fill(bg)
        .border(1.0, p.border)
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(on_press)
        .on_double_press_tx(on_double_press)
        .on_secondary_press(on_secondary_press)
        .child(header)
        .child(grid)
}

fn render_zone_tile(zone: &ZoneClock, scale: f32, p: &Palette) -> El {
    row()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(10.0)
        .center_y()
        .radius(7.0)
        .fill(p.badge_bg)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .items_start()
                .child(
                    text(zone.place.clone())
                        .font(TextStyle::new(13.0 * scale, 600.0))
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(zone.detail.clone())
                        .font(TextStyle::new(11.0 * scale, 400.0))
                        .color(p.text_muted)
                        .truncate(),
                ),
        )
        .child(
            text(zone.time.clone())
                .font(
                    TextStyle::new(16.0 * scale, 600.0)
                        .family(MONO_FAMILY)
                        .features("'tnum' 1"),
                )
                .color(p.text),
        )
}

/// Dictionary answer: headword + first sense on the left, part-of-speech inset on the right
/// (same two-pane shape as the calendar card).
#[allow(clippy::too_many_arguments)]
fn render_definition_card<S: 'static>(
    card: &AnswerCard,
    def: &DefinitionPreview,
    selected: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_double_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_secondary_press: impl Fn(&mut S, PointerPress, &mut rune::Tx) + 'static,
) -> El {
    let bg = if selected { p.hover } else { p.surface };
    let category = format_category_label(card.badge);
    let header_label = if def.term.eq_ignore_ascii_case(&def.headword) {
        category
    } else {
        format!("{category} · {}", def.term)
    };

    let mut left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_start()
        .child(
            text(header_label)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.accent)
                .truncate(),
        )
        .child(
            text(def.headword.clone())
                .font(TextStyle::new(22.0 * scale, 600.0).lh(27.0 * scale))
                .color(p.text)
                .truncate(),
        );

    if let Some(pron) = &def.pronunciation {
        left = left.child(
            text(format!("/{pron}/"))
                .font(
                    TextStyle::new(13.0 * scale, 400.0)
                        .lh(18.0 * scale)
                        .italic(),
                )
                .color(p.text_muted)
                .truncate(),
        );
    }

    if let Some(definition) = &def.definition {
        left = left.child(
            text(definition.clone())
                .font(TextStyle::new(14.0 * scale, 400.0).lh(20.0 * scale))
                .color(p.text)
                .wrap(),
        );
    } else {
        left = left.child(
            text(card.primary.clone())
                .font(TextStyle::new(14.0 * scale, 400.0).lh(20.0 * scale))
                .color(p.text)
                .wrap(),
        );
    }

    if let Some(example) = &def.example {
        left = left.child(
            text(format!("“{example}”"))
                .font(
                    TextStyle::new(13.0 * scale, 400.0)
                        .lh(18.0 * scale)
                        .italic(),
                )
                .color(p.text_muted)
                .wrap(),
        );
    } else if def.definition.is_none() {
        left = left.child(
            text(card.secondary.clone())
                .font(TextStyle::new(13.0 * scale, 400.0).lh(18.0 * scale))
                .color(p.text_muted)
                .wrap(),
        );
    }

    left = left.child(spacer());

    let footer = if def.more > 0 {
        let label = if def.more == 1 {
            "+1 more sense".to_owned()
        } else {
            format!("+{} more senses", def.more)
        };
        Some(label)
    } else if def.definition.is_some() {
        Some("Enter shows the full entry".to_owned())
    } else {
        None
    };
    if let Some(footer) = footer {
        left = left.child(
            el().px(8.0).py(3.0).radius(5.0).fill(p.badge_bg).child(
                text(footer)
                    .font(TextStyle::new(11.5 * scale, 500.0))
                    .color(p.text_muted),
            ),
        );
    }

    let side = render_definition_side(def, scale, p);

    row()
        .key("answer-card")
        .role("option")
        .label(format!("{}: {}", card.badge, def.headword))
        .w_full()
        .padding(16.0)
        .gap(16.0)
        .radius(10.0)
        .fill(bg)
        .border(1.0, p.border)
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(on_press)
        .on_double_press_tx(on_double_press)
        .on_secondary_press(on_secondary_press)
        .child(left)
        .child(side)
}

fn render_definition_side(def: &DefinitionPreview, scale: f32, p: &Palette) -> El {
    let pos = def
        .part_of_speech
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("—");
    let initial = def
        .headword
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    let senses = def.more + usize::from(def.definition.is_some());
    let senses_label = match senses {
        0 => "No entry".to_owned(),
        1 => "1 sense".to_owned(),
        n => format!("{n} senses"),
    };

    col()
        .key("definition-side")
        .w(132.0 * scale)
        .shrink()
        .px(12.0 * scale)
        .py(14.0 * scale)
        .gap(10.0 * scale)
        .radius(8.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .items_center()
        .child(
            text(pos.to_owned())
                .font(TextStyle::new(11.5 * scale, 600.0))
                .color(p.accent)
                .truncate(),
        )
        .child(
            text(initial)
                .font(TextStyle::new(36.0 * scale, 600.0).lh(40.0 * scale))
                .color(p.text),
        )
        .child(
            text(senses_label)
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(p.text_muted),
        )
}

fn render_mini_calendar(cal: &CalendarPreview, p: &Palette) -> El {
    let hdr_style = TextStyle::new(10.5, 500.0);
    let mono_day = TextStyle::new(11.5, 500.0)
        .family(MONO_FAMILY)
        .features("'tnum' 1");
    let mono_day_bold = TextStyle::new(11.5, 600.0)
        .family(MONO_FAMILY)
        .features("'tnum' 1");
    let mono_wk = TextStyle::new(10.0, 500.0)
        .family(MONO_FAMILY)
        .features("'tnum' 1");

    let weekday_headers = match cal.week_start {
        WeekStart::Monday => WEEKDAY_HEADERS_MON,
        WeekStart::Sunday => WEEKDAY_HEADERS_SUN,
    };

    let mut header = row()
        .h(18.0)
        .gap(0.0)
        .center_y()
        .child(el().w(22.0).center());
    for day_hdr in weekday_headers {
        header = header.child(
            el().w(26.0)
                .center()
                .child(text(day_hdr).font(hdr_style).color(p.text_faint)),
        );
    }

    let mut cal_box = col()
        .key("mini-calendar")
        .w(224.0)
        .shrink()
        .px(9.0)
        .py(10.0)
        .gap(2.0)
        .radius(8.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .px(2.0)
                .pb(4.0)
                .child(
                    text(cal.month_label.clone())
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.text),
                )
                .child(spacer()),
        )
        .child(header);

    let offset = usize::from(cal.first_weekday_col0());
    let total_days = usize::from(cal.days_in_month);
    let highlight_range = cal.highlight_start.zip(cal.highlight_end);
    let is_range = highlight_range.is_some_and(|(s, e)| s != e);

    for (row_idx, wk_num) in cal.week_numbers.iter().enumerate() {
        let mut wk_row = row().h(24.0).gap(0.0).center_y().child(
            el().w(22.0).h(24.0).center().child(
                text(format!("{wk_num:02}"))
                    .font(mono_wk)
                    .color(p.text_faint),
            ),
        );

        for col_idx in 0..7_usize {
            let slot = row_idx * 7 + col_idx;
            if slot < offset || slot >= offset + total_days {
                wk_row = wk_row.child(el().w(26.0).h(24.0));
                continue;
            }
            let day = (slot - offset + 1) as u8;
            let is_highlighted = highlight_range.is_some_and(|(s, e)| day >= s && day <= e);
            let is_today = cal.today_day == Some(day);

            let cell = if is_highlighted {
                if is_range {
                    let (range_start, range_end) = highlight_range.unwrap();
                    let left_r = if day == range_start || col_idx == 0 {
                        6.0
                    } else {
                        0.0
                    };
                    let right_r = if day == range_end || col_idx == 6 {
                        6.0
                    } else {
                        0.0
                    };
                    let (fg, font) = if is_today {
                        (p.accent, mono_day_bold)
                    } else {
                        (p.text, mono_day)
                    };
                    el().w(26.0)
                        .h(24.0)
                        .corners([left_r, right_r, right_r, left_r])
                        .center()
                        .fill(p.accent.alpha(0.24))
                        .child(text(day.to_string()).font(font).color(fg))
                } else {
                    el().w(26.0)
                        .h(24.0)
                        .radius(6.0)
                        .center()
                        .fill(p.accent)
                        .child(
                            text(day.to_string())
                                .font(mono_day_bold)
                                .color(p.accent_text),
                        )
                }
            } else if is_today {
                el().w(26.0)
                    .h(24.0)
                    .radius(6.0)
                    .center()
                    .fill(p.hover)
                    .child(text(day.to_string()).font(mono_day_bold).color(p.accent))
            } else {
                el().w(26.0)
                    .h(24.0)
                    .center()
                    .child(text(day.to_string()).font(mono_day).color(p.text))
            };

            wk_row = wk_row.child(cell);
        }

        cal_box = cal_box.child(wk_row);
    }

    cal_box
}
