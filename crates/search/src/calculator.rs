use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use launch_core::{AnswerCard, AnswerKind};

use crate::currency;

/// Wall-clock limit per calculation, so a runaway sum never holds up typing.
pub(crate) const EVAL_BUDGET: Duration = Duration::from_millis(5);
/// What `evaluate` allows. Tests get longer: a busy machine can pause a thread past 5 ms, which
/// would drop an answer they expect.
const DEFAULT_BUDGET: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_secs(5)
} else {
    EVAL_BUDGET
};
const MAX_OUTPUT_LEN: usize = 120;

struct DeadlineInterrupt {
    deadline: Instant,
}

impl fend_core::Interrupt for DeadlineInterrupt {
    fn should_interrupt(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

pub fn evaluate(query: &str) -> Option<AnswerCard> {
    evaluate_with(query, currency::snapshot())
}

/// Evaluates with explicit currency state (`None` = currency conversion off).
pub(crate) fn evaluate_with(query: &str, fx: Option<currency::Snapshot>) -> Option<AnswerCard> {
    evaluate_within(query, fx, DEFAULT_BUDGET)
}

pub(crate) fn evaluate_within(
    query: &str,
    fx: Option<currency::Snapshot>,
    budget: Duration,
) -> Option<AnswerCard> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalized = normalize_expression(trimmed);
    // `log 3/2` → `log(3/2)`: a maths function written without brackets is a sum always.
    let normalized = match bracket_bare_functions(&normalized) {
        Some(bracketed) => bracketed,
        None if should_evaluate(trimmed, &normalized) => normalized,
        None => return None,
    };

    let mut ctx = fend_core::Context::new();
    ctx.set_decimal_separator_style(fend_core::DecimalSeparatorStyle::Dot);
    let used_currency = Arc::new(AtomicBool::new(false));
    let used_extra = Arc::new(AtomicBool::new(false));
    let fx_off = fx.is_none();
    let (ecb_date, extra_date, fx_offline) = match fx {
        Some(fx) => {
            let ecb_date = fx.rates.as_ref().map(|r| r.date());
            let extra_date = fx.extra.as_ref().map(|r| r.date());
            ctx.set_exchange_rate_handler_v2(currency::Handler {
                rates: fx.rates,
                extra: fx.extra,
                used: Arc::clone(&used_currency),
                used_extra: Arc::clone(&used_extra),
            });
            (ecb_date, extra_date, fx.offline)
        }
        None => (None, None, false),
    };
    let interrupt = DeadlineInterrupt {
        deadline: Instant::now() + budget,
    };

    let result = match fend_core::evaluate_with_interrupt(&normalized, &mut ctx, &interrupt) {
        Ok(result) => result,
        Err(_) if fx_off => return currency_off_card(trimmed, &normalized, budget),
        Err(_) => return None,
    };
    if result.output_is_empty() {
        return None;
    }

    let raw = result.get_main_result().trim();
    if raw.is_empty()
        || raw.len() > MAX_OUTPUT_LEN
        || raw.contains('\n')
        || raw.contains(|c: char| c.is_control())
        || raw.eq_ignore_ascii_case(trimmed)
        || raw.eq_ignore_ascii_case(&normalized)
    {
        return None;
    }

    if used_currency.load(Ordering::Relaxed) {
        let source = if used_extra.load(Ordering::Relaxed) {
            RateSource::ExchangeRateApi(extra_date?)
        } else {
            RateSource::Ecb(ecb_date?)
        };
        return currency_card(trimmed, raw, source, fx_offline);
    }

    let kind = classify_kind(&normalized);
    let badge = match kind {
        AnswerKind::Base => "BASE",
        AnswerKind::Unit => "UNIT",
        _ => "MATH",
    };

    let copy_value = raw
        .strip_prefix("approx. ")
        .unwrap_or(raw)
        .trim()
        .to_owned();
    let alt_copy_value = if copy_value != raw {
        Some(raw.to_owned())
    } else {
        None
    };

    let secondary = match kind {
        AnswerKind::Base => "Base conversion · Enter copies result".to_owned(),
        AnswerKind::Unit => "Unit conversion · Enter copies value".to_owned(),
        _ => "Calculator · Enter copies result".to_owned(),
    };

    Some(AnswerCard {
        kind,
        badge,
        input_echo: trimmed.to_owned(),
        primary: raw.to_owned(),
        secondary,
        copy_value,
        alt_copy_value,
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

/// When a query fails while currency conversion is off, checks whether it asked for an
/// exchange rate (`100 usd to eur`) and if so says how to turn conversion on.
fn currency_off_card(input: &str, normalized: &str, budget: Duration) -> Option<AnswerCard> {
    let mut ctx = fend_core::Context::new();
    ctx.set_decimal_separator_style(fend_core::DecimalSeparatorStyle::Dot);
    let used = Arc::new(AtomicBool::new(false));
    ctx.set_exchange_rate_handler_v2(currency::Probe {
        used: Arc::clone(&used),
    });
    let interrupt = DeadlineInterrupt {
        deadline: Instant::now() + budget,
    };
    let _ = fend_core::evaluate_with_interrupt(normalized, &mut ctx, &interrupt);
    used.load(Ordering::Relaxed).then(|| AnswerCard {
        kind: AnswerKind::CurrencyOff,
        badge: "FX",
        input_echo: input.to_owned(),
        primary: "Currency conversion is off".to_owned(),
        secondary: "Turn it on in Settings → Advanced · Enter opens Settings".to_owned(),
        copy_value: String::new(),
        alt_copy_value: None,
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

/// Where a conversion's rates came from, and the day they were published.
enum RateSource {
    Ecb(jiff::civil::Date),
    /// At least one currency ECB doesn't publish; ExchangeRate-API's terms ask for credit.
    ExchangeRateApi(jiff::civil::Date),
}

fn currency_card(input: &str, raw: &str, source: RateSource, offline: bool) -> Option<AnswerCard> {
    let primary = currency::tidy_amount(raw).unwrap_or_else(|| raw.to_owned());
    let copy_value = primary
        .split_once(' ')
        .map_or(primary.as_str(), |(n, _)| n)
        .to_owned();
    let (name, date) = match source {
        RateSource::Ecb(date) => ("ECB rates", date),
        RateSource::ExchangeRateApi(date) => ("Rates by ExchangeRate-API", date),
    };
    let day = date.strftime("%-d %b %Y");
    let source = if offline {
        format!("{name} · {day} (last saved, offline)")
    } else {
        format!("{name} · {day}")
    };
    Some(AnswerCard {
        kind: AnswerKind::Unit,
        badge: "FX",
        input_echo: input.to_owned(),
        alt_copy_value: Some(primary.clone()),
        primary,
        // The ExchangeRate-API credit is long; the footer already says Enter copies.
        secondary: if name == "ECB rates" {
            format!("{source} · Enter copies value")
        } else {
            source
        },
        copy_value,
        definition: None,
        zones: Vec::new(),
        calendar: None,
    })
}

fn normalize_expression(input: &str) -> String {
    let replaced: String = input
        .chars()
        .map(|ch| match ch {
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            _ => ch,
        })
        .collect();
    let replaced = replaced.replace('π', "pi").replace('τ', "tau");
    let replaced = currency::rewrite_amounts(&replaced);

    let lower = replaced.to_ascii_lowercase();
    if let Some(idx) = lower.find("% off ") {
        let pct = replaced[..idx].trim();
        let base = replaced[idx + 6..].trim();
        if !pct.is_empty() && !base.is_empty() {
            return format!("({base}) - ({pct}% of ({base}))");
        }
    }
    if let Some(idx) = lower.find("% tip on ") {
        let pct = replaced[..idx].trim();
        let base = replaced[idx + 9..].trim();
        if !pct.is_empty() && !base.is_empty() {
            return format!("({pct}% of ({base}))");
        }
    }

    if let Some(expanded) = expand_trailing_percent_op(&replaced) {
        return expanded;
    }

    replaced.trim().to_owned()
}

fn expand_trailing_percent_op(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    let without_pct = trimmed.strip_suffix('%')?.trim_end();
    let pct_start = without_pct
        .char_indices()
        .rfind(|&(_, c)| !c.is_ascii_digit() && c != '.')
        .map_or(0, |(idx, c)| idx + c.len_utf8());
    let pct = &without_pct[pct_start..];
    if pct.is_empty() || !is_plain_number(pct) {
        return None;
    }

    let before_num = without_pct[..pct_start].trim_end();
    let op = before_num.chars().next_back()?;
    if op != '+' && op != '-' {
        return None;
    }

    let lhs = before_num[..before_num.len() - op.len_utf8()].trim();
    if lhs.is_empty()
        || lhs.ends_with('%')
        || lhs.ends_with(['+', '-', '*', '/', '^', '('])
        || !balanced_parens(lhs)
    {
        return None;
    }

    Some(format!("({lhs}) {op} ({pct}% of ({lhs}))"))
}

fn balanced_parens(s: &str) -> bool {
    let mut depth: i32 = 0;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn should_evaluate(original: &str, normalized: &str) -> bool {
    if original.is_empty() || normalized.is_empty() {
        return false;
    }

    // Reject plain integers or plain decimals (likely queries or port/year lookups).
    if is_plain_number(original) {
        return false;
    }

    let lower = normalized.to_ascii_lowercase();

    // Single bare alphabetic word: allow only mathematical constants.
    if original.chars().all(|c| c.is_ascii_alphabetic()) {
        return matches!(lower.as_str(), "pi" | "tau" | "phi");
    }

    // Reject code/version tokens like `2fa`, `v2`, `h264`, `mp3`, `gpt4`, `i18n`, `utf8`
    // unless they start with an explicit radix literal (`0x`, `0b`, `0o`).
    if is_alnum_code_token(original, &lower) {
        return false;
    }

    // Require a clear mathematical operator, conversion keyword, radix prefix, or constant.
    let has_math_op = normalized
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '^' | '%' | '(' | ')' | '!' | '√'));
    if has_math_op {
        // Avoid interpreting hyphenated words like `e-commerce` as `e - commerce`.
        if normalized.contains('-')
            && !normalized
                .chars()
                .any(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | '/' | '^' | '('))
        {
            return false;
        }
        return true;
    }

    let has_conversion = lower.contains(" in ") || lower.contains(" to ") || lower.contains(" as ");
    if has_conversion {
        return true;
    }

    lower.starts_with("0x")
        || lower.starts_with("0b")
        || lower.starts_with("0o")
        || matches!(lower.as_str(), "pi" | "tau" | "phi")
}

/// Brackets maths functions written without them, the way they're written by hand: the
/// argument runs to the next `+`/`-` (or closing bracket, comma or `to`/`in`/`as`), so
/// `log 3/2` → `log(3/2)`, `sin 2pi/3` → `sin(2pi/3)`, `log 2 + 1` → `log(2) + 1` and
/// `sqrt 2 * log 100` → `sqrt(2 * log(100))`. Names are lowercased (`Log 2`, from
/// autocorrect), and only arguments starting with a number or constant count, so `log in`
/// and `round robin` stay searches. `None` when there was nothing to bracket.
fn bracket_bare_functions(expr: &str) -> Option<String> {
    let mut out: Vec<char> = expr.chars().collect();
    let mut changed = false;
    let mut i = 0;
    while i < out.len() {
        let starts_word = out[i].is_ascii_alphabetic()
            && (i == 0 || !(out[i - 1].is_ascii_alphanumeric() || out[i - 1] == '_'));
        if !starts_word {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < out.len() && out[end].is_ascii_alphanumeric() {
            end += 1;
        }
        let name: String = out[i..end].iter().collect::<String>().to_ascii_lowercase();
        let mut arg = end;
        while arg < out.len() && out[arg] == ' ' {
            arg += 1;
        }
        if !BARE_FUNCTIONS.contains(&name.as_str()) || arg == end || !starts_argument(&out[arg..]) {
            i = end;
            continue;
        }
        let close = argument_end(&out, arg);
        let mut replaced: Vec<char> = name.chars().collect();
        replaced.push('(');
        replaced.extend(
            out[arg..close]
                .iter()
                .copied()
                .collect::<String>()
                .trim_end()
                .chars(),
        );
        replaced.push(')');
        let next = i + name.len() + 1;
        out.splice(i..close, replaced);
        // Carry on inside the argument, so a function in it gets its own brackets.
        i = next;
        changed = true;
    }
    changed.then(|| out.into_iter().collect())
}

const BARE_FUNCTIONS: &[&str] = &[
    "log", "ln", "log2", "log10", "sqrt", "cbrt", "sin", "cos", "tan", "asin", "acos", "atan",
    "sinh", "cosh", "tanh", "exp", "abs", "floor", "ceil", "round",
];
const CONSTANTS: &[&str] = &["pi", "e", "tau", "phi"];

/// A number (`2`, `.5`, `-1`) or a constant (`pi`, `e`) followed by something that isn't a
/// letter, or another bare function (`sqrt log 100`).
fn starts_argument(rest: &[char]) -> bool {
    let rest = match rest.first() {
        Some('-' | '+') => &rest[1..],
        _ => rest,
    };
    match rest.first() {
        Some(c) if c.is_ascii_digit() || *c == '.' => true,
        Some(c) if c.is_ascii_alphabetic() => {
            let word: String = rest
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            let word = word.to_ascii_lowercase();
            let after = rest[word.len()..].iter().find(|c| **c != ' ');
            CONSTANTS.contains(&word.as_str()) && !after.is_some_and(|c| c.is_ascii_alphabetic())
                || BARE_FUNCTIONS.contains(&word.as_str())
                    && starts_argument_after(&rest[word.len()..])
        }
        _ => false,
    }
}

fn starts_argument_after(rest: &[char]) -> bool {
    let skipped = rest.iter().take_while(|c| **c == ' ').count();
    skipped > 0 && starts_argument(&rest[skipped..])
}

/// Where a bare function's argument starting at `from` ends: the first top-level `+`/`-`
/// that isn't a sign, `,`, unmatched `)`, or ` to `/` in `/` as `/` into `.
fn argument_end(chars: &[char], from: usize) -> usize {
    let mut depth = 0_i32;
    let mut after_operand = false;
    let mut i = from;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return i,
            ')' => depth -= 1,
            ',' if depth == 0 => return i,
            '+' | '-' if depth == 0 && after_operand => {
                // `2e-3` is one number.
                let exponent =
                    i >= 2 && matches!(chars[i - 1], 'e' | 'E') && chars[i - 2].is_ascii_digit();
                if !exponent {
                    return i;
                }
            }
            ' ' if depth == 0 => {
                let rest: String = chars[i..]
                    .iter()
                    .take(7)
                    .collect::<String>()
                    .to_ascii_lowercase();
                if [" to ", " in ", " as ", " into "]
                    .iter()
                    .any(|w| rest.starts_with(w))
                {
                    return i;
                }
            }
            _ => {}
        }
        if c != ' ' {
            after_operand = !matches!(c, '+' | '-' | '*' | '/' | '^' | '(' | '×' | '÷');
        }
        i += 1;
    }
    chars.len()
}

fn is_plain_number(s: &str) -> bool {
    let mut seen_dot = false;
    let mut seen_digit = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            seen_digit = true;
        } else if ch == '.' && !seen_dot {
            seen_dot = true;
        } else {
            return false;
        }
    }
    seen_digit
}

fn is_alnum_code_token(original: &str, lower: &str) -> bool {
    if lower.starts_with("0x") || lower.starts_with("0b") || lower.starts_with("0o") {
        return false;
    }
    let single_token = original
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !single_token {
        return false;
    }
    let has_alpha = original.chars().any(|c| c.is_ascii_alphabetic());
    let has_digit = original.chars().any(|c| c.is_ascii_digit());
    has_alpha && has_digit
}

fn classify_kind(normalized: &str) -> AnswerKind {
    let lower = normalized.to_ascii_lowercase();
    let base_marker = lower.starts_with("0x")
        || lower.starts_with("0b")
        || lower.starts_with("0o")
        || [
            " to bin",
            " in bin",
            " to binary",
            " in binary",
            " to hex",
            " in hex",
            " to oct",
            " in oct",
            " to octal",
            " to dec",
            " in dec",
            " to decimal",
            " in decimal",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
    if base_marker {
        return AnswerKind::Base;
    }

    if lower.contains(" in ") || lower.contains(" to ") || lower.contains(" as ") {
        return AnswerKind::Unit;
    }

    AnswerKind::Math
}
