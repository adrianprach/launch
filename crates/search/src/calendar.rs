use crate::timezones::{self, Place, ZonePick};
use jiff::civil::{Date, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Timestamp, Unit, ZonedDateTime};
use launch_core::{AnswerCard, AnswerKind, CalendarPreview, TimeFormat, WeekStart, ZoneClock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarOptions {
    pub week_start: WeekStart,
    pub time_format: TimeFormat,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        Self {
            week_start: WeekStart::Monday,
            time_format: TimeFormat::H24,
        }
    }
}

const LEGACY_OPTIONS: CalendarOptions = CalendarOptions {
    week_start: WeekStart::Monday,
    time_format: TimeFormat::H12,
};

pub fn evaluate(query: &str) -> Option<AnswerCard> {
    let now = ZonedDateTime::now();
    evaluate_at(query, &now)
}

pub fn evaluate_at(query: &str, now: &ZonedDateTime) -> Option<AnswerCard> {
    evaluate_at_with(query, now, LEGACY_OPTIONS)
}

pub fn evaluate_at_with(
    query: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = expand_day_aliases(&normalize_space(&trimmed.to_ascii_lowercase()));
    let today = now.date();

    if let Some(card) = eval_world_clock(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_unix_epoch(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_time_span(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_clock_arithmetic(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_meta_queries(trimmed, &lower, today, opts.week_start) {
        return Some(card);
    }
    if let Some(card) = eval_calendar_view(trimmed, &lower, today, opts.week_start) {
        return Some(card);
    }
    if let Some(card) = eval_difference_or_countdown(trimmed, &lower, today, opts.week_start) {
        return Some(card);
    }
    if let Some(card) = eval_time_offset(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_period_range(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_date_arithmetic(trimmed, &lower, today, opts.week_start) {
        return Some(card);
    }
    if let Some(date) = parse_date_expr(&lower, today, false, opts.week_start) {
        return Some(single_date_card(
            trimmed,
            date,
            today,
            None,
            opts.week_start,
        ));
    }

    None
}

/// Shorthand for the day words: `2mr`, `tmr`, `tmrw`, `2moro` -> `tomorrow`; `yday`, `yest` ->
/// `yesterday`. Only whole words are replaced, so `2mr+3h` works but `tmrx` is left alone.
fn expand_day_aliases(lower: &str) -> String {
    let mut out = String::with_capacity(lower.len() + 8);
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        out.push_str(match word.as_str() {
            "2mr" | "2moro" | "2morrow" | "tmr" | "tmrw" | "tmrow" => "tomorrow",
            "yday" | "yest" | "ystday" => "yesterday",
            other => other,
        });
        word.clear();
    };
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn normalize_space(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn weekday_mon0(w: Weekday) -> i64 {
    match w {
        Weekday::Monday => 0,
        Weekday::Tuesday => 1,
        Weekday::Wednesday => 2,
        Weekday::Thursday => 3,
        Weekday::Friday => 4,
        Weekday::Saturday => 5,
        Weekday::Sunday => 6,
    }
}

fn weekday_offset(w: Weekday, week_start: WeekStart) -> i64 {
    match week_start {
        WeekStart::Monday => weekday_mon0(w),
        WeekStart::Sunday => (weekday_mon0(w) + 1) % 7,
    }
}

fn weekday_full_name(w: Weekday) -> &'static str {
    match w {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

fn weekday_short_name(w: Weekday) -> &'static str {
    match w {
        Weekday::Monday => "Mon",
        Weekday::Tuesday => "Tue",
        Weekday::Wednesday => "Wed",
        Weekday::Thursday => "Thu",
        Weekday::Friday => "Fri",
        Weekday::Saturday => "Sat",
        Weekday::Sunday => "Sun",
    }
}

fn month_full_name(month: i8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "Month",
    }
}

fn month_short_name(month: i8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "Mon",
    }
}

fn format_long_date(d: Date) -> String {
    format!(
        "{}, {} {}, {}",
        weekday_full_name(d.weekday()),
        month_full_name(d.month()),
        d.day(),
        d.year()
    )
}

fn format_short_date(d: Date) -> String {
    format!("{} {}, {}", month_short_name(d.month()), d.day(), d.year())
}

fn format_iso_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

fn format_time_12h(hour: i8, minute: i8) -> String {
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let h12 = match hour % 12 {
        0 => 12,
        n => n,
    };
    format!("{h12}:{minute:02} {suffix}")
}

fn format_time(hour: i8, minute: i8, fmt: TimeFormat) -> String {
    match fmt {
        TimeFormat::H24 => format!("{hour:02}:{minute:02}"),
        TimeFormat::H12 => format_time_12h(hour, minute),
    }
}

fn format_offset(offset: Offset) -> String {
    let total_mins = offset.seconds() / 60;
    let sign = if total_mins >= 0 { '+' } else { '-' };
    let abs = total_mins.abs();
    let hours = abs / 60;
    let mins = abs % 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

fn days_between(from: Date, to: Date) -> i64 {
    from.until((Unit::Day, to))
        .map(|s| i64::from(s.get_days()))
        .unwrap_or(0)
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    if days >= 0 {
        date.checked_add(Span::new().days(days)).ok()
    } else {
        date.checked_sub(Span::new().days(-days)).ok()
    }
}

fn add_months(date: Date, months: i64) -> Option<Date> {
    if months >= 0 {
        date.checked_add(Span::new().months(months)).ok()
    } else {
        date.checked_sub(Span::new().months(-months)).ok()
    }
}

fn add_years(date: Date, years: i64) -> Option<Date> {
    if years >= 0 {
        date.checked_add(Span::new().years(years)).ok()
    } else {
        date.checked_sub(Span::new().years(-years)).ok()
    }
}

fn is_weekday(w: Weekday) -> bool {
    !matches!(w, Weekday::Saturday | Weekday::Sunday)
}

fn add_business_days(mut date: Date, count: i64) -> Option<Date> {
    if count == 0 {
        return Some(date);
    }
    let step = if count > 0 { 1 } else { -1 };
    let mut remaining = count.abs();
    // Guard against absurd offsets keeping search O(1)/sub-ms.
    if remaining > 100_000 {
        return None;
    }
    while remaining > 0 {
        date = add_days(date, step)?;
        if is_weekday(date.weekday()) {
            remaining -= 1;
        }
    }
    Some(date)
}

fn business_days_between(from: Date, to: Date) -> i64 {
    if from == to {
        return 0;
    }
    let (start, end, sign) = if to > from {
        (from, to, 1_i64)
    } else {
        (to, from, -1_i64)
    };
    let total_days = days_between(start, end);
    if total_days > 2_000_000 {
        return 0;
    }
    let full_weeks = total_days / 7;
    let rem = total_days % 7;
    let mut count = full_weeks * 5;
    let mut cursor = start;
    for _ in 0..rem {
        cursor = match add_days(cursor, 1) {
            Some(d) => d,
            None => break,
        };
        if is_weekday(cursor.weekday()) {
            count += 1;
        }
    }
    count * sign
}

fn relative_day_phrase(delta: i64) -> String {
    match delta {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        d if d > 1 => format!("In {d} days"),
        d => format!("{} days ago", -d),
    }
}

fn pluralize(n: i64, singular: &str) -> String {
    if n.abs() == 1 {
        format!("{n} {singular}")
    } else {
        format!("{n} {singular}s")
    }
}

pub fn build_calendar_preview(
    year: i16,
    month: i8,
    today: Date,
    highlight_range: Option<(u8, u8)>,
) -> Option<CalendarPreview> {
    build_calendar_preview_with(year, month, today, highlight_range, WeekStart::Monday)
}

pub fn build_calendar_preview_with(
    year: i16,
    month: i8,
    today: Date,
    highlight_range: Option<(u8, u8)>,
    week_start: WeekStart,
) -> Option<CalendarPreview> {
    let first = Date::new(year, month, 1).ok()?;
    let first_weekday_mon0 = weekday_mon0(first.weekday()) as u8;
    let col_offset = match week_start {
        WeekStart::Monday => first_weekday_mon0,
        WeekStart::Sunday => (first_weekday_mon0 + 1) % 7,
    };
    let days_in_month = first.days_in_month() as u8;
    let today_day = (today.year() == year && today.month() == month).then_some(today.day() as u8);

    let total_cells = usize::from(col_offset) + usize::from(days_in_month);
    let rows = total_cells.div_ceil(7);
    let mut week_numbers = Vec::with_capacity(rows);
    for row in 0..rows {
        let cell_start = row * 7;
        let day_in_month = if cell_start < usize::from(col_offset) {
            1_i8
        } else {
            ((cell_start - usize::from(col_offset)) + 1).min(usize::from(days_in_month)) as i8
        };
        let row_date = Date::new(year, month, day_in_month).ok()?;
        week_numbers.push(row_date.iso_week_date().week());
    }

    let (highlight_start, highlight_end) = match highlight_range {
        Some((s, e)) => (
            Some(s.clamp(1, days_in_month)),
            Some(e.clamp(1, days_in_month)),
        ),
        None => (None, None),
    };

    Some(CalendarPreview {
        year,
        month,
        month_label: format!("{} {}", month_full_name(month), year),
        first_weekday_mon0,
        week_start,
        days_in_month,
        today_day,
        highlight_start,
        highlight_end,
        week_numbers,
    })
}

fn single_date_card(
    echo: &str,
    date: Date,
    today: Date,
    detail_prefix: Option<String>,
    week_start: WeekStart,
) -> AnswerCard {
    let long = format_long_date(date);
    let iso = format_iso_date(date);
    let delta = days_between(today, date);
    let rel = relative_day_phrase(delta);
    let wk = date.iso_week_date().week();
    let day = date.day() as u8;
    let secondary = match detail_prefix {
        Some(prefix) => format!("{prefix} · {rel} · Week {wk} · {iso}"),
        None => format!("{rel} · Week {wk} · {iso}"),
    };
    AnswerCard {
        kind: AnswerKind::Date,
        badge: "DATE",
        input_echo: echo.to_owned(),
        primary: long.clone(),
        secondary,
        copy_value: long,
        alt_copy_value: Some(iso),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            date.year(),
            date.month(),
            today,
            Some((day, day)),
            week_start,
        ),
    }
}

fn choose_range_display_month(start: Date, end: Date) -> (i16, i8, u8, u8) {
    if start.year() == end.year() && start.month() == end.month() {
        return (
            start.year(),
            start.month(),
            start.day() as u8,
            end.day() as u8,
        );
    }
    let start_month_days = (start.days_in_month() - start.day() + 1) as i64;
    let end_month_days = i64::from(end.day());
    if end_month_days > start_month_days {
        (end.year(), end.month(), 1, end.day() as u8)
    } else {
        (
            start.year(),
            start.month(),
            start.day() as u8,
            start.days_in_month() as u8,
        )
    }
}

struct RangeCardSpec<'a> {
    echo: &'a str,
    badge: &'static str,
    primary: String,
    secondary: String,
    copy_value: String,
    alt_copy_value: Option<String>,
    today: Date,
    start: Date,
    end: Date,
    week_start: WeekStart,
}

fn range_date_card(spec: RangeCardSpec<'_>) -> AnswerCard {
    let (year, month, hl_s, hl_e) = choose_range_display_month(spec.start, spec.end);
    AnswerCard {
        kind: AnswerKind::Date,
        badge: spec.badge,
        input_echo: spec.echo.to_owned(),
        primary: spec.primary,
        secondary: spec.secondary,
        copy_value: spec.copy_value,
        alt_copy_value: spec.alt_copy_value,
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            year,
            month,
            spec.today,
            Some((hl_s, hl_e)),
            spec.week_start,
        ),
    }
}

fn fortnight_range_card(
    echo: &str,
    today: Date,
    start: Date,
    end: Date,
    secondary: String,
    week_start: WeekStart,
) -> AnswerCard {
    let label = format!("{} – {}", format_short_date(start), format_short_date(end));
    range_date_card(RangeCardSpec {
        echo,
        badge: "FORTNIGHT",
        primary: label.clone(),
        secondary,
        copy_value: label,
        alt_copy_value: Some(format_iso_date(start)),
        today,
        start,
        end,
        week_start,
    })
}

fn eval_period_range(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let today = now.date();
    let week_start = add_days(today, -weekday_offset(today.weekday(), opts.week_start))?;
    let mon_start = add_days(today, -weekday_mon0(today.weekday()))?;
    let week_span_label = match opts.week_start {
        WeekStart::Monday => "(Mon–Sun)",
        WeekStart::Sunday => "(Sun–Sat)",
    };
    match lower {
        "now" => {
            let t = format_time(now.hour(), now.minute(), opts.time_format);
            let primary = format!("{t} · {}", format_long_date(today));
            let iso = format_iso_date(today);
            return Some(AnswerCard {
                kind: AnswerKind::Date,
                badge: "NOW",
                input_echo: echo.to_owned(),
                primary: primary.clone(),
                secondary: format!(
                    "Week {} · {} · {iso}",
                    today.iso_week_date().week(),
                    format_offset(now.offset())
                ),
                copy_value: primary,
                alt_copy_value: Some(iso),
                definition: None,
                zones: Vec::new(),
                calendar: build_calendar_preview_with(
                    today.year(),
                    today.month(),
                    today,
                    Some((today.day() as u8, today.day() as u8)),
                    opts.week_start,
                ),
            });
        }
        "this week" | "current week" => {
            let end = add_days(week_start, 6)?;
            let label = format!(
                "{} – {}",
                format_short_date(week_start),
                format_short_date(end)
            );
            let wk = end.iso_week_date().week();
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEK",
                primary: label.clone(),
                secondary: format!("This week · ISO Week {wk} {week_span_label}"),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(week_start)),
                today,
                start: week_start,
                end,
                week_start: opts.week_start,
            }));
        }
        "next week" => {
            let start = add_days(week_start, 7)?;
            let end = add_days(start, 6)?;
            let label = format!("{} – {}", format_short_date(start), format_short_date(end));
            let wk = end.iso_week_date().week();
            let starts_in = days_between(today, start);
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEK",
                primary: label.clone(),
                secondary: format!("ISO Week {wk} · Starts in {}", pluralize(starts_in, "day")),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(start)),
                today,
                start,
                end,
                week_start: opts.week_start,
            }));
        }
        "last week" | "prev week" | "previous week" => {
            let start = add_days(week_start, -7)?;
            let end = add_days(start, 6)?;
            let label = format!("{} – {}", format_short_date(start), format_short_date(end));
            let wk = end.iso_week_date().week();
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEK",
                primary: label.clone(),
                secondary: format!("Last week · ISO Week {wk} {week_span_label}"),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(start)),
                today,
                start,
                end,
                week_start: opts.week_start,
            }));
        }
        "fortnight" | "a fortnight" => {
            let target = add_days(today, 14)?;
            return Some(single_date_card(
                echo,
                target,
                today,
                Some("1 fortnight (14 days)".to_owned()),
                opts.week_start,
            ));
        }
        "this fortnight" | "current fortnight" => {
            let end = add_days(week_start, 13)?;
            let wk1 = add_days(week_start, 1)
                .unwrap_or(week_start)
                .iso_week_date()
                .week();
            let wk2 = end.iso_week_date().week();
            return Some(fortnight_range_card(
                echo,
                today,
                week_start,
                end,
                format!("This fortnight · ISO Weeks {wk1}–{wk2} (14 days)"),
                opts.week_start,
            ));
        }
        "next fortnight" => {
            let start = add_days(week_start, 7)?;
            let end = add_days(start, 13)?;
            let wk1 = add_days(start, 1).unwrap_or(start).iso_week_date().week();
            let wk2 = end.iso_week_date().week();
            let starts_in = days_between(today, start);
            let plus_14 = add_days(today, 14)?;
            return Some(fortnight_range_card(
                echo,
                today,
                start,
                end,
                format!(
                    "ISO Weeks {wk1}–{wk2} · Starts in {} (+14d: {})",
                    pluralize(starts_in, "day"),
                    format_short_date(plus_14)
                ),
                opts.week_start,
            ));
        }
        "last fortnight" | "prev fortnight" | "previous fortnight" => {
            let start = add_days(week_start, -14)?;
            let end = add_days(start, 13)?;
            let wk1 = add_days(start, 1).unwrap_or(start).iso_week_date().week();
            let wk2 = end.iso_week_date().week();
            return Some(fortnight_range_card(
                echo,
                today,
                start,
                end,
                format!("Last fortnight · ISO Weeks {wk1}–{wk2} (14 days)"),
                opts.week_start,
            ));
        }
        "this weekend" | "weekend" => {
            let sat = add_days(mon_start, 5)?;
            let sun = add_days(mon_start, 6)?;
            let label = format!("{} – {}", format_short_date(sat), format_short_date(sun));
            let delta = days_between(today, sat);
            let rel = if delta <= 0 {
                "Happening now".to_owned()
            } else {
                format!("Starts in {}", pluralize(delta, "day"))
            };
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEKEND",
                primary: label.clone(),
                secondary: format!("Saturday & Sunday · {rel}"),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(sat)),
                today,
                start: sat,
                end: sun,
                week_start: opts.week_start,
            }));
        }
        "next weekend" => {
            let sat = add_days(mon_start, 12)?;
            let sun = add_days(mon_start, 13)?;
            let label = format!("{} – {}", format_short_date(sat), format_short_date(sun));
            let delta = days_between(today, sat);
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEKEND",
                primary: label.clone(),
                secondary: format!("Next weekend · Starts in {}", pluralize(delta, "day")),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(sat)),
                today,
                start: sat,
                end: sun,
                week_start: opts.week_start,
            }));
        }
        "last weekend" | "prev weekend" | "previous weekend" => {
            let sat = add_days(mon_start, -2)?;
            let sun = add_days(mon_start, -1)?;
            let label = format!("{} – {}", format_short_date(sat), format_short_date(sun));
            return Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEKEND",
                primary: label.clone(),
                secondary: "Last weekend · Saturday & Sunday".to_owned(),
                copy_value: label,
                alt_copy_value: Some(format_iso_date(sat)),
                today,
                start: sat,
                end: sun,
                week_start: opts.week_start,
            }));
        }
        "this month" | "current month" => {
            let first = today.first_of_month();
            let last = today.last_of_month();
            return Some(month_card(
                echo,
                first,
                last,
                today,
                "This month",
                opts.week_start,
            ));
        }
        "next month" => {
            let first = add_months(today.first_of_month(), 1)?;
            let last = first.last_of_month();
            return Some(month_card(
                echo,
                first,
                last,
                today,
                "Next month",
                opts.week_start,
            ));
        }
        "last month" | "prev month" | "previous month" => {
            let first = add_months(today.first_of_month(), -1)?;
            let last = first.last_of_month();
            return Some(month_card(
                echo,
                first,
                last,
                today,
                "Last month",
                opts.week_start,
            ));
        }
        "this year" | "current year" => {
            let first = Date::new(today.year(), 1, 1).ok()?;
            let last = Date::new(today.year(), 12, 31).ok()?;
            return Some(year_card(echo, first, last, today, opts.week_start));
        }
        "next year" => {
            let first = Date::new(today.year() + 1, 1, 1).ok()?;
            let last = Date::new(today.year() + 1, 12, 31).ok()?;
            return Some(year_card(echo, first, last, today, opts.week_start));
        }
        "last year" | "prev year" | "previous year" => {
            let first = Date::new(today.year() - 1, 1, 1).ok()?;
            let last = Date::new(today.year() - 1, 12, 31).ok()?;
            return Some(year_card(echo, first, last, today, opts.week_start));
        }
        "this quarter" | "current quarter" => {
            return Some(quarter_card(echo, today, 0, opts.week_start));
        }
        "next quarter" => return Some(quarter_card(echo, today, 1, opts.week_start)),
        "last quarter" | "prev quarter" | "previous quarter" => {
            return Some(quarter_card(echo, today, -1, opts.week_start));
        }
        _ => {}
    }
    None
}

fn month_card(
    echo: &str,
    first: Date,
    last: Date,
    today: Date,
    context: &str,
    week_start: WeekStart,
) -> AnswerCard {
    let title = format!("{} {}", month_full_name(first.month()), first.year());
    let delta = days_between(today, first);
    let rel = if delta > 0 {
        format!("Starts in {}", pluralize(delta, "day"))
    } else if first.year() == today.year() && first.month() == today.month() {
        format!(
            "{} left this month",
            pluralize(i64::from(last.day() - today.day()), "day")
        )
    } else {
        format!("Ended {} ago", pluralize(-days_between(last, today), "day"))
    };
    let secondary = format!(
        "{context} · {} – {} ({} days) · {rel}",
        format_short_date(first),
        format_short_date(last),
        first.days_in_month()
    );
    AnswerCard {
        kind: AnswerKind::CalendarMonth,
        badge: "MONTH",
        input_echo: echo.to_owned(),
        primary: title.clone(),
        secondary,
        copy_value: title,
        alt_copy_value: Some(format_iso_date(first)),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(first.year(), first.month(), today, None, week_start),
    }
}

fn year_card(
    echo: &str,
    first: Date,
    last: Date,
    today: Date,
    week_start: WeekStart,
) -> AnswerCard {
    let year = first.year();
    let leap = if first.days_in_year() == 366 {
        "Leap year"
    } else {
        "Standard year"
    };
    let title = format!("{year}");
    let delta = days_between(today, first);
    let rel = if year == today.year() {
        format!(
            "Day {} of {} · {} remaining",
            today.day_of_year(),
            today.days_in_year(),
            days_between(today, last)
        )
    } else if delta > 0 {
        format!("Starts in {}", pluralize(delta, "day"))
    } else {
        format!("Ended {} ago", pluralize(-days_between(last, today), "day"))
    };
    AnswerCard {
        kind: AnswerKind::Date,
        badge: "YEAR",
        input_echo: echo.to_owned(),
        primary: title.clone(),
        secondary: format!("{leap} · {} days · {rel}", first.days_in_year()),
        copy_value: title,
        alt_copy_value: Some(format_iso_date(first)),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(year, 1, today, Some((1, 1)), week_start),
    }
}

fn quarter_card(echo: &str, today: Date, offset: i32, week_start: WeekStart) -> AnswerCard {
    let current_q = (i32::from(today.month()) - 1) / 3;
    let abs_q = i32::from(today.year()) * 4 + current_q + offset;
    let year = abs_q.div_euclid(4) as i16;
    let q_idx = abs_q.rem_euclid(4) as i8;
    let start_month = q_idx * 3 + 1;
    let end_month = start_month + 2;
    let start = Date::new(year, start_month, 1).unwrap_or(today);
    let end = Date::new(year, end_month, 1)
        .unwrap_or(today)
        .last_of_month();
    let title = format!("Q{} {year}", q_idx + 1);
    let len_days = days_between(start, end) + 1;
    let label = format!(
        "{} – {} ({len_days} days)",
        format_short_date(start),
        format_short_date(end)
    );
    AnswerCard {
        kind: AnswerKind::Date,
        badge: "QUARTER",
        input_echo: echo.to_owned(),
        primary: title.clone(),
        secondary: label,
        copy_value: title,
        alt_copy_value: Some(format_iso_date(start)),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            start.year(),
            start.month(),
            today,
            Some((1, 1)),
            week_start,
        ),
    }
}

fn eval_meta_queries(
    echo: &str,
    lower: &str,
    today: Date,
    week_start: WeekStart,
) -> Option<AnswerCard> {
    match lower {
        "week number" | "iso week" | "week #" | "this week number" => {
            let iso = today.iso_week_date();
            let wk = iso.week();
            let start = add_days(today, -weekday_offset(today.weekday(), week_start))?;
            let end = add_days(start, 6)?;
            let primary = format!("Week {wk} ({})", iso.year());
            Some(range_date_card(RangeCardSpec {
                echo,
                badge: "WEEK",
                primary,
                secondary: format!("{} – {}", format_short_date(start), format_short_date(end)),
                copy_value: format!("Week {wk}"),
                alt_copy_value: Some(format!("{:04}-W{wk:02}", iso.year())),
                today,
                start,
                end,
                week_start,
            }))
        }
        "day of year" | "current day of year" => {
            let doy = today.day_of_year();
            let total = today.days_in_year();
            let remaining = total - doy;
            let primary = format!("Day {doy} of {total}");
            Some(AnswerCard {
                kind: AnswerKind::Date,
                badge: "DATE",
                input_echo: echo.to_owned(),
                primary: primary.clone(),
                secondary: format!(
                    "{remaining} days left in {} · {}",
                    today.year(),
                    format_iso_date(today)
                ),
                copy_value: doy.to_string(),
                alt_copy_value: Some(primary),
                definition: None,
                zones: Vec::new(),
                calendar: build_calendar_preview_with(
                    today.year(),
                    today.month(),
                    today,
                    Some((today.day() as u8, today.day() as u8)),
                    week_start,
                ),
            })
        }
        _ => None,
    }
}

fn eval_calendar_view(
    echo: &str,
    lower: &str,
    today: Date,
    week_start: WeekStart,
) -> Option<AnswerCard> {
    if matches!(lower, "calendar" | "cal") {
        let first = today.first_of_month();
        let last = today.last_of_month();
        return Some(month_card(
            echo,
            first,
            last,
            today,
            "Current month",
            week_start,
        ));
    }

    let stripped = lower
        .strip_prefix("calendar ")
        .or_else(|| lower.strip_prefix("cal "));

    if let Some(rest) = stripped {
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if let Some((year, month)) = parse_month_year_tokens(&tokens, today, true)
            .or_else(|| parse_relative_month_tokens(&tokens, today))
        {
            let first = Date::new(year, month, 1).ok()?;
            let last = first.last_of_month();
            return Some(month_card(echo, first, last, today, "Calendar", week_start));
        }
    }

    // Bare "<month> <year>" (e.g. "december 2026" or "jan 2027")
    // or relative "<next|coming|last|prev|previous> <month>"
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.len() == 2
        && let Some((year, month)) = parse_month_year_tokens(&tokens, today, true)
            .or_else(|| parse_relative_month_tokens(&tokens, today))
    {
        let first = Date::new(year, month, 1).ok()?;
        let last = first.last_of_month();
        return Some(month_card(echo, first, last, today, "Calendar", week_start));
    }

    // Bare full month name ("december", "february") -> upcoming or current occurrence
    if tokens.len() == 1
        && let Some(month) = parse_month_name(tokens[0], false)
    {
        let year = if month >= today.month() {
            today.year()
        } else {
            today.year() + 1
        };
        let first = Date::new(year, month, 1).ok()?;
        let last = first.last_of_month();
        return Some(month_card(echo, first, last, today, "Calendar", week_start));
    }

    None
}

fn eval_unix_epoch(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    if matches!(
        lower,
        "unix" | "epoch" | "timestamp" | "unix timestamp" | "unix time"
    ) {
        let secs = now.timestamp().as_second();
        let iso = now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
        return Some(AnswerCard {
            kind: AnswerKind::Date,
            badge: "EPOCH",
            input_echo: echo.to_owned(),
            primary: secs.to_string(),
            secondary: format!("Unix epoch seconds · {iso}"),
            copy_value: secs.to_string(),
            alt_copy_value: Some(iso),
            definition: None,
            zones: Vec::new(),
            calendar: None,
        });
    }

    let num_str = lower
        .strip_prefix("epoch ")
        .or_else(|| lower.strip_prefix("unix "))
        .or_else(|| lower.strip_prefix("timestamp "))
        .map(str::trim)
        .or_else(|| {
            if (lower.len() == 10 || lower.len() == 13) && lower.chars().all(|c| c.is_ascii_digit())
            {
                Some(lower)
            } else {
                None
            }
        })?;

    let val: i64 = num_str.parse().ok()?;
    let (ts, unit_label) = if val.abs() >= 100_000_000_000 {
        (Timestamp::from_millisecond(val).ok()?, "ms timestamp")
    } else if (1_000_000_000..=2_600_000_000).contains(&val)
        || lower.starts_with("epoch ")
        || lower.starts_with("unix ")
        || lower.starts_with("timestamp ")
    {
        (Timestamp::from_second(val).ok()?, "s timestamp")
    } else {
        return None;
    };

    let utc = ts.to_zoned_datetime(TimeZone::UTC);
    let local = ts.to_zoned_datetime(now.time_zone().clone());
    let local_fmt = format!(
        "{} · {}",
        format_long_date(local.date()),
        format_time(local.hour(), local.minute(), opts.time_format)
    );
    let utc_iso = utc.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    Some(AnswerCard {
        kind: AnswerKind::Date,
        badge: "EPOCH",
        input_echo: echo.to_owned(),
        primary: local_fmt.clone(),
        secondary: format!("Decoded {unit_label} · UTC: {utc_iso}"),
        copy_value: local_fmt,
        alt_copy_value: Some(utc_iso),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            local.year(),
            local.month(),
            now.date(),
            Some((local.day() as u8, local.day() as u8)),
            opts.week_start,
        ),
    })
}

fn eval_world_clock(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let Some(place) = lower
        .strip_prefix("time in ")
        .or_else(|| lower.strip_prefix("now in "))
        .or_else(|| lower.strip_prefix("time at "))
        .or_else(|| lower.strip_prefix("now at "))
        .or_else(|| lower.strip_prefix("clock "))
        .or_else(|| lower.strip_prefix("date in "))
    else {
        return eval_time_at_place(echo, lower, now, opts);
    };
    let place = place.trim();

    match timezones::resolve(place, now.timestamp())? {
        Place::One(pick) => Some(single_zone_card(echo, &pick, now, opts)),
        Place::Many { country, zones } => {
            Some(multi_zone_card(echo, &country, &zones, now, opts, None))
        }
    }
}

/// A clock time on another city's clock, shown on yours: `10pm at pp`, `22:00 in phnom penh`,
/// `friday 9am in london`, or place first: `pp 10pm`. The answer is your local time; the line under it says which day that
/// is for you and how far ahead or behind that city is.
fn eval_time_at_place(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    // Sums ("9am in london + 3h", "now + 2h in tokyo") are clock arithmetic.
    if lower.contains('+') || lower.starts_with('-') || lower.contains(" -") {
        return None;
    }
    let (pick, base) = time_then_place(lower, now, opts).or_else(|| {
        // "pp 10pm", "london friday 9am": only when the whole query isn't already a time or
        // day here ("christmas 9am" is not Christmas Island).
        if resolve_clock_base_in(lower, now, opts, opts.week_start).is_some() {
            return None;
        }
        place_then_time(lower, now, opts)
    })?;
    let there = base.at;
    let local = there.with_time_zone(now.time_zone().clone());

    let day = |at: &ZonedDateTime| {
        format!(
            "{}, {} {}",
            weekday_short_name(at.weekday()),
            month_short_name(at.month()),
            at.day()
        )
    };
    let primary = format!(
        "{} · {}",
        format_time(local.hour(), local.minute(), opts.time_format),
        day(&local)
    );
    // The query already names the time there, so the line under the answer stays short
    // enough to fit: "Your time · Tomorrow · Phnom Penh 3h 30m behind".
    let diff_mins = (there.offset().seconds() - local.offset().seconds()) / 60;
    let secondary = format!(
        "Your time · {} · {} {}",
        relative_day_phrase(days_between(now.date(), local.date())),
        pick.label,
        format_hour_diff(diff_mins)
    );

    Some(AnswerCard {
        kind: AnswerKind::TimeZone,
        badge: "TIME",
        input_echo: echo.to_owned(),
        primary: primary.clone(),
        secondary,
        copy_value: primary,
        alt_copy_value: Some(local.strftime("%Y-%m-%d %H:%M %:z").to_string()),
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

/// `10pm at pp`, `22:00 in phnom penh`: the clock time read on that city's clock.
fn time_then_place(
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<(ZonePick, ClockBase)> {
    let (when, place) = lower
        .rsplit_once(" in ")
        .or_else(|| lower.rsplit_once(" at "))?;
    let pick = timezones::resolve_one(place.trim())?;
    let base = clock_time_there(when.trim(), &pick, now, opts)?;
    Some((pick, base))
}

/// `pp 10pm`, `new york friday 9am`, `tokyo at 22:00`: the place first, then the clock time.
fn place_then_time(
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<(ZonePick, ClockBase)> {
    let words: Vec<&str> = lower.split_whitespace().collect();
    (1..words.len()).find_map(|split| {
        let pick = timezones::resolve_one(&words[..split].join(" "))?;
        let base = clock_time_there(&words[split..].join(" "), &pick, now, opts)?;
        Some((pick, base))
    })
}

/// `when` read on `pick`'s clock. It needs a clock time: "now" is the world clock card, and a
/// day alone ("christmas in tokyo") gets no answer.
fn clock_time_there(
    when: &str,
    pick: &ZonePick,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<ClockBase> {
    if when.is_empty() {
        return None;
    }
    let base = resolve_clock_base_in(
        when,
        &now.with_time_zone(pick.tz.clone()),
        opts,
        opts.week_start,
    )?;
    (!base.date_only && base.label != "now").then_some(base)
}

fn single_zone_card(
    echo: &str,
    pick: &ZonePick,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> AnswerCard {
    let target = now.with_time_zone(pick.tz.clone());
    let time_str = format_time(target.hour(), target.minute(), opts.time_format);
    let day_str = format!(
        "{}, {} {}",
        weekday_short_name(target.weekday()),
        month_short_name(target.month()),
        target.day()
    );
    let primary = format!("{time_str} · {day_str}");

    let diff_mins = (target.offset().seconds() - now.offset().seconds()) / 60;
    let diff_str = format_hour_diff(diff_mins);
    let place = match &pick.country {
        Some(country) if *country != pick.label => format!("{}, {country}", pick.label),
        _ => pick.label.clone(),
    };
    let offset = format_offset(target.offset());
    let secondary = if pick.name == pick.label {
        format!("{place} · {diff_str}")
    } else {
        format!("{place} ({} · {offset}) · {diff_str}", pick.name)
    };

    AnswerCard {
        kind: AnswerKind::TimeZone,
        badge: "TIME",
        input_echo: echo.to_owned(),
        primary: primary.clone(),
        secondary,
        copy_value: primary,
        alt_copy_value: Some(target.strftime("%Y-%m-%d %H:%M %:z").to_string()),
        definition: None,
        zones: Vec::new(),
        calendar: None,
    }
}

/// A country on several offsets: one row per offset (west to east), each with its main city.
/// `at` is the instant shown, in the user's zone (now, or the result of clock arithmetic, whose
/// `note` then leads the summary and every row names its weekday).
fn multi_zone_card(
    echo: &str,
    country: &str,
    zones: &[ZonePick],
    at: &ZonedDateTime,
    opts: CalendarOptions,
    note: Option<&str>,
) -> AnswerCard {
    let now = at;
    let mut rows = Vec::with_capacity(zones.len());
    let mut copy_lines = Vec::with_capacity(zones.len());
    let mut iso_lines = Vec::with_capacity(zones.len());
    for pick in zones {
        let there = now.with_time_zone(pick.tz.clone());
        let time = format_time(there.hour(), there.minute(), opts.time_format);
        let diff_mins = (there.offset().seconds() - now.offset().seconds()) / 60;
        let mut detail = format!(
            "{} · {}",
            format_offset(there.offset()),
            format_hour_diff(diff_mins)
        );
        let weekday = weekday_short_name(there.weekday());
        if note.is_some() || there.date() != now.date() {
            detail = format!("{weekday} · {detail}");
        }
        copy_lines.push(format!("{} {time} {weekday}", pick.label));
        iso_lines.push(format!(
            "{} {}",
            pick.label,
            there.strftime("%Y-%m-%d %H:%M %:z")
        ));
        rows.push(ZoneClock {
            place: pick.label.clone(),
            time,
            detail,
        });
    }
    let span = match (zones.first(), zones.last()) {
        (Some(first), Some(last)) => format!(
            " · {} to {}",
            format_offset(first.tz.to_offset(now.timestamp())),
            format_offset(last.tz.to_offset(now.timestamp()))
        ),
        _ => String::new(),
    };
    AnswerCard {
        kind: AnswerKind::TimeZone,
        badge: "TIME",
        input_echo: echo.to_owned(),
        primary: country.to_owned(),
        secondary: match note {
            Some(note) => format!("{note} · {} time zones", zones.len()),
            None => format!("{} time zones{span}", zones.len()),
        },
        copy_value: copy_lines.join("\n"),
        alt_copy_value: Some(iso_lines.join("\n")),
        definition: None,
        zones: rows,
        calendar: None,
    }
}

fn format_hour_diff(diff_mins: i32) -> String {
    if diff_mins == 0 {
        return "Same as local time".to_owned();
    }
    let dir = if diff_mins > 0 { "ahead" } else { "behind" };
    let abs = diff_mins.abs();
    let hrs = abs / 60;
    let mins = abs % 60;
    if mins == 0 {
        format!("{hrs}h {dir}")
    } else {
        format!("{hrs}h {mins:02}m {dir}")
    }
}

fn eval_time_offset(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    // Handles sub-day & day/week/month/year offsets:
    //   "in 2 weeks", "in 2h 30m", "+3 days", "2 weeks from now", "5 days ago", "10 business days from now"
    let (sign, rest): (i64, &str) = if let Some(r) = lower.strip_prefix("in ") {
        (1, r.trim())
    } else if let Some(r) = lower.strip_prefix('+') {
        (1, r.trim())
    } else if let Some(r) = lower.strip_suffix(" from now") {
        (1, r.trim())
    } else if let Some(r) = lower.strip_suffix(" from today") {
        (1, r.trim())
    } else if let Some(r) = lower.strip_suffix(" later") {
        (1, r.trim())
    } else if let Some(r) = lower.strip_suffix(" ahead") {
        (1, r.trim())
    } else {
        let r = lower.strip_suffix(" ago")?;
        (-1, r.trim())
    };

    if let Some((hours, mins)) = parse_compound_hm(rest) {
        let total_mins = sign * (hours * 60 + mins);
        let span = Span::new().minutes(total_mins.abs());
        let resolved = if total_mins >= 0 {
            now.checked_add(span).ok()?
        } else {
            now.checked_sub(span).ok()?
        };
        return Some(resolved_time_card(echo, &resolved, now, opts, None, None));
    }

    let (amount, unit) = parse_amount_and_unit(rest)?;
    let target = apply_date_offset(now.date(), sign * amount, unit)?;
    let prefix = match unit {
        OffsetUnit::BusinessDays => Some(format!(
            "{} {}",
            pluralize(amount, "business day"),
            if sign >= 0 { "ahead" } else { "earlier" }
        )),
        _ => None,
    };
    Some(single_date_card(
        echo,
        target,
        now.date(),
        prefix,
        opts.week_start,
    ))
}

/// The card for one resolved instant: its time and long date, a calendar with the day marked, and
/// "Today · note" underneath. Copying gives the display text; ⌥-copy gives ISO.
fn resolved_time_card(
    echo: &str,
    resolved: &ZonedDateTime,
    now: &ZonedDateTime,
    opts: CalendarOptions,
    note: Option<String>,
    city: Option<&str>,
) -> AnswerCard {
    let time_str = format_time(resolved.hour(), resolved.minute(), opts.time_format);
    let date_str = format_long_date(resolved.date());
    let primary = format!("{time_str} · {date_str}");
    let iso = resolved.strftime("%Y-%m-%d %H:%M").to_string();
    let target_date = resolved.date();
    // "Today" / "Tomorrow" are judged on the calendar of the zone the answer is shown in.
    let today = now.with_time_zone(resolved.time_zone().clone()).date();
    let mut parts: Vec<String> = Vec::new();
    parts.extend(city.map(str::to_owned));
    parts.push(relative_day_phrase(days_between(today, target_date)));
    parts.extend(note);
    let mut alt = iso.clone();
    if city.is_some() {
        let local = resolved.with_time_zone(now.time_zone().clone());
        if local.offset() != resolved.offset() {
            parts.push(format!(
                "your time {} {}",
                format_time(local.hour(), local.minute(), opts.time_format),
                weekday_short_name(local.weekday())
            ));
        }
        alt = resolved.strftime("%Y-%m-%d %H:%M %:z").to_string();
    }
    AnswerCard {
        kind: AnswerKind::Date,
        badge: if city.is_some() { "TIME" } else { "CLOCK" },
        input_echo: echo.to_owned(),
        primary: primary.clone(),
        secondary: parts.join(" · "),
        copy_value: primary,
        alt_copy_value: Some(alt),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            target_date.year(),
            target_date.month(),
            today,
            Some((target_date.day() as u8, target_date.day() as u8)),
            opts.week_start,
        ),
    }
}

/// Whole days and extra seconds. Whole days are added as calendar days (so a DST change doesn't
/// shift the wall-clock time); everything else is exact elapsed seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ClockDelta {
    days: i64,
    secs: i64,
}

impl ClockDelta {
    fn scaled(self, sign: i64) -> Self {
        Self {
            days: self.days * sign,
            secs: self.secs * sign,
        }
    }

    fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            days: self.days.checked_add(other.days)?,
            secs: self.secs.checked_add(other.secs)?,
        })
    }

    /// Approximate length, for the "9h 30m earlier" note.
    fn total_secs(self) -> i64 {
        self.days * 86_400 + self.secs
    }
}

const MAX_CLOCK_DELTA_DAYS: i64 = 36_500;

#[derive(Clone, Copy)]
struct ClockUnit {
    secs: i64,
    /// Whole amounts of this unit are added as this many calendar days (0 = exact seconds).
    calendar_days: i64,
    /// False for a bare `m` or `s`, which could mean metres or seconds in a unit conversion.
    strong: bool,
}

fn clock_unit(word: &str) -> Option<ClockUnit> {
    let (secs, calendar_days, strong) = match word {
        "s" | "sec" | "secs" | "second" | "seconds" => (1, 0, false),
        "m" => (60, 0, false),
        "min" | "mins" | "minute" | "minutes" => (60, 0, true),
        "h" | "hr" | "hrs" | "hour" | "hours" => (3_600, 0, true),
        "d" | "day" | "days" => (86_400, 1, true),
        "w" | "wk" | "wks" | "week" | "weeks" => (604_800, 7, true),
        _ => return None,
    };
    Some(ClockUnit {
        secs,
        calendar_days,
        strong,
    })
}

fn delta_of(amount: f64, unit: ClockUnit) -> Option<ClockDelta> {
    if !amount.is_finite() || !(0.0..=1_000_000.0).contains(&amount) {
        return None;
    }
    if unit.calendar_days > 0 && amount.fract() == 0.0 {
        return Some(ClockDelta {
            days: (amount as i64).checked_mul(unit.calendar_days)?,
            secs: 0,
        });
    }
    Some(ClockDelta {
        days: 0,
        secs: (amount * unit.secs as f64).round() as i64,
    })
}

/// `"9.5h"`, `"14hr"`, `"2h30m"`, `"2 hours 30 minutes"`, `"90 min"`, `"1d"`, `"2 weeks"`, `"an hour"`,
/// `"half an hour"`. Returns the delta, whether an unambiguous unit was used, and whether a day or
/// week unit was used.
fn parse_clock_phrase(text: &str) -> Option<(ClockDelta, bool, bool)> {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut i = 0;
    let mut total = ClockDelta::default();
    let mut pairs = 0;
    let mut strong = false;
    let mut calendar = false;
    let skip_separators = |i: &mut usize| {
        while *i < chars.len() && (chars[*i].is_whitespace() || chars[*i] == ',') {
            *i += 1;
        }
    };
    let read_word = |i: &mut usize| {
        let start = *i;
        while *i < chars.len() && chars[*i].is_ascii_alphabetic() {
            *i += 1;
        }
        chars[start..*i].iter().collect::<String>()
    };
    while i < chars.len() {
        skip_separators(&mut i);
        if i >= chars.len() {
            break;
        }
        if chars[i].is_ascii_alphabetic() {
            // Words: "and" joins parts; "half an hour" and "an hour" stand for an amount.
            let word = read_word(&mut i);
            let amount = match word.as_str() {
                "and" => continue,
                "half" => 0.5,
                "a" | "an" => 1.0,
                _ => return None,
            };
            skip_separators(&mut i);
            let mut unit_word = read_word(&mut i);
            if word == "half" && (unit_word == "an" || unit_word == "a") {
                skip_separators(&mut i);
                unit_word = read_word(&mut i);
            }
            let unit = clock_unit(&unit_word)?;
            total = total.plus(delta_of(amount, unit)?)?;
            pairs += 1;
            strong |= unit.strong;
            calendar |= unit.calendar_days > 0;
            continue;
        }
        let start = i;
        let mut dots = 0;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
            if chars[i] == '.' {
                dots += 1;
            }
            i += 1;
        }
        let number: String = chars[start..i].iter().collect();
        if number.is_empty() || dots > 1 || !number.bytes().any(|b| b.is_ascii_digit()) {
            return None;
        }
        let amount: f64 = number.parse().ok()?;
        skip_separators(&mut i);
        let unit = clock_unit(&read_word(&mut i))?;
        total = total.plus(delta_of(amount, unit)?)?;
        pairs += 1;
        strong |= unit.strong;
        calendar |= unit.calendar_days > 0;
    }
    (pairs > 0).then_some((total, strong, calendar))
}

/// "9h 30m later", "2d 3h earlier"; zero is "No change".
fn format_clock_delta(total_secs: i64) -> String {
    let abs = total_secs.abs();
    if abs == 0 {
        return "No change".to_owned();
    }
    let (d, h, m, sec) = (
        abs / 86_400,
        abs % 86_400 / 3_600,
        abs % 3_600 / 60,
        abs % 60,
    );
    let mut parts = Vec::new();
    for (n, unit) in [(d, "d"), (h, "h"), (m, "m"), (sec, "s")] {
        if n > 0 {
            parts.push(format!("{n}{unit}"));
        }
    }
    format!(
        "{} {}",
        parts.join(" "),
        if total_secs > 0 { "later" } else { "earlier" }
    )
}

struct ClockBase {
    at: ZonedDateTime,
    label: String,
    needs_strong_unit: bool,
    /// The base named a day but no time, so it starts at midnight.
    date_only: bool,
    /// The city whose clock the base is read on ("now in tokyo"); `None` is the local zone.
    city: Option<String>,
}

/// The start of clock arithmetic: nothing (now, with a sign first), `now`, a clock time today
/// (`5pm`), or a day with an optional clock time (`tomorrow`, `yesterday 5pm`, `friday 9:30`,
/// `dec 25 noon`).
fn resolve_clock_base(
    base_text: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
    week_start: WeekStart,
) -> Option<ClockBase> {
    // "now in tokyo", "9am in london", "tomorrow 9am in new york", or just "tokyo". A bare word
    // is read as a time or day first, so "christmas + 3h" never becomes Christmas Island.
    let (when, pick) = match base_text.rsplit_once(" in ") {
        Some((when, place)) => (when.trim(), timezones::resolve_one(place.trim())?),
        None => {
            if let Some(base) = resolve_clock_base_in(base_text, now, opts, week_start) {
                return Some(base);
            }
            ("now", timezones::resolve_one(base_text)?)
        }
    };
    let city = pick.label;
    let there = now.with_time_zone(pick.tz);
    let when = match when {
        "time" | "clock" | "date" => "now",
        other => other,
    };
    let mut base = resolve_clock_base_in(when, &there, opts, week_start)?;
    if when == "now" {
        base.label = format!("now in {city}");
    } else {
        base.label = format!("{} in {city}", base.label);
    }
    base.city = Some(city);
    Some(base)
}

fn resolve_clock_base_in(
    base_text: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
    week_start: WeekStart,
) -> Option<ClockBase> {
    let tz = now.time_zone();
    let simple = |at: ZonedDateTime, label: String, needs_strong_unit: bool| ClockBase {
        at,
        label,
        needs_strong_unit,
        date_only: false,
        city: None,
    };
    match base_text {
        "" => return Some(simple(now.clone(), "now".to_owned(), true)),
        "now" => return Some(simple(now.clone(), "now".to_owned(), false)),
        _ => {}
    }
    let text = base_text.strip_prefix("at ").unwrap_or(base_text);

    // A clock time alone means today.
    if let Some((hour, minute)) = parse_clock_time(text) {
        let at = resolve_civil_in_tz(now.date(), hour, minute, tz)?;
        let label = format!("{} today", format_time(hour, minute, opts.time_format));
        return Some(simple(at, label, false));
    }

    // A day, then maybe a clock time: "tomorrow 9am", "friday at 5:30pm", "dec 25 noon".
    let words: Vec<&str> = text.split_whitespace().collect();
    if let Some((last, day_words)) = words.split_last()
        && !day_words.is_empty()
        && let Some((hour, minute)) = parse_clock_time(last)
    {
        let day_text = day_words
            .strip_suffix(&["at"])
            .unwrap_or(day_words)
            .join(" ");
        let date = parse_date_expr(&day_text, now.date(), false, week_start)?;
        let at = resolve_civil_in_tz(date, hour, minute, tz)?;
        return Some(simple(at, base_text.to_owned(), false));
    }

    let date = parse_date_expr(text, now.date(), false, week_start)?;
    let at = resolve_civil_in_tz(date, 0, 0, tz)?;
    Some(ClockBase {
        at,
        label: format!("{base_text} {}", format_time(0, 0, opts.time_format)),
        needs_strong_unit: false,
        date_only: true,
        city: None,
    })
}

/// Clock arithmetic: `now - 9.5h`, `now + 14hr`, `now+2h30m`, `+14h`, `-90 min`, `5pm + 3h`,
/// `now + 1d - 30m`, `tomorrow 9am - 3h`, `yesterday + 14h`. The result is a date and time
/// (hours and minutes carry over midnight).
fn eval_clock_arithmetic(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let s = lower.trim();
    // A trailing "in <place>" shows the result on that city's clock: "now + 10 hrs in tokyo".
    let (s, show_in) = match s.rfind(" in ") {
        Some(at) if s[..at].contains(['+', '-']) => {
            let place = s[at + 4..].trim();
            match timezones::resolve_one(place) {
                Some(zone) => (s[..at].trim_end(), Some((place, zone))),
                None => (s, None),
            }
        }
        _ => (s, None),
    };
    let first_sign = s.find(['+', '-'])?;
    let (base_text, rest) = s.split_at(first_sign);
    let base_text = base_text.trim();

    // Where the arithmetic starts from, and a label for the note line. A bare "+14h" needs an
    // unambiguous unit so "+5m" stays a unit-conversion question. A base that is only a day
    // ("tomorrow", "friday") starts at midnight, and leaves day sums to the date calculator.
    let base = resolve_clock_base(base_text, now, opts, opts.week_start)?;
    // Split "+ 1d - 30m" into signed terms.
    let mut terms: Vec<(i64, String)> = Vec::new();
    for ch in rest.chars() {
        match ch {
            '+' | '-' => terms.push((if ch == '+' { 1 } else { -1 }, String::new())),
            _ => terms.last_mut()?.1.push(ch),
        }
    }
    if terms.is_empty() || terms.len() > 8 {
        return None;
    }

    let mut delta = ClockDelta::default();
    let mut strong = false;
    let mut calendar = false;
    for (sign, text) in &terms {
        let (term, term_strong, term_calendar) = parse_clock_phrase(text)?;
        delta = delta.plus(term.scaled(*sign))?;
        strong |= term_strong;
        calendar |= term_calendar;
    }
    if base.needs_strong_unit && !strong {
        return None;
    }
    if base.date_only
        && calendar
        && eval_date_arithmetic(echo, lower, now.date(), opts.week_start).is_some()
    {
        // "tomorrow + 3 days" is a date question the date calculator already answers.
        return None;
    }
    if delta.days.abs() > MAX_CLOCK_DELTA_DAYS || delta.secs.abs() > MAX_CLOCK_DELTA_DAYS * 86_400 {
        return None;
    }

    // A jiff `Span` has one sign for all its units, so days and seconds are added separately
    // (`+1d` then `-30m` must not flip each other).
    let resolved = base
        .at
        .checked_add(Span::new().try_days(delta.days).ok()?)
        .ok()?
        .checked_add(Span::new().try_seconds(delta.secs).ok()?)
        .ok()?;
    let note = format!(
        "{} · from {}",
        format_clock_delta(delta.total_secs()),
        base.label
    );
    // A country on several offsets ("now in us + 10 hrs", "9am in tokyo + 3h in australia")
    // shows the result on each of its clocks. Its base clock is its main city's.
    let country_place = match &show_in {
        Some((place, _)) => Some(*place),
        None if base.city.is_some() => Some(
            base_text
                .rsplit_once(" in ")
                .map_or(base_text, |(_, place)| place.trim()),
        ),
        None => None,
    };
    if let Some(Place::Many { country, zones }) =
        country_place.and_then(|place| timezones::resolve(place, resolved.timestamp()))
    {
        let local = resolved.with_time_zone(now.time_zone().clone());
        let note = note.replace(
            &format!("now in {}", base.city.as_deref().unwrap_or("")),
            "now",
        );
        return Some(multi_zone_card(
            echo,
            &country,
            &zones,
            &local,
            opts,
            Some(&note),
        ));
    }
    let (resolved, city) = match &show_in {
        Some((_, pick)) => (
            resolved.with_time_zone(pick.tz.clone()),
            Some(pick.label.as_str()),
        ),
        None => (resolved, base.city.as_deref()),
    };
    Some(resolved_time_card(
        echo,
        &resolved,
        now,
        opts,
        Some(note),
        city,
    ))
}

/// One end of a clock range: a full time (`10am`, `17:00`, `noon`) or a bare hour (`5`, `17`)
/// whose half of the day comes from the other end.
#[derive(Clone, Copy)]
enum SpanEnd {
    At(i16),
    BareHour(i16),
}

fn parse_span_end(text: &str) -> Option<SpanEnd> {
    let text = text.trim();
    if let Some((hour, minute)) = parse_clock_time(text) {
        return Some(SpanEnd::At(i16::from(hour) * 60 + i16::from(minute)));
    }
    let hour = parse_1_or_2_digits(text)?;
    (hour <= 23).then_some(SpanEnd::BareHour(i16::from(hour)))
}

/// Minutes from `start` to `end` on a clock, going past midnight when `end` is earlier
/// (a range that ends where it starts is a full day).
fn clock_minutes_between(start: i16, end: i16) -> i16 {
    match (end - start).rem_euclid(1_440) {
        0 => 1_440,
        mins => mins,
    }
}

/// Reads a bare hour as whichever clock time makes the shorter range with the other end.
fn bare_hour_candidates(hour: i16) -> Vec<i16> {
    if hour > 12 || hour == 0 {
        vec![hour * 60]
    } else {
        vec![(hour % 12) * 60, (hour % 12 + 12) * 60]
    }
}

/// How long between two clock times: `10am to 17:00`, `5 pm - 1am`, `9:30–18:00`,
/// `from 9am until 5pm`, `hours between 9am and 5:30pm`, `9am to 5`, `10 to 5pm`. At least one
/// end must be a real time (so `9-5` stays maths); an end earlier than the start runs past
/// midnight. Either end can be `now` (`now to 15:00`, `until 5pm`), and a trailing place reads
/// the times on that city's clock (`now to 15:00 in pp`).
fn eval_time_span(
    echo: &str,
    lower: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let mut s = lower.trim();
    // "… in pp" / "… at london": only when the rest is a span and the place resolves.
    let mut place: Option<ZonePick> = None;
    if let Some((rest, name)) = s.rsplit_once(" in ").or_else(|| s.rsplit_once(" at "))
        && let Some(pick) = timezones::resolve_one(name.trim())
    {
        s = rest.trim_end();
        place = Some(pick);
    }
    let here = match &place {
        Some(pick) => now.with_time_zone(pick.tz.clone()),
        None => now.clone(),
    };
    let now_mins = i16::from(here.hour()) * 60 + i16::from(here.minute());
    let mut asked = false;
    for prefix in [
        "how many hours ",
        "how many minutes ",
        "how long ",
        "hours ",
        "minutes ",
        "mins ",
        "time ",
        "duration ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            asked = true;
            break;
        }
    }
    // "until 5pm", "how long until 15:00", "time to 15:00": from now. A bare "to 15:00" only
    // after one of the question words above.
    let mut from_now = false;
    for prefix in ["until ", "till ", "til ", "to "] {
        if prefix == "to " && !asked {
            continue;
        }
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            from_now = true;
            break;
        }
    }
    let between = s.strip_prefix("between ");
    let s = between.unwrap_or_else(|| s.strip_prefix("from ").unwrap_or(s));
    let (a, b) = if from_now {
        ("now", s)
    } else if between.is_some() {
        s.split_once(" and ")?
    } else {
        [
            " to ", " until ", " till ", " til ", "->", "→", "–", "—", "-",
        ]
        .iter()
        .find_map(|sep| s.split_once(sep))?
    };
    let end_of = |text: &str| {
        if text.trim() == "now" {
            Some(SpanEnd::At(now_mins))
        } else {
            parse_span_end(text)
        }
    };
    let uses_now = a.trim() == "now" || b.trim() == "now";
    if uses_now && a.trim() == b.trim() {
        return None;
    }
    let (start, end) = match (end_of(a), end_of(b)) {
        (Some(start), Some(end)) => (start, end),
        // "now to friday 9am", "until tomorrow 15:00": the other end names a day.
        _ if uses_now => return dated_span(echo, a, b, &here, place.as_ref(), opts),
        _ => return None,
    };
    let (start, end) = match (start, end) {
        (SpanEnd::At(a), SpanEnd::At(b)) => (a, b),
        (SpanEnd::BareHour(h), SpanEnd::At(b)) => (
            bare_hour_candidates(h)
                .into_iter()
                .min_by_key(|&a| clock_minutes_between(a, b))?,
            b,
        ),
        (SpanEnd::At(a), SpanEnd::BareHour(h)) => (
            a,
            bare_hour_candidates(h)
                .into_iter()
                .min_by_key(|&b| clock_minutes_between(a, b))?,
        ),
        (SpanEnd::BareHour(_), SpanEnd::BareHour(_)) => return None,
    };
    let mins = clock_minutes_between(start, end);
    let length = format_clock_delta(i64::from(mins) * 60)
        .trim_end_matches(" later")
        .to_owned();
    let hours = f64::from(mins) / 60.0;
    let decimal = format!("{hours:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    let clock = |m: i16| format_time((m / 60) as i8, (m % 60) as i8, opts.time_format);
    let label = |m: i16, text: &str| {
        if text.trim() == "now" {
            format!("Now {}", clock(m))
        } else {
            clock(m)
        }
    };
    let mut secondary = format!(
        "{} → {} · {decimal} {}",
        label(start, a),
        label(end, b),
        if decimal == "1" { "hour" } else { "hours" }
    );
    if end <= start {
        secondary.push_str(if b.trim() == "now" {
            " · since yesterday"
        } else if uses_now {
            " · tomorrow"
        } else {
            " · overnight"
        });
    }
    if let Some(pick) = &place {
        secondary.push_str(&format!(" · {} time", pick.label));
    }
    Some(AnswerCard {
        kind: AnswerKind::Duration,
        badge: "DURATION",
        input_echo: echo.to_owned(),
        primary: length.clone(),
        secondary,
        copy_value: length,
        alt_copy_value: Some(decimal),
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

/// A span between now and a moment on another day: `now to friday 9am`, `until tomorrow
/// 15:00`, `monday 9am to now`. Read on `here`'s clock.
fn dated_span(
    echo: &str,
    a: &str,
    b: &str,
    here: &ZonedDateTime,
    place: Option<&ZonePick>,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    let to_then = a.trim() == "now";
    let other = if to_then { b } else { a }.trim();
    // "15:00 tomorrow" reads like "tomorrow 15:00".
    let swapped = other
        .split_once(' ')
        .filter(|(first, _)| parse_clock_time(first).is_some())
        .map(|(time, day)| format!("{day} {time}"));
    let base = resolve_clock_base_in(other, here, opts, opts.week_start)
        .or_else(|| resolve_clock_base_in(swapped.as_deref()?, here, opts, opts.week_start))?;
    if base.label == "now" {
        return None;
    }
    let mut at = base.at.clone();
    // "now to friday 9am" on a Friday after 9am means next Friday (and "friday 9am to now" on
    // a Friday before 9am means last Friday).
    let names_weekday = other
        .split_whitespace()
        .any(|w| parse_weekday(w, true).is_some());
    let past = at.timestamp() <= here.timestamp();
    if names_weekday && past == to_then {
        at = at
            .checked_add(Span::new().days(if to_then { 7 } else { -7 }))
            .ok()?;
    }
    let secs =
        (at.timestamp().as_second() - here.timestamp().as_second()) * if to_then { 1 } else { -1 };
    let mins = secs / 60;
    if mins <= 0 {
        return None;
    }
    let length = format_clock_delta(mins * 60)
        .trim_end_matches(" later")
        .to_owned();
    let decimal = format!("{:.2}", mins as f64 / 60.0)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    let at = &at;
    let then = format!(
        "{} {} {} {}",
        weekday_short_name(at.weekday()),
        month_short_name(at.month()),
        at.day(),
        format_time(at.hour(), at.minute(), opts.time_format)
    );
    let now_label = format!(
        "Now {}",
        format_time(here.hour(), here.minute(), opts.time_format)
    );
    let (from, to) = if to_then {
        (now_label, then)
    } else {
        (then, now_label)
    };
    let mut secondary = format!(
        "{from} → {to} · {decimal} {}",
        if decimal == "1" { "hour" } else { "hours" }
    );
    if let Some(pick) = place {
        secondary.push_str(&format!(" · {} time", pick.label));
    }
    Some(AnswerCard {
        kind: AnswerKind::Duration,
        badge: "DURATION",
        input_echo: echo.to_owned(),
        primary: length.clone(),
        secondary,
        copy_value: length,
        alt_copy_value: Some(decimal),
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

fn eval_date_arithmetic(
    echo: &str,
    lower: &str,
    today: Date,
    week_start: WeekStart,
) -> Option<AnswerCard> {
    if let Some((lhs, sign, rhs)) = lower
        .split_once(" + ")
        .map(|(l, r)| (l.trim(), 1_i64, r.trim()))
        .or_else(|| {
            lower
                .split_once(" - ")
                .map(|(l, r)| (l.trim(), -1_i64, r.trim()))
        })
    {
        let base_date = parse_date_expr(lhs, today, false, week_start)?;
        let (amount, unit) = parse_amount_and_unit(rhs)?;
        let resolved = apply_date_offset(base_date, sign * amount, unit)?;
        let prefix = format!("From {}", format_short_date(base_date));
        return Some(single_date_card(
            echo,
            resolved,
            today,
            Some(prefix),
            week_start,
        ));
    }

    let (lhs, sign, label_word, rhs) = if let Some((l, r)) = lower.split_once(" from ") {
        (l.trim(), 1_i64, "From", r.trim())
    } else if let Some((l, r)) = lower.split_once(" after ") {
        (l.trim(), 1_i64, "After", r.trim())
    } else if let Some((l, r)) = lower.split_once(" before ") {
        (l.trim(), -1_i64, "Before", r.trim())
    } else {
        return None;
    };

    let (amount, unit) = parse_amount_and_unit(lhs)?;
    let base_date = parse_date_expr(rhs, today, false, week_start)?;
    let resolved = apply_date_offset(base_date, sign * amount, unit)?;
    let prefix = format!("{label_word} {}", format_short_date(base_date));
    Some(single_date_card(
        echo,
        resolved,
        today,
        Some(prefix),
        week_start,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffUnit {
    Days,
    Weeks,
    Fortnights,
    Months,
    BusinessDays,
}

fn eval_difference_or_countdown(
    echo: &str,
    lower: &str,
    today: Date,
    week_start: WeekStart,
) -> Option<AnswerCard> {
    let stripped = lower.strip_prefix("how many ").unwrap_or(lower).trim();

    // "<unit> between <d1> and <d2>"
    for (prefix, unit) in [
        ("business days between ", DiffUnit::BusinessDays),
        ("workdays between ", DiffUnit::BusinessDays),
        ("working days between ", DiffUnit::BusinessDays),
        ("fortnights between ", DiffUnit::Fortnights),
        ("days between ", DiffUnit::Days),
        ("weeks between ", DiffUnit::Weeks),
        ("months between ", DiffUnit::Months),
    ] {
        if let Some(rest) = stripped.strip_prefix(prefix)
            && let Some((a, b)) = rest.split_once(" and ")
        {
            let d1 = parse_date_expr(a.trim(), today, false, week_start)?;
            let d2 = parse_date_expr(b.trim(), today, false, week_start)?;
            return Some(format_diff_card(echo, d1, d2, today, unit, week_start));
        }
    }

    // "<unit> until|till|til|to|since <d>"
    for (unit_prefix, unit) in [
        ("business days ", DiffUnit::BusinessDays),
        ("workdays ", DiffUnit::BusinessDays),
        ("working days ", DiffUnit::BusinessDays),
        ("fortnights ", DiffUnit::Fortnights),
        ("days ", DiffUnit::Days),
        ("weeks ", DiffUnit::Weeks),
        ("months ", DiffUnit::Months),
    ] {
        if let Some(after_unit) = stripped.strip_prefix(unit_prefix) {
            if let Some(target_str) = after_unit
                .strip_prefix("until ")
                .or_else(|| after_unit.strip_prefix("till "))
                .or_else(|| after_unit.strip_prefix("til "))
                .or_else(|| after_unit.strip_prefix("to "))
            {
                let target = parse_date_expr(target_str.trim(), today, true, week_start)?;
                return Some(format_diff_card(
                    echo, today, target, today, unit, week_start,
                ));
            }
            if let Some(target_str) = after_unit.strip_prefix("since ") {
                let past = parse_date_expr(target_str.trim(), today, false, week_start)?;
                return Some(format_diff_card(echo, past, today, today, unit, week_start));
            }
        }
    }

    // "<date1> - <date2>"
    if let Some((lhs, rhs)) = lower.split_once(" - ")
        && let Some(d1) = parse_date_expr(lhs.trim(), today, false, week_start)
        && let Some(d2) = parse_date_expr(rhs.trim(), today, false, week_start)
    {
        return Some(format_diff_card(
            echo,
            d2,
            d1,
            today,
            DiffUnit::Days,
            week_start,
        ));
    }

    None
}

fn format_diff_card(
    echo: &str,
    from: Date,
    to: Date,
    today: Date,
    unit: DiffUnit,
    week_start: WeekStart,
) -> AnswerCard {
    let total_days = days_between(from, to);
    let biz_days = business_days_between(from, to);
    let primary = match unit {
        DiffUnit::Days => pluralize(total_days, "day"),
        DiffUnit::BusinessDays => pluralize(biz_days, "business day"),
        DiffUnit::Weeks => {
            let weeks = total_days / 7;
            let rem = total_days % 7;
            if rem == 0 {
                pluralize(weeks, "week")
            } else {
                format!("{:.1} weeks", total_days as f64 / 7.0)
            }
        }
        DiffUnit::Fortnights => {
            let fortnights = total_days / 14;
            let rem = total_days % 14;
            if rem == 0 {
                pluralize(fortnights, "fortnight")
            } else {
                format!("{:.1} fortnights", total_days as f64 / 14.0)
            }
        }
        DiffUnit::Months => {
            let approx = total_days as f64 / 30.4375;
            format!("{approx:.1} months")
        }
    };

    let focus = to;
    let secondary = format!(
        "{} → {} ({}, {})",
        format_short_date(from),
        format_short_date(to),
        pluralize(total_days.abs(), "day"),
        pluralize(biz_days.abs(), "business day")
    );
    AnswerCard {
        kind: AnswerKind::Duration,
        badge: "DURATION",
        input_echo: echo.to_owned(),
        primary: primary.clone(),
        secondary,
        copy_value: primary,
        alt_copy_value: Some(format_iso_date(focus)),
        definition: None,
        zones: Vec::new(),
        calendar: build_calendar_preview_with(
            focus.year(),
            focus.month(),
            today,
            Some((focus.day() as u8, focus.day() as u8)),
            week_start,
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OffsetUnit {
    Days,
    Weeks,
    Fortnights,
    Months,
    Years,
    BusinessDays,
}

fn apply_date_offset(base: Date, signed_amount: i64, unit: OffsetUnit) -> Option<Date> {
    match unit {
        OffsetUnit::Days => add_days(base, signed_amount),
        OffsetUnit::Weeks => add_days(base, signed_amount.checked_mul(7)?),
        OffsetUnit::Fortnights => add_days(base, signed_amount.checked_mul(14)?),
        OffsetUnit::Months => add_months(base, signed_amount),
        OffsetUnit::Years => add_years(base, signed_amount),
        OffsetUnit::BusinessDays => add_business_days(base, signed_amount),
    }
}

fn parse_count_token(tok: &str) -> Option<i64> {
    match tok {
        "a" | "an" | "one" => Some(1),
        _ => tok.parse().ok(),
    }
}

fn parse_amount_and_unit(s: &str) -> Option<(i64, OffsetUnit)> {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let amount = parse_count_token(tokens[0])?;
    if amount <= 0 || amount > 100_000 {
        return None;
    }
    let unit_str = tokens[1..].join(" ");
    let unit = match unit_str.as_str() {
        "d" | "day" | "days" => OffsetUnit::Days,
        "w" | "wk" | "wks" | "week" | "weeks" => OffsetUnit::Weeks,
        "fortnight" | "fortnights" => OffsetUnit::Fortnights,
        "mo" | "mos" | "month" | "months" => OffsetUnit::Months,
        "y" | "yr" | "yrs" | "year" | "years" => OffsetUnit::Years,
        "bd" | "bday" | "bdays" | "business day" | "business days" | "workday" | "workdays"
        | "working day" | "working days" => OffsetUnit::BusinessDays,
        _ => return None,
    };
    Some((amount, unit))
}

fn parse_compound_hm(s: &str) -> Option<(i64, i64)> {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    // Single compact token like "2h30m", "45m", "3h"
    if tokens.len() == 1 {
        return parse_compact_hm_token(tokens[0]);
    }
    // Two compact tokens: "2h 30m" or "an hour" / "a minute"
    if tokens.len() == 2 {
        if let (Some((h1, m1)), Some((h2, m2))) = (
            parse_compact_hm_token(tokens[0]),
            parse_compact_hm_token(tokens[1]),
        ) && (h1 > 0 || m2 > 0)
        {
            return Some((h1 + h2, m1 + m2));
        }
        let n = parse_count_token(tokens[0])?;
        if n <= 0 || n > 100_000 {
            return None;
        }
        return match tokens[1] {
            "h" | "hr" | "hrs" | "hour" | "hours" => Some((n, 0)),
            "m" | "min" | "mins" | "minute" | "minutes" => Some((0, n)),
            _ => None,
        };
    }
    // Four tokens: "1 hour 15 minutes"
    if tokens.len() == 4 {
        let n1 = parse_count_token(tokens[0])?;
        let n2 = parse_count_token(tokens[2])?;
        if n1 <= 0 || n2 < 0 || n1 > 100_000 || n2 > 100_000 {
            return None;
        }
        let h = matches!(tokens[1], "h" | "hr" | "hrs" | "hour" | "hours");
        let m = matches!(tokens[3], "m" | "min" | "mins" | "minute" | "minutes");
        if h && m {
            return Some((n1, n2));
        }
    }
    None
}

fn parse_compact_hm_token(tok: &str) -> Option<(i64, i64)> {
    if let Some(h_idx) = tok.find('h')
        && let Some(m_str) = tok[h_idx + 1..].strip_suffix('m')
        && !m_str.is_empty()
    {
        let h: i64 = tok[..h_idx].parse().ok()?;
        let m: i64 = m_str.parse().ok()?;
        return Some((h, m));
    }
    if let Some(h_str) = tok.strip_suffix('h') {
        return Some((h_str.parse().ok()?, 0));
    }
    if let Some(m_str) = tok.strip_suffix('m') {
        return Some((0, m_str.parse().ok()?));
    }
    None
}

fn parse_date_expr(
    s: &str,
    today: Date,
    prefer_future: bool,
    week_start: WeekStart,
) -> Option<Date> {
    let s = normalize_space(s.trim());
    let s = s.as_str();
    let w_off = weekday_offset(today.weekday(), week_start);
    match s {
        "today" | "now" => return Some(today),
        "tomorrow" | "tmr" | "tmrw" => return today.tomorrow().ok(),
        "yesterday" => return today.yesterday().ok(),
        "day after tomorrow" => return add_days(today, 2),
        "day before yesterday" => return add_days(today, -2),
        "start of week" | "start of this week" => {
            return add_days(today, -w_off);
        }
        "end of week" | "end of this week" => {
            return add_days(today, 6 - w_off);
        }
        "start of next week" | "next week" => {
            return add_days(today, 7 - w_off);
        }
        "end of next week" => {
            return add_days(today, 13 - w_off);
        }
        "start of next fortnight" | "next fortnight" => {
            return add_days(today, 7 - w_off);
        }
        "end of next fortnight" => {
            return add_days(today, 20 - w_off);
        }
        "start of last fortnight" | "last fortnight" => {
            return add_days(today, -14 - w_off);
        }
        "start of month" | "start of this month" => return Some(today.first_of_month()),
        "end of month" | "end of this month" | "eom" => return Some(today.last_of_month()),
        "start of next month" | "next month" => {
            return add_months(today.first_of_month(), 1);
        }
        "end of next month" => return Some(add_months(today.first_of_month(), 1)?.last_of_month()),
        "start of last month" | "last month" => return add_months(today.first_of_month(), -1),
        "end of last month" => {
            return Some(add_months(today.first_of_month(), -1)?.last_of_month());
        }
        "start of quarter" | "start of this quarter" => {
            let qm = ((today.month() - 1) / 3) * 3 + 1;
            return Date::new(today.year(), qm, 1).ok();
        }
        "end of quarter" | "end of this quarter" | "eoq" => {
            let qm = ((today.month() - 1) / 3) * 3 + 3;
            return Some(Date::new(today.year(), qm, 1).ok()?.last_of_month());
        }
        "start of year" | "start of this year" => return Date::new(today.year(), 1, 1).ok(),
        "end of year" | "end of this year" | "eoy" => return Date::new(today.year(), 12, 31).ok(),
        "new year" | "new years" | "new year's day" | "new years day" => {
            return Date::new(today.year() + 1, 1, 1).ok();
        }
        "new year's eve" | "new years eve" | "nye" => {
            return Date::new(today.year(), 12, 31).ok();
        }
        _ => {}
    }

    if let Some((month, day)) = parse_named_annual_date(s) {
        let d = Date::new(today.year(), month, day).ok()?;
        return Some(if d < today {
            Date::new(today.year() + 1, month, day).ok()?
        } else {
            d
        });
    }

    // Weekday expressions ("next monday", "last wed") or relative month-day / holiday ("next nov 28", "last christmas", "next feb 29")
    if let Some((modifier, rest)) = s.split_once(' ') {
        if let Some(wd) = parse_weekday(rest, true) {
            let today_w = weekday_offset(today.weekday(), week_start);
            let target_w = weekday_offset(wd, week_start);
            return match modifier {
                "next" | "coming" => {
                    let mut diff = (target_w - today_w).rem_euclid(7);
                    if diff == 0 {
                        diff = 7;
                    }
                    add_days(today, diff)
                }
                "last" | "prev" | "previous" => {
                    let mut diff = (today_w - target_w).rem_euclid(7);
                    if diff == 0 {
                        diff = 7;
                    }
                    add_days(today, -diff)
                }
                "this" => add_days(today, target_w - today_w),
                _ => None,
            };
        }

        if let Some((month, day)) =
            parse_month_day_no_year(rest).or_else(|| parse_named_annual_date(rest))
        {
            return resolve_relative_month_day(modifier, month, day, today);
        }
    }

    if let Some(wd) = parse_weekday(s, false) {
        let today_w = weekday_mon0(today.weekday());
        let target_w = weekday_mon0(wd);
        let diff = (target_w - today_w).rem_euclid(7);
        let delta = if diff == 0 && prefer_future { 7 } else { diff };
        return add_days(today, delta);
    }

    // ISO date YYYY-MM-DD
    if let Some(iso) = parse_iso_date(s) {
        return Some(iso);
    }

    // Natural month + day ("dec 25", "december 25, 2026", "25 dec", "1st may 2027")
    parse_month_day_expr(s, today, prefer_future)
}

const MAX_DURATION_MINUTES: i64 = 10_080; // 7 days

/// Parses natural-language durations into whole minutes in `1..=10_080` (1 minute up to 7 days).
///
/// Accepts compact forms (`"45m"`, `"1h"`, `"2h30m"`), spaced forms (`"45 min"`, `"2h 30m"`,
/// `"1 hour 15 minutes"`), natural phrases (`"an hour"`, `"a minute"`, `"half an hour"`),
/// fractional hours (`"1.5h"`, `"0.5 hours"`), and day/week counts up to 7 days.
pub fn parse_duration_minutes(input: &str) -> Option<u32> {
    let lower = normalize_space(&input.trim().to_ascii_lowercase());
    if lower.is_empty() || lower.contains('-') || lower.contains('+') {
        return None;
    }

    match lower.as_str() {
        "half an hour" | "half hour" | "a half hour" | "half hr" => return Some(30),
        "quarter of an hour" | "quarter hour" | "a quarter hour" => return Some(15),
        "an hour and a half" | "one hour and a half" | "1 hour and a half" | "hour and a half" => {
            return Some(90);
        }
        _ => {}
    }

    if let Some((hours, mins)) = parse_compound_hm(&lower) {
        if hours < 0 || mins < 0 {
            return None;
        }
        let total = hours.checked_mul(60)?.checked_add(mins)?;
        return validate_duration_minutes(total);
    }

    if lower.contains(" and ") {
        let without_and = normalize_space(&lower.replace(" and ", " "));
        if let Some((hours, mins)) = parse_compound_hm(&without_and) {
            if hours < 0 || mins < 0 {
                return None;
            }
            let total = hours.checked_mul(60)?.checked_add(mins)?;
            return validate_duration_minutes(total);
        }
        if let Some(total) = parse_flexible_hm_minutes(&without_and) {
            return validate_duration_minutes(total);
        }
    }

    if let Some(total) = parse_flexible_hm_minutes(&lower) {
        return validate_duration_minutes(total);
    }

    if let Some((amount, unit)) = parse_amount_and_unit(&lower) {
        let total = match unit {
            OffsetUnit::Days => amount.checked_mul(1_440)?,
            OffsetUnit::Weeks => amount.checked_mul(10_080)?,
            _ => return None,
        };
        return validate_duration_minutes(total);
    }

    if let Some(d_str) = lower.strip_suffix('d')
        && !d_str.is_empty()
        && d_str.bytes().all(|b| b.is_ascii_digit())
    {
        let days: i64 = d_str.parse().ok()?;
        let total = days.checked_mul(1_440)?;
        return validate_duration_minutes(total);
    }

    None
}

/// Parses a natural-language target clock time (with an optional date prefix) relative to `now`.
///
/// Without a date prefix (`"5pm"`, `"at 5:30 pm"`, `"17:45"`, `"noon"`, `"midnight"`), resolves
/// on `now.date()`, advancing to tomorrow if the resulting instant is `<= now`.
/// With an explicit date prefix (`"tomorrow 9am"`, `"tomorrow at 5pm"`, `"friday 6pm"`,
/// `"2026-12-02 09:00"`), resolves on that date and returns `None` if it is already `<= now`.
pub fn parse_until_time(input: &str, now: &ZonedDateTime) -> Option<ZonedDateTime> {
    let lower = normalize_space(&input.trim().to_ascii_lowercase());
    if lower.is_empty() {
        return None;
    }

    let bare = lower.strip_prefix("at ").unwrap_or(&lower);
    if let Some((hour, minute)) = parse_clock_time(bare) {
        let candidate = resolve_civil_in_tz(now.date(), hour, minute, now.time_zone())?;
        if candidate.timestamp() > now.timestamp() {
            return Some(candidate);
        }
        let next_day = now.date().tomorrow().ok()?;
        let next = resolve_civil_in_tz(next_day, hour, minute, now.time_zone())?;
        return (next.timestamp() > now.timestamp()).then_some(next);
    }

    let tokens: Vec<&str> = lower.split_whitespace().collect();
    let (prefix_tokens, hour, minute) = if tokens.len() >= 3
        && let Some((h, m)) = parse_clock_time(&format!(
            "{} {}",
            tokens[tokens.len() - 2],
            tokens[tokens.len() - 1]
        )) {
        (&tokens[..tokens.len() - 2], h, m)
    } else if tokens.len() >= 2
        && let Some((h, m)) = parse_clock_time(tokens[tokens.len() - 1])
    {
        (&tokens[..tokens.len() - 1], h, m)
    } else {
        return None;
    };

    let date_tokens = prefix_tokens.strip_suffix(&["at"]).unwrap_or(prefix_tokens);
    if date_tokens.is_empty() {
        return None;
    }
    let date_part = date_tokens.join(" ");
    let target_date = parse_date_expr(&date_part, now.date(), true, WeekStart::Monday)?;
    let target = resolve_civil_in_tz(target_date, hour, minute, now.time_zone())?;
    (target.timestamp() > now.timestamp()).then_some(target)
}

fn validate_duration_minutes(total: i64) -> Option<u32> {
    if (1..=MAX_DURATION_MINUTES).contains(&total) {
        u32::try_from(total).ok()
    } else {
        None
    }
}

#[derive(Clone, Copy)]
enum DurationPart {
    WholeHours(i64),
    FractionalHours(i64),
    Minutes(i64),
}

impl DurationPart {
    fn total_minutes(self) -> i64 {
        match self {
            Self::WholeHours(m) | Self::FractionalHours(m) | Self::Minutes(m) => m,
        }
    }
}

fn is_hour_unit(tok: &str) -> bool {
    matches!(tok, "h" | "hr" | "hrs" | "hour" | "hours")
}

fn is_minute_unit(tok: &str) -> bool {
    matches!(tok, "m" | "min" | "mins" | "minute" | "minutes")
}

fn parse_unsigned_int(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_decimal_hours_minutes(s: &str) -> Option<i64> {
    if s.is_empty()
        || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || s.bytes().filter(|&b| b == b'.').count() != 1
        || !s.bytes().any(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hours: f64 = s.parse().ok()?;
    if !hours.is_finite() || hours <= 0.0 || hours > (MAX_DURATION_MINUTES as f64 / 60.0) + 1.0 {
        return None;
    }
    Some((hours * 60.0).round() as i64)
}

fn parse_compact_duration_token(tok: &str) -> Option<DurationPart> {
    for suffix in ["hours", "hour", "hrs", "hr", "h"] {
        if let Some(num) = tok.strip_suffix(suffix) {
            if let Some(n) = parse_unsigned_int(num) {
                return Some(DurationPart::WholeHours(n.checked_mul(60)?));
            }
            if let Some(mins) = parse_decimal_hours_minutes(num) {
                return Some(DurationPart::FractionalHours(mins));
            }
            return None;
        }
    }
    for suffix in ["minutes", "minute", "mins", "min", "m"] {
        if let Some(num) = tok.strip_suffix(suffix) {
            return Some(DurationPart::Minutes(parse_unsigned_int(num)?));
        }
    }
    None
}

fn parse_spaced_duration_pair(num_tok: &str, unit_tok: &str) -> Option<DurationPart> {
    if is_hour_unit(unit_tok) {
        if let Some(n) = parse_count_token(num_tok)
            && n >= 0
        {
            return Some(DurationPart::WholeHours(n.checked_mul(60)?));
        }
        if let Some(mins) = parse_decimal_hours_minutes(num_tok) {
            return Some(DurationPart::FractionalHours(mins));
        }
        return None;
    }
    if is_minute_unit(unit_tok) {
        let n = parse_count_token(num_tok)?;
        if n >= 0 {
            return Some(DurationPart::Minutes(n));
        }
    }
    None
}

fn parse_flexible_hm_minutes(s: &str) -> Option<i64> {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    match tokens.as_slice() {
        [single] => parse_compact_duration_token(single).map(DurationPart::total_minutes),
        [a, b] => {
            if let Some(part) = parse_spaced_duration_pair(a, b) {
                return Some(part.total_minutes());
            }
            if let (Some(DurationPart::WholeHours(h)), Some(DurationPart::Minutes(m))) = (
                parse_compact_duration_token(a),
                parse_compact_duration_token(b),
            ) {
                return h.checked_add(m);
            }
            None
        }
        [a, b, c] => {
            if let (Some(DurationPart::WholeHours(h)), Some(DurationPart::Minutes(m))) = (
                parse_compact_duration_token(a),
                parse_spaced_duration_pair(b, c),
            ) {
                return h.checked_add(m);
            }
            if let (Some(DurationPart::WholeHours(h)), Some(DurationPart::Minutes(m))) = (
                parse_spaced_duration_pair(a, b),
                parse_compact_duration_token(c),
            ) {
                return h.checked_add(m);
            }
            None
        }
        _ => None,
    }
}

fn parse_clock_time(s: &str) -> Option<(i8, i8)> {
    match s {
        "noon" => return Some((12, 0)),
        "midnight" => return Some((0, 0)),
        _ => {}
    }

    if let Some((time_part, is_pm)) = s
        .strip_suffix("am")
        .map(|rest| (rest.trim_end(), false))
        .or_else(|| s.strip_suffix("pm").map(|rest| (rest.trim_end(), true)))
    {
        let (hour12, minute) = if let Some((h_str, m_str)) = time_part.split_once(':') {
            (parse_1_or_2_digits(h_str)?, parse_2_digits(m_str)?)
        } else {
            (parse_1_or_2_digits(time_part)?, 0)
        };
        if !(1..=12).contains(&hour12) || minute > 59 {
            return None;
        }
        let hour24 = match (hour12, is_pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, false) => h,
            (h, true) => h + 12,
        };
        return Some((hour24 as i8, minute as i8));
    }

    let (h_str, m_str) = s.split_once(':')?;
    let hour = parse_1_or_2_digits(h_str)?;
    let minute = parse_2_digits(m_str)?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some((hour as i8, minute as i8))
}

fn parse_1_or_2_digits(s: &str) -> Option<u8> {
    if !(1..=2).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_2_digits(s: &str) -> Option<u8> {
    if s.len() != 2 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn resolve_civil_in_tz(date: Date, hour: i8, minute: i8, tz: &TimeZone) -> Option<ZonedDateTime> {
    date.at(hour, minute, 0, 0)
        .to_zoned_datetime(tz.clone())
        .ok()
}

fn parse_iso_date(s: &str) -> Option<Date> {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 {
        return None;
    }
    let year: i16 = parts[0].parse().ok()?;
    let month: i8 = parts[1].parse().ok()?;
    let day: i8 = parts[2].parse().ok()?;
    Date::new(year, month, day).ok()
}

fn parse_month_day_parts(s: &str) -> Option<(i8, i8, Option<i16>)> {
    let clean = s.replace(',', " ");
    let tokens: Vec<&str> = clean.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 3 {
        return None;
    }

    if let Some(m) = parse_month_name(tokens[0], true) {
        let d = parse_day_ordinal(tokens[1])?;
        let y = if tokens.len() == 3 {
            Some(parse_year_4digit(tokens[2])?)
        } else {
            None
        };
        Some((m, d, y))
    } else {
        let m = parse_month_name(tokens[1], true)?;
        let d = parse_day_ordinal(tokens[0])?;
        let y = if tokens.len() == 3 {
            Some(parse_year_4digit(tokens[2])?)
        } else {
            None
        };
        Some((m, d, y))
    }
}

fn parse_month_day_no_year(s: &str) -> Option<(i8, i8)> {
    let (month, day, explicit_year) = parse_month_day_parts(s)?;
    explicit_year.is_none().then_some((month, day))
}

fn parse_named_annual_date(s: &str) -> Option<(i8, i8)> {
    match s {
        "christmas" | "xmas" => Some((12, 25)),
        "new year" | "new years" | "new year's day" | "new years day" => Some((1, 1)),
        "new year's eve" | "new years eve" | "nye" => Some((12, 31)),
        "halloween" => Some((10, 31)),
        "valentine's day" | "valentines day" => Some((2, 14)),
        _ => None,
    }
}

fn resolve_relative_month_day(modifier: &str, month: i8, day: i8, today: Date) -> Option<Date> {
    match modifier {
        "next" | "coming" | "upcoming" => (today.year()..=today.year() + 4)
            .find_map(|y| Date::new(y, month, day).ok().filter(|&d| d > today)),
        "last" | "prev" | "previous" => (today.year() - 4..=today.year())
            .rev()
            .find_map(|y| Date::new(y, month, day).ok().filter(|&d| d < today)),
        "this" => Date::new(today.year(), month, day).ok(),
        _ => None,
    }
}

fn parse_month_day_expr(s: &str, today: Date, prefer_future: bool) -> Option<Date> {
    let (month, day, explicit_year) = parse_month_day_parts(s)?;
    if let Some(y) = explicit_year {
        return Date::new(y, month, day).ok();
    }
    let this_year = Date::new(today.year(), month, day).ok()?;
    if prefer_future && this_year < today {
        Date::new(today.year() + 1, month, day).ok()
    } else {
        Some(this_year)
    }
}

fn parse_day_ordinal(tok: &str) -> Option<i8> {
    let trimmed = tok
        .strip_suffix("st")
        .or_else(|| tok.strip_suffix("nd"))
        .or_else(|| tok.strip_suffix("rd"))
        .or_else(|| tok.strip_suffix("th"))
        .unwrap_or(tok);
    let d: i8 = trimmed.parse().ok()?;
    (1..=31).contains(&d).then_some(d)
}

fn parse_year_4digit(tok: &str) -> Option<i16> {
    if tok.len() != 4 || !tok.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    tok.parse().ok()
}

fn parse_month_year_tokens(tokens: &[&str], today: Date, allow_abbr: bool) -> Option<(i16, i8)> {
    match tokens.len() {
        1 => {
            let month = parse_month_name(tokens[0], allow_abbr)?;
            let year = if month >= today.month() {
                today.year()
            } else {
                today.year() + 1
            };
            Some((year, month))
        }
        2 => {
            if let (Some(month), Some(year)) = (
                parse_month_name(tokens[0], allow_abbr),
                parse_year_4digit(tokens[1]),
            ) {
                return Some((year, month));
            }
            if let (Some(year), Some(month)) = (
                parse_year_4digit(tokens[0]),
                parse_month_name(tokens[1], allow_abbr),
            ) {
                return Some((year, month));
            }
            None
        }
        _ => None,
    }
}

fn parse_relative_month_tokens(tokens: &[&str], today: Date) -> Option<(i16, i8)> {
    if tokens.len() != 2 {
        return None;
    }
    let month = parse_month_name(tokens[1], true)?;
    let year = match tokens[0] {
        "next" | "coming" | "upcoming" => {
            if month > today.month() {
                today.year()
            } else {
                today.year() + 1
            }
        }
        "last" | "prev" | "previous" => {
            if month < today.month() {
                today.year()
            } else {
                today.year() - 1
            }
        }
        _ => return None,
    };
    Some((year, month))
}

fn parse_weekday(tok: &str, allow_abbr: bool) -> Option<Weekday> {
    match tok {
        "monday" => Some(Weekday::Monday),
        "tuesday" => Some(Weekday::Tuesday),
        "wednesday" => Some(Weekday::Wednesday),
        "thursday" => Some(Weekday::Thursday),
        "friday" => Some(Weekday::Friday),
        "saturday" => Some(Weekday::Saturday),
        "sunday" => Some(Weekday::Sunday),
        _ if allow_abbr => match tok {
            "mon" => Some(Weekday::Monday),
            "tue" | "tues" => Some(Weekday::Tuesday),
            "wed" => Some(Weekday::Wednesday),
            "thu" | "thur" | "thurs" => Some(Weekday::Thursday),
            "fri" => Some(Weekday::Friday),
            "sat" => Some(Weekday::Saturday),
            "sun" => Some(Weekday::Sunday),
            _ => None,
        },
        _ => None,
    }
}

fn parse_month_name(tok: &str, allow_abbr: bool) -> Option<i8> {
    match tok {
        "january" => Some(1),
        "february" => Some(2),
        "march" => Some(3),
        "april" => Some(4),
        "may" => Some(5),
        "june" => Some(6),
        "july" => Some(7),
        "august" => Some(8),
        "september" => Some(9),
        "october" => Some(10),
        "november" => Some(11),
        "december" => Some(12),
        _ if allow_abbr => match tok {
            "jan" => Some(1),
            "feb" => Some(2),
            "mar" => Some(3),
            "apr" => Some(4),
            "jun" => Some(6),
            "jul" => Some(7),
            "aug" => Some(8),
            "sep" | "sept" => Some(9),
            "oct" => Some(10),
            "nov" => Some(11),
            "dec" => Some(12),
            _ => None,
        },
        _ => None,
    }
}
