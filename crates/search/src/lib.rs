pub mod apps;
pub mod calculator;
pub mod calendar;
pub mod currency;
pub mod desktop_entries;
pub mod dictionary;
pub mod emoji;
pub mod stardict;
pub mod system_settings;
mod timezones;
pub mod windows_apps;

pub use apps::AppCatalog;
pub use calendar::{CalendarOptions, parse_duration_minutes, parse_until_time};
use jiff::ZonedDateTime;
use launch_core::AnswerCard;
pub use timezones::{describe_place, set_place_nicknames};

#[derive(Clone, Debug)]
pub struct SearchOutput {
    pub query: String,
    pub answer: Option<AnswerCard>,
    pub indices: Vec<usize>,
}

/// Evaluates natural-language calendar/date queries first (so `2026-12-25` and
/// `dec 25 - today` resolve as dates), then falls back to the gated `fend-core` calculator.
pub fn evaluate_answer(query: &str) -> Option<AnswerCard> {
    dictionary::evaluate(query)
        .or_else(|| calendar::evaluate(query))
        .or_else(|| calculator::evaluate(query))
}

pub fn evaluate_answer_at(query: &str, now: &ZonedDateTime) -> Option<AnswerCard> {
    dictionary::evaluate(query)
        .or_else(|| calendar::evaluate_at(query, now))
        .or_else(|| calculator::evaluate(query))
}

pub fn evaluate_answer_at_with(
    query: &str,
    now: &ZonedDateTime,
    opts: CalendarOptions,
) -> Option<AnswerCard> {
    dictionary::evaluate(query)
        .or_else(|| calendar::evaluate_at_with(query, now, opts))
        .or_else(|| calculator::evaluate(query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use launch_core::AnswerKind;
    use nucleo_matcher::{Config, Matcher};
    use std::time::Instant;

    fn fixed_now() -> ZonedDateTime {
        date(2026, 11, 27)
            .at(14, 30, 0, 0)
            .in_tz("Australia/Adelaide")
            .expect("valid test timezone")
    }

    fn clock(query: &str) -> Option<AnswerCard> {
        calendar::evaluate_at_with(
            query,
            &fixed_now(),
            CalendarOptions {
                week_start: launch_core::WeekStart::Monday,
                time_format: launch_core::TimeFormat::H24,
            },
        )
    }

    #[test]
    fn clock_arithmetic_adds_and_subtracts_hours_from_now() {
        // fixed_now is Fri 27 Nov 2026, 14:30.
        let back = clock("now - 9.5h").expect("now - 9.5h");
        assert_eq!(back.primary, "05:00 · Friday, November 27, 2026");
        assert!(
            back.secondary
                .starts_with("Today · 9h 30m earlier · from now")
        );
        assert_eq!(back.alt_copy_value.as_deref(), Some("2026-11-27 05:00"));
        assert_eq!(back.badge, "CLOCK");

        let ahead = clock("now + 14hr").expect("now + 14hr");
        assert_eq!(ahead.primary, "04:30 · Saturday, November 28, 2026");
        assert!(ahead.secondary.starts_with("Tomorrow · 14h later"));

        // Spacing, case, units and sign-only forms all work.
        for q in [
            "now+14h",
            "NOW + 14 hours",
            "now + 14hrs",
            "+14h",
            "+ 14 hr",
        ] {
            assert_eq!(clock(q).expect(q).primary, ahead.primary, "{q}");
        }
        assert_eq!(clock("-9.5h").expect("-9.5h").primary, back.primary);
        assert_eq!(
            clock("now - 570 min").expect("minutes").primary,
            back.primary
        );
        assert_eq!(clock("now - 9h 30m").expect("h m").primary, back.primary);
        assert_eq!(clock("now - 9h30m").expect("compact").primary, back.primary);
        assert_eq!(
            clock("now - half an hour").expect("half").primary,
            "14:00 · Friday, November 27, 2026"
        );
    }

    #[test]
    fn time_span_between_two_clock_times() {
        let span = clock("10am to 17:00").expect("10am to 17:00");
        assert_eq!(span.primary, "7h");
        assert_eq!(span.secondary, "10:00 → 17:00 · 7 hours");
        assert_eq!(span.badge, "DURATION");
        assert_eq!(span.alt_copy_value.as_deref(), Some("7"));
        for q in [
            "10am - 5pm",
            "10am-5pm",
            "10:00–17:00",
            "from 10am to 5 pm",
            "10 AM until 5 PM",
            "between 10am and 5pm",
            "hours between 10am and 5pm",
            "how long from 10am to 5pm",
            "10 to 5pm",
            "10am to 5",
            "10am to 17",
        ] {
            assert_eq!(clock(q).expect(q).primary, "7h", "{q}");
        }

        let half = clock("9:15am to 5:45pm").expect("minutes");
        assert_eq!(half.primary, "8h 30m");
        assert_eq!(half.alt_copy_value.as_deref(), Some("8.5"));

        let night = clock("5 pm to 1am").expect("overnight");
        assert_eq!(night.primary, "8h");
        assert!(
            night.secondary.ends_with("overnight"),
            "{}",
            night.secondary
        );
        assert_eq!(clock("11pm to 2").expect("bare end").primary, "3h");
        assert_eq!(clock("noon to midnight").expect("words").primary, "12h");
        assert_eq!(clock("9am to 9:20am").expect("short").primary, "20m");
        assert_eq!(
            clock("9am to 9:20am")
                .expect("short")
                .alt_copy_value
                .as_deref(),
            Some("0.33")
        );
    }

    #[test]
    fn time_span_from_now_here_and_in_another_city() {
        // fixed_now is 14:30 in Adelaide (UTC+10:30), so 11:00 in Phnom Penh (UTC+7).
        let soon = clock("now to 15:00").expect("now to 15:00");
        assert_eq!(soon.badge, "DURATION");
        assert_eq!(soon.primary, "30m");
        assert_eq!(soon.secondary, "Now 14:30 → 15:00 · 0.5 hours");
        for q in [
            "now to 3pm",
            "now until 15:00",
            "until 3pm",
            "from now to 15:00",
            "now - 15:00",
        ] {
            assert_eq!(clock(q).expect(q).primary, "30m", "{q}");
        }

        let pp = clock("now to 15:00 in pp").expect("now to 15:00 in pp");
        assert_eq!(pp.badge, "DURATION");
        assert_eq!(pp.primary, "4h");
        assert_eq!(
            pp.secondary,
            "Now 11:00 → 15:00 · 4 hours · Phnom Penh time"
        );
        assert_eq!(
            clock("until 3pm in phnom penh")
                .expect("until in city")
                .primary,
            "4h"
        );

        // Past the time today: it counts to tomorrow's.
        let late = clock("now to 9am").expect("tomorrow");
        assert_eq!(late.primary, "18h 30m");
        assert!(late.secondary.ends_with("tomorrow"), "{}", late.secondary);

        // Question forms count from now.
        for q in [
            "how long until 15:00",
            "time until 3pm",
            "time to 15:00",
            "minutes until 15:00",
        ] {
            assert_eq!(clock(q).expect(q).primary, "30m", "{q}");
        }
        assert_eq!(
            clock("how long until 3pm in pp")
                .expect("question in city")
                .primary,
            "4h"
        );
        let since = clock("15:00 to now").expect("since");
        assert!(
            since.secondary.ends_with("since yesterday"),
            "{}",
            since.secondary
        );

        // The other end can name a day: fixed_now is a Friday, so "friday 9am" is next week's.
        assert_eq!(
            clock("now to 15:00 tomorrow").expect("time day").primary,
            "1d 30m"
        );
        assert_eq!(
            clock("now to tomorrow 3pm").expect("day time").primary,
            "1d 30m"
        );
        let friday = clock("now to friday 9am").expect("weekday");
        assert_eq!(friday.primary, "6d 18h 30m");
        assert!(
            friday.secondary.contains("Fri Dec 4 09:00"),
            "{}",
            friday.secondary
        );
        assert_eq!(
            clock("friday 9am to now").expect("since weekday").primary,
            "5h 30m"
        );
        assert_eq!(
            clock("until 15:00 tomorrow in pp")
                .expect("day in city")
                .primary,
            "1d 4h"
        );

        // A span between two fixed times is the same length anywhere.
        assert_eq!(clock("9am to 5pm in london").expect("place").primary, "8h");
    }

    #[test]
    fn time_span_leaves_other_queries_alone() {
        // Two bare numbers stay maths; clock arithmetic and dates still work.
        assert!(clock("9-5").is_none());
        assert!(clock("9 to 5").is_none());
        assert_eq!(
            clock("5pm - 3h").expect("arithmetic").primary,
            "14:00 · Friday, November 27, 2026"
        );
        assert!(clock("2026-12-25").is_none_or(|c| c.badge != "DURATION"));
        assert_eq!(
            evaluate_answer_at("9-5", &fixed_now())
                .expect("maths")
                .primary,
            "4"
        );
    }

    #[test]
    fn clock_arithmetic_chains_days_and_clock_bases() {
        let chained = clock("now + 1d - 30m").expect("chain");
        assert_eq!(chained.primary, "14:00 · Saturday, November 28, 2026");
        assert!(
            chained.secondary.contains("23h 30m later"),
            "{}",
            chained.secondary
        );

        let from_clock = clock("5pm + 3h").expect("clock base");
        assert_eq!(from_clock.primary, "20:00 · Friday, November 27, 2026");
        assert!(from_clock.secondary.contains("from 17:00 today"));
        assert_eq!(
            clock("now + 2 weeks").expect("weeks").primary,
            "14:30 · Friday, December 11, 2026"
        );
        assert_eq!(
            clock("now - 1.5d").expect("fractional days").primary,
            "02:30 · Thursday, November 26, 2026"
        );
    }

    #[test]
    fn clock_arithmetic_accepts_day_words_and_shorthand() {
        // fixed_now is Fri 27 Nov 2026, 14:30. A day with no time starts at midnight.
        let t = clock("tomorrow + 9h").expect("tomorrow + 9h");
        assert_eq!(t.primary, "09:00 · Saturday, November 28, 2026");
        assert!(
            t.secondary.contains("from tomorrow 00:00"),
            "{}",
            t.secondary
        );
        for q in [
            "2mr + 9h",
            "tmr + 9h",
            "tmrw+9h",
            "2moro + 9 hours",
            "TOMORROW + 9h",
        ] {
            assert_eq!(clock(q).expect(q).primary, t.primary, "{q}");
        }

        let y = clock("yesterday + 14hr").expect("yesterday + 14hr");
        assert_eq!(y.primary, "14:00 · Thursday, November 26, 2026");
        assert_eq!(clock("yday + 14hr").expect("yday").primary, y.primary);
        assert_eq!(
            clock("today + 9.5h").expect("today").primary,
            "09:30 · Friday, November 27, 2026"
        );

        // A day with a clock time.
        assert_eq!(
            clock("tomorrow 9am - 3h").expect("tomorrow 9am").primary,
            "06:00 · Saturday, November 28, 2026"
        );
        assert_eq!(
            clock("2mr 9am - 3h").expect("2mr 9am").primary,
            "06:00 · Saturday, November 28, 2026"
        );
        assert_eq!(
            clock("yesterday at 5pm + 2h")
                .expect("yesterday at 5pm")
                .primary,
            "19:00 · Thursday, November 26, 2026"
        );
        assert_eq!(
            clock("friday 9:30 + 90 min").expect("friday").primary,
            "11:00 · Friday, November 27, 2026"
        );
        assert_eq!(
            clock("tomorrow noon + 1d")
                .expect("day units with a clock time")
                .primary,
            "12:00 · Sunday, November 29, 2026"
        );

        // The shorthand also works for plain date lookups.
        let tomorrow = clock("2mr").expect("2mr alone");
        assert!(
            tomorrow.primary.contains("November 28"),
            "{}",
            tomorrow.primary
        );
        assert!(
            clock("yday")
                .expect("yday alone")
                .primary
                .contains("November 26")
        );
    }

    #[test]
    fn clock_arithmetic_works_in_another_timezone() {
        // fixed_now is Fri 27 Nov 2026, 14:30 in Adelaide (UTC+10:30): 13:00 in Tokyo, 04:00 in London.
        let tokyo = clock("now in tokyo + 3h").expect("now in tokyo + 3h");
        assert_eq!(tokyo.primary, "16:00 · Friday, November 27, 2026");
        assert_eq!(tokyo.badge, "TIME");
        assert!(
            tokyo
                .secondary
                .starts_with("Tokyo · Today · 3h later · from now in Tokyo"),
            "{}",
            tokyo.secondary
        );
        assert!(
            tokyo.secondary.contains("your time 17:30 Fri"),
            "{}",
            tokyo.secondary
        );
        assert_eq!(
            tokyo.alt_copy_value.as_deref(),
            Some("2026-11-27 16:00 +09:00")
        );
        for q in [
            "tokyo + 3h",
            "time in tokyo + 3h",
            "now in Tokyo+3h",
            "NOW IN TOKYO + 3 hours",
        ] {
            assert_eq!(clock(q).expect(q).primary, tokyo.primary, "{q}");
        }

        assert_eq!(
            clock("now in tokyo - 9.5h").expect("minus").primary,
            "03:30 · Friday, November 27, 2026"
        );
        // Crossing midnight in London: "Tomorrow" is London's tomorrow, and the local time is shown.
        let london = clock("now in london + 14hr").expect("london");
        assert_eq!(london.primary, "18:00 · Friday, November 27, 2026");
        assert!(
            london.secondary.contains("your time 04:30 Sat"),
            "{}",
            london.secondary
        );
        let next_day = clock("now in london + 21h").expect("london next day");
        assert_eq!(next_day.primary, "01:00 · Saturday, November 28, 2026");
        assert!(
            next_day.secondary.contains("London · Tomorrow"),
            "{}",
            next_day.secondary
        );

        // A time of day or a day word read on that city's clock.
        assert_eq!(
            clock("9am in tokyo + 3h").expect("9am in tokyo").primary,
            "12:00 · Friday, November 27, 2026"
        );
        assert_eq!(
            clock("tomorrow 9am in tokyo - 3h")
                .expect("tomorrow in tokyo")
                .primary,
            "06:00 · Saturday, November 28, 2026"
        );
        assert_eq!(
            clock("2mr in london + 9h").expect("2mr in london").primary,
            "09:00 · Saturday, November 28, 2026"
        );

        // Unknown places and plain "now in <city>" are not swallowed.
        assert!(clock("now in atlantis + 3h").is_none_or(|c| !c.secondary.contains("from now in")));
        assert!(
            clock("now in tokyo")
                .expect("plain world clock")
                .secondary
                .contains("Tokyo")
        );
    }

    #[test]
    fn clock_arithmetic_can_show_the_result_in_another_timezone() {
        // fixed_now is Fri 27 Nov 2026, 14:30 in Adelaide (UTC+10:30).
        let tokyo = clock("now + 10 hrs in tokyo").expect("now + 10 hrs in tokyo");
        assert_eq!(tokyo.primary, "23:00 · Friday, November 27, 2026");
        assert_eq!(tokyo.badge, "TIME");
        assert!(
            tokyo
                .secondary
                .starts_with("Tokyo · Today · 10h later · from now"),
            "{}",
            tokyo.secondary
        );
        assert!(
            tokyo.secondary.contains("your time 00:30 Sat"),
            "{}",
            tokyo.secondary
        );
        assert_eq!(
            tokyo.alt_copy_value.as_deref(),
            Some("2026-11-27 23:00 +09:00")
        );

        let phnom_penh = clock("now + 10 hrs in phnom penh").expect("phnom penh");
        assert_eq!(phnom_penh.primary, "21:00 · Friday, November 27, 2026");
        assert!(
            phnom_penh.secondary.starts_with("Phnom Penh · Today"),
            "{}",
            phnom_penh.secondary
        );
        for q in [
            "NOW+10hrs IN Phnom Penh",
            "now + 10h in cambodia",
            "now + 10 hours in phnom penh",
        ] {
            assert_eq!(clock(q).expect(q).primary, phnom_penh.primary, "{q}");
        }

        // Subtracting, crossing midnight in that city, and a clock-time start.
        assert_eq!(
            clock("now - 9.5h in tokyo").expect("minus").primary,
            "03:30 · Friday, November 27, 2026"
        );
        let next_day = clock("now + 14hr in tokyo").expect("next day there");
        assert_eq!(next_day.primary, "03:00 · Saturday, November 28, 2026");
        assert!(
            next_day.secondary.contains("Tokyo · Tomorrow"),
            "{}",
            next_day.secondary
        );
        assert_eq!(
            clock("5pm + 3h in london").expect("clock base").primary,
            "09:30 · Friday, November 27, 2026"
        );

        // A leading zone moves the starting clock; a trailing one only changes where it is shown.
        assert_eq!(
            clock("now in tokyo + 3h in london").expect("both").primary,
            "07:00 · Friday, November 27, 2026"
        );
        assert!(clock("now + 3h in atlantis").is_none_or(|c| !c.secondary.contains("from now")));
    }

    #[test]
    fn every_listed_city_resolves_on_this_machine() {
        for place in [
            "phnom penh",
            "cambodia",
            "hanoi",
            "saigon",
            "vientiane",
            "yangon",
            "manila",
            "kuala lumpur",
            "kathmandu",
            "dhaka",
            "karachi",
            "colombo",
            "tehran",
            "riyadh",
            "tel aviv",
            "moscow",
            "kyiv",
            "athens",
            "helsinki",
            "oslo",
            "copenhagen",
            "vienna",
            "prague",
            "brussels",
            "cairo",
            "nairobi",
            "lagos",
            "johannesburg",
            "mexico city",
            "buenos aires",
            "bogota",
            "honolulu",
            "anchorage",
            "tokyo",
            "sydney",
            "new york",
        ] {
            let card = clock(&format!("now + 1h in {place}"))
                .unwrap_or_else(|| panic!("{place} should resolve"));
            assert!(
                card.secondary.contains("1h later"),
                "{place}: {}",
                card.secondary
            );
        }
    }

    #[test]
    fn clock_arithmetic_leaves_day_sums_to_the_date_calculator() {
        // A day with no time plus whole days is a date question, not a time-of-day one.
        for q in [
            "tomorrow + 3 days",
            "today + 2 weeks",
            "2mr + 1 day",
            "dec 25 - 2 weeks",
        ] {
            let card = clock(q).unwrap_or_else(|| panic!("{q} still answers"));
            assert!(!card.secondary.contains("00:00"), "{q}: {}", card.secondary);
        }
        assert!(clock("tomorrow + banana").is_none_or(|c| !c.secondary.contains("from")));
        // Compact day units are not a date-calculator form, so these become a time at midnight.
        assert_eq!(
            clock("2mr + 1d").expect("2mr + 1d").primary,
            "00:00 · Sunday, November 29, 2026"
        );
    }

    #[test]
    fn clock_arithmetic_does_not_swallow_other_queries() {
        for q in [
            "now + apples",
            "now - 5",
            "+5m", // a bare sign with only an ambiguous `m` stays calculator territory
            "5 m + 3 m",
            "2 + 2",
            "now + 99999999999h",
            "dec 25 - 2 weeks",
        ] {
            assert!(
                clock(q).is_none_or(|c| !c.secondary.contains("from now")),
                "{q} must not become clock arithmetic"
            );
        }
        assert_eq!(
            evaluate_answer_at_with("2 + 2", &fixed_now(), CalendarOptions::default())
                .expect("math")
                .copy_value,
            "4"
        );
        // The older relative forms still work.
        assert!(clock("in 2h 30m").is_some());
        assert!(clock("3 days ago").is_some());
    }

    #[test]
    fn calculator_evaluates_math_units_and_bases() {
        let math = calculator::evaluate("(12*7)+15%").expect("percent math");
        assert_eq!(math.kind, AnswerKind::Math);
        assert_eq!(math.copy_value, "96.6");

        let sub_pct = calculator::evaluate("100 - 15%").expect("percent subtract");
        assert_eq!(sub_pct.copy_value, "85");

        let pct_add_pct = calculator::evaluate("20% + 30%").expect("literal percent add");
        assert_eq!(pct_add_pct.copy_value, "50%");

        let pct_of = calculator::evaluate("20% of 150").expect("percent of");
        assert_eq!(pct_of.copy_value, "30");

        let pct_off = calculator::evaluate("15% off 80").expect("percent off");
        assert_eq!(pct_off.copy_value, "68");

        let unit = calculator::evaluate("10 km in miles").expect("unit conversion");
        assert_eq!(unit.kind, AnswerKind::Unit);
        assert!(unit.primary.contains("6.2137"));
        assert!(!unit.copy_value.starts_with("approx. "));

        let temp = calculator::evaluate("72 F to C").expect("temp conversion");
        assert_eq!(temp.kind, AnswerKind::Unit);
        assert!(temp.primary.contains("22.22"));

        let base = calculator::evaluate("0xff to bin").expect("base conversion");
        assert_eq!(base.kind, AnswerKind::Base);
        assert_eq!(base.copy_value, "11111111");

        let sqrt = calculator::evaluate("sqrt(144)").expect("sqrt");
        assert_eq!(sqrt.copy_value, "12");

        let pi = calculator::evaluate("pi").expect("pi");
        assert!(pi.copy_value.starts_with("3.14159"));
    }

    #[test]
    fn calculator_functions_without_brackets() {
        let at = |q: &str| calculator::evaluate(q).map(|c| c.primary);
        assert_eq!(at("log 2").as_deref(), Some("approx. 0.3010299957"));
        assert_eq!(at("log 2"), at("log(2)"));
        assert_eq!(at("ln 10").as_deref(), Some("approx. 2.3025850930"));
        assert_eq!(at("log2 8").as_deref(), Some("approx. 3"));
        assert_eq!(at("sqrt 16").as_deref(), Some("4"));
        assert_eq!(at("sin pi").as_deref(), Some("0"));
        assert_eq!(at("Cos 0").as_deref(), Some("1"));
        assert_eq!(at("log 2 + 1").as_deref(), Some("approx. 1.3010299957"));
        // The argument runs to the next + or -, as written by hand.
        assert_eq!(at("log 3/2"), at("log(3/2)"));
        assert_eq!(at("log 3/2").as_deref(), Some("approx. 0.176091260"));
        assert_eq!(at("sin pi/2").as_deref(), Some("1"));
        assert_eq!(at("sqrt 2*8").as_deref(), Some("4"));
        assert_eq!(at("sqrt 16 - 1").as_deref(), Some("3"));
        assert_eq!(at("2 * log 100"), at("2 * log(100)"));
        assert_eq!(at("log 10^3"), at("log(10^3)"));
        assert_eq!(at("sqrt log 10000 * 4"), at("sqrt(log(10000 * 4))"));
        assert_eq!(at("1 + ln e^2"), at("1 + ln(e^2)"));
        assert_eq!(at("(log 100) / 2"), at("(log(100)) / 2"));
        assert_eq!(at("exp -0"), at("exp(-0)"));
        // Words after a function name stay searches.
        for q in [
            "log in",
            "log out",
            "round robin",
            "sin city",
            "abs workout",
            "exp",
            "log",
        ] {
            assert_eq!(at(q), None, "{q}");
        }
    }

    #[test]
    fn calculator_gating_rejects_non_math_queries() {
        for q in [
            "", "2fa", "safari", "2026", "123", "3.14", "mp3", "v2", "mon", "act", "h264",
        ] {
            assert!(
                evaluate_answer_at(q, &fixed_now()).is_none(),
                "expected no answer card for '{q}'"
            );
        }
    }

    #[test]
    fn calculator_timeout_guard_aborts_runaway_input() {
        let started = Instant::now();
        // The real limit, not the longer one tests get by default.
        let res = calculator::evaluate_within("9^9^9", None, calculator::EVAL_BUDGET);
        let elapsed = started.elapsed();
        assert!(res.is_none(), "expected runaway power to abort");
        assert!(
            elapsed.as_millis() < 1000,
            "expected runaway expression to abort quickly, took {:?}",
            elapsed
        );
    }

    #[test]
    fn calendar_handles_relative_dates_weeks_months_and_boundaries() {
        let now = fixed_now(); // Fri Nov 27, 2026

        let today = calendar::evaluate_at("today", &now).unwrap();
        assert_eq!(today.primary, "Friday, November 27, 2026");
        assert_eq!(today.alt_copy_value.as_deref(), Some("2026-11-27"));

        let tmr = calendar::evaluate_at("tomorrow", &now).unwrap();
        assert_eq!(tmr.alt_copy_value.as_deref(), Some("2026-11-28"));

        let yest = calendar::evaluate_at("yesterday", &now).unwrap();
        assert_eq!(yest.alt_copy_value.as_deref(), Some("2026-11-26"));

        let next_week = calendar::evaluate_at("next week", &now).unwrap();
        assert_eq!(next_week.primary, "Nov 30, 2026 – Dec 6, 2026");
        assert_eq!(next_week.alt_copy_value.as_deref(), Some("2026-11-30"));
        let cal = next_week.calendar.as_ref().expect("mini calendar");
        assert_eq!(cal.year, 2026);
        assert_eq!(cal.month, 12);
        assert_eq!(cal.highlight_start, Some(1));
        assert_eq!(cal.highlight_end, Some(6));

        let last_week = calendar::evaluate_at("last week", &now).unwrap();
        assert_eq!(last_week.primary, "Nov 16, 2026 – Nov 22, 2026");

        let this_week = calendar::evaluate_at("this week", &now).unwrap();
        assert_eq!(this_week.primary, "Nov 23, 2026 – Nov 29, 2026");
        assert_eq!(this_week.calendar.as_ref().unwrap().today_day, Some(27));

        let next_month = calendar::evaluate_at("next month", &now).unwrap();
        assert_eq!(next_month.kind, AnswerKind::CalendarMonth);
        assert_eq!(next_month.primary, "December 2026");
        assert_eq!(next_month.alt_copy_value.as_deref(), Some("2026-12-01"));

        let last_month = calendar::evaluate_at("last month", &now).unwrap();
        assert_eq!(last_month.primary, "October 2026");

        let next_year = calendar::evaluate_at("next year", &now).unwrap();
        assert_eq!(next_year.primary, "2027");

        let weekend = calendar::evaluate_at("this weekend", &now).unwrap();
        assert_eq!(weekend.primary, "Nov 28, 2026 – Nov 29, 2026");

        let eom = calendar::evaluate_at("end of month", &now).unwrap();
        assert_eq!(eom.alt_copy_value.as_deref(), Some("2026-11-30"));

        let eoy = calendar::evaluate_at("end of year", &now).unwrap();
        assert_eq!(eoy.alt_copy_value.as_deref(), Some("2026-12-31"));
    }

    #[test]
    fn calendar_handles_weekdays_and_offsets() {
        let now = fixed_now(); // Fri Nov 27, 2026

        let next_mon = calendar::evaluate_at("next monday", &now).unwrap();
        assert_eq!(next_mon.alt_copy_value.as_deref(), Some("2026-11-30"));

        let next_fri = calendar::evaluate_at("next friday", &now).unwrap();
        assert_eq!(next_fri.alt_copy_value.as_deref(), Some("2026-12-04"));

        let last_wed = calendar::evaluate_at("last wednesday", &now).unwrap();
        assert_eq!(last_wed.alt_copy_value.as_deref(), Some("2026-11-25"));

        let bare_fri = calendar::evaluate_at("friday", &now).unwrap();
        assert_eq!(bare_fri.alt_copy_value.as_deref(), Some("2026-11-27"));

        assert_eq!(
            calendar::evaluate_at("in 3 days", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-11-30")
        );
        assert_eq!(
            calendar::evaluate_at("in 2 weeks", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-11")
        );
        assert_eq!(
            calendar::evaluate_at("in 6 months", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2027-05-27")
        );
        assert_eq!(
            calendar::evaluate_at("3 days ago", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-11-24")
        );
        assert_eq!(
            calendar::evaluate_at("10 business days from now", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-11")
        );
        assert!(
            calendar::evaluate_at("in 2h 30m", &now)
                .unwrap()
                .primary
                .starts_with("5:00 PM")
        );

        assert_eq!(
            calendar::evaluate_at("today + 2 weeks", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-11")
        );
        assert_eq!(
            calendar::evaluate_at("next week + 3 days", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-03")
        );
        assert_eq!(
            calendar::evaluate_at("2026-12-01 + 30 days", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-31")
        );
        assert_eq!(
            calendar::evaluate_at("dec 25 - 2 weeks", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-11")
        );
    }

    #[test]
    fn calendar_handles_countdowns_views_epochs_and_world_clock() {
        let now = fixed_now();

        let xmas = calendar::evaluate_at("days until dec 25", &now).unwrap();
        assert_eq!(xmas.kind, AnswerKind::Duration);
        assert_eq!(xmas.primary, "28 days");

        let ny_weeks = calendar::evaluate_at("weeks until 2027-01-01", &now).unwrap();
        assert_eq!(ny_weeks.primary, "5 weeks");

        let biz = calendar::evaluate_at("business days until dec 4", &now).unwrap();
        assert_eq!(biz.primary, "5 business days");

        let between =
            calendar::evaluate_at("days between 2026-01-01 and 2026-12-31", &now).unwrap();
        assert_eq!(between.primary, "364 days");

        let diff = evaluate_answer_at("dec 25 - today", &now).unwrap();
        assert_eq!(diff.kind, AnswerKind::Duration);
        assert_eq!(diff.primary, "28 days");

        let cal = calendar::evaluate_at("calendar", &now).unwrap();
        let grid = cal.calendar.as_ref().unwrap();
        assert_eq!(grid.month_label, "November 2026");
        assert_eq!(grid.first_weekday_mon0, 6); // Nov 1, 2026 is Sunday -> Mon0 offset 6
        assert_eq!(grid.days_in_month, 30);
        assert_eq!(grid.today_day, Some(27));
        assert_eq!(grid.week_numbers, vec![44, 45, 46, 47, 48, 49]);

        let jan27 = calendar::evaluate_at("jan 2027", &now).unwrap();
        assert_eq!(jan27.primary, "January 2027");

        let wk = calendar::evaluate_at("week number", &now).unwrap();
        assert_eq!(wk.primary, "Week 48 (2026)");

        let doy = calendar::evaluate_at("day of year", &now).unwrap();
        assert_eq!(doy.primary, "Day 331 of 365");

        let unix = calendar::evaluate_at("unix", &now).unwrap();
        assert_eq!(unix.badge, "EPOCH");

        let decoded = calendar::evaluate_at("epoch 1700000000", &now).unwrap();
        assert!(decoded.secondary.contains("2023-11-14T22:13:20Z"));

        let tokyo = calendar::evaluate_at("time in tokyo", &now).unwrap();
        assert_eq!(tokyo.kind, AnswerKind::TimeZone);
        assert!(tokyo.primary.starts_with("1:00 PM"));

        let utc = calendar::evaluate_at("time in utc", &now).unwrap();
        assert!(utc.primary.starts_with("4:00 AM"));
    }

    #[test]
    fn place_nicknames_of_your_own() {
        let now = fixed_now();
        let at = |q: &str| calendar::evaluate_at(q, &now);
        assert!(at("time in grandmas").is_none());
        set_place_nicknames([
            ("Grandmas".to_owned(), "Siem Reap".to_owned()),
            ("bigsmoke".to_owned(), "london".to_owned()),
        ]);
        let card = at("time in grandmas").expect("nickname");
        assert!(card.secondary.contains("Siem Reap"), "{}", card.secondary);
        assert!(at("10pm at bigsmoke").is_some_and(|c| c.secondary.contains("London")));
        assert!(at("grandmas 9am").is_some_and(|c| c.secondary.contains("Siem Reap")));
        assert_eq!(describe_place("siem reap").as_deref(), Some("Siem Reap"));
        assert_eq!(describe_place("grandmas"), None);
        assert!(describe_place("usa").is_some_and(|d| d.contains("time zones")));
    }

    #[test]
    fn clock_time_in_a_city_shows_your_time() {
        // Adelaide is UTC+10:30 on the fixed date; Phnom Penh is UTC+7.
        let now = fixed_now();
        let at = |q: &str| calendar::evaluate_at(q, &now).unwrap_or_else(|| panic!("{q}"));

        let pp = at("10pm at pp");
        assert_eq!(pp.kind, AnswerKind::TimeZone);
        assert_eq!(pp.primary, "1:30 AM · Sat, Nov 28");
        assert_eq!(
            pp.secondary,
            "Your time · Tomorrow · Phnom Penh 3h 30m behind"
        );
        assert_eq!(
            pp.alt_copy_value.as_deref(),
            Some("2026-11-28 01:30 +10:30")
        );
        for q in [
            "22:00 at phnom penh",
            "10pm in pp",
            "10 pm in Phnom Penh",
            "22:00 at pnh",
        ] {
            assert_eq!(at(q).primary, "1:30 AM · Sat, Nov 28", "{q}");
        }

        for q in ["pp 10pm", "Phnom Penh 22:00", "pp at 10pm", "pp today 10pm"] {
            assert_eq!(at(q).primary, "1:30 AM · Sat, Nov 28", "{q}");
        }
        assert!(at("new york friday 9am").secondary.contains("New York"));
        // A day and time here stays a local date, not Christmas Island.
        assert!(
            calendar::evaluate_at("dec 25 9am", &now)
                .is_none_or(|c| !c.secondary.starts_with("Your time"))
        );
        assert!(
            calendar::evaluate_at("christmas 9am", &now)
                .is_none_or(|c| !c.secondary.starts_with("Your time"))
        );

        let same_day = at("9am in pp");
        assert_eq!(same_day.primary, "12:30 PM · Fri, Nov 27");
        assert_eq!(
            same_day.secondary,
            "Your time · Today · Phnom Penh 3h 30m behind"
        );

        assert!(
            at("friday 9am in london")
                .secondary
                .contains("London 10h 30m behind")
        );

        let now_pp = at("now in pp");
        assert!(now_pp.primary.starts_with("11:00 AM"));
        assert!(now_pp.secondary.contains("3h 30m behind"));
        assert_eq!(at("now at pp").primary, now_pp.primary);

        // Sums stay clock arithmetic, and a day without a time isn't converted.
        assert!(
            at("9am in london + 3h")
                .secondary
                .contains("from 9:00 AM today in London")
        );
        assert!(
            calendar::evaluate_at("christmas in pp", &now)
                .is_none_or(|c| !c.secondary.starts_with("Your time"))
        );
        assert!(calendar::evaluate_at("10pm at nowhere land", &now).is_none());
    }

    #[test]
    fn world_clock_covers_zone_database_countries_and_nicknames() {
        let now = fixed_now();
        let at = |q: &str| calendar::evaluate_at(q, &now).unwrap_or_else(|| panic!("{q}"));

        // Any IANA city, with its country.
        let ub = at("time in ulaanbaatar");
        assert!(
            ub.secondary
                .starts_with("Ulaanbaatar, Mongolia (Asia/Ulaanbaatar")
        );
        assert!(
            at("time in Port of Spain")
                .secondary
                .contains("America/Port_of_Spain")
        );
        assert!(at("time in asia/kabul").secondary.contains("Asia/Kabul"));

        // Single-offset country: one clock under the country's name.
        assert!(
            at("time in kenya")
                .secondary
                .starts_with("Kenya (Africa/Nairobi")
        );

        // Multi-offset country: one row per offset, west to east.
        let us = at("time in usa");
        assert_eq!(us.primary, "United States");
        assert!(us.zones.len() >= 5, "{:?}", us.zones);
        assert_eq!(us.zones.last().unwrap().place, "New York");
        assert!(us.copy_value.lines().count() == us.zones.len());
        let br = at("time in brazil");
        assert!(br.zones.iter().any(|z| z.place == "Sao Paulo"));
        assert!(!at("time in russia").zones.is_empty());

        // Nicknames, abbreviations and fixed offsets.
        assert!(
            at("time in big apple")
                .secondary
                .contains("America/New_York")
        );
        assert!(at("time in aest").secondary.contains("Australia/Sydney"));
        assert!(at("time in wib").secondary.contains("Asia/Jakarta"));
        assert!(
            at("time in são paulo")
                .secondary
                .contains("America/Sao_Paulo")
        );
        assert!(at("time in utc+5:30").primary.starts_with("9:30 AM"));
        assert!(calendar::evaluate_at("time in atlantis", &now).is_none());
    }

    #[test]
    fn clock_arithmetic_uses_the_wider_place_lookup() {
        let now = fixed_now();
        let at = |q: &str| calendar::evaluate_at(q, &now);
        // A multi-zone country shows the result on each of its clocks.
        let us = at("now in us + 10 hrs").expect("us");
        assert_eq!(us.primary, "United States");
        assert!(us.zones.len() >= 5);
        assert!(
            us.secondary.starts_with("10h later · from now · "),
            "{}",
            us.secondary
        );
        // Fri Nov 27 04:00 UTC + 10h = 14:00 UTC = 9:00 AM in New York, weekday named.
        let ny = us.zones.iter().find(|z| z.place == "New York").unwrap();
        assert_eq!(ny.time, "9:00 AM");
        assert!(ny.detail.starts_with("Fri · "), "{}", ny.detail);
        let shown_in = at("now + 10 hrs in usa").expect("shown in usa");
        assert_eq!(shown_in.zones, us.zones);
        // A clock time in a country starts from its main city: 9am in New York + 3h = noon.
        let nine = at("9am in usa + 3h").expect("9am in usa");
        let ny = nine.zones.iter().find(|z| z.place == "New York").unwrap();
        assert_eq!(ny.time, "12:00 PM");
        assert!(
            nine.secondary.contains("from 9:00 AM today in New York"),
            "{}",
            nine.secondary
        );
        assert!(at("now + 2h in nairobi").is_some_and(|c| c.secondary.contains("Nairobi")));
        // Day words stay day words, not zone names (Indian/Christmas).
        assert!(at("christmas + 3h").is_none_or(|c| !c.secondary.contains("Christmas")));
    }

    #[test]
    fn calendar_handles_fortnights_and_natural_from_expressions() {
        let now = fixed_now(); // Fri Nov 27, 2026
        let on_nov_28 = date(2026, 11, 28)
            .at(9, 0, 0, 0)
            .in_tz("Australia/Adelaide")
            .unwrap();
        let on_nov_29 = date(2026, 11, 29)
            .at(9, 0, 0, 0)
            .in_tz("Australia/Adelaide")
            .unwrap();

        let next_fn = calendar::evaluate_at("next fortnight", &now).unwrap();
        assert_eq!(next_fn.badge, "FORTNIGHT");
        assert_eq!(next_fn.primary, "Nov 30, 2026 – Dec 13, 2026");
        assert_eq!(next_fn.alt_copy_value.as_deref(), Some("2026-11-30"));
        let fn_cal = next_fn.calendar.as_ref().unwrap();
        assert_eq!(fn_cal.year, 2026);
        assert_eq!(fn_cal.month, 12);
        assert_eq!(fn_cal.highlight_start, Some(1));
        assert_eq!(fn_cal.highlight_end, Some(13));

        let this_fn = calendar::evaluate_at("this fortnight", &now).unwrap();
        assert_eq!(this_fn.primary, "Nov 23, 2026 – Dec 6, 2026");

        let last_fn = calendar::evaluate_at("last fortnight", &now).unwrap();
        assert_eq!(last_fn.primary, "Nov 9, 2026 – Nov 22, 2026");

        for q in ["fortnight", "in a fortnight", "a fortnight from now"] {
            assert_eq!(
                calendar::evaluate_at(q, &now)
                    .unwrap()
                    .alt_copy_value
                    .as_deref(),
                Some("2026-12-11"),
                "query '{q}'"
            );
        }
        assert_eq!(
            calendar::evaluate_at("a fortnight ago", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-11-13")
        );
        assert_eq!(
            calendar::evaluate_at("in 2 fortnights", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-25")
        );
        assert_eq!(
            calendar::evaluate_at("fortnights until dec 25", &now)
                .unwrap()
                .primary,
            "2 fortnights"
        );
        assert_eq!(
            calendar::evaluate_at("in a week", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-04")
        );
        assert_eq!(
            calendar::evaluate_at("a month ago", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-10-27")
        );
        assert!(
            calendar::evaluate_at("in an hour", &now)
                .unwrap()
                .primary
                .starts_with("3:30 PM")
        );

        let nov28_plus = calendar::evaluate_at("28 days from next nov 28", &now).unwrap();
        assert_eq!(nov28_plus.primary, "Saturday, December 26, 2026");
        assert_eq!(nov28_plus.alt_copy_value.as_deref(), Some("2026-12-26"));

        let same_day_roll = calendar::evaluate_at("28 days from next nov 28", &on_nov_28).unwrap();
        assert_eq!(same_day_roll.alt_copy_value.as_deref(), Some("2027-12-26"));

        let past_day_roll = calendar::evaluate_at("28 days from next nov 28", &on_nov_29).unwrap();
        assert_eq!(past_day_roll.alt_copy_value.as_deref(), Some("2027-12-26"));

        assert_eq!(
            calendar::evaluate_at("next nov 28", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-11-28")
        );
        assert_eq!(
            calendar::evaluate_at("last nov 28", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2025-11-28")
        );
        assert_eq!(
            calendar::evaluate_at("next feb 29", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2028-02-29")
        );

        assert_eq!(
            calendar::evaluate_at("2 weeks after dec 1", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-15")
        );
        assert_eq!(
            calendar::evaluate_at("10 days before dec 25", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-15")
        );
        assert_eq!(
            calendar::evaluate_at("2 fortnights from nov 28", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-26")
        );
        assert_eq!(
            calendar::evaluate_at("10 business days from next monday", &now)
                .unwrap()
                .alt_copy_value
                .as_deref(),
            Some("2026-12-14")
        );
        assert_eq!(
            calendar::evaluate_at("next january", &now).unwrap().primary,
            "January 2027"
        );
        assert_eq!(
            calendar::evaluate_at("last december", &now)
                .unwrap()
                .primary,
            "December 2025"
        );
    }

    #[test]
    fn combined_evaluator_prioritizes_dates_without_breaking_math() {
        let now = fixed_now();
        let iso = evaluate_answer_at("2026-12-25", &now).unwrap();
        assert_eq!(iso.kind, AnswerKind::Date);
        assert_eq!(iso.primary, "Friday, December 25, 2026");

        let math_sub = evaluate_answer_at("2026 - 12", &now).unwrap();
        assert_eq!(math_sub.kind, AnswerKind::Math);
        assert_eq!(math_sub.copy_value, "2014");
    }

    #[test]
    fn app_filter_ranks_safari_first() {
        let catalog = AppCatalog::from_items(apps::seeded_query_apps(&[]), 0.0);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let matches = catalog.filter(&mut matcher, "saf");
        assert!(!matches.is_empty());
        assert_eq!(catalog.items[matches[0]].title, "Safari");
    }

    #[test]
    fn discover_in_scans_custom_dirs_and_ignores_missing() {
        let unique = format!(
            "launch-discover-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let root = std::env::temp_dir().join(unique);
        let app_dir = root.join("MyTool.app");
        std::fs::create_dir_all(&app_dir).expect("create dummy app bundle");
        let missing = root.join("does-not-exist");

        // `.app` bundles (`discover_in` on macOS; Linux reads `.desktop` entries instead).
        let catalog = AppCatalog::discover_bundles_in(&[root.clone(), missing.clone()]);
        assert_eq!(catalog.items.len(), 1);
        assert_eq!(catalog.items[0].title, "MyTool");

        let empty_catalog = AppCatalog::discover_in(&[missing]);
        assert!(
            empty_catalog.items.is_empty(),
            "discover_in must not fall back to sample_apps()"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snippets_rank_below_commands_and_quicklinks() {
        use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem, SearchSensitivity};
        use std::collections::HashMap;

        let make = |id: &str, kind: ItemKind, title: &str, kw: &[&str]| SearchItem {
            id: ItemId(id.to_owned()),
            kind,
            title: title.to_owned(),
            subtitle: String::new(),
            icon: IconRef::Symbol("S"),
            keywords: kw.iter().map(|k| (*k).to_owned()).collect(),
            actions: vec![Action::RunSnippet(id.to_owned())],
        };
        let items = vec![
            make("snippet:1", ItemKind::Snippet, "Clipboard", &["clip"]),
            make("builtin:clip", ItemKind::Builtin, "Clipboard History", &[]),
        ];
        let rank = |q: &str| {
            let mut matcher = Matcher::new(Config::DEFAULT);
            apps::filter_items_with_options(
                &mut matcher,
                &items,
                q,
                SearchSensitivity::Medium,
                &HashMap::new(),
            )
            .into_iter()
            .map(|i| items[i].id.0.as_str())
            .collect::<Vec<_>>()
        };
        // The snippet's title is the closer match, but the command comes first.
        assert_eq!(rank("clipboard"), ["builtin:clip", "snippet:1"]);
        // Typing the snippet's exact keyword still puts it on top.
        assert_eq!(rank("clip")[0], "snippet:1");

        // A quicklink with the same name and keyword as a snippet comes first.
        let items = vec![
            make("snippet:2", ItemKind::Snippet, "GitHub", &["gh"]),
            make("quicklink:gh", ItemKind::QuickLink, "GitHub", &["gh"]),
        ];
        for q in ["github", "gh"] {
            let mut matcher = Matcher::new(Config::DEFAULT);
            let ranked = apps::filter_items_with_options(
                &mut matcher,
                &items,
                q,
                SearchSensitivity::Medium,
                &HashMap::new(),
            );
            assert_eq!(items[ranked[0]].id.0, "quicklink:gh", "query {q}");
        }
    }

    #[test]
    fn filter_items_with_options_ranks_exact_alias_first_and_respects_sensitivity() {
        use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem, SearchSensitivity};
        use std::collections::HashMap;
        use std::path::PathBuf;

        let make_item = |id: &str, title: &str| SearchItem {
            id: ItemId(id.to_owned()),
            kind: ItemKind::App,
            title: title.to_owned(),
            subtitle: "/Applications".to_owned(),
            icon: IconRef::Symbol("A"),
            keywords: Vec::new(),
            actions: vec![Action::OpenPath(PathBuf::from("/Applications/Test.app"))],
        };

        let items = vec![
            make_item("app:safari", "Safari"),
            make_item("app:notes", "Notes"),
            make_item("app:monitor", "Activity Monitor"),
        ];

        let mut aliases = HashMap::new();
        aliases.insert("app:notes".to_owned(), "saf".to_owned());

        let mut matcher = Matcher::new(Config::DEFAULT);
        let ranked = apps::filter_items_with_options(
            &mut matcher,
            &items,
            "saf",
            SearchSensitivity::Medium,
            &aliases,
        );
        assert!(ranked.len() >= 2);
        assert_eq!(items[ranked[0]].id.0, "app:notes");
        assert_eq!(items[ranked[1]].id.0, "app:safari");

        // Weak dispersed fuzzy match ("avtr" in "Activity Monitor") allowed on Low, rejected on High
        let low = apps::filter_items_with_options(
            &mut matcher,
            &items,
            "avtr",
            SearchSensitivity::Low,
            &HashMap::new(),
        );
        assert!(
            low.iter().any(|&i| items[i].id.0 == "app:monitor"),
            "expected weak fuzzy match to pass on Low sensitivity"
        );
        let high = apps::filter_items_with_options(
            &mut matcher,
            &items,
            "avtr",
            SearchSensitivity::High,
            &HashMap::new(),
        );
        assert!(
            !high.iter().any(|&i| items[i].id.0 == "app:monitor"),
            "expected weak fuzzy match to be filtered on High sensitivity"
        );
    }

    #[test]
    fn calendar_respects_sunday_week_start() {
        use launch_core::{TimeFormat, WeekStart};

        let now = fixed_now(); // Fri Nov 27, 2026
        let opts = CalendarOptions {
            week_start: WeekStart::Sunday,
            time_format: TimeFormat::H24,
        };

        let this_week = calendar::evaluate_at_with("this week", &now, opts).unwrap();
        assert_eq!(this_week.primary, "Nov 22, 2026 – Nov 28, 2026");
        assert!(this_week.secondary.contains("(Sun–Sat)"));
        assert_eq!(
            this_week.calendar.as_ref().unwrap().week_start,
            WeekStart::Sunday
        );

        let next_week = calendar::evaluate_at_with("next week", &now, opts).unwrap();
        assert_eq!(next_week.primary, "Nov 29, 2026 – Dec 5, 2026");
        assert_eq!(next_week.alt_copy_value.as_deref(), Some("2026-11-29"));

        let last_week = calendar::evaluate_at_with("last week", &now, opts).unwrap();
        assert_eq!(last_week.primary, "Nov 15, 2026 – Nov 21, 2026");
        assert!(last_week.secondary.contains("(Sun–Sat)"));

        // Weekend must always remain Saturday & Sunday
        let weekend = calendar::evaluate_at_with("this weekend", &now, opts).unwrap();
        assert_eq!(weekend.primary, "Nov 28, 2026 – Nov 29, 2026");

        let cal = calendar::evaluate_at_with("calendar", &now, opts).unwrap();
        let grid = cal.calendar.as_ref().unwrap();
        assert_eq!(grid.first_weekday_mon0, 6); // Nov 1, 2026 is Sunday
        assert_eq!(grid.week_start, WeekStart::Sunday);
        assert_eq!(grid.first_weekday_col0(), 0);
        assert_eq!(grid.week_numbers.len(), 5);

        let sow = calendar::evaluate_at_with("start of week", &now, opts).unwrap();
        assert_eq!(sow.alt_copy_value.as_deref(), Some("2026-11-22"));
        let eow = calendar::evaluate_at_with("end of week", &now, opts).unwrap();
        assert_eq!(eow.alt_copy_value.as_deref(), Some("2026-11-28"));
    }

    #[test]
    fn calendar_respects_24h_and_12h_time_format() {
        use launch_core::{TimeFormat, WeekStart};

        let now = fixed_now(); // Fri Nov 27, 2026 14:30 Australia/Adelaide (UTC+10:30)
        let opts_24 = CalendarOptions {
            week_start: WeekStart::Monday,
            time_format: TimeFormat::H24,
        };
        let opts_12 = CalendarOptions {
            week_start: WeekStart::Monday,
            time_format: TimeFormat::H12,
        };

        let now_24 = evaluate_answer_at_with("now", &now, opts_24).unwrap();
        assert!(now_24.primary.starts_with("14:30"));
        let now_12 = evaluate_answer_at_with("now", &now, opts_12).unwrap();
        assert!(now_12.primary.starts_with("2:30 PM"));

        let tokyo_24 = evaluate_answer_at_with("time in tokyo", &now, opts_24).unwrap();
        assert!(tokyo_24.primary.starts_with("13:00"));
        let tokyo_12 = evaluate_answer_at_with("time in tokyo", &now, opts_12).unwrap();
        assert!(tokyo_12.primary.starts_with("1:00 PM"));

        let offset_24 = evaluate_answer_at_with("in 2h 30m", &now, opts_24).unwrap();
        assert!(offset_24.primary.starts_with("17:00"));
        let offset_12 = evaluate_answer_at_with("in 2h 30m", &now, opts_12).unwrap();
        assert!(offset_12.primary.starts_with("5:00 PM"));

        let epoch_24 = evaluate_answer_at_with("epoch 1700000000", &now, opts_24).unwrap();
        assert!(epoch_24.primary.contains("08:43"));
        assert!(!epoch_24.primary.contains("AM"));
        let epoch_12 = evaluate_answer_at_with("epoch 1700000000", &now, opts_12).unwrap();
        assert!(epoch_12.primary.contains("8:43 AM"));
    }

    #[test]
    fn parse_duration_minutes_accepts_natural_and_compact_forms() {
        assert_eq!(parse_duration_minutes("45m"), Some(45));
        assert_eq!(parse_duration_minutes("45 min"), Some(45));
        assert_eq!(parse_duration_minutes("45 mins"), Some(45));
        assert_eq!(parse_duration_minutes("45 minutes"), Some(45));
        assert_eq!(parse_duration_minutes("90m"), Some(90));
        assert_eq!(parse_duration_minutes("1h"), Some(60));
        assert_eq!(parse_duration_minutes("1 hr"), Some(60));
        assert_eq!(parse_duration_minutes("1 hour"), Some(60));
        assert_eq!(parse_duration_minutes("2h 30m"), Some(150));
        assert_eq!(parse_duration_minutes("2h30m"), Some(150));
        assert_eq!(parse_duration_minutes("1 hour 15 minutes"), Some(75));
        assert_eq!(parse_duration_minutes("1 hour and 15 minutes"), Some(75));
        assert_eq!(parse_duration_minutes("1h 30 min"), Some(90));
        assert_eq!(parse_duration_minutes("1 hour 30m"), Some(90));
        assert_eq!(parse_duration_minutes("an hour"), Some(60));
        assert_eq!(parse_duration_minutes("a minute"), Some(1));
        assert_eq!(parse_duration_minutes("half an hour"), Some(30));
        assert_eq!(parse_duration_minutes("half hour"), Some(30));
        assert_eq!(parse_duration_minutes("1.5h"), Some(90));
        assert_eq!(parse_duration_minutes("1.5 hours"), Some(90));
        assert_eq!(parse_duration_minutes("0.5h"), Some(30));
        assert_eq!(parse_duration_minutes("  2H   30M  "), Some(150));
        assert_eq!(parse_duration_minutes("10080m"), Some(10_080));
        assert_eq!(parse_duration_minutes("7 days"), Some(10_080));
    }

    #[test]
    fn parse_duration_minutes_rejects_invalid_and_out_of_range() {
        for invalid in [
            "", "   ", "0m", "0 hours", "0.0h", "-5m", "+5m", "45", "1.5", "safari", "10081m",
            "999999m", "8 days", "5pm",
        ] {
            assert_eq!(
                parse_duration_minutes(invalid),
                None,
                "expected None for '{invalid}'"
            );
        }
    }

    #[test]
    fn parse_until_time_resolves_clock_times_and_date_prefixes() {
        let now = fixed_now(); // Fri Nov 27, 2026 14:30 Australia/Adelaide
        let evening = date(2026, 11, 27)
            .at(18, 0, 0, 0)
            .in_tz("Australia/Adelaide")
            .unwrap();

        let five_pm_today = parse_until_time("5pm", &now).unwrap();
        assert_eq!(five_pm_today.date(), date(2026, 11, 27));
        assert_eq!((five_pm_today.hour(), five_pm_today.minute()), (17, 0));

        let five_pm_tomorrow = parse_until_time("5pm", &evening).unwrap();
        assert_eq!(five_pm_tomorrow.date(), date(2026, 11, 28));
        assert_eq!(
            (five_pm_tomorrow.hour(), five_pm_tomorrow.minute()),
            (17, 0)
        );

        let at_five_thirty = parse_until_time("at 5:30 pm", &now).unwrap();
        assert_eq!(at_five_thirty.date(), date(2026, 11, 27));
        assert_eq!((at_five_thirty.hour(), at_five_thirty.minute()), (17, 30));

        let five_thirty = parse_until_time("5:30 pm", &now).unwrap();
        assert_eq!(five_thirty.date(), date(2026, 11, 27));
        assert_eq!((five_thirty.hour(), five_thirty.minute()), (17, 30));

        let h24 = parse_until_time("17:45", &now).unwrap();
        assert_eq!(h24.date(), date(2026, 11, 27));
        assert_eq!((h24.hour(), h24.minute()), (17, 45));

        let morning_rolls = parse_until_time("09:30", &now).unwrap();
        assert_eq!(morning_rolls.date(), date(2026, 11, 28));
        assert_eq!((morning_rolls.hour(), morning_rolls.minute()), (9, 30));

        let single_digit_24h = parse_until_time("9:05", &now).unwrap();
        assert_eq!(single_digit_24h.date(), date(2026, 11, 28));
        assert_eq!((single_digit_24h.hour(), single_digit_24h.minute()), (9, 5));

        let noon = parse_until_time("noon", &now).unwrap();
        assert_eq!(noon.date(), date(2026, 11, 28));
        assert_eq!((noon.hour(), noon.minute()), (12, 0));

        let midnight = parse_until_time("midnight", &now).unwrap();
        assert_eq!(midnight.date(), date(2026, 11, 28));
        assert_eq!((midnight.hour(), midnight.minute()), (0, 0));

        let twelve_am = parse_until_time("12am", &now).unwrap();
        assert_eq!(twelve_am.date(), date(2026, 11, 28));
        assert_eq!((twelve_am.hour(), twelve_am.minute()), (0, 0));

        let twelve_pm = parse_until_time("12pm", &now).unwrap();
        assert_eq!(twelve_pm.date(), date(2026, 11, 28));
        assert_eq!((twelve_pm.hour(), twelve_pm.minute()), (12, 0));

        let tmr_9am = parse_until_time("tomorrow 9am", &now).unwrap();
        assert_eq!(tmr_9am.date(), date(2026, 11, 28));
        assert_eq!((tmr_9am.hour(), tmr_9am.minute()), (9, 0));

        let tmr_at_5pm = parse_until_time("tomorrow at 5pm", &now).unwrap();
        assert_eq!(tmr_at_5pm.date(), date(2026, 11, 28));
        assert_eq!((tmr_at_5pm.hour(), tmr_at_5pm.minute()), (17, 0));

        let fri_6pm = parse_until_time("friday 6pm", &now).unwrap();
        assert_eq!(fri_6pm.date(), date(2026, 12, 4));
        assert_eq!((fri_6pm.hour(), fri_6pm.minute()), (18, 0));

        let iso = parse_until_time("2026-12-02 09:00", &now).unwrap();
        assert_eq!(iso.date(), date(2026, 12, 2));
        assert_eq!((iso.hour(), iso.minute()), (9, 0));

        // Works with non-IANA fixed-offset time zones too.
        let fixed_tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(5));
        let fixed_now_dt = date(2026, 11, 27)
            .at(10, 0, 0, 0)
            .to_zoned_datetime(fixed_tz)
            .unwrap();
        let fixed_res = parse_until_time("5pm", &fixed_now_dt).unwrap();
        assert_eq!(fixed_res.date(), date(2026, 11, 27));
        assert_eq!((fixed_res.hour(), fixed_res.minute()), (17, 0));
        assert_eq!(fixed_res.offset(), fixed_now_dt.offset());
    }

    #[test]
    fn parse_until_time_rejects_past_explicit_dates_and_invalid_strings() {
        let now = fixed_now(); // Fri Nov 27, 2026 14:30 Australia/Adelaide

        for invalid in [
            "",
            "   ",
            "yesterday 5pm",
            "today 1pm",
            "today 14:30",
            "2026-11-26 23:00",
            "25:00",
            "24:00",
            "13pm",
            "0am",
            "5:99pm",
            "5:5pm",
            "9:5",
            "5",
            "tomorrow",
            "safari",
        ] {
            assert_eq!(
                parse_until_time(invalid, &now),
                None,
                "expected None for '{invalid}'"
            );
        }
    }
}
