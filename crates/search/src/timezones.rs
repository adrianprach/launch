//! Place-name → time zone resolution for the world clock and clock arithmetic.
//!
//! Three layers, all offline:
//! 1. A curated table of nicknames, abbreviations (`pst`, `aest`, `wib`), regions (`california`)
//!    and cities that are not IANA zone names (`seattle`, `osaka`, `rio`).
//! 2. Every zone in the system time zone database (`jiff::tz::db()`, i.e. `/usr/share/zoneinfo`,
//!    kept current by OS updates): `Asia/Ulaanbaatar` answers "ulaanbaatar" and "asia/ulaanbaatar".
//! 3. Countries, from the same directory's `iso3166.tab` (names) and `zone.tab` (each country's
//!    zones). A country spanning several offsets resolves to one major city per offset.
//!
//! Missing tables (another OS, a stripped tzdata) just leave layers 2–3 empty.

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

/// One resolved clock: what to call it and which zone it reads.
#[derive(Clone, Debug)]
pub(crate) struct ZonePick {
    /// "Tokyo", "Pacific Time", "UTC+5:30".
    pub label: String,
    /// The IANA name, or the fixed offset text for `utc+5`.
    pub name: String,
    /// The country the zone belongs to, when known ("Japan").
    pub country: Option<String>,
    pub tz: TimeZone,
}

#[derive(Clone, Debug)]
pub(crate) enum Place {
    One(ZonePick),
    /// A country whose zones are on more than one offset right now: one city per offset,
    /// west to east.
    Many {
        country: String,
        zones: Vec<ZonePick>,
    },
}

/// The user's own nicknames (normalized nickname, place text), checked before everything else.
static NICKNAMES: RwLock<Vec<(String, String)>> = RwLock::new(Vec::new());

/// Replaces the user's place nicknames (`pp` → `Phnom Penh`). A nickname points at a place
/// name the world clock already knows; nicknames don't chain.
pub fn set_place_nicknames(pairs: impl IntoIterator<Item = (String, String)>) {
    let list = pairs
        .into_iter()
        .map(|(nickname, place)| (normalize(&nickname), place))
        .filter(|(nickname, place)| !nickname.is_empty() && !place.trim().is_empty())
        .collect();
    if let Ok(mut nicknames) = NICKNAMES.write() {
        *nicknames = list;
    }
}

/// The place a nickname of the user's stands for, if `place` is one.
fn nickname_target(place: &str) -> Option<String> {
    let key = normalize(place);
    let nicknames = NICKNAMES.read().ok()?;
    nicknames
        .iter()
        .find(|(nickname, _)| *nickname == key)
        .map(|(_, target)| target.clone())
}

/// How the world clock reads `place` ("Phnom Penh, Cambodia", "Eastern Time"), without the
/// user's nicknames; `None` if it doesn't know it. For checking a nickname in Settings.
pub fn describe_place(place: &str) -> Option<String> {
    match resolve_in(index(), place, Timestamp::now())? {
        Place::One(pick) => Some(match pick.country {
            Some(country) if country != pick.label => format!("{}, {country}", pick.label),
            _ => pick.label,
        }),
        Place::Many { country, zones } => Some(format!("{country} ({} time zones)", zones.len())),
    }
}

/// Resolves a place for the world clock card (countries may give several clocks).
pub(crate) fn resolve(place: &str, now: Timestamp) -> Option<Place> {
    let target = nickname_target(place);
    resolve_in(index(), target.as_deref().unwrap_or(place), now)
}

/// Resolves a place to a single clock (a multi-zone country gives its main city).
pub(crate) fn resolve_one(place: &str) -> Option<ZonePick> {
    let target = nickname_target(place);
    let place = target.as_deref().unwrap_or(place);
    let idx = index();
    let key = normalize(place);
    if let Some(Target::Country(code)) = lookup_target(idx, &key) {
        let country = idx.countries.get(code)?;
        let zone = country.main_zone()?;
        return pick_zone(idx, &zone.iana, &city_label(&zone.iana), true);
    }
    match resolve_in(idx, place, Timestamp::now())? {
        Place::One(pick) => Some(pick),
        Place::Many { .. } => None,
    }
}

fn resolve_in(idx: &Index, place: &str, now: Timestamp) -> Option<Place> {
    let compact: String = place
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            if c == '−' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    if let Some(pick) = parse_fixed_offset(&compact) {
        return Some(Place::One(pick));
    }
    let key = normalize(place);
    if key.is_empty() {
        return None;
    }
    match lookup_target(idx, &key)? {
        Target::Zone { label, iana } => pick_zone(idx, iana, label, false).map(Place::One),
        Target::City { label, iana } => pick_zone(idx, iana, label, true).map(Place::One),
        Target::Country(code) => country_place(idx, code, now),
    }
}

enum Target<'a> {
    /// A curated alias or abbreviation; the label is shown as is.
    Zone {
        label: &'a str,
        iana: &'a str,
    },
    /// A city; the country is shown beside it.
    City {
        label: &'a str,
        iana: &'a str,
    },
    Country(&'a str),
}

fn lookup_target<'a>(idx: &'a Index, key: &str) -> Option<Target<'a>> {
    if let Some(&(label, iana)) = idx.aliases.get(key) {
        return Some(if let Some(code) = iana.strip_prefix('@') {
            Target::Country(code)
        } else {
            Target::Zone { label, iana }
        });
    }
    if let Some(iana) = idx.full_names.get(key) {
        return Some(Target::City {
            label: idx
                .city_labels
                .get(iana.as_str())
                .map_or(iana, String::as_str),
            iana,
        });
    }
    if let Some(iana) = idx.cities.get(key) {
        return Some(Target::City {
            label: idx
                .city_labels
                .get(iana.as_str())
                .map_or(iana, String::as_str),
            iana,
        });
    }
    idx.country_names
        .get(key)
        .map(|code| Target::Country(code.as_str()))
}

fn pick_zone(idx: &Index, iana: &str, label: &str, with_country: bool) -> Option<ZonePick> {
    let tz = jiff::tz::db().get(iana).ok()?;
    let country = with_country
        .then(|| idx.zone_country.get(iana))
        .flatten()
        .and_then(|code| idx.countries.get(code))
        .map(|c| c.name.clone());
    Some(ZonePick {
        label: label.to_owned(),
        name: iana.to_owned(),
        country,
        tz,
    })
}

fn country_place(idx: &Index, code: &str, now: Timestamp) -> Option<Place> {
    let country = idx.countries.get(code)?;
    // Group the country's zones by their offset right now; each group shows its best-known city.
    let mut groups: Vec<(Offset, &CountryZone)> = Vec::new();
    for zone in &country.zones {
        let Ok(tz) = jiff::tz::db().get(&zone.iana) else {
            continue;
        };
        let offset = tz.to_offset(now);
        match groups.iter_mut().find(|(o, _)| *o == offset) {
            Some((_, best)) => {
                if preference(&zone.iana) < preference(&best.iana) {
                    *best = zone;
                }
            }
            None => groups.push((offset, zone)),
        }
    }
    match groups.len() {
        0 => None,
        1 => {
            let main = country.main_zone()?;
            pick_zone(idx, &main.iana, &country.name, false).map(Place::One)
        }
        _ => {
            groups.sort_by_key(|(offset, _)| offset.seconds());
            let zones = groups
                .into_iter()
                .filter_map(|(_, zone)| {
                    let mut pick = pick_zone(idx, &zone.iana, &city_label(&zone.iana), false)?;
                    pick.country = Some(country.name.clone());
                    Some(pick)
                })
                .collect();
            Some(Place::Many {
                country: country.name.clone(),
                zones,
            })
        }
    }
}

/// `utc`, `gmt`, `z`, `utc+5`, `gmt-3`, `utc+5:30`, `utc+0530`.
fn parse_fixed_offset(key: &str) -> Option<ZonePick> {
    let rest = ["utc", "gmt", "zulu", "z"]
        .iter()
        .find_map(|p| key.strip_prefix(p))?;
    if rest.is_empty() {
        return Some(ZonePick {
            label: "UTC".to_owned(),
            name: "UTC".to_owned(),
            country: None,
            tz: TimeZone::UTC,
        });
    }
    let (sign, digits) = match rest.as_bytes()[0] {
        b'+' => (1, &rest[1..]),
        b'-' => (-1, &rest[1..]),
        _ => return None,
    };
    let (h, m) = match digits.split_once(':') {
        Some((h, m)) => (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?),
        None if digits.len() == 4 => (digits[..2].parse().ok()?, digits[2..].parse().ok()?),
        None => (digits.parse().ok()?, 0),
    };
    if h > 14 || m >= 60 || (h == 14 && m > 0) {
        return None;
    }
    let secs = sign * (h * 3600 + m * 60);
    let offset = Offset::from_seconds(secs).ok()?;
    let sign_char = if sign > 0 { '+' } else { '-' };
    let label = if m == 0 {
        format!("UTC{sign_char}{h}")
    } else {
        format!("UTC{sign_char}{h}:{m:02}")
    };
    Some(ZonePick {
        label: label.clone(),
        name: label,
        country: None,
        tz: TimeZone::fixed(offset),
    })
}

// ---------------------------------------------------------------------------------------------
// Index
// ---------------------------------------------------------------------------------------------

struct CountryZone {
    iana: String,
}

struct Country {
    name: String,
    /// In `zone.tab` order (most populous region first within a country, mostly).
    zones: Vec<CountryZone>,
}

impl Country {
    fn main_zone(&self) -> Option<&CountryZone> {
        self.zones.iter().min_by_key(|z| preference(&z.iana))
    }
}

struct Index {
    /// Normalized alias → (label, IANA name, or `@CC` for a country).
    aliases: HashMap<String, (&'static str, &'static str)>,
    /// Normalized full IANA name ("asia/tokyo") → IANA name.
    full_names: HashMap<String, String>,
    /// Normalized city ("ulaanbaatar") → IANA name.
    cities: HashMap<String, String>,
    /// IANA name → display city ("Port of Spain").
    city_labels: HashMap<String, String>,
    /// Normalized country name → ISO code.
    country_names: HashMap<String, String>,
    /// IANA name → ISO code (from `zone.tab`).
    zone_country: HashMap<String, String>,
    countries: HashMap<String, Country>,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let names: Vec<String> = jiff::tz::db()
            .available()
            .map(|n| n.as_str().to_owned())
            .collect();
        let dir = zoneinfo_dir();
        let read = |file: &str, bundled: &str| {
            dir.as_ref()
                .and_then(|d| std::fs::read_to_string(d.join(file)).ok())
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| bundled.to_owned())
        };
        build_index(
            &names,
            &read("iso3166.tab", BUNDLED_ISO3166_TAB),
            &read("zone.tab", BUNDLED_ZONE_TAB),
        )
    })
}

/// Copies of tzdb's `iso3166.tab` and `zone.tab` (public domain, tzdata 2026f), used when the
/// system has no zoneinfo directory (Windows) so country and city lookups still work there.
const BUNDLED_ISO3166_TAB: &str = include_str!("../data/tzdb/iso3166.tab");
const BUNDLED_ZONE_TAB: &str = include_str!("../data/tzdb/zone.tab");

fn zoneinfo_dir() -> Option<PathBuf> {
    let env = std::env::var_os("TZDIR").map(PathBuf::from);
    env.into_iter()
        .chain(
            [
                "/usr/share/zoneinfo",
                "/usr/share/lib/zoneinfo",
                "/etc/zoneinfo",
            ]
            .map(PathBuf::from),
        )
        .find(|d| Path::new(d).join("zone.tab").is_file())
}

const CONTINENTS: [&str; 10] = [
    "Africa",
    "America",
    "Antarctica",
    "Arctic",
    "Asia",
    "Atlantic",
    "Australia",
    "Europe",
    "Indian",
    "Pacific",
];

fn build_index(zone_names: &[String], iso3166: &str, zone_tab: &str) -> Index {
    let mut countries: HashMap<String, Country> = HashMap::new();
    let mut country_names: HashMap<String, String> = HashMap::new();
    let rows: Vec<(&str, &str)> = iso3166
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(code, raw)| (code, raw.trim()))
        .collect();
    // Display names first, so "samoa" is Samoa rather than the first "Samoa (…)" row.
    for &(code, raw) in &rows {
        country_names.insert(normalize(display_country(code, raw)), code.to_owned());
    }
    for &(code, raw) in &rows {
        for key in country_keys(raw) {
            country_names.entry(key).or_insert_with(|| code.to_owned());
        }
    }
    for &(code, raw) in &rows {
        let name = display_country(code, raw).to_owned();
        countries.insert(
            code.to_owned(),
            Country {
                name,
                zones: Vec::new(),
            },
        );
    }

    let mut zone_country = HashMap::new();
    for line in zone_tab.lines().filter(|l| !l.starts_with('#')) {
        let mut cols = line.split('\t');
        let (Some(codes), Some(_coords), Some(iana)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        for code in codes.split(',') {
            zone_country
                .entry(iana.to_owned())
                .or_insert_with(|| code.to_owned());
            // Antarctic stations only count for Antarctica itself.
            if iana.starts_with("Antarctica/") && code != "AQ" {
                continue;
            }
            if let Some(country) = countries.get_mut(code) {
                country.zones.push(CountryZone {
                    iana: iana.to_owned(),
                });
            }
        }
    }

    let mut full_names = HashMap::new();
    let mut cities: HashMap<String, String> = HashMap::new();
    let mut city_labels = HashMap::new();
    // Canonical zones (those in zone.tab) win a shared city name over backward links.
    let mut sorted: Vec<&String> = zone_names.iter().collect();
    sorted.sort_by_key(|n| (!zone_country.contains_key(n.as_str()), n.len()));
    for name in sorted {
        let Some((head, _)) = name.split_once('/') else {
            continue;
        };
        if !CONTINENTS.contains(&head) {
            continue;
        }
        full_names.insert(normalize(name), name.clone());
        let label = city_label(name);
        cities
            .entry(normalize(&label))
            .or_insert_with(|| name.clone());
        city_labels.insert(name.clone(), label);
    }

    let mut aliases = HashMap::new();
    for &(label, iana, extra) in ALIASES {
        for key in std::iter::once(label).chain(extra.iter().copied()) {
            aliases.entry(normalize(key)).or_insert((label, iana));
        }
    }
    for &(code, names) in COUNTRY_ALIASES {
        for key in names {
            aliases.entry(normalize(key)).or_insert(("", code));
        }
    }

    Index {
        aliases,
        full_names,
        cities,
        city_labels,
        country_names,
        zone_country,
        countries,
    }
}

/// "America/Argentina/Buenos_Aires" → "Buenos Aires".
fn city_label(iana: &str) -> String {
    let last = iana.rsplit('/').next().unwrap_or(iana).replace('_', " ");
    match last.as_str() {
        "St Johns" => "St. John's".to_owned(),
        "Port-au-Prince" => last,
        _ => last.replace('-', " "),
    }
}

/// Lowercase, fold accents, drop punctuation, collapse spaces, "saint" → "st", no leading "the".
pub(crate) fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        match ch {
            'a'..='z' | '0'..='9' | '/' => out.push(ch),
            '-' | '−' | '_' | ',' | ' ' | '\t' => out.push(' '),
            '&' => out.push_str(" and "),
            '.' | '\'' | '’' | '‘' | '`' | '(' | ')' => {}
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'ç' | 'č' | 'ć' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ī' => out.push('i'),
            'ñ' | 'ń' | 'ň' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' | 'ō' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'ű' | 'ū' | 'ů' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ł' => out.push('l'),
            'ś' | 'š' | 'ş' | 'ș' => out.push('s'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            'ř' => out.push('r'),
            'ğ' => out.push('g'),
            'ț' | 'ţ' => out.push('t'),
            'đ' | 'ď' => out.push('d'),
            _ => {}
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    let words = match words.first() {
        Some(&"the") if words.len() > 1 => &words[1..],
        _ => &words[..],
    };
    words
        .iter()
        .map(|w| if *w == "saint" { "st" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Search keys for an `iso3166.tab` name: "Korea (South)" → "korea south", "south korea";
/// "Myanmar (Burma)" → "myanmar burma", "burma myanmar", "myanmar".
fn country_keys(raw: &str) -> Vec<String> {
    let mut keys = vec![normalize(raw)];
    if let Some((base, rest)) = raw.split_once('(') {
        let paren = rest.trim_end_matches(')').trim();
        let base = base.trim();
        keys.push(normalize(base));
        keys.push(normalize(&format!("{paren} {base}")));
    }
    keys
}

/// Friendlier display names than `iso3166.tab` for a few countries.
fn display_country<'a>(code: &str, raw: &'a str) -> &'a str {
    match code {
        "GB" => "United Kingdom",
        "KR" => "South Korea",
        "KP" => "North Korea",
        "CD" => "DR Congo",
        "CG" => "Republic of the Congo",
        "MM" => "Myanmar",
        "AS" => "American Samoa",
        "WS" => "Samoa",
        "SZ" => "Eswatini",
        "UM" => "US Minor Outlying Islands",
        "TF" => "French Southern Territories",
        _ => raw,
    }
}

/// Lower is better. The zone shown for a multi-zone country's offset group, and the main zone
/// for single-clock answers ("now in usa + 3h" → New York).
fn preference(iana: &str) -> usize {
    PREFERRED
        .iter()
        .position(|p| *p == iana)
        .unwrap_or(PREFERRED.len())
}

const PREFERRED: &[&str] = &[
    // United States
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Los_Angeles",
    "America/Anchorage",
    "Pacific/Honolulu",
    "America/Phoenix",
    // Canada
    "America/Toronto",
    "America/Vancouver",
    "America/Winnipeg",
    "America/Edmonton",
    "America/Halifax",
    "America/St_Johns",
    "America/Regina",
    // Mexico
    "America/Mexico_City",
    "America/Tijuana",
    "America/Cancun",
    "America/Hermosillo",
    "America/Chihuahua",
    // Brazil
    "America/Sao_Paulo",
    "America/Manaus",
    "America/Noronha",
    "America/Rio_Branco",
    // Chile, Ecuador
    "America/Santiago",
    "America/Punta_Arenas",
    "Pacific/Easter",
    "America/Guayaquil",
    "Pacific/Galapagos",
    // Argentina, Greenland
    "America/Argentina/Buenos_Aires",
    "America/Nuuk",
    // Australia, New Zealand
    "Australia/Sydney",
    "Australia/Brisbane",
    "Australia/Adelaide",
    "Australia/Darwin",
    "Australia/Perth",
    "Australia/Hobart",
    "Australia/Melbourne",
    "Pacific/Auckland",
    // Russia
    "Europe/Moscow",
    "Europe/Kaliningrad",
    "Europe/Samara",
    "Asia/Yekaterinburg",
    "Asia/Omsk",
    "Asia/Novosibirsk",
    "Asia/Krasnoyarsk",
    "Asia/Irkutsk",
    "Asia/Yakutsk",
    "Asia/Vladivostok",
    "Asia/Magadan",
    "Asia/Kamchatka",
    // Europe
    "Europe/London",
    "Europe/Paris",
    "Europe/Berlin",
    "Europe/Madrid",
    "Atlantic/Canary",
    "Europe/Lisbon",
    "Atlantic/Azores",
    "Europe/Kyiv",
    "Asia/Nicosia",
    // Asia, Africa, Pacific
    "Asia/Shanghai",
    "Asia/Jakarta",
    "Asia/Makassar",
    "Asia/Jayapura",
    "Asia/Kuala_Lumpur",
    "Asia/Almaty",
    "Asia/Tashkent",
    "Asia/Ulaanbaatar",
    "Asia/Gaza",
    "Africa/Kinshasa",
    "Africa/Lubumbashi",
    "Pacific/Port_Moresby",
    "Pacific/Tarawa",
    "Pacific/Kiritimati",
    "Pacific/Tahiti",
    "Pacific/Majuro",
    "Pacific/Pohnpei",
];

// ---------------------------------------------------------------------------------------------
// Curated aliases
// ---------------------------------------------------------------------------------------------

const NY: &str = "America/New_York";
const CHI: &str = "America/Chicago";
const DEN: &str = "America/Denver";
const LA: &str = "America/Los_Angeles";

/// (label, IANA zone, other names). The label itself is also a name. Checked before the zone
/// database, so these also settle ambiguities ("san juan" is Puerto Rico, not Argentina).
const ALIASES: &[(&str, &str, &[&str])] = &[
    // Abbreviations and zone names
    (
        "Pacific Time",
        LA,
        &[
            "pt",
            "pst",
            "pdt",
            "pacific",
            "pacific standard time",
            "pacific daylight time",
        ],
    ),
    (
        "Mountain Time",
        DEN,
        &["mt", "mst", "mdt", "mountain", "mountain standard time"],
    ),
    (
        "Central Time",
        CHI,
        &["ct", "cst", "cdt", "central", "central standard time"],
    ),
    (
        "Eastern Time",
        NY,
        &["et", "est", "edt", "eastern", "eastern standard time"],
    ),
    (
        "Atlantic Time",
        "America/Halifax",
        &["ast", "adt", "atlantic"],
    ),
    (
        "Newfoundland Time",
        "America/St_Johns",
        &["nst", "ndt", "newfoundland"],
    ),
    (
        "Alaska Time",
        "America/Anchorage",
        &["akt", "akst", "akdt", "alaska"],
    ),
    (
        "Hawaii Time",
        "Pacific/Honolulu",
        &["hst", "hast", "hdt", "hawaii"],
    ),
    ("Arizona", "America/Phoenix", &[]),
    ("Chamorro Time", "Pacific/Guam", &["chst"]),
    ("Samoa Time", "Pacific/Pago_Pago", &["sst"]),
    (
        "UK Time",
        "Europe/London",
        &["bst", "uk time", "british time", "british summer time"],
    ),
    ("Irish Time", "Europe/Dublin", &[]),
    ("Western European Time", "Europe/Lisbon", &["wet", "west"]),
    (
        "Central European Time",
        "Europe/Berlin",
        &["cet", "cest", "met", "mez", "central european time"],
    ),
    ("Eastern European Time", "Europe/Athens", &["eet", "eest"]),
    ("Moscow Time", "Europe/Moscow", &["msk"]),
    ("Turkey Time", "Europe/Istanbul", &["trt"]),
    ("Israel Time", "Asia/Jerusalem", &["idt", "israel time"]),
    ("Gulf Time", "Asia/Dubai", &["gst", "gulf"]),
    ("Arabia Time", "Asia/Riyadh", &["arabia standard time"]),
    ("Iran Time", "Asia/Tehran", &["irst", "irdt"]),
    ("Afghanistan Time", "Asia/Kabul", &["aft"]),
    ("Pakistan Time", "Asia/Karachi", &["pkt"]),
    (
        "India (IST)",
        "Asia/Kolkata",
        &["ist", "india time", "indian standard time"],
    ),
    ("Nepal Time", "Asia/Kathmandu", &["npt"]),
    ("Indochina Time", "Asia/Bangkok", &["ict", "indochina"]),
    ("Western Indonesia Time", "Asia/Jakarta", &["wib"]),
    ("Central Indonesia Time", "Asia/Makassar", &["wita"]),
    ("Eastern Indonesia Time", "Asia/Jayapura", &["wit"]),
    ("Singapore Time", "Asia/Singapore", &["sgt"]),
    ("Malaysia Time", "Asia/Kuala_Lumpur", &["myt"]),
    (
        "Philippine Time",
        "Asia/Manila",
        &["pht", "philippine time"],
    ),
    ("Hong Kong Time", "Asia/Hong_Kong", &["hkt"]),
    (
        "China Time",
        "Asia/Shanghai",
        &["china standard time", "beijing time"],
    ),
    ("Korea Time", "Asia/Seoul", &["kst"]),
    ("Japan Time", "Asia/Tokyo", &["jst"]),
    ("Australian Western Time", "Australia/Perth", &["awst"]),
    (
        "Australian Central Time",
        "Australia/Adelaide",
        &["acst", "acdt"],
    ),
    (
        "Australian Eastern Time",
        "Australia/Sydney",
        &["aest", "aedt", "aet"],
    ),
    (
        "New Zealand Time",
        "Pacific/Auckland",
        &["nzst", "nzdt", "nzt"],
    ),
    (
        "Brasília Time",
        "America/Sao_Paulo",
        &["brt", "brasilia time"],
    ),
    ("Argentina Time", "America/Argentina/Buenos_Aires", &["art"]),
    ("Chile Time", "America/Santiago", &["clt", "clst"]),
    ("Colombia Time", "America/Bogota", &["cot"]),
    ("Peru Time", "America/Lima", &["pet"]),
    ("Venezuela Time", "America/Caracas", &["vet"]),
    ("South Africa Time", "Africa/Johannesburg", &["sast"]),
    ("Central Africa Time", "Africa/Maputo", &["cat"]),
    ("East Africa Time", "Africa/Nairobi", &["eat"]),
    ("West Africa Time", "Africa/Lagos", &["wat"]),
    // US states and regions
    (
        "California",
        LA,
        &["ca", "cali", "socal", "norcal", "west coast"],
    ),
    ("Washington State", LA, &["washington state", "wa state"]),
    ("Oregon", LA, &[]),
    ("Nevada", LA, &[]),
    ("Colorado", DEN, &[]),
    ("Utah", DEN, &[]),
    ("New Mexico", DEN, &[]),
    ("Texas", CHI, &["tx"]),
    ("Illinois", CHI, &[]),
    ("Minnesota", CHI, &[]),
    ("Wisconsin", CHI, &[]),
    ("Missouri", CHI, &[]),
    ("Louisiana", CHI, &[]),
    ("Tennessee", CHI, &[]),
    ("Florida", NY, &["fl"]),
    ("Massachusetts", NY, &[]),
    ("New Jersey", NY, &["nj"]),
    ("Pennsylvania", NY, &[]),
    ("Virginia", NY, &[]),
    ("North Carolina", NY, &[]),
    ("Ohio", NY, &[]),
    ("Michigan", "America/Detroit", &[]),
    ("East Coast", NY, &[]),
    // US cities
    (
        "New York",
        NY,
        &[
            "nyc",
            "ny",
            "big apple",
            "the big apple",
            "manhattan",
            "brooklyn",
            "new york city",
        ],
    ),
    (
        "Washington, D.C.",
        NY,
        &["dc", "washington dc", "washington"],
    ),
    ("Boston", NY, &[]),
    ("Philadelphia", NY, &["philly"]),
    ("Atlanta", NY, &["atl"]),
    ("Miami", NY, &[]),
    ("Orlando", NY, &[]),
    ("Pittsburgh", NY, &[]),
    ("Charlotte", NY, &[]),
    ("Baltimore", NY, &[]),
    ("Cleveland", NY, &[]),
    ("Chicago", CHI, &["chi", "chi town", "windy city"]),
    ("Houston", CHI, &[]),
    ("Dallas", CHI, &[]),
    ("Austin", CHI, &[]),
    ("San Antonio", CHI, &[]),
    ("New Orleans", CHI, &["nola"]),
    ("Nashville", CHI, &[]),
    ("Minneapolis", CHI, &[]),
    ("St. Louis", CHI, &[]),
    ("Kansas City", CHI, &[]),
    ("Milwaukee", CHI, &[]),
    ("Memphis", CHI, &[]),
    ("Salt Lake City", DEN, &["slc"]),
    ("Albuquerque", DEN, &[]),
    ("Las Vegas", LA, &["vegas"]),
    (
        "Los Angeles",
        LA,
        &["la", "l a", "city of angels", "hollywood"],
    ),
    (
        "San Francisco",
        LA,
        &[
            "sf",
            "san fran",
            "frisco",
            "bay area",
            "sf bay area",
            "silicon valley",
        ],
    ),
    ("San Jose", LA, &[]),
    ("San Diego", LA, &[]),
    ("Seattle", LA, &[]),
    ("Portland", LA, &[]),
    ("Sacramento", LA, &[]),
    ("Cupertino", LA, &[]),
    ("Palo Alto", LA, &[]),
    ("Puerto Rico", "America/Puerto_Rico", &["san juan"]),
    // Canada
    (
        "Toronto",
        "America/Toronto",
        &["ontario", "the six", "the 6ix"],
    ),
    ("Montreal", "America/Toronto", &["quebec", "montréal"]),
    ("Ottawa", "America/Toronto", &[]),
    ("Quebec City", "America/Toronto", &[]),
    ("Calgary", "America/Edmonton", &["alberta"]),
    ("British Columbia", "America/Vancouver", &["bc"]),
    ("Manitoba", "America/Winnipeg", &[]),
    ("Saskatchewan", "America/Regina", &[]),
    ("Nova Scotia", "America/Halifax", &[]),
    // Latin America
    ("Rio de Janeiro", "America/Sao_Paulo", &["rio"]),
    ("Brasília", "America/Sao_Paulo", &["brasilia"]),
    ("Mexico City", "America/Mexico_City", &["cdmx"]),
    ("Guadalajara", "America/Mexico_City", &[]),
    ("Medellín", "America/Bogota", &[]),
    ("Cusco", "America/Lima", &[]),
    ("Valparaíso", "America/Santiago", &[]),
    ("Easter Island", "Pacific/Easter", &[]),
    ("Galápagos", "Pacific/Galapagos", &[]),
    ("Cartagena", "America/Bogota", &[]),
    ("Punta Cana", "America/Santo_Domingo", &[]),
    // UK & Ireland
    ("London", "Europe/London", &["ldn"]),
    ("England", "Europe/London", &[]),
    ("Scotland", "Europe/London", &[]),
    ("Wales", "Europe/London", &[]),
    ("Northern Ireland", "Europe/London", &[]),
    ("Manchester", "Europe/London", &[]),
    ("Birmingham", "Europe/London", &[]),
    ("Liverpool", "Europe/London", &[]),
    ("Edinburgh", "Europe/London", &[]),
    ("Glasgow", "Europe/London", &[]),
    ("Cardiff", "Europe/London", &[]),
    ("Cambridge", "Europe/London", &[]),
    ("Oxford", "Europe/London", &[]),
    ("Cork", "Europe/Dublin", &[]),
    // Europe
    ("Munich", "Europe/Berlin", &["münchen", "munchen"]),
    ("Frankfurt", "Europe/Berlin", &[]),
    ("Hamburg", "Europe/Berlin", &[]),
    ("Cologne", "Europe/Berlin", &["köln", "koln"]),
    ("Düsseldorf", "Europe/Berlin", &[]),
    ("Stuttgart", "Europe/Berlin", &[]),
    ("Lyon", "Europe/Paris", &[]),
    ("Marseille", "Europe/Paris", &[]),
    ("Nice", "Europe/Paris", &[]),
    ("Toulouse", "Europe/Paris", &[]),
    ("Bordeaux", "Europe/Paris", &[]),
    ("Milan", "Europe/Rome", &["milano"]),
    ("Naples", "Europe/Rome", &[]),
    ("Florence", "Europe/Rome", &["firenze"]),
    ("Venice", "Europe/Rome", &[]),
    ("Turin", "Europe/Rome", &[]),
    ("Barcelona", "Europe/Madrid", &["bcn"]),
    ("Valencia", "Europe/Madrid", &[]),
    ("Seville", "Europe/Madrid", &["sevilla"]),
    ("Málaga", "Europe/Madrid", &[]),
    ("Ibiza", "Europe/Madrid", &[]),
    ("Mallorca", "Europe/Madrid", &["majorca", "palma"]),
    ("Porto", "Europe/Lisbon", &["oporto"]),
    ("Rotterdam", "Europe/Amsterdam", &[]),
    ("The Hague", "Europe/Amsterdam", &["den haag", "hague"]),
    ("Antwerp", "Europe/Brussels", &[]),
    ("Geneva", "Europe/Zurich", &["genève", "geneve"]),
    ("Basel", "Europe/Zurich", &[]),
    ("Bern", "Europe/Zurich", &[]),
    ("Kraków", "Europe/Warsaw", &["krakow", "cracow"]),
    ("Salzburg", "Europe/Vienna", &[]),
    ("Gothenburg", "Europe/Stockholm", &["göteborg"]),
    (
        "Saint Petersburg",
        "Europe/Moscow",
        &["st petersburg", "petersburg", "leningrad"],
    ),
    ("Ankara", "Europe/Istanbul", &[]),
    ("Constantinople", "Europe/Istanbul", &[]),
    ("Lviv", "Europe/Kyiv", &[]),
    ("Kyiv", "Europe/Kyiv", &["kiev"]),
    ("Thessaloniki", "Europe/Athens", &[]),
    ("Dubrovnik", "Europe/Zagreb", &[]),
    ("Reykjavík", "Atlantic/Reykjavik", &[]),
    // Middle East & Africa
    ("Abu Dhabi", "Asia/Dubai", &[]),
    ("Doha", "Asia/Qatar", &[]),
    ("Mecca", "Asia/Riyadh", &["makkah", "jeddah", "medina"]),
    ("Tel Aviv", "Asia/Jerusalem", &["tlv"]),
    ("Kuwait City", "Asia/Kuwait", &[]),
    ("Manama", "Asia/Bahrain", &[]),
    ("Muscat", "Asia/Muscat", &[]),
    ("Marrakesh", "Africa/Casablanca", &["marrakech", "rabat"]),
    (
        "Cape Town",
        "Africa/Johannesburg",
        &["joburg", "jozi", "durban", "pretoria"],
    ),
    ("Zanzibar", "Africa/Dar_es_Salaam", &[]),
    ("Abuja", "Africa/Lagos", &[]),
    ("Addis Ababa", "Africa/Addis_Ababa", &["addis"]),
    // Asia
    ("Mumbai", "Asia/Kolkata", &["bombay"]),
    ("Delhi", "Asia/Kolkata", &["new delhi"]),
    ("Bangalore", "Asia/Kolkata", &["bengaluru"]),
    ("Chennai", "Asia/Kolkata", &["madras"]),
    ("Hyderabad", "Asia/Kolkata", &[]),
    ("Pune", "Asia/Kolkata", &[]),
    ("Goa", "Asia/Kolkata", &[]),
    ("Kolkata", "Asia/Kolkata", &["calcutta"]),
    ("Lahore", "Asia/Karachi", &["islamabad"]),
    ("Beijing", "Asia/Shanghai", &["peking"]),
    ("Shenzhen", "Asia/Shanghai", &[]),
    ("Guangzhou", "Asia/Shanghai", &["canton"]),
    ("Chengdu", "Asia/Shanghai", &[]),
    ("Hangzhou", "Asia/Shanghai", &[]),
    ("Wuhan", "Asia/Shanghai", &[]),
    ("Xi'an", "Asia/Shanghai", &["xian"]),
    ("Osaka", "Asia/Tokyo", &[]),
    ("Kyoto", "Asia/Tokyo", &[]),
    ("Yokohama", "Asia/Tokyo", &[]),
    ("Sapporo", "Asia/Tokyo", &[]),
    ("Okinawa", "Asia/Tokyo", &[]),
    ("Busan", "Asia/Seoul", &["pusan"]),
    ("Kaohsiung", "Asia/Taipei", &[]),
    (
        "Ho Chi Minh City",
        "Asia/Ho_Chi_Minh",
        &["saigon", "hcmc", "ho chi minh"],
    ),
    ("Hanoi", "Asia/Ho_Chi_Minh", &[]),
    ("Da Nang", "Asia/Ho_Chi_Minh", &["danang"]),
    ("Phnom Penh", "Asia/Phnom_Penh", &["pp", "pnh"]),
    ("Siem Reap", "Asia/Phnom_Penh", &[]),
    ("Phuket", "Asia/Bangkok", &["chiang mai", "pattaya"]),
    ("Bali", "Asia/Makassar", &["denpasar"]),
    ("Surabaya", "Asia/Jakarta", &[]),
    ("Cebu", "Asia/Manila", &[]),
    ("Kuala Lumpur", "Asia/Kuala_Lumpur", &["kl"]),
    ("Penang", "Asia/Kuala_Lumpur", &[]),
    ("Mandalay", "Asia/Yangon", &[]),
    // Oceania
    ("Canberra", "Australia/Sydney", &["new south wales", "nsw"]),
    ("Victoria (Australia)", "Australia/Melbourne", &["victoria"]),
    (
        "Gold Coast",
        "Australia/Brisbane",
        &["queensland", "qld", "cairns"],
    ),
    ("South Australia", "Australia/Adelaide", &[]),
    ("Western Australia", "Australia/Perth", &[]),
    ("Tasmania", "Australia/Hobart", &["tassie"]),
    ("Northern Territory", "Australia/Darwin", &[]),
    (
        "Wellington",
        "Pacific/Auckland",
        &["christchurch", "queenstown"],
    ),
];

/// Country nicknames and codes that `iso3166.tab` does not spell out.
const COUNTRY_ALIASES: &[(&str, &[&str])] = &[
    (
        "@US",
        &[
            "us",
            "usa",
            "u s",
            "u s a",
            "america",
            "united states of america",
            "states",
            "the states",
        ],
    ),
    (
        "@GB",
        &["uk", "u k", "great britain", "britain", "united kingdom"],
    ),
    ("@AE", &["uae", "emirates"]),
    (
        "@CD",
        &[
            "drc",
            "dr congo",
            "congo kinshasa",
            "democratic republic of the congo",
        ],
    ),
    ("@CG", &["congo brazzaville"]),
    ("@CZ", &["czechia"]),
    ("@NL", &["holland"]),
    ("@MM", &["burma"]),
    ("@SZ", &["swaziland"]),
    ("@CI", &["ivory coast"]),
    ("@TL", &["timor leste"]),
    ("@VA", &["vatican"]),
    ("@MO", &["macao"]),
    ("@KR", &["korea", "rok"]),
    ("@KP", &["dprk"]),
    ("@TR", &["turkiye"]),
    ("@CV", &["cabo verde"]),
    ("@BA", &["bosnia"]),
    ("@TT", &["trinidad", "tobago"]),
    ("@PG", &["png"]),
    ("@SA", &["ksa", "saudi"]),
    ("@NZ", &["nz", "aotearoa"]),
    ("@RU", &["russian federation"]),
    ("@CN", &["prc", "mainland china"]),
    ("@TW", &["roc"]),
    ("@PS", &["palestinian territories"]),
    ("@VN", &["viet nam"]),
    ("@LA", &["lao"]),
    ("@SG", &["sg"]),
    ("@HK", &["hk"]),
    ("@PH", &["phl"]),
    ("@DE", &["deutschland"]),
    ("@ES", &["españa", "espana"]),
    ("@MX", &["méxico"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> Index {
        let names: Vec<String> = [
            "America/New_York",
            "America/Chicago",
            "America/Denver",
            "America/Phoenix",
            "America/Los_Angeles",
            "Pacific/Honolulu",
            "Europe/Berlin",
            "Europe/Busingen",
            "Asia/Ulaanbaatar",
            "Asia/Hovd",
            "America/Argentina/Buenos_Aires",
            "America/Buenos_Aires",
            "America/St_Johns",
            "US/Eastern",
            "EST5EDT",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let iso = "#code\tname\nUS\tUnited States\nDE\tGermany\nMN\tMongolia\nAR\tArgentina\nKR\tKorea (South)\nCA\tCanada\n";
        let tab = "#\nUS\t+1\tAmerica/New_York\tEastern\nUS\t+1\tAmerica/Chicago\tCentral\nUS\t+1\tAmerica/Denver\tMountain\nUS\t+1\tAmerica/Phoenix\tMST - AZ\nUS\t+1\tAmerica/Los_Angeles\tPacific\nUS\t+1\tPacific/Honolulu\tHawaii\nDE\t+1\tEurope/Berlin\tmost\nDE\t+1\tEurope/Busingen\tBusingen\nMN\t+1\tAsia/Ulaanbaatar\tmost\nMN\t+1\tAsia/Hovd\twest\nAR\t+1\tAmerica/Argentina/Buenos_Aires\tBA\nCA\t+1\tAmerica/St_Johns\tNewfoundland\n";
        build_index(&names, iso, tab)
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn one(idx: &Index, q: &str) -> ZonePick {
        match resolve_in(idx, q, ts("2026-12-09T12:00:00Z")) {
            Some(Place::One(p)) => p,
            other => panic!("{q}: {other:?}"),
        }
    }

    #[test]
    fn normalizes_punctuation_accents_and_saint() {
        assert_eq!(normalize("  São  Paulo "), "sao paulo");
        assert_eq!(normalize("St. John's"), "st johns");
        assert_eq!(normalize("Saint John’s"), "st johns");
        assert_eq!(normalize("Port-au-Prince"), "port au prince");
        assert_eq!(normalize("The Hague"), "hague");
        assert_eq!(normalize("Asia/Ho_Chi_Minh"), "asia/ho chi minh");
    }

    #[test]
    fn resolves_zone_database_cities_and_full_names() {
        let idx = sample_index();
        let ub = one(&idx, "ulaanbaatar");
        assert_eq!(ub.name, "Asia/Ulaanbaatar");
        assert_eq!(ub.country.as_deref(), Some("Mongolia"));
        assert_eq!(one(&idx, "Asia/Ulaanbaatar").name, "Asia/Ulaanbaatar");
        // Canonical zones win a city name over backward links.
        assert_eq!(
            one(&idx, "buenos aires").name,
            "America/Argentina/Buenos_Aires"
        );
        assert_eq!(one(&idx, "saint john's").name, "America/St_Johns");
        assert_eq!(one(&idx, "st johns").label, "St. John's");
        // Root-level legacy names are not cities.
        assert!(resolve_in(&idx, "est5edt", Timestamp::now()).is_none());
    }

    #[test]
    fn resolves_aliases_abbreviations_and_offsets() {
        let idx = sample_index();
        let pst = one(&idx, "PST");
        assert_eq!(
            (pst.label.as_str(), pst.name.as_str()),
            ("Pacific Time", LA)
        );
        assert_eq!(one(&idx, "seattle").label, "Seattle");
        assert_eq!(one(&idx, "big apple").name, NY);
        assert_eq!(one(&idx, "utc").name, "UTC");
        let plus = one(&idx, "utc+5:30");
        assert_eq!(plus.label, "UTC+5:30");
        assert_eq!(plus.tz.to_offset(Timestamp::UNIX_EPOCH).seconds(), 19_800);
        assert_eq!(
            one(&idx, "gmt-3")
                .tz
                .to_offset(Timestamp::UNIX_EPOCH)
                .seconds(),
            -10_800
        );
        assert_eq!(one(&idx, "utc+0545").label, "UTC+5:45");
        assert!(resolve_in(&idx, "utc+15", Timestamp::now()).is_none());
        assert!(resolve_in(&idx, "atlantis", Timestamp::now()).is_none());
    }

    #[test]
    fn single_offset_country_is_one_clock() {
        let idx = sample_index();
        // Berlin and Busingen share an offset: one clock, labelled with the country.
        let de = one(&idx, "germany");
        assert_eq!(
            (de.label.as_str(), de.name.as_str()),
            ("Germany", "Europe/Berlin")
        );
        assert_eq!(
            one(&idx, "argentina").name,
            "America/Argentina/Buenos_Aires"
        );
    }

    #[test]
    fn multi_zone_country_lists_one_city_per_offset() {
        let idx = sample_index();
        // December: Denver and Phoenix are both UTC-7, so one clock (Denver) stands for both.
        let Some(Place::Many { country, zones }) =
            resolve_in(&idx, "usa", ts("2026-12-09T12:00:00Z"))
        else {
            panic!("usa should list several zones");
        };
        assert_eq!(country, "United States");
        let names: Vec<&str> = zones.iter().map(|z| z.label.as_str()).collect();
        assert_eq!(
            names,
            ["Honolulu", "Los Angeles", "Denver", "Chicago", "New York"]
        );
        // July: Arizona (no DST) leaves Denver and shares Los Angeles' clock instead.
        let Some(Place::Many { zones, .. }) =
            resolve_in(&idx, "united states", ts("2026-07-09T12:00:00Z"))
        else {
            panic!("united states should list several zones");
        };
        let names: Vec<&str> = zones.iter().map(|z| z.label.as_str()).collect();
        assert_eq!(
            names,
            ["Honolulu", "Los Angeles", "Denver", "Chicago", "New York"]
        );
    }

    #[test]
    fn bundled_tables_cover_countries_and_cities_without_a_zoneinfo_dir() {
        let names: Vec<String> = jiff::tz::db()
            .available()
            .map(|n| n.as_str().to_owned())
            .collect();
        let idx = build_index(&names, BUNDLED_ISO3166_TAB, BUNDLED_ZONE_TAB);
        match resolve_in(&idx, "usa", ts("2026-12-09T12:00:00Z")) {
            Some(Place::Many { zones, .. }) => assert!(zones.len() >= 4, "{zones:?}"),
            other => panic!("usa: {other:?}"),
        }
        assert_eq!(one(&idx, "phnom penh").name, "Asia/Phnom_Penh");
        assert_eq!(one(&idx, "germany").name, "Europe/Berlin");
    }

    #[test]
    fn country_name_variants_from_iso3166() {
        let idx = sample_index();
        assert!(matches!(
            lookup_target(&idx, "south korea"),
            Some(Target::Country("KR"))
        ));
        assert!(matches!(
            lookup_target(&idx, "korea"),
            Some(Target::Country("KR"))
        ));
        assert!(matches!(
            lookup_target(&idx, "america"),
            Some(Target::Country("US"))
        ));
    }

    #[test]
    fn primary_city_of_multi_zone_country() {
        let idx = sample_index();
        let us = idx.countries.get("US").unwrap();
        assert_eq!(us.main_zone().unwrap().iana, NY);
        let mn = idx.countries.get("MN").unwrap();
        assert_eq!(mn.main_zone().unwrap().iana, "Asia/Ulaanbaatar");
    }

    #[test]
    fn real_system_tables_load() {
        // Every Mac and most Linux boxes ship zone.tab; skip quietly elsewhere.
        if zoneinfo_dir().is_none() {
            return;
        }
        let idx = index();
        assert!(idx.countries.len() > 200, "{}", idx.countries.len());
        assert!(idx.cities.len() > 300, "{}", idx.cities.len());
        for q in [
            "kabul",
            "nuuk",
            "port of spain",
            "brazil",
            "russia",
            "kenya",
            "south korea",
            "ulaanbaatar",
            "asia/tokyo",
        ] {
            assert!(resolve(q, Timestamp::now()).is_some(), "{q}");
        }
        let Some(Place::Many { zones, .. }) = resolve("australia", ts("2026-12-09T12:00:00Z"))
        else {
            panic!("australia should list several zones");
        };
        assert!(zones.iter().any(|z| z.name == "Australia/Sydney"));
        assert!(zones.iter().any(|z| z.name == "Australia/Perth"));
        assert!(zones.len() <= 8);
        assert_eq!(resolve_one("brazil").unwrap().name, "America/Sao_Paulo");
        assert_eq!(resolve_one("canada").unwrap().name, "America/Toronto");
    }
}
