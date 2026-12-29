//! Settings → Advanced → Place Nicknames: the user's own names for world-clock places
//! (`pp` for Phnom Penh), used by `time in pp`, `10pm at pp` and `pp 10pm`.

use super::text_input;
use launch_core::{MAX_PLACE_NICKNAMES, PlaceNickname, sanitized_place_nicknames};
use rune::{El, TextEdit, TextStyle, edit_access, row, text};

use super::{
    SettingsState, compact_input_box, group_with, secondary_button, settings_card,
    sync_prefs_and_refresh_items,
};
use crate::theme::Palette;

/// Group label, also listed in the Advanced row labels for the sidebar search.
pub(super) const GROUP_LABEL: &str = "Place Nicknames";

fn nickname_edits(list: &[PlaceNickname]) -> Vec<(TextEdit, TextEdit)> {
    list.iter()
        .map(|n| (TextEdit::new(&n.nickname), TextEdit::new(&n.place)))
        .collect()
}

/// The editors, created from prefs the first time a row is touched.
fn edits_mut(st: &mut SettingsState) -> &mut Vec<(TextEdit, TextEdit)> {
    let prefs = &st.prefs.place_nicknames;
    st.ui
        .place_nickname_edits
        .get_or_insert_with(|| nickname_edits(prefs))
}

/// Saves the rows to prefs (half-filled rows wait until they have both fields) and refreshes
/// the launcher's answer card.
fn save(st: &mut SettingsState, tx: &mut rune::Tx) {
    let list = edits_mut(st)
        .iter()
        .map(|(nickname, place)| PlaceNickname::new(&nickname.text, &place.text))
        .collect();
    st.prefs.place_nicknames = sanitized_place_nicknames(list);
    sync_prefs_and_refresh_items(st, tx);
}

pub(super) fn render_place_nicknames_group(s: &SettingsState, p: &Palette) -> El {
    let fallback = nickname_edits(&s.prefs.place_nicknames);
    let edits = s.ui.place_nickname_edits.as_ref().unwrap_or(&fallback);
    let mut rows = Vec::with_capacity(edits.len() + 1);
    for (i, (nickname, place)) in edits.iter().enumerate() {
        let nickname_input = text_input(nickname, TextStyle::new(12.0, 500.0))
            .key(format!("input-place-nickname-{i}"))
            .label("Nickname")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("pp", p.text_faint)
            .on_edit(edit_access(move |st: &mut SettingsState| {
                &mut edits_mut(st)[i].0
            }))
            .on_input_change(save);
        let place_input = text_input(place, TextStyle::new(12.0, 400.0))
            .key(format!("input-place-nickname-place-{i}"))
            .label("Place")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("Phnom Penh", p.text_faint)
            .on_edit(edit_access(move |st: &mut SettingsState| {
                &mut edits_mut(st)[i].1
            }))
            .on_input_change(save);
        // What the world clock makes of the place, so a typo shows straight away.
        let place_text = place.text.trim();
        let (check, check_color) = if place_text.is_empty() {
            (String::new(), p.text_faint)
        } else {
            match launch_search::describe_place(place_text) {
                Some(found) => (found, p.text_faint),
                None => ("Unknown place".to_owned(), p.danger),
            }
        };
        rows.push(
            row()
                .key(format!("place-nickname-row-{i}"))
                .w_full()
                .px(14.0)
                .py(9.0)
                .gap(8.0)
                .center_y()
                .child(compact_input_box(120.0, p, nickname_input))
                .child(compact_input_box(200.0, p, place_input))
                .child(
                    text(check)
                        .font(TextStyle::new(11.5, 400.0))
                        .color(check_color)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(secondary_button(
                    format!("place-nickname-remove-{i}"),
                    "Remove",
                    true,
                    true,
                    p,
                    move |st, tx| {
                        let edits = edits_mut(st);
                        if i < edits.len() {
                            edits.remove(i);
                        }
                        save(st, tx);
                    },
                )),
        );
    }
    let can_add = edits.len() < MAX_PLACE_NICKNAMES;
    rows.push(
        row()
            .w_full()
            .px(14.0)
            .py(9.0)
            .gap(8.0)
            .center_y()
            .child(
                text("Try “time in pp”, “10pm at pp” or “pp 10pm”.")
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.text_faint)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(secondary_button(
                "place-nickname-add",
                "Add Nickname",
                false,
                can_add,
                p,
                |st, _| {
                    let edits = edits_mut(st);
                    if edits.len() < MAX_PLACE_NICKNAMES {
                        edits.push((TextEdit::default(), TextEdit::default()));
                    }
                },
            )),
    );
    group_with(
        GROUP_LABEL,
        Some("Your own names for places in the world clock".to_owned()),
        None,
        settings_card("advanced-place-nicknames-card", rows, p),
        p,
    )
}
