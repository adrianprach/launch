use crate::theme::Palette;
use launch_core::{AnswerCard, CalendarPreview};
use rune::tok::{radius, type_};
use rune::{Color, El, Family, TextStyle, col, el, row, spacer, text};

const WEEKDAY_HEADERS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

pub fn render_answer_card<S: 'static>(
    card: &AnswerCard,
    selected: bool,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let badge_bg = if selected { p.accent } else { p.badge_bg };
    let badge_fg = if selected {
        if p.dark { p.bg } else { Color::WHITE }
    } else {
        p.badge_fg
    };

    let badge_el = el()
        .px(7.0)
        .py(2.0)
        .radius(4.0)
        .fill(badge_bg)
        .border(1.0, if selected { p.accent } else { p.border })
        .child(
            text(format!("[{}]", card.badge))
                .font(
                    TextStyle::new(10.5, 600.0)
                        .family(Family::SystemMono)
                        .tracking(0.3),
                )
                .color(badge_fg),
        );

    let hint_text = match (selected, &card.alt_copy_value) {
        (true, Some(_)) => "[↵] Copy  [⇧↵] ISO",
        (true, None) => "[↵] Copy",
        (false, _) => "Click or ↑ to copy",
    };

    if let Some(cal) = &card.calendar {
        render_calendar_card(card, cal, selected, badge_el, hint_text, p, on_press)
    } else {
        render_compact_card(card, selected, badge_el, hint_text, p, on_press)
    }
}

fn card_frame(selected: bool, p: &Palette) -> (Color, f32, Color) {
    if selected {
        (p.accent_fill, 1.5, p.accent_border)
    } else {
        (p.surface, 1.0, p.border)
    }
}

fn render_compact_card<S: 'static>(
    card: &AnswerCard,
    selected: bool,
    badge_el: El,
    hint_text: &'static str,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let (bg, border_w, border_color) = card_frame(selected, p);
    let mono_result = TextStyle::new(22.0, 600.0)
        .family(Family::SystemMono)
        .features("'tnum' 1")
        .lh(28.0);
    let hint_style = TextStyle::new(10.5, 500.0).family(Family::SystemMono);

    col()
        .key("answer-card")
        .role("option")
        .label(format!("{}: {}", card.badge, card.primary))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(radius::MD)
        .fill(bg)
        .border(border_w, border_color)
        .hover(if selected { p.accent_fill } else { p.hover })
        .on_press_tx(on_press)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(badge_el)
                .child(
                    text(card.input_echo.clone())
                        .font(type_::LABEL)
                        .color(p.text_muted)
                        .truncate(),
                )
                .child(spacer())
                .child(text(hint_text).font(hint_style).color(if selected {
                    p.accent_text
                } else {
                    p.text_muted
                })),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(
                    text(card.primary.clone())
                        .font(mono_result)
                        .color(p.text)
                        .wrap(),
                )
                .child(spacer()),
        )
        .child(
            text(card.secondary.clone())
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_muted)
                .truncate(),
        )
}

fn render_calendar_card<S: 'static>(
    card: &AnswerCard,
    cal: &CalendarPreview,
    selected: bool,
    badge_el: El,
    hint_text: &'static str,
    p: &Palette,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let (bg, border_w, border_color) = card_frame(selected, p);
    let hint_style = TextStyle::new(10.5, 500.0).family(Family::SystemMono);

    let iso_badge = card.alt_copy_value.as_ref().map(|alt| {
        el().px(7.0)
            .py(2.0)
            .radius(4.0)
            .fill(p.surface_alt)
            .border(1.0, p.border)
            .child(
                text(alt.clone())
                    .font(
                        TextStyle::new(11.0, 500.0)
                            .family(Family::SystemMono)
                            .features("'tnum' 1"),
                    )
                    .color(p.text),
            )
    });

    let mut left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .items_start()
        .child(
            row().w_full().gap(8.0).center_y().child(badge_el).child(
                text(card.input_echo.clone())
                    .font(type_::LABEL)
                    .color(p.text_muted)
                    .truncate(),
            ),
        )
        .child(
            text(card.primary.clone())
                .font(TextStyle::new(17.5, 600.0).lh(23.0))
                .color(p.text)
                .wrap(),
        )
        .child(
            text(card.secondary.clone())
                .font(TextStyle::new(12.0, 400.0).lh(17.0))
                .color(p.text_muted)
                .wrap(),
        );

    left = left.child(spacer());

    let mut action_row = row().w_full().gap(8.0).center_y();
    if let Some(iso) = iso_badge {
        action_row = action_row.child(iso);
    }
    action_row = action_row
        .child(spacer())
        .child(text(hint_text).font(hint_style).color(if selected {
            p.accent_text
        } else {
            p.text_muted
        }));
    left = left.child(action_row);

    let grid = render_mini_calendar(cal, p);

    row()
        .key("answer-card")
        .role("option")
        .label(format!("{}: {}", card.badge, card.primary))
        .w_full()
        .padding(12.0)
        .gap(14.0)
        .radius(radius::MD)
        .fill(bg)
        .border(border_w, border_color)
        .hover(if selected { p.accent_fill } else { p.hover })
        .on_press_tx(on_press)
        .child(left)
        .child(grid)
}

fn render_mini_calendar(cal: &CalendarPreview, p: &Palette) -> El {
    let mono_hdr = TextStyle::new(10.0, 600.0)
        .family(Family::SystemMono)
        .features("'tnum' 1");
    let mono_day = TextStyle::new(11.0, 500.0)
        .family(Family::SystemMono)
        .features("'tnum' 1");
    let mono_wk = TextStyle::new(9.5, 500.0)
        .family(Family::SystemMono)
        .features("'tnum' 1");

    let mut header = row().h(18.0).gap(2.0).center_y().child(
        el().w(20.0)
            .center()
            .child(text("W").font(mono_wk).color(p.text_muted)),
    );
    for day_hdr in WEEKDAY_HEADERS {
        header = header.child(
            el().w(24.0)
                .center()
                .child(text(day_hdr).font(mono_hdr).color(p.text_muted)),
        );
    }

    let mut cal_box = col()
        .key("mini-calendar")
        .w(220.0)
        .shrink()
        .padding(8.0)
        .gap(3.0)
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .pb(2.0)
                .child(
                    text(cal.month_label.clone())
                        .font(TextStyle::new(11.5, 600.0).family(Family::SystemMono))
                        .color(p.text),
                )
                .child(spacer()),
        )
        .child(header);

    let offset = usize::from(cal.first_weekday_mon0);
    let total_days = usize::from(cal.days_in_month);

    for (row_idx, wk_num) in cal.week_numbers.iter().enumerate() {
        let mut wk_row = row().h(20.0).gap(2.0).center_y().child(
            el().w(20.0).center().child(
                text(format!("{wk_num:02}"))
                    .font(mono_wk)
                    .color(p.text_faint),
            ),
        );

        for col_idx in 0..7_usize {
            let slot = row_idx * 7 + col_idx;
            if slot < offset || slot >= offset + total_days {
                wk_row = wk_row.child(el().w(24.0).h(20.0));
                continue;
            }
            let day = (slot - offset + 1) as u8;
            let is_highlighted = cal
                .highlight_start
                .zip(cal.highlight_end)
                .is_some_and(|(s, e)| day >= s && day <= e);
            let is_today = cal.today_day == Some(day);

            let (cell_fill, cell_border, cell_fg) = if is_highlighted {
                let on_accent = if p.dark { p.bg } else { Color::WHITE };
                (
                    p.accent,
                    if is_today { Some(p.text) } else { None },
                    on_accent,
                )
            } else if is_today {
                (p.today_bg, Some(p.accent_border), p.accent_text)
            } else {
                (Color::TRANSPARENT, None, p.text)
            };

            let mut cell = el().w(24.0).h(20.0).radius(4.0).center().fill(cell_fill);
            if let Some(b_col) = cell_border {
                cell = cell.border(1.0, b_col);
            }
            cell = cell.child(text(day.to_string()).font(mono_day).color(cell_fg));
            wk_row = wk_row.child(cell);
        }

        cal_box = cal_box.child(wk_row);
    }

    cal_box
}
