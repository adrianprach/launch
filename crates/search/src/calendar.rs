use jiff::civil::{Date, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Timestamp, Unit, ZonedDateTime};
use launch_core::{AnswerCard, AnswerKind, CalendarPreview, TimeFormat, WeekStart};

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

    let lower = normalize_space(&trimmed.to_ascii_lowercase());
    let today = now.date();

    if let Some(card) = eval_world_clock(trimmed, &lower, now, opts) {
        return Some(card);
    }
    if let Some(card) = eval_unix_epoch(trimmed, &lower, now, opts) {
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
    let place = lower
        .strip_prefix("time in ")
        .or_else(|| lower.strip_prefix("now in "))
        .or_else(|| lower.strip_prefix("clock "))
        .or_else(|| lower.strip_prefix("date in "))?
        .trim();

    let (city_label, iana) = lookup_timezone(place)?;
    let target = now.in_tz(iana).ok()?;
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
    let secondary = format!(
        "{city_label} ({iana} · {}) · {diff_str}",
        format_offset(target.offset())
    );

    Some(AnswerCard {
        kind: AnswerKind::TimeZone,
        badge: "TIME",
        input_echo: echo.to_owned(),
        primary: primary.clone(),
        secondary,
        copy_value: primary,
        alt_copy_value: Some(target.strftime("%Y-%m-%d %H:%M %Z").to_string()),
        calendar: None,
    })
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
        let time_str = format_time(resolved.hour(), resolved.minute(), opts.time_format);
        let date_str = format_long_date(resolved.date());
        let primary = format!("{time_str} · {date_str}");
        let iso = resolved.strftime("%Y-%m-%d %H:%M").to_string();
        let target_date = resolved.date();
        return Some(AnswerCard {
            kind: AnswerKind::Date,
            badge: "TIME",
            input_echo: echo.to_owned(),
            primary: primary.clone(),
            secondary: format!(
                "{} · {iso}",
                relative_day_phrase(days_between(now.date(), target_date))
            ),
            copy_value: primary,
            alt_copy_value: Some(iso),
            calendar: build_calendar_preview_with(
                target_date.year(),
                target_date.month(),
                now.date(),
                Some((target_date.day() as u8, target_date.day() as u8)),
                opts.week_start,
            ),
        });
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

fn lookup_timezone(place: &str) -> Option<(&'static str, &'static str)> {
    let entry = match place {
        "utc" | "gmt" => ("UTC", "UTC"),
        "london" | "uk" | "bst" => ("London", "Europe/London"),
        "dublin" | "ireland" => ("Dublin", "Europe/Dublin"),
        "lisbon" | "portugal" => ("Lisbon", "Europe/Lisbon"),
        "paris" | "france" => ("Paris", "Europe/Paris"),
        "berlin" | "germany" | "munich" | "frankfurt" | "cet" | "cest" => {
            ("Berlin", "Europe/Berlin")
        }
        "amsterdam" | "netherlands" => ("Amsterdam", "Europe/Amsterdam"),
        "zurich" | "switzerland" => ("Zurich", "Europe/Zurich"),
        "madrid" | "barcelona" | "spain" => ("Madrid", "Europe/Madrid"),
        "rome" | "milan" | "italy" => ("Rome", "Europe/Rome"),
        "stockholm" | "sweden" => ("Stockholm", "Europe/Stockholm"),
        "warsaw" | "poland" => ("Warsaw", "Europe/Warsaw"),
        "istanbul" | "turkey" => ("Istanbul", "Europe/Istanbul"),
        "dubai" | "uae" | "abu dhabi" => ("Dubai", "Asia/Dubai"),
        "india" | "mumbai" | "delhi" | "new delhi" | "bangalore" | "bengaluru" | "ist" => {
            ("India (IST)", "Asia/Kolkata")
        }
        "bangkok" | "thailand" => ("Bangkok", "Asia/Bangkok"),
        "jakarta" | "indonesia" => ("Jakarta", "Asia/Jakarta"),
        "singapore" | "sg" => ("Singapore", "Asia/Singapore"),
        "hong kong" | "hk" => ("Hong Kong", "Asia/Hong_Kong"),
        "taipei" | "taiwan" => ("Taipei", "Asia/Taipei"),
        "beijing" | "shanghai" | "china" => ("Shanghai", "Asia/Shanghai"),
        "seoul" | "korea" | "kst" => ("Seoul", "Asia/Seoul"),
        "tokyo" | "osaka" | "japan" | "jst" => ("Tokyo", "Asia/Tokyo"),
        "sydney" | "aest" | "aedt" => ("Sydney", "Australia/Sydney"),
        "melbourne" => ("Melbourne", "Australia/Melbourne"),
        "brisbane" => ("Brisbane", "Australia/Brisbane"),
        "adelaide" => ("Adelaide", "Australia/Adelaide"),
        "perth" => ("Perth", "Australia/Perth"),
        "auckland" | "nz" | "new zealand" => ("Auckland", "Pacific/Auckland"),
        "nyc" | "new york" | "boston" | "miami" | "est" | "edt" | "et" => {
            ("New York", "America/New_York")
        }
        "toronto" => ("Toronto", "America/Toronto"),
        "chicago" | "austin" | "dallas" | "cst" | "cdt" | "ct" => ("Chicago", "America/Chicago"),
        "denver" | "mst" | "mdt" | "mt" => ("Denver", "America/Denver"),
        "sf" | "san francisco" | "la" | "los angeles" | "seattle" | "pst" | "pdt" | "pt" => {
            ("San Francisco", "America/Los_Angeles")
        }
        "vancouver" => ("Vancouver", "America/Vancouver"),
        "sao paulo" | "brazil" => ("Sao Paulo", "America/Sao_Paulo"),
        _ => return None,
    };
    Some(entry)
}
