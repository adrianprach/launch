//! Currency conversion for the calculator, from the European Central Bank's daily
//! reference rates.
//!
//! The rates live in one small XML file that ECB publishes once per working day at about
//! 16:00 Frankfurt time. Launch keeps the last copy it downloaded in the data folder and
//! the calculator only ever reads that saved copy, so typing never waits on the network.
//!
//! Network use is limited to [`fetch_ecb`]: a single HTTPS GET of [`ECB_DAILY_URL`]. The app
//! calls it only when the user has turned currency conversion on, has just typed a currency
//! conversion, and the saved rates are older than ECB's latest working-day publication.
//! When the download fails (offline, ECB down), the last saved rates keep working.
//!
//! ECB publishes about 30 currencies. The rest (VND, THB's neighbours, most of Africa and
//! Latin America) come from ExchangeRate-API's open endpoint, [`ER_API_URL`], through
//! [`fetch_er_api`]: one HTTPS GET of a small JSON file, only after the user typed a
//! currency ECB doesn't publish, and at most once per ExchangeRate-API update (daily). ECB's
//! rate wins for every currency it covers.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use jiff::civil::{Date, Time, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, ZonedDateTime};

/// ECB's euro foreign exchange reference rates for the latest working day.
pub const ECB_DAILY_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";

/// ExchangeRate-API's open (no key) latest rates, euro based. Its terms ask apps to credit it.
pub const ER_API_URL: &str = "https://open.er-api.com/v6/latest/EUR";

const CACHE_DIR: &str = "currency";
const CACHE_FILE: &str = "ecb-eurofxref-daily.xml";
const ER_CACHE_FILE: &str = "er-api-latest-eur.json";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// The real files are about 1.5 KB (ECB) and 6 KB (ExchangeRate-API); anything far larger is
/// not a rates file.
const MAX_BODY_BYTES: u64 = 64 * 1024;
/// ECB publishes "around 16:00 CET"; allow some slack before expecting the new file.
const PUBLISH_CUTOFF: Time = Time::constant(16, 30, 0, 0);

/// One day's rates: how many units of each currency one euro buys.
#[derive(Clone, Debug, PartialEq)]
pub struct RateTable {
    date: Date,
    per_eur: BTreeMap<String, f64>,
}

impl RateTable {
    /// Parses ECB's `eurofxref-daily.xml`. Returns `None` unless it holds a date and at
    /// least one positive, finite rate.
    pub fn parse_ecb(xml: &str) -> Option<Self> {
        let mut date = None;
        let mut per_eur = BTreeMap::new();
        for tag in xml.split('<').filter(|t| t.starts_with("Cube")) {
            if let Some(time) = attr(tag, "time") {
                date = time.parse::<Date>().ok().or(date);
            }
            let (Some(code), Some(rate)) = (attr(tag, "currency"), attr(tag, "rate")) else {
                continue;
            };
            let code = code.trim();
            let valid_code = code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase());
            if let Ok(rate) = rate.trim().parse::<f64>()
                && valid_code
                && rate.is_finite()
                && rate > 0.0
            {
                per_eur.insert(code.to_owned(), rate);
            }
        }
        if per_eur.is_empty() {
            return None;
        }
        Some(Self {
            date: date?,
            per_eur,
        })
    }

    /// The working day these rates are for.
    pub fn date(&self) -> Date {
        self.date
    }

    /// Units of `code` one euro buys (`EUR` itself is 1).
    pub fn per_eur(&self, code: &str) -> Option<f64> {
        if code.eq_ignore_ascii_case("EUR") {
            return Some(1.0);
        }
        self.per_eur.get(&code.to_ascii_uppercase()).copied()
    }

    /// The currency codes these rates cover, euro included.
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        std::iter::once("EUR").chain(self.per_eur.keys().map(String::as_str))
    }

    /// True when ECB should already have published newer rates than these at `now`.
    pub fn is_stale(&self, now: &ZonedDateTime) -> bool {
        self.date < latest_publication(now)
    }
}

/// Reads `name='value'` or `name="value"` out of one tag's text.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let idx = rest.find(name)?;
        let preceded_ok = idx == 0 || rest.as_bytes()[idx - 1].is_ascii_whitespace();
        let after = rest[idx + name.len()..].trim_start();
        rest = &rest[idx + name.len()..];
        if !preceded_ok {
            continue;
        }
        let Some(after_eq) = after.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        let quote = after_eq
            .chars()
            .next()
            .filter(|c| *c == '\'' || *c == '"')?;
        let body = &after_eq[1..];
        return body.find(quote).map(|end| &body[..end]);
    }
}

/// The working day of the newest rates ECB should have published by `now`: today after
/// about 16:30 Frankfurt time on a weekday, otherwise the previous weekday. ECB also skips
/// TARGET holidays; on those days a fetch just returns the previous day's file.
pub fn latest_publication(now: &ZonedDateTime) -> Date {
    let frankfurt =
        TimeZone::get("Europe/Berlin").unwrap_or_else(|_| TimeZone::fixed(Offset::constant(1)));
    let local = now.with_time_zone(frankfurt);
    let mut day = local.date();
    if is_weekend(day) || local.time() < PUBLISH_CUTOFF {
        day = previous_day(day);
    }
    while is_weekend(day) {
        day = previous_day(day);
    }
    day
}

fn is_weekend(day: Date) -> bool {
    matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday)
}

fn previous_day(day: Date) -> Date {
    day.yesterday().unwrap_or(day)
}

/// Where the last downloaded rates file is kept.
pub fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_DIR).join(CACHE_FILE)
}

/// Loads the saved rates, if any were downloaded before and still parse.
pub fn load_cached(data_dir: &Path) -> Option<RateTable> {
    let xml = std::fs::read_to_string(cache_path(data_dir)).ok()?;
    RateTable::parse_ecb(&xml)
}

/// Saves a downloaded rates file (written to a temporary file, then renamed into place).
pub fn save_cache(data_dir: &Path, xml: &str) -> io::Result<()> {
    launch_core::write_atomic(&cache_path(data_dir), xml.as_bytes())
}

/// Downloads ECB's daily rates file: one HTTPS GET of [`ECB_DAILY_URL`] with a short
/// timeout. Blocking, so call it off the UI thread. Returns the raw XML, already checked to
/// parse, so it can be passed to [`save_cache`] as is.
pub fn fetch_ecb() -> Result<(String, RateTable), String> {
    let xml = get_limited(ECB_DAILY_URL)?;
    let table = RateTable::parse_ecb(&xml).ok_or_else(|| "unexpected rates file".to_owned())?;
    Ok((xml, table))
}

/// Rates for the currencies ECB doesn't publish, from ExchangeRate-API (about 160 currencies,
/// updated once a day).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraRates {
    updated: Timestamp,
    next_update: Timestamp,
    per_eur: BTreeMap<String, f64>,
}

impl ExtraRates {
    /// Parses `open.er-api.com/v6/latest/EUR`. Returns `None` unless it is a successful,
    /// euro-based reply with update times and at least one positive, finite rate.
    pub fn parse_er_api(json: &str) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Reply {
            result: String,
            base_code: String,
            time_last_update_unix: i64,
            time_next_update_unix: i64,
            rates: BTreeMap<String, f64>,
        }
        let reply: Reply = serde_json::from_str(json).ok()?;
        if reply.result != "success" || reply.base_code != "EUR" {
            return None;
        }
        let per_eur: BTreeMap<String, f64> = reply
            .rates
            .into_iter()
            .filter(|(code, rate)| {
                code.len() == 3
                    && code.bytes().all(|b| b.is_ascii_uppercase())
                    && rate.is_finite()
                    && *rate > 0.0
            })
            .collect();
        if per_eur.is_empty() {
            return None;
        }
        Some(Self {
            updated: Timestamp::from_second(reply.time_last_update_unix).ok()?,
            next_update: Timestamp::from_second(reply.time_next_update_unix).ok()?,
            per_eur,
        })
    }

    /// The day (UTC) these rates were published.
    pub fn date(&self) -> Date {
        self.updated.to_zoned_datetime(TimeZone::UTC).date()
    }

    /// Units of `code` one euro buys.
    pub fn per_eur(&self, code: &str) -> Option<f64> {
        if code.eq_ignore_ascii_case("EUR") {
            return Some(1.0);
        }
        self.per_eur.get(&code.to_ascii_uppercase()).copied()
    }

    /// True once ExchangeRate-API's next update time has passed.
    pub fn is_stale(&self, now: Timestamp) -> bool {
        now >= self.next_update
    }
}

/// Where the last downloaded ExchangeRate-API file is kept.
pub fn extra_cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_DIR).join(ER_CACHE_FILE)
}

/// Loads the saved ExchangeRate-API rates, if any were downloaded before and still parse.
pub fn load_cached_extra(data_dir: &Path) -> Option<ExtraRates> {
    let json = std::fs::read_to_string(extra_cache_path(data_dir)).ok()?;
    ExtraRates::parse_er_api(&json)
}

/// Saves a downloaded ExchangeRate-API file (temporary file, then renamed into place).
pub fn save_extra_cache(data_dir: &Path, json: &str) -> io::Result<()> {
    launch_core::write_atomic(&extra_cache_path(data_dir), json.as_bytes())
}

/// Downloads ExchangeRate-API's euro rates: one HTTPS GET of [`ER_API_URL`] with a short
/// timeout. Blocking, so call it off the UI thread. Returns the raw JSON, already checked to
/// parse, so it can be passed to [`save_extra_cache`] as is.
pub fn fetch_er_api() -> Result<(String, ExtraRates), String> {
    let json = get_limited(ER_API_URL)?;
    let rates =
        ExtraRates::parse_er_api(&json).ok_or_else(|| "unexpected rates file".to_owned())?;
    Ok((json, rates))
}

/// One HTTPS GET with the shared timeout, native TLS and body size cap.
fn get_limited(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent("Launch")
        .build()
        .into();
    agent
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// The ISO 4217 codes fend understands as currencies.
pub(crate) const CURRENCY_CODES: &[&str] = &[
    "AED", "AFN", "ALL", "AMD", "ANG", "AOA", "ARS", "AUD", "AWG", "AZN", "BAM", "BBD", "BDT",
    "BGN", "BHD", "BIF", "BMD", "BND", "BOB", "BOV", "BRL", "BSD", "BTN", "BWP", "BYN", "BZD",
    "CAD", "CDF", "CHE", "CHF", "CHW", "CLF", "CLP", "CNY", "COP", "COU", "CRC", "CUC", "CUP",
    "CVE", "CZK", "DJF", "DKK", "DOP", "DZD", "EGP", "ERN", "ETB", "EUR", "FJD", "FKP", "GBP",
    "GEL", "GHS", "GIP", "GMD", "GNF", "GTQ", "GYD", "HKD", "HNL", "HRK", "HTG", "HUF", "IDR",
    "ILS", "INR", "IQD", "IRR", "ISK", "JMD", "JOD", "JPY", "KES", "KGS", "KHR", "KMF", "KPW",
    "KRW", "KWD", "KYD", "KZT", "LAK", "LBP", "LKR", "LRD", "LSL", "LYD", "MAD", "MDL", "MGA",
    "MKD", "MMK", "MNT", "MOP", "MRU", "MUR", "MVR", "MWK", "MXN", "MXV", "MYR", "MZN", "NAD",
    "NGN", "NIO", "NOK", "NPR", "NZD", "OMR", "PAB", "PEN", "PGK", "PHP", "PKR", "PLN", "PYG",
    "QAR", "RON", "RSD", "RUB", "RWF", "SAR", "SBD", "SCR", "SDG", "SEK", "SGD", "SHP", "SLE",
    "SLL", "SOS", "SRD", "SSP", "STN", "SVC", "SYP", "SZL", "THB", "TJS", "TMT", "TND", "TOP",
    "TRY", "TTD", "TWD", "TZS", "UAH", "UGX", "USD", "USN", "UYI", "UYU", "UYW", "UZS", "VED",
    "VES", "VND", "VUV", "WST", "XAF", "XAG", "XAU", "XBA", "XBB", "XBC", "XBD", "XCD", "XDR",
    "XOF", "XPD", "XPF", "XPT", "XSU", "XTS", "XUA", "XXX", "YER", "ZAR", "ZMW", "ZWL",
];

/// True for an ISO currency code fend knows, in any case (`vnd`, `USD`).
pub(crate) fn is_currency_code(word: &str) -> bool {
    word.len() == 3
        && CURRENCY_CODES
            .iter()
            .any(|code| code.eq_ignore_ascii_case(word))
}

/// Currency symbols and prefixes fend doesn't know, longest first so `HK$` wins over `$`.
const SYMBOLS: &[(&str, &str)] = &[
    ("us$", "USD"),
    ("au$", "AUD"),
    ("hk$", "HKD"),
    ("nz$", "NZD"),
    ("s$", "SGD"),
    ("c$", "CAD"),
    ("a$", "AUD"),
    ("r$", "BRL"),
    ("rm", "MYR"),
    ("rp", "IDR"),
    ("$", "USD"),
    ("€", "EUR"),
    ("£", "GBP"),
    ("¥", "JPY"),
    ("₫", "VND"),
    ("₹", "INR"),
    ("₩", "KRW"),
    ("฿", "THB"),
    ("₱", "PHP"),
    ("₽", "RUB"),
    ("₪", "ILS"),
    ("₦", "NGN"),
    ("₴", "UAH"),
    ("₭", "LAK"),
    ("₮", "MNT"),
    ("₸", "KZT"),
    ("₡", "CRC"),
    ("₲", "PYG"),
    ("₵", "GHS"),
    ("₼", "AZN"),
    ("₾", "GEL"),
    ("₺", "TRY"),
    ("៛", "KHR"),
];

/// Currency names fend doesn't know. Only read as currencies next to an amount or as the
/// target after `to` / `in`. `pound`, `peso`, `franc` and `dollar`-like words are left out
/// (a weight, or more than one currency); fend reads `dollar` and `euro` itself.
const NAMES: &[(&str, &str)] = &[
    ("dong", "VND"),
    ("baht", "THB"),
    ("yen", "JPY"),
    ("yuan", "CNY"),
    ("rmb", "CNY"),
    ("renminbi", "CNY"),
    ("won", "KRW"),
    ("rupee", "INR"),
    ("rupees", "INR"),
    ("rupiah", "IDR"),
    ("ringgit", "MYR"),
    ("ruble", "RUB"),
    ("rubles", "RUB"),
    ("rouble", "RUB"),
    ("roubles", "RUB"),
    ("lira", "TRY"),
    ("hryvnia", "UAH"),
    ("naira", "NGN"),
    ("rand", "ZAR"),
    ("shekel", "ILS"),
    ("shekels", "ILS"),
    ("dirham", "AED"),
    ("dirhams", "AED"),
    ("riyal", "SAR"),
    ("riyals", "SAR"),
    ("kip", "LAK"),
    ("riel", "KHR"),
    ("riels", "KHR"),
    ("kyat", "MMK"),
    ("taka", "BDT"),
    ("zloty", "PLN"),
    ("forint", "HUF"),
    ("koruna", "CZK"),
    ("dollar", "USD"),
    ("dollars", "USD"),
    ("euro", "EUR"),
    ("euros", "EUR"),
];

/// The codes fend only reads as currencies in upper case (`khr` isn't, `KHR` is). The
/// rest work either way, and `cup` stays the cooking measure.
const LOWER_CASE_MISSES: &[&str] = &["khr", "mwk", "php"];

/// A currency code fend doesn't read in lower case (`khr`), as the upper-case code.
fn code_to_raise(word: &str) -> Option<String> {
    LOWER_CASE_MISSES
        .contains(&word)
        .then(|| word.to_ascii_uppercase())
}

/// Powers of ten for amount suffixes: `100k`, `2m`, `1.5bn`, `2 million`.
fn multiplier(word: &str) -> Option<usize> {
    match word.to_ascii_lowercase().as_str() {
        "k" | "thousand" => Some(3),
        "m" | "mn" | "mil" | "mio" | "million" | "millions" => Some(6),
        "b" | "bn" | "billion" | "billions" => Some(9),
        "t" | "tn" | "trillion" | "trillions" => Some(12),
        _ => None,
    }
}

/// A currency code (`vnd`), a name (`dong`), or a symbol on its own (`₫`), as an ISO code.
fn currency_word(word: &str) -> Option<String> {
    let lower = word.to_lowercase();
    if is_currency_code(&lower) {
        return Some(lower.to_ascii_uppercase());
    }
    NAMES
        .iter()
        .chain(SYMBOLS)
        .find(|(name, _)| *name == lower)
        .map(|(_, code)| (*code).to_owned())
}

/// Splits a currency symbol off the front or back of `token` (`₫100k`, `$2m`, `100k₫`).
fn split_symbol(token: &str) -> (Option<&'static str>, &str) {
    let lower = token.to_lowercase();
    for (symbol, code) in SYMBOLS {
        if lower.starts_with(symbol)
            && token.is_char_boundary(symbol.len())
            && token[symbol.len()..].starts_with(|c: char| c.is_ascii_digit())
        {
            return (Some(code), &token[symbol.len()..]);
        }
        if !symbol.chars().all(|c| c.is_ascii_alphabetic())
            && lower.ends_with(symbol)
            && token.len() > symbol.len()
            && token.is_char_boundary(token.len() - symbol.len())
        {
            return (Some(code), &token[..token.len() - symbol.len()]);
        }
    }
    (None, token)
}

/// `2`, `2.5`, `2,000,000`: the integer and fraction digits, and whether commas were taken
/// out.
fn plain_number(text: &str) -> Option<(String, String, bool)> {
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    if int.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if int.bytes().all(|b| b.is_ascii_digit()) {
        return Some((int.to_owned(), frac.to_owned(), false));
    }
    let groups: Vec<&str> = int.split(',').collect();
    let grouped = groups.len() > 1
        && (1..=3).contains(&groups[0].len())
        && groups[1..].iter().all(|g| g.len() == 3)
        && groups.iter().all(|g| g.bytes().all(|b| b.is_ascii_digit()));
    grouped.then(|| (groups.concat(), frac.to_owned(), true))
}

/// `2.5` times 10^`zeros` written out exactly (`2500000`), with no float rounding.
fn scaled(int: &str, frac: &str, zeros: usize) -> String {
    let mut digits = format!("{int}{frac}");
    let point = int.len() + zeros;
    while digits.len() < point {
        digits.push('0');
    }
    let (whole, rest) = digits.split_at(point);
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let rest = rest.trim_end_matches('0');
    if rest.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{rest}")
    }
}

/// Rewrites everyday money amounts into what fend reads, and leaves everything else alone:
/// `2m vnd` → `2000000 VND`, `100k dong` → `100000 VND`, `₫100k` → `100000 VND`,
/// `2,000,000 vnd`, `2 million vnd`, `100 usd to baht` → `100 usd to THB`. A suffix or name
/// is only read as money next to a currency, so `2m to ft` stays metres.
pub(crate) fn rewrite_amounts(input: &str) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut changed = false;
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        let (symbol, core) = split_symbol(token);
        // The number, then an optional suffix glued on (`2m`) or as the next word (`2 million`).
        let digits_end = core
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
            .unwrap_or(core.len());
        let (number, glued) = core.split_at(digits_end);
        // A code glued on (`10000khr`): the amount, then the code as its own word.
        if symbol.is_none()
            && !glued.is_empty()
            && is_currency_code(glued)
            && !glued.eq_ignore_ascii_case("cup")
            && let Some((int, frac, _)) = plain_number(number)
        {
            out.push(scaled(&int, &frac, 0));
            out.push(glued.to_ascii_uppercase());
            changed = true;
            i += 1;
            continue;
        }
        let parsed = plain_number(number).and_then(|(int, frac, commas)| {
            if glued.is_empty() {
                match tokens.get(i + 1).and_then(|w| multiplier(w)) {
                    Some(zeros) => Some((scaled(&int, &frac, zeros), true, 2)),
                    None => Some((scaled(&int, &frac, 0), commas, 1)),
                }
            } else {
                multiplier(glued).map(|zeros| (scaled(&int, &frac, zeros), true, 1))
            }
        });
        if let Some((amount, rewritten, used)) = parsed {
            let after = tokens.get(i + used).copied();
            if let Some(code) = symbol {
                out.push(amount);
                out.push(code.to_owned());
                changed = true;
                i += used;
                continue;
            }
            if let Some(code) = after.and_then(currency_word) {
                let name = after.is_some_and(|w| !is_currency_code(w));
                let raise = after.and_then(code_to_raise).is_some();
                if rewritten || name || raise {
                    out.push(amount);
                    out.push(code);
                    changed = true;
                    i += used + 1;
                    continue;
                }
            }
        }
        // A currency name as the target: `100 usd to baht`.
        if matches!(token.to_ascii_lowercase().as_str(), "to" | "in")
            && i + 2 == tokens.len()
            && let Some(code) = currency_word(tokens[i + 1])
            && (!is_currency_code(tokens[i + 1]) || code_to_raise(tokens[i + 1]).is_some())
        {
            out.push(token.to_owned());
            out.push(code);
            changed = true;
            i += 2;
            continue;
        }
        out.push(token.to_owned());
        i += 1;
    }
    if changed {
        out.join(" ")
    } else {
        input.to_owned()
    }
}

/// What ECB publishes, for telling before any ECB file is saved whether a currency needs
/// ExchangeRate-API.
const ECB_CODES: &[&str] = &[
    "EUR", "USD", "JPY", "BGN", "CZK", "DKK", "GBP", "HUF", "PLN", "RON", "SEK", "CHF", "ISK",
    "NOK", "TRY", "AUD", "BRL", "CAD", "CNY", "HKD", "IDR", "ILS", "INR", "KRW", "MXN", "MYR",
    "NZD", "PHP", "SGD", "THB", "ZAR",
];

// --- What the calculator sees ----------------------------------------------------------

#[derive(Default)]
struct Shared {
    enabled: bool,
    rates: Option<Arc<RateTable>>,
    extra: Option<Arc<ExtraRates>>,
    /// The last refresh attempt failed, so the rates shown may be out of date.
    offline: bool,
}

static SHARED: RwLock<Shared> = RwLock::new(Shared {
    enabled: false,
    rates: None,
    extra: None,
    offline: false,
});
static WANTED: AtomicBool = AtomicBool::new(false);
static WANTED_EXTRA: AtomicBool = AtomicBool::new(false);

/// Turns currency conversion in the calculator on or off. While off, currency expressions
/// get no answer card and nothing asks for rates.
pub fn set_enabled(enabled: bool) {
    if let Ok(mut shared) = SHARED.write() {
        shared.enabled = enabled;
    }
}

/// Hands the calculator a rates table (from the saved file or a fresh download).
pub fn set_rates(rates: RateTable) {
    if let Ok(mut shared) = SHARED.write() {
        shared.rates = Some(Arc::new(rates));
    }
}

/// Hands the calculator ExchangeRate-API's rates for the currencies ECB doesn't publish.
pub fn set_extra_rates(rates: ExtraRates) {
    if let Ok(mut shared) = SHARED.write() {
        shared.extra = Some(Arc::new(rates));
    }
}

/// Records whether the last refresh attempt failed, shown on the card as "last saved".
pub fn set_offline(offline: bool) {
    if let Ok(mut shared) = SHARED.write() {
        shared.offline = offline;
    }
}

/// True once since the last call if the calculator met a currency while conversion is on:
/// the app's cue to check whether the saved rates need refreshing.
pub fn take_wanted() -> bool {
    WANTED.swap(false, Ordering::Relaxed)
}

/// True once since the last call if the calculator met a currency ECB doesn't publish: the
/// app's cue to check whether the saved ExchangeRate-API rates need refreshing.
pub fn take_wanted_extra() -> bool {
    WANTED_EXTRA.swap(false, Ordering::Relaxed)
}

/// What the calculator uses for one evaluation: `None` while conversion is off.
pub(crate) struct Snapshot {
    pub(crate) rates: Option<Arc<RateTable>>,
    pub(crate) extra: Option<Arc<ExtraRates>>,
    pub(crate) offline: bool,
}

pub(crate) fn snapshot() -> Option<Snapshot> {
    let shared = SHARED.read().ok()?;
    shared.enabled.then(|| Snapshot {
        rates: shared.rates.clone(),
        extra: shared.extra.clone(),
        offline: shared.offline,
    })
}

/// fend's exchange-rate hook. It notes that a currency was asked for (so the app can
/// refresh stale rates) and answers from the saved tables only, never the network: ECB's
/// rate when ECB publishes the currency, else ExchangeRate-API's.
pub(crate) struct Handler {
    pub(crate) rates: Option<Arc<RateTable>>,
    pub(crate) extra: Option<Arc<ExtraRates>>,
    pub(crate) used: Arc<AtomicBool>,
    /// Set when an answer needed an ExchangeRate-API rate (the card then credits it).
    pub(crate) used_extra: Arc<AtomicBool>,
}

impl fend_core::ExchangeRateFnV2 for Handler {
    fn relative_to_base_currency(
        &self,
        currency: &str,
        _options: &fend_core::ExchangeRateFnV2Options,
    ) -> Result<f64, Box<dyn std::error::Error + Send + Sync + 'static>> {
        self.used.store(true, Ordering::Relaxed);
        WANTED.store(true, Ordering::Relaxed);
        if let Some(rate) = self.rates.as_ref().and_then(|r| r.per_eur(currency)) {
            return Ok(rate);
        }
        let ecb_publishes = match &self.rates {
            Some(rates) => rates.codes().any(|c| c.eq_ignore_ascii_case(currency)),
            None => ECB_CODES.iter().any(|c| c.eq_ignore_ascii_case(currency)),
        };
        if ecb_publishes {
            return Err(format!("no ECB rate for {currency}").into());
        }
        WANTED_EXTRA.store(true, Ordering::Relaxed);
        let rate = self.extra.as_ref().and_then(|r| r.per_eur(currency));
        if rate.is_some() {
            self.used_extra.store(true, Ordering::Relaxed);
        }
        rate.ok_or_else(|| format!("no rate for {currency}").into())
    }
}

/// fend's exchange-rate hook while currency conversion is off: notes that a currency was asked
/// for (so the calculator can say conversion is off) and answers nothing. Unlike [`Handler`]
/// it never asks the app for rates, so nothing is downloaded.
pub(crate) struct Probe {
    pub(crate) used: Arc<AtomicBool>,
}

impl fend_core::ExchangeRateFnV2 for Probe {
    fn relative_to_base_currency(
        &self,
        _currency: &str,
        _options: &fend_core::ExchangeRateFnV2Options,
    ) -> Result<f64, Box<dyn std::error::Error + Send + Sync + 'static>> {
        self.used.store(true, Ordering::Relaxed);
        Err("currency conversion is off".into())
    }
}

/// Rounds the number at the start of fend's currency result (`approx. 85.8369 EUR`) to
/// the currency's usual decimals: `85.84 EUR`.
pub(crate) fn tidy_amount(raw: &str) -> Option<String> {
    let body = raw.strip_prefix("approx. ").unwrap_or(raw).trim();
    let (number, unit) = body.split_once(' ')?;
    let unit = unit.trim();
    let value: f64 = number.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    let decimals = if ZERO_DECIMAL.contains(&unit) { 0 } else { 2 };
    Some(format!("{value:.decimals$} {unit}"))
}

/// Currencies not usually shown with cents (ISO 4217 zero-decimal, plus HUF and IDR).
const ZERO_DECIMAL: &[&str] = &[
    "BIF", "CLP", "DJF", "GNF", "HUF", "IDR", "ISK", "JPY", "KMF", "KRW", "PYG", "RWF", "UGX",
    "UYI", "VND", "VUV", "XAF", "XOF", "XPF",
];

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref">
	<gesmes:subject>Reference rates</gesmes:subject>
	<Cube>
		<Cube time='2026-12-04'>
			<Cube currency='USD' rate='1.0800'/>
			<Cube currency='JPY' rate='162.50'/>
			<Cube currency="GBP" rate="0.8400"/>
			<Cube currency='BAD' rate='-1'/>
		</Cube>
	</Cube>
</gesmes:Envelope>"#;

    fn berlin(y: i16, m: i8, d: i8, h: i8, min: i8) -> ZonedDateTime {
        date(y, m, d)
            .at(h, min, 0, 0)
            .in_tz("Europe/Berlin")
            .expect("tz")
    }

    #[test]
    fn parses_ecb_file() {
        let t = RateTable::parse_ecb(SAMPLE).expect("parses");
        assert_eq!(t.date(), date(2026, 12, 4));
        assert_eq!(t.per_eur("usd"), Some(1.08));
        assert_eq!(t.per_eur("GBP"), Some(0.84));
        assert_eq!(t.per_eur("EUR"), Some(1.0));
        assert_eq!(t.per_eur("BAD"), None, "non-positive rates are dropped");
        assert_eq!(t.codes().count(), 4);
    }

    #[test]
    fn rejects_files_without_rates_or_date() {
        assert!(RateTable::parse_ecb("").is_none());
        assert!(RateTable::parse_ecb("<html>maintenance</html>").is_none());
        assert!(RateTable::parse_ecb("<Cube currency='USD' rate='1.1'/>").is_none());
    }

    #[test]
    fn latest_publication_follows_working_days() {
        // Friday 4 Dec 2026: before the cutoff it's still Thursday's file, after it Friday's.
        assert_eq!(
            latest_publication(&berlin(2026, 12, 4, 10, 0)),
            date(2026, 12, 3)
        );
        assert_eq!(
            latest_publication(&berlin(2026, 12, 4, 17, 0)),
            date(2026, 12, 4)
        );
        // Weekend and Monday morning still point at Friday.
        assert_eq!(
            latest_publication(&berlin(2026, 12, 5, 12, 0)),
            date(2026, 12, 4)
        );
        assert_eq!(
            latest_publication(&berlin(2026, 12, 7, 9, 0)),
            date(2026, 12, 4)
        );
        assert_eq!(
            latest_publication(&berlin(2026, 12, 7, 18, 0)),
            date(2026, 12, 7)
        );
        // Another zone is converted to Frankfurt time first (Adelaide is 9.5 h ahead):
        // 03:00 on Tuesday in Adelaide is 17:30 on Monday in Frankfurt.
        let adelaide = date(2026, 12, 8)
            .at(3, 0, 0, 0)
            .in_tz("Australia/Adelaide")
            .expect("tz");
        assert_eq!(latest_publication(&adelaide), date(2026, 12, 7));
    }

    #[test]
    fn staleness() {
        let t = RateTable::parse_ecb(SAMPLE).expect("parses");
        assert!(!t.is_stale(&berlin(2026, 12, 6, 12, 0)));
        assert!(t.is_stale(&berlin(2026, 12, 7, 17, 0)));
    }

    #[test]
    fn cache_round_trip() {
        let dir = std::env::temp_dir().join(format!("launch-fx-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load_cached(&dir).is_none());
        save_cache(&dir, SAMPLE).expect("save");
        assert_eq!(load_cached(&dir).map(|t| t.date()), Some(date(2026, 12, 4)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fx(rates: Option<RateTable>, offline: bool) -> Option<Snapshot> {
        fx_with(rates, None, offline)
    }

    fn fx_with(
        rates: Option<RateTable>,
        extra: Option<ExtraRates>,
        offline: bool,
    ) -> Option<Snapshot> {
        Some(Snapshot {
            rates: rates.map(Arc::new),
            extra: extra.map(Arc::new),
            offline,
        })
    }

    /// A trimmed `open.er-api.com/v6/latest/EUR` reply (2025-12-04 00:02 UTC). Its USD
    /// differs from ECB's on purpose: ECB's rate must win.
    const ER_SAMPLE: &str = r#"{"result":"success","provider":"https://www.exchangerate-api.com",
        "time_last_update_unix":1764806521,"time_last_update_utc":"Thu, 04 Dec 2025 00:02:01 +0000",
        "time_next_update_unix":1764893671,"time_eol_unix":0,"base_code":"EUR",
        "rates":{"EUR":1,"USD":1.07,"VND":27000,"THB":37.8,"BAD":-1,"toolong":2}}"#;

    #[test]
    fn parses_er_api_rates() {
        let r = ExtraRates::parse_er_api(ER_SAMPLE).expect("parses");
        assert_eq!(r.per_eur("vnd"), Some(27000.0));
        assert_eq!(r.per_eur("EUR"), Some(1.0));
        assert_eq!(r.per_eur("BAD"), None);
        assert_eq!(r.date(), date(2025, 12, 4));
        let next = Timestamp::from_second(1_764_893_671).expect("ts");
        assert!(!r.is_stale(next - jiff::SignedDuration::from_secs(1)));
        assert!(r.is_stale(next));
        assert!(ExtraRates::parse_er_api(r#"{"result":"error","error-type":"x"}"#).is_none());
        assert!(
            ExtraRates::parse_er_api(
                &ER_SAMPLE.replace(r#""base_code":"EUR""#, r#""base_code":"USD""#)
            )
            .is_none()
        );
    }

    #[test]
    fn rewrites_everyday_amounts() {
        for (input, want) in [
            ("2m vnd to usd", "2000000 VND to usd"),
            ("2M VND to USD", "2000000 VND to USD"),
            ("100k vnd", "100000 VND"),
            ("1.5k usd to vnd", "1500 USD to vnd"),
            ("2.25bn vnd to usd", "2250000000 VND to usd"),
            ("2 million vnd to usd", "2000000 VND to usd"),
            ("2,000,000 vnd to usd", "2000000 VND to usd"),
            ("100k dong to usd", "100000 VND to usd"),
            ("₫100k to usd", "100000 VND to usd"),
            ("100k₫ to usd", "100000 VND to usd"),
            ("$2k to vnd", "2000 USD to vnd"),
            ("rm50 to sgd", "50 MYR to sgd"),
            ("100 usd to dong", "100 usd to VND"),
            ("100 baht in usd", "100 THB in usd"),
            ("10000 khr to usd", "10000 KHR to usd"),
            ("10000khr to usd", "10000 KHR to usd"),
            ("10000KHR to USD", "10000 KHR to USD"),
            ("10k riels to usd", "10000 KHR to usd"),
            ("៛10000 to usd", "10000 KHR to usd"),
            ("100 usd to khr", "100 usd to KHR"),
            ("100 php in usd", "100 PHP in usd"),
        ] {
            assert_eq!(rewrite_amounts(input), want, "{input}");
        }
        // Not money: left exactly as typed.
        for input in [
            "2m to ft",
            "100k",
            "5 km in miles",
            "100 usd to eur",
            "max(1,2)",
            "2  +  2",
            "I won 2 games",
            "2 cups to ml",
            "1 cup in ml",
            "2cup to ml",
        ] {
            assert_eq!(rewrite_amounts(input), input, "{input}");
        }
    }

    #[test]
    fn converts_currencies_ecb_does_not_publish() {
        let ecb = RateTable::parse_ecb(SAMPLE);
        let er = ExtraRates::parse_er_api(ER_SAMPLE);
        let convert =
            |q: &str| crate::calculator::evaluate_with(q, fx_with(ecb.clone(), er.clone(), false));
        // 2,000,000 VND = 74.07 EUR; ECB's 1.08 USD per EUR wins over ExchangeRate-API's 1.07.
        for q in [
            "2m vnd to usd",
            "2000000 vnd to usd",
            "2,000,000 vnd to usd",
            "2 million vnd in usd",
            "₫2m to usd",
            "2m dong to usd",
        ] {
            let card = convert(q).expect(q);
            assert_eq!(card.primary, "80.00 USD", "{q}");
            assert!(
                card.secondary
                    .starts_with("Rates by ExchangeRate-API · 4 Dec 2025"),
                "{q}: {}",
                card.secondary
            );
        }
        assert_eq!(
            convert("100k vnd to usd").expect("100k").primary,
            "4.00 USD"
        );
        // Riel: lower case, glued, by name and by sign (4300 KHR per EUR here).
        let er_khr = ExtraRates::parse_er_api(
            &ER_SAMPLE.replace(r#""THB":37.8"#, r#""THB":37.8,"KHR":4300"#),
        );
        let convert_khr = |q: &str| {
            crate::calculator::evaluate_with(q, fx_with(ecb.clone(), er_khr.clone(), false))
        };
        for q in [
            "10000KHR to USD",
            "10000 khr to usd",
            "10000khr to usd",
            "10k riels to usd",
            "៛10000 to usd",
        ] {
            assert_eq!(convert_khr(q).expect(q).primary, "2.51 USD", "{q}");
        }
        assert_eq!(
            convert_khr("100 usd to khr").expect("to khr").primary,
            "398148.15 KHR"
        );
        assert_eq!(
            convert("100 usd to dong").expect("to dong").primary,
            "2500000 VND"
        );
        // This ECB file has no THB, so ExchangeRate-API's rate fills in.
        assert_eq!(
            convert("100 eur to thb").expect("THB").primary,
            "3780.00 THB"
        );
        // Only ECB currencies: still credited to ECB.
        let ecb_only = convert("100 usd to eur").expect("ecb");
        assert!(
            ecb_only.secondary.starts_with("ECB rates"),
            "{}",
            ecb_only.secondary
        );
        // No ExchangeRate-API file yet: no answer (the app downloads it, then recomputes).
        assert!(
            crate::calculator::evaluate_with("2m vnd to usd", fx(ecb.clone(), false)).is_none()
        );
        // Metres stay metres.
        assert_eq!(convert("2m to ft").expect("unit").badge, "UNIT");
    }

    #[test]
    fn calculator_converts_with_saved_rates() {
        let rates = RateTable::parse_ecb(SAMPLE);
        let card = crate::calculator::evaluate_with("100 usd to eur", fx(rates.clone(), false))
            .expect("converts");
        assert_eq!(card.primary, "92.59 EUR");
        assert_eq!(card.copy_value, "92.59");
        assert_eq!(card.badge, "FX");
        assert!(
            card.secondary.starts_with("ECB rates · 4 Dec 2026"),
            "{}",
            card.secondary
        );

        let mixed =
            crate::calculator::evaluate_with("$20 + 15 eur to gbp", fx(rates.clone(), true))
                .expect("mixed");
        assert_eq!(mixed.primary, "28.16 GBP");
        assert!(
            mixed.secondary.contains("last saved"),
            "{}",
            mixed.secondary
        );

        let yen = crate::calculator::evaluate_with("10 eur in jpy", fx(rates, false)).expect("yen");
        assert_eq!(yen.primary, "1625 JPY");
    }

    #[test]
    fn calculator_without_rates_gives_no_currency_card() {
        assert!(crate::calculator::evaluate_with("100 usd to eur", fx(None, false)).is_none());
        // Conversion off: a currency query says how to turn it on; maths doesn't.
        let off = crate::calculator::evaluate_with("100 usd to eur", None).expect("off card");
        assert_eq!(off.kind, launch_core::AnswerKind::CurrencyOff);
        assert!(off.secondary.contains("Settings → Advanced"));
        assert!(
            crate::calculator::evaluate_with("$20 + 15 eur", None)
                .is_some_and(|c| c.kind == launch_core::AnswerKind::CurrencyOff)
        );
        assert_eq!(
            crate::calculator::evaluate_with("2 + 2", None).map(|c| c.primary),
            Some("4".to_owned())
        );
        assert!(
            crate::calculator::evaluate_with("10 km in miles", None)
                .is_some_and(|c| c.badge == "UNIT")
        );
        assert!(crate::calculator::evaluate_with("hello world", None).is_none());
        // Ordinary maths and units are untouched by the currency hook.
        let km = crate::calculator::evaluate_with("10 km in miles", fx(None, false))
            .expect("units still work");
        assert_eq!(km.badge, "UNIT");
    }

    /// Hits the network, so it only runs on request: `cargo test -- --ignored fetches_live`.
    #[test]
    #[ignore = "downloads ECB's rates file"]
    fn fetches_live_ecb_rates() {
        let (xml, table) = fetch_ecb().expect("download");
        assert!(xml.contains("eurofxref"));
        assert!(table.per_eur("USD").is_some());
    }

    /// Hits the network, so it only runs on request: `cargo test -- --ignored fetches_live`.
    #[test]
    #[ignore = "downloads ExchangeRate-API's rates file"]
    fn fetches_live_er_api_rates() {
        let (json, rates) = fetch_er_api().expect("download");
        assert!(json.contains("\"base_code\":\"EUR\""));
        assert!(rates.per_eur("VND").is_some());
    }

    #[test]
    fn tidies_amounts() {
        assert_eq!(
            tidy_amount("approx. 85.8369098712 EUR").as_deref(),
            Some("85.84 EUR")
        );
        assert_eq!(tidy_amount("16250 JPY").as_deref(), Some("16250 JPY"));
        assert_eq!(
            tidy_amount("approx. 16249.6 JPY").as_deref(),
            Some("16250 JPY")
        );
        assert_eq!(tidy_amount("hello"), None);
    }
}
