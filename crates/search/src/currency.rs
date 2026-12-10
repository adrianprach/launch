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

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use jiff::ZonedDateTime;
use jiff::civil::{Date, Time, Weekday};
use jiff::tz::{Offset, TimeZone};

/// ECB's euro foreign exchange reference rates for the latest working day.
pub const ECB_DAILY_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";

const CACHE_DIR: &str = "currency";
const CACHE_FILE: &str = "ecb-eurofxref-daily.xml";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// The real file is about 1.5 KB; anything far larger is not the rates file.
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
    let xml = agent
        .get(ECB_DAILY_URL)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let table = RateTable::parse_ecb(&xml).ok_or_else(|| "unexpected rates file".to_owned())?;
    Ok((xml, table))
}

// --- What the calculator sees ----------------------------------------------------------

#[derive(Default)]
struct Shared {
    enabled: bool,
    rates: Option<Arc<RateTable>>,
    /// The last refresh attempt failed, so the rates shown may be out of date.
    offline: bool,
}

static SHARED: RwLock<Shared> = RwLock::new(Shared {
    enabled: false,
    rates: None,
    offline: false,
});
static WANTED: AtomicBool = AtomicBool::new(false);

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

/// What the calculator uses for one evaluation: `None` while conversion is off.
pub(crate) struct Snapshot {
    pub(crate) rates: Option<Arc<RateTable>>,
    pub(crate) offline: bool,
}

pub(crate) fn snapshot() -> Option<Snapshot> {
    let shared = SHARED.read().ok()?;
    shared.enabled.then(|| Snapshot {
        rates: shared.rates.clone(),
        offline: shared.offline,
    })
}

/// fend's exchange-rate hook. It notes that a currency was asked for (so the app can
/// refresh stale rates) and answers from the saved table only, never the network.
pub(crate) struct Handler {
    pub(crate) rates: Option<Arc<RateTable>>,
    pub(crate) used: Arc<AtomicBool>,
}

impl fend_core::ExchangeRateFnV2 for Handler {
    fn relative_to_base_currency(
        &self,
        currency: &str,
        _options: &fend_core::ExchangeRateFnV2Options,
    ) -> Result<f64, Box<dyn std::error::Error + Send + Sync + 'static>> {
        self.used.store(true, Ordering::Relaxed);
        WANTED.store(true, Ordering::Relaxed);
        self.rates
            .as_ref()
            .and_then(|r| r.per_eur(currency))
            .ok_or_else(|| format!("no ECB rate for {currency}").into())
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

/// Currencies in ECB's list that are not usually shown with cents.
const ZERO_DECIMAL: &[&str] = &["JPY", "KRW", "ISK", "HUF", "IDR"];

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
        Some(Snapshot {
            rates: rates.map(Arc::new),
            offline,
        })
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
