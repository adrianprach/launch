//! Sleep Schedule routines: "at 23:30 on weeknights, quit the browsers, pause the music and put
//! the computer to sleep". Plain data saved in `settings.json`; the app crate runs them.

use serde::{Deserialize, Serialize};

/// What a routine does once its apps are closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineAction {
    #[default]
    Sleep,
    /// Lock the screen (Linux, Windows) or start the screen saver (macOS, which locks when
    /// "Require password" is on).
    Lock,
    /// Only quit apps and pause music.
    Nothing,
}

impl RoutineAction {
    pub const ALL: [RoutineAction; 3] = [Self::Sleep, Self::Lock, Self::Nothing];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sleep => "Sleep",
            Self::Lock => {
                if cfg!(target_os = "macos") {
                    "Screen saver"
                } else {
                    "Lock"
                }
            }
            Self::Nothing => "Just close apps",
        }
    }
}

/// A browser the "Quit browsers" option closes, matched by bundle ID (macOS), or by app or
/// executable name elsewhere (case-insensitive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownBrowser {
    pub name: &'static str,
    pub bundle_id: &'static str,
    /// Other names the app's process goes by (Linux executables, Windows `.exe` stems).
    pub aliases: &'static [&'static str],
}

/// Browsers closed by "Quit browsers".
pub const KNOWN_BROWSERS: &[KnownBrowser] = &[
    KnownBrowser {
        name: "Zen",
        bundle_id: "app.zen-browser.zen",
        aliases: &["zen", "zen-browser", "zen browser"],
    },
    KnownBrowser {
        name: "Google Chrome",
        bundle_id: "com.google.Chrome",
        aliases: &["chrome", "google-chrome", "google-chrome-stable"],
    },
    KnownBrowser {
        name: "Brave Browser",
        bundle_id: "com.brave.Browser",
        aliases: &["brave", "brave-browser"],
    },
    KnownBrowser {
        name: "Safari",
        bundle_id: "com.apple.Safari",
        aliases: &[],
    },
    KnownBrowser {
        name: "Arc",
        bundle_id: "company.thebrowser.Browser",
        aliases: &[],
    },
    KnownBrowser {
        name: "Firefox",
        bundle_id: "org.mozilla.firefox",
        aliases: &["firefox"],
    },
    KnownBrowser {
        name: "Microsoft Edge",
        bundle_id: "com.microsoft.edgemac",
        aliases: &["msedge", "microsoft-edge", "microsoft-edge-stable", "edge"],
    },
    KnownBrowser {
        name: "Vivaldi",
        bundle_id: "com.vivaldi.Vivaldi",
        aliases: &["vivaldi", "vivaldi-stable"],
    },
    KnownBrowser {
        name: "Opera",
        bundle_id: "com.operasoftware.Opera",
        aliases: &["opera"],
    },
    KnownBrowser {
        name: "Chromium",
        bundle_id: "org.chromium.Chromium",
        aliases: &["chromium", "chromium-browser"],
    },
];

pub const MAX_SLEEP_ROUTINES: usize = 12;
pub const MAX_ROUTINE_WARN_MINUTES: u32 = 30;
/// Longest "run first" entry kept (a Shortcut name, command line or path).
pub const MAX_RUN_FIRST_CHARS: usize = 1000;

/// Days of the week as a bit set, Monday = bit 0 … Sunday = bit 6.
pub const EVERY_DAY: u8 = 0b111_1111;
pub const WEEKNIGHTS: u8 = 0b001_1111; // Mon–Fri
pub const WEEKENDS: u8 = 0b110_0000;

/// One scheduled routine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SleepRoutine {
    /// Stable id (unique among routines), used to remember skips and snoozes.
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// Days it runs ([`EVERY_DAY`] bits, Monday = bit 0).
    pub days: u8,
    pub hour: u8,
    pub minute: u8,
    /// Quit every browser in [`KNOWN_BROWSERS`].
    pub quit_browsers: bool,
    /// More apps to quit, by name or bundle ID ("Slack", "com.spotify.client").
    pub quit_apps: Vec<String>,
    /// Pause whatever Music, Spotify or YouTube Music is playing.
    pub pause_music: bool,
    /// Force quit apps that are still open after the grace period (unsaved work is lost).
    pub force_quit: bool,
    /// Runs before anything is quit; empty = nothing. macOS: a Shortcut's name. Linux: a shell
    /// command line. Windows: a `.cmd` / `.bat` file (or anything the shell can open).
    pub run_first: String,
    pub action: RoutineAction,
    /// Minutes of warning (notch countdown) before it runs; 0 runs without warning.
    pub warn_minutes: u32,
}

impl Default for SleepRoutine {
    fn default() -> Self {
        Self {
            id: 1,
            name: "Bedtime".to_owned(),
            enabled: true,
            days: EVERY_DAY,
            hour: 23,
            minute: 30,
            quit_browsers: true,
            quit_apps: Vec::new(),
            pause_music: true,
            force_quit: false,
            run_first: String::new(),
            action: RoutineAction::Sleep,
            warn_minutes: 5,
        }
    }
}

impl SleepRoutine {
    pub fn has_run_first(&self) -> bool {
        !self.run_first.trim().is_empty()
    }

    /// A short name for the "run first" step: the Shortcut name, or a script's file name.
    pub fn run_first_label(&self) -> String {
        let raw = self.run_first.trim();
        let last = raw
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(raw)
            .trim_matches(['\'', '"']);
        let label = if last.is_empty() { raw } else { last };
        if label.chars().count() > 28 {
            label.chars().take(27).collect::<String>() + "…"
        } else {
            label.to_owned()
        }
    }

    /// Whether it runs on `weekday` (Monday = 0 … Sunday = 6).
    pub fn runs_on(&self, weekday: u8) -> bool {
        weekday < 7 && self.days & (1 << weekday) != 0
    }

    pub fn display_name(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() { "Routine" } else { name }
    }

    /// "Every day", "Weeknights", "Weekends", "Mon, Wed, Fri" or "Never".
    pub fn days_label(&self) -> String {
        match self.days & EVERY_DAY {
            EVERY_DAY => "Every day".to_owned(),
            WEEKNIGHTS => "Weeknights".to_owned(),
            WEEKENDS => "Weekends".to_owned(),
            0 => "Never".to_owned(),
            bits => {
                const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                NAMES
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| bits & (1 << i) != 0)
                    .map(|(_, n)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
    }

    /// "Quit browsers, Slack · pause music · sleep": what it does, for subtitles.
    pub fn summary(&self) -> String {
        let mut quits: Vec<String> = Vec::new();
        if self.quit_browsers {
            quits.push("browsers".to_owned());
        }
        quits.extend(self.quit_apps.iter().cloned());
        let mut parts = Vec::new();
        if self.has_run_first() {
            parts.push(format!("run “{}”", self.run_first_label()));
        }
        if !quits.is_empty() {
            parts.push(format!(
                "{} {}",
                if self.force_quit {
                    "force quit"
                } else {
                    "quit"
                },
                quits.join(", ")
            ));
        }
        if self.pause_music {
            parts.push("pause music".to_owned());
        }
        match self.action {
            RoutineAction::Sleep => parts.push("sleep".to_owned()),
            RoutineAction::Lock => parts.push(RoutineAction::Lock.label().to_lowercase()),
            RoutineAction::Nothing => {}
        }
        if parts.is_empty() {
            return "Does nothing yet".to_owned();
        }
        let mut s = parts.join(" · ");
        if let Some(first) = s.get(..1) {
            s = first.to_uppercase() + &s[1..];
        }
        s
    }
}

/// Valid fields, unique ids, at most [`MAX_SLEEP_ROUTINES`].
pub fn sanitized_sleep_routines(list: Vec<SleepRoutine>) -> Vec<SleepRoutine> {
    let mut out: Vec<SleepRoutine> = Vec::new();
    for mut r in list {
        if out.len() == MAX_SLEEP_ROUTINES {
            break;
        }
        r.hour = r.hour.min(23);
        r.minute = r.minute.min(59);
        r.days &= EVERY_DAY;
        r.warn_minutes = r.warn_minutes.min(MAX_ROUTINE_WARN_MINUTES);
        r.name = r.name.trim().chars().take(60).collect();
        r.run_first = r
            .run_first
            .trim()
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .take(MAX_RUN_FIRST_CHARS)
            .collect();
        r.quit_apps = r
            .quit_apps
            .iter()
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty())
            .take(30)
            .collect();
        if r.id == 0 || out.iter().any(|o| o.id == r.id) {
            r.id = out.iter().map(|o| o.id).max().unwrap_or(0) + 1;
        }
        out.push(r);
    }
    out
}

/// A fresh id for a new routine.
pub fn next_routine_id(list: &[SleepRoutine]) -> u64 {
    list.iter().map(|r| r.id).max().unwrap_or(0) + 1
}

/// Parses "23:30", "2330", "11:30pm", "11pm", "7" into (hour, minute).
pub fn parse_routine_time(input: &str) -> Option<(u8, u8)> {
    let s = input.trim().to_ascii_lowercase().replace(' ', "");
    let (body, meridiem) = if let Some(b) = s.strip_suffix("am") {
        (b, Some(false))
    } else if let Some(b) = s.strip_suffix("pm") {
        (b, Some(true))
    } else {
        (s.as_str(), None)
    };
    let (h, m) = if let Some((h, m)) = body.split_once([':', '.']) {
        (h, m)
    } else if body.len() > 2 {
        body.split_at(body.len() - 2)
    } else {
        (body, "0")
    };
    if h.is_empty() || m.is_empty() || m.len() > 2 || h.len() > 2 {
        return None;
    }
    let mut hour: u8 = h.parse().ok()?;
    let minute: u8 = m.parse().ok()?;
    if minute > 59 {
        return None;
    }
    match meridiem {
        Some(pm) => {
            if hour == 0 || hour > 12 {
                return None;
            }
            hour %= 12;
            if pm {
                hour += 12;
            }
        }
        None if hour > 23 => return None,
        None => {}
    }
    Some((hour, minute))
}

/// Whether a running app is a target of `routine`: a known browser (when on), or one of the
/// listed names / bundle IDs. `exe` is the process's executable name, when known.
pub fn routine_targets_app(
    routine: &SleepRoutine,
    name: &str,
    bundle_id: Option<&str>,
    exe: Option<&str>,
) -> bool {
    let eq = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let exe_stem = exe.map(|e| {
        let e = e.rsplit(['/', '\\']).next().unwrap_or(e);
        [".exe", ".EXE", ".app", ".desktop"]
            .iter()
            .find_map(|suffix| e.strip_suffix(suffix))
            .unwrap_or(e)
    });
    let name_matches = |want: &str| {
        eq(name, want)
            || bundle_id.is_some_and(|b| eq(b, want))
            || exe_stem.is_some_and(|e| eq(e, want))
    };
    if routine.quit_browsers
        && KNOWN_BROWSERS.iter().any(|b| {
            bundle_id.is_some_and(|id| eq(id, b.bundle_id))
                || name_matches(b.name)
                || b.aliases.iter().any(|a| name_matches(a))
        })
    {
        return true;
    }
    // "slack.exe" in the list matches as "slack", like the process's own `.exe` above.
    routine.quit_apps.iter().any(|want| {
        let want = want.trim();
        let stem = want
            .len()
            .checked_sub(4)
            .filter(|&at| want.is_char_boundary(at) && want[at..].eq_ignore_ascii_case(".exe"))
            .map_or(want, |at| &want[..at]);
        !stem.is_empty() && name_matches(stem)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse_routine_time("23:30"), Some((23, 30)));
        assert_eq!(parse_routine_time("2330"), Some((23, 30)));
        assert_eq!(parse_routine_time("930"), Some((9, 30)));
        assert_eq!(parse_routine_time("11:30 pm"), Some((23, 30)));
        assert_eq!(parse_routine_time("11pm"), Some((23, 0)));
        assert_eq!(parse_routine_time("12am"), Some((0, 0)));
        assert_eq!(parse_routine_time("7"), Some((7, 0)));
        assert_eq!(parse_routine_time("24:00"), None);
        assert_eq!(parse_routine_time("13pm"), None);
        assert_eq!(parse_routine_time("10:75"), None);
        assert_eq!(parse_routine_time(""), None);
    }

    #[test]
    fn days_labels() {
        let mut r = SleepRoutine::default();
        assert_eq!(r.days_label(), "Every day");
        r.days = WEEKNIGHTS;
        assert_eq!(r.days_label(), "Weeknights");
        r.days = 0b000_0101;
        assert_eq!(r.days_label(), "Mon, Wed");
        assert!(r.runs_on(0) && !r.runs_on(1) && r.runs_on(2));
    }

    #[test]
    fn targets_browsers_and_listed_apps() {
        let mut r = SleepRoutine {
            quit_apps: vec!["Slack".to_owned()],
            ..SleepRoutine::default()
        };
        assert!(routine_targets_app(
            &r,
            "Zen",
            Some("app.zen-browser.zen"),
            None
        ));
        assert!(routine_targets_app(
            &r,
            "Brave Browser",
            Some("com.brave.Browser"),
            None
        ));
        assert!(routine_targets_app(
            &r,
            "google-chrome",
            None,
            Some("/opt/google/chrome/chrome")
        ));
        assert!(routine_targets_app(
            &r,
            "chrome",
            None,
            Some("C:\\x\\chrome.exe")
        ));
        assert!(routine_targets_app(
            &r,
            "Whatever",
            None,
            Some("/Applications/Zen.app")
        ));
        assert!(routine_targets_app(
            &r,
            "Slack",
            Some("com.tinyspeck.slackmacgap"),
            None
        ));
        assert!(!routine_targets_app(
            &r,
            "Terminal",
            Some("com.apple.Terminal"),
            None
        ));
        r.quit_apps = vec!["Code.EXE".to_owned()];
        assert!(routine_targets_app(
            &r,
            "Visual Studio Code",
            None,
            Some("C:\\Users\\x\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe")
        ));
        r.quit_apps = vec![".exe".to_owned()];
        assert!(!routine_targets_app(&r, "", None, None));
        r.quit_browsers = false;
        assert!(!routine_targets_app(
            &r,
            "Zen",
            Some("app.zen-browser.zen"),
            None
        ));
    }

    #[test]
    fn sanitizes() {
        let a = SleepRoutine {
            id: 3,
            hour: 99,
            warn_minutes: 500,
            quit_apps: vec![" ".to_owned(), " Slack ".to_owned()],
            ..SleepRoutine::default()
        };
        let list = sanitized_sleep_routines(vec![a.clone(), a]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].hour, 23);
        assert_eq!(list[0].warn_minutes, MAX_ROUTINE_WARN_MINUTES);
        assert_eq!(list[0].quit_apps, vec!["Slack".to_owned()]);
        assert_ne!(list[0].id, list[1].id);
    }

    #[test]
    fn summary_reads_naturally() {
        let r = SleepRoutine::default();
        assert_eq!(r.summary(), "Quit browsers · pause music · sleep");
    }

    #[test]
    fn run_first_step() {
        let mut r = SleepRoutine {
            run_first: "  sh '/home/me/.local/share/launch/scripts/bedtime-1.sh'\n".to_owned(),
            pause_music: false,
            ..SleepRoutine::default()
        };
        assert_eq!(r.run_first_label(), "bedtime-1.sh");
        assert_eq!(r.summary(), "Run “bedtime-1.sh” · quit browsers · sleep");
        r = sanitized_sleep_routines(vec![r]).remove(0);
        assert!(!r.run_first.contains('\n'));
        r.run_first = "Wind Down".to_owned();
        assert_eq!(r.run_first_label(), "Wind Down");
        r.run_first = "C:\\Scripts\\a very long bedtime script name.cmd".to_owned();
        assert_eq!(r.run_first_label().chars().count(), 28);
        r.run_first = "   ".to_owned();
        assert!(!r.has_run_first());
    }
}
