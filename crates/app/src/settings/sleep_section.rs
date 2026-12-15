//! Settings → Sleep Schedule: bedtime routines that quit browsers and other apps, pause music
//! and put the computer to sleep, with a countdown on the notch first.

use launch_core::{
    KNOWN_BROWSERS, MAX_SLEEP_ROUTINES, RoutineAction, SleepRoutine, next_routine_id,
    parse_routine_time, sanitized_sleep_routines,
};
use rune::{Color, El, TextEdit, TextStyle, Tx, col, edit_access, el, row, text, text_input};

use super::{
    GROUP_RADIUS, SettingsState, compact_input_box, group_with, secondary_button, setting_row,
    sync_prefs_and_launcher, toggle_switch,
};
use crate::theme::Palette;

pub(super) const KEYWORDS: &[&str] = &[
    "sleep",
    "schedule",
    "bedtime",
    "routine",
    "night",
    "browser",
    "browsers",
    "zen",
    "chrome",
    "brave",
    "safari",
    "quit",
    "close",
    "music",
    "pause",
    "lock",
    "timer",
    "shutdown",
    "wind down",
];

pub(super) const ROW_LABELS: &[&str] = &[
    "Routines",
    "Name",
    "Time",
    "Days",
    "Quit browsers",
    "Also quit",
    "Pause music",
    "Force quit",
    "Then",
    "Warn on the notch",
];

const DAY_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const WARN_CHOICES: [(u32, &str); 4] = [(0, "Off"), (1, "1 min"), (5, "5 min"), (10, "10 min")];

/// One routine's text fields: name, time, more apps to quit.
pub struct RoutineEdits {
    name: TextEdit,
    time: TextEdit,
    apps: TextEdit,
}

impl RoutineEdits {
    fn from(r: &SleepRoutine) -> Self {
        Self {
            name: TextEdit::new(&r.name),
            time: TextEdit::new(format!("{:02}:{:02}", r.hour, r.minute)),
            apps: TextEdit::new(r.quit_apps.join(", ")),
        }
    }
}

fn all_edits(list: &[SleepRoutine]) -> Vec<RoutineEdits> {
    list.iter().map(RoutineEdits::from).collect()
}

/// The editors, created from prefs the first time a field is touched.
fn edits_mut(st: &mut SettingsState) -> &mut Vec<RoutineEdits> {
    let prefs = &st.prefs.sleep_routines;
    st.ui.sleep_edits.get_or_insert_with(|| all_edits(prefs))
}

/// Changes routine `i`, then saves and tells the launcher (which reschedules).
fn change(st: &mut SettingsState, i: usize, tx: &mut Tx, f: impl FnOnce(&mut SleepRoutine)) {
    let Some(r) = st.prefs.sleep_routines.get_mut(i) else {
        return;
    };
    f(r);
    st.prefs.sleep_routines =
        sanitized_sleep_routines(std::mem::take(&mut st.prefs.sleep_routines));
    sync_prefs_and_launcher(st, tx);
}

fn card(key: String, rows: Vec<El>, p: &Palette) -> El {
    let mut card = col()
        .key(key)
        .w_full()
        .radius(GROUP_RADIUS)
        .clip_rounded(GROUP_RADIUS)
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

/// A row of small pressable segments (`segmented_control` with per-routine keys).
fn segments(
    key: String,
    options: &[&str],
    active: impl Fn(usize) -> bool,
    p: &Palette,
    on_select: impl Fn(&mut SettingsState, usize, &mut Tx) + Clone + 'static,
) -> El {
    let mut bar = row()
        .key(key.clone())
        .h(28.0)
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border);
    for (idx, &opt) in options.iter().enumerate() {
        let on = active(idx);
        let cb = on_select.clone();
        bar = bar.child(
            row()
                .key(format!("{key}-{idx}"))
                .role("button")
                .label(opt.to_owned())
                .checked(on)
                .h(22.0)
                .min_w(24.0)
                .px(8.0)
                .center()
                .radius(5.0)
                .fill(if on { p.hover } else { Color::TRANSPARENT })
                .hover(p.hover)
                .child(
                    text(opt.to_owned())
                        .font(TextStyle::new(12.0, if on { 600.0 } else { 400.0 }))
                        .color(if on { p.text } else { p.text_muted }),
                )
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.ui.open_dropdown = None;
                    cb(st, idx, tx);
                }),
        );
    }
    bar
}

fn render_routine(
    s: &SettingsState,
    i: usize,
    r: &SleepRoutine,
    e: &RoutineEdits,
    p: &Palette,
) -> El {
    let enabled = r.enabled;

    let name_input = text_input(&e.name, TextStyle::new(13.0, 600.0))
        .key(format!("input-sleep-name-{i}"))
        .label("Routine name")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("Bedtime", p.text_faint)
        .on_edit(edit_access(move |st: &mut SettingsState| {
            &mut edits_mut(st)[i].name
        }))
        .on_input_change(move |st: &mut SettingsState, tx| {
            let name = edits_mut(st)[i].name.text.clone();
            change(st, i, tx, |r| r.name = name);
        });
    let header = row()
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .child(toggle_switch(
            format!("toggle-sleep-enabled-{i}"),
            "Routine on",
            enabled,
            true,
            p,
            move |st, tx| change(st, i, tx, |r| r.enabled = !r.enabled),
        ))
        .child(compact_input_box(220.0, p, name_input))
        .child(
            text(if enabled {
                r.summary()
            } else {
                "Off".to_owned()
            })
            .font(TextStyle::new(11.5, 400.0))
            .color(p.text_faint)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(secondary_button(
            format!("sleep-remove-{i}"),
            "Remove",
            true,
            true,
            p,
            move |st, tx| {
                if i < st.prefs.sleep_routines.len() {
                    st.prefs.sleep_routines.remove(i);
                    let edits = edits_mut(st);
                    if i < edits.len() {
                        edits.remove(i);
                    }
                    sync_prefs_and_launcher(st, tx);
                }
            },
        ));

    let time_text = e.time.text.trim().to_owned();
    let time_ok = parse_routine_time(&time_text).is_some();
    let time_input = text_input(&e.time, TextStyle::new(12.0, 500.0).features("'tnum' 1"))
        .key(format!("input-sleep-time-{i}"))
        .label("Time")
        .single_line()
        .w_full()
        .color(if time_ok { p.text } else { p.danger })
        .placeholder("23:30", p.text_faint)
        .on_edit(edit_access(move |st: &mut SettingsState| {
            &mut edits_mut(st)[i].time
        }))
        .on_input_change(move |st: &mut SettingsState, tx| {
            let raw = edits_mut(st)[i].time.text.clone();
            if let Some((h, m)) = parse_routine_time(&raw) {
                change(st, i, tx, |r| {
                    r.hour = h;
                    r.minute = m;
                });
            }
        });
    let time_row = setting_row(
        "Time",
        Some(if time_ok || time_text.is_empty() {
            "24-hour or 12-hour, like 23:30 or 11:30pm".to_owned()
        } else {
            "Not a time yet: try 23:30 or 11:30pm".to_owned()
        }),
        compact_input_box(96.0, p, time_input),
        true,
        p,
    );

    let days = r.days;
    let days_row = setting_row(
        "Days",
        Some(r.days_label()),
        segments(
            format!("sleep-days-{i}"),
            &DAY_LETTERS,
            |d| days & (1 << d) != 0,
            p,
            move |st, d, tx| change(st, i, tx, |r| r.days ^= 1 << d),
        )
        .label(DAY_NAMES.join(", ")),
        true,
        p,
    );

    let browsers: Vec<&str> = KNOWN_BROWSERS.iter().take(6).map(|b| b.name).collect();
    let browsers_row = setting_row(
        "Quit browsers",
        Some(format!("{}, and more", browsers.join(", "))),
        toggle_switch(
            format!("toggle-sleep-browsers-{i}"),
            "Quit browsers",
            r.quit_browsers,
            true,
            p,
            move |st, tx| change(st, i, tx, |r| r.quit_browsers = !r.quit_browsers),
        ),
        true,
        p,
    );

    let apps_input = text_input(&e.apps, TextStyle::new(12.0, 400.0))
        .key(format!("input-sleep-apps-{i}"))
        .label("Also quit")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("Slack, Discord, Code", p.text_faint)
        .on_edit(edit_access(move |st: &mut SettingsState| {
            &mut edits_mut(st)[i].apps
        }))
        .on_input_change(move |st: &mut SettingsState, tx| {
            let raw = edits_mut(st)[i].apps.text.clone();
            let apps = raw
                .split([',', '\n'])
                .map(|a| a.trim().to_owned())
                .filter(|a| !a.is_empty())
                .collect();
            change(st, i, tx, |r| r.quit_apps = apps);
        });
    let apps_row = setting_row(
        "Also quit",
        Some("App names or bundle IDs, separated by commas".to_owned()),
        compact_input_box(240.0, p, apps_input),
        true,
        p,
    );

    let music_row = setting_row(
        "Pause music",
        Some("Music, Spotify or YouTube Music, if it's playing".to_owned()),
        toggle_switch(
            format!("toggle-sleep-music-{i}"),
            "Pause music",
            r.pause_music,
            true,
            p,
            move |st, tx| change(st, i, tx, |r| r.pause_music = !r.pause_music),
        ),
        true,
        p,
    );

    let force_row = setting_row(
        "Force quit",
        Some(format!(
            "Apps still open after {} s are force quit (unsaved work is lost)",
            crate::sleep_schedule::QUIT_GRACE_SECS
        )),
        toggle_switch(
            format!("toggle-sleep-force-{i}"),
            "Force quit",
            r.force_quit,
            true,
            p,
            move |st, tx| change(st, i, tx, |r| r.force_quit = !r.force_quit),
        ),
        true,
        p,
    );

    let action_labels: Vec<&str> = RoutineAction::ALL.iter().map(|a| a.label()).collect();
    let action = r.action;
    let action_row = setting_row(
        "Then",
        None,
        segments(
            format!("sleep-action-{i}"),
            &action_labels,
            |k| RoutineAction::ALL[k] == action,
            p,
            move |st, k, tx| change(st, i, tx, |r| r.action = RoutineAction::ALL[k]),
        ),
        true,
        p,
    );

    let warn = r.warn_minutes;
    let warn_labels: Vec<&str> = WARN_CHOICES.iter().map(|(_, l)| *l).collect();
    let warn_row = setting_row(
        "Warn on the notch",
        Some(if warn == 0 {
            "Runs without a countdown".to_owned()
        } else {
            "Counts down with +15 min and Skip".to_owned()
        }),
        segments(
            format!("sleep-warn-{i}"),
            &warn_labels,
            |k| WARN_CHOICES[k].0 == warn,
            p,
            move |st, k, tx| change(st, i, tx, |r| r.warn_minutes = WARN_CHOICES[k].0),
        ),
        true,
        p,
    );

    let _ = s;
    card(
        format!("sleep-routine-card-{i}"),
        vec![
            header,
            time_row,
            days_row,
            browsers_row,
            apps_row,
            music_row,
            force_row,
            action_row,
            warn_row,
        ],
        p,
    )
}

pub(super) fn render_sleep_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let fallback = all_edits(&s.prefs.sleep_routines);
    let edits =
        s.ui.sleep_edits
            .as_ref()
            .filter(|e| e.len() == s.prefs.sleep_routines.len())
            .unwrap_or(&fallback);

    let mut out = Vec::new();
    for (i, r) in s.prefs.sleep_routines.iter().enumerate() {
        if let Some(e) = edits.get(i) {
            out.push(render_routine(s, i, r, e, p));
        }
    }

    let can_add = s.prefs.sleep_routines.len() < MAX_SLEEP_ROUTINES;
    let footer = row()
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .child(
            text(
                "Routines run only while Launch is open and the computer is awake. One that \
                 comes due while it's asleep is skipped, never run late.",
            )
            .font(TextStyle::new(11.5, 400.0))
            .color(p.text_faint)
            .wrap()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(secondary_button(
            "sleep-add",
            "Add Routine",
            false,
            can_add,
            p,
            |st, tx| {
                let list = &st.prefs.sleep_routines;
                if list.len() >= MAX_SLEEP_ROUTINES {
                    return;
                }
                let routine = SleepRoutine {
                    id: next_routine_id(list),
                    name: if list.is_empty() {
                        "Bedtime".to_owned()
                    } else {
                        format!("Routine {}", list.len() + 1)
                    },
                    ..SleepRoutine::default()
                };
                edits_mut(st).push(RoutineEdits::from(&routine));
                st.prefs.sleep_routines.push(routine);
                sync_prefs_and_launcher(st, tx);
            },
        ));
    out.push(card("sleep-add-card".to_owned(), vec![footer], p));

    vec![group_with(
        "Routines",
        Some("Open “Sleep Schedule” in the launcher to see what's next, skip or snooze".to_owned()),
        None,
        col().w_full().gap(12.0).children(out),
        p,
    )]
}
