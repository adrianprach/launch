//! Hyprland settings changed from Launch: gaps, borders, blur, opacity, input and so on, read
//! with `j/getoption` and set live with `eval hl.config({ … })`. The user's config files are
//! never edited: Launch remembers what was changed here and sets it again when it starts and
//! after each config reload, until it's reset.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::{option_flag, option_number, query};

/// What values an option takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Toggle,
    Number {
        step: f32,
        min: f32,
        max: f32,
    },
    /// `(Lua value, name)`.
    Choice(&'static [(&'static str, &'static str)]),
}

/// One option on the Hyprland Settings screen.
#[derive(Debug, PartialEq)]
pub struct HyprOption {
    /// As `hl.config` takes it (`decoration.blur.size`).
    pub key: &'static str,
    pub title: &'static str,
    pub section: &'static str,
    pub kind: Kind,
}

const fn toggle(key: &'static str, title: &'static str, section: &'static str) -> HyprOption {
    HyprOption {
        key,
        title,
        section,
        kind: Kind::Toggle,
    }
}

const fn number(
    key: &'static str,
    title: &'static str,
    section: &'static str,
    (step, min, max): (f32, f32, f32),
) -> HyprOption {
    HyprOption {
        key,
        title,
        section,
        kind: Kind::Number { step, min, max },
    }
}

const fn choice(
    key: &'static str,
    title: &'static str,
    section: &'static str,
    values: &'static [(&'static str, &'static str)],
) -> HyprOption {
    HyprOption {
        key,
        title,
        section,
        kind: Kind::Choice(values),
    }
}

const WINDOWS: &str = "Windows";
const EFFECTS: &str = "Effects";
const INPUT: &str = "Mouse & Keyboard";
const TOUCHPAD: &str = "Touchpad";
const DISPLAY: &str = "Display";

pub static OPTIONS: &[HyprOption] = &[
    choice(
        "general.layout",
        "Window Layout",
        WINDOWS,
        &[
            ("\"dwindle\"", "Dwindle"),
            ("\"master\"", "Master"),
            ("\"scrolling\"", "Scrolling"),
            ("\"monocle\"", "Monocle"),
        ],
    ),
    number(
        "general.gaps_in",
        "Gaps Between Windows",
        WINDOWS,
        (1.0, 0.0, 100.0),
    ),
    number(
        "general.gaps_out",
        "Gaps at Screen Edges",
        WINDOWS,
        (2.0, 0.0, 200.0),
    ),
    number(
        "general.border_size",
        "Border Width",
        WINDOWS,
        (1.0, 0.0, 20.0),
    ),
    number(
        "decoration.rounding",
        "Corner Rounding",
        WINDOWS,
        (1.0, 0.0, 50.0),
    ),
    toggle(
        "general.resize_on_border",
        "Resize by Dragging Borders",
        WINDOWS,
    ),
    toggle("general.snap.enabled", "Snap Floating Windows", WINDOWS),
    toggle("misc.focus_on_activate", "Let Apps Take Focus", WINDOWS),
    toggle("animations.enabled", "Animations", EFFECTS),
    toggle("decoration.blur.enabled", "Blur", EFFECTS),
    number(
        "decoration.blur.size",
        "Blur Size",
        EFFECTS,
        (1.0, 1.0, 30.0),
    ),
    number(
        "decoration.blur.passes",
        "Blur Passes",
        EFFECTS,
        (1.0, 1.0, 8.0),
    ),
    toggle("decoration.shadow.enabled", "Shadows", EFFECTS),
    number(
        "decoration.active_opacity",
        "Focused Window Opacity",
        EFFECTS,
        (0.05, 0.1, 1.0),
    ),
    number(
        "decoration.inactive_opacity",
        "Other Windows Opacity",
        EFFECTS,
        (0.05, 0.1, 1.0),
    ),
    toggle("decoration.dim_inactive", "Dim Other Windows", EFFECTS),
    choice(
        "input.follow_mouse",
        "Focus Follows Mouse",
        INPUT,
        &[
            ("0", "Off"),
            ("1", "On"),
            ("2", "Scroll only"),
            ("3", "Detached"),
        ],
    ),
    number("input.sensitivity", "Mouse Speed", INPUT, (0.1, -1.0, 1.0)),
    choice(
        "input.accel_profile",
        "Mouse Acceleration",
        INPUT,
        &[
            ("\"\"", "Default"),
            ("\"flat\"", "Flat (off)"),
            ("\"adaptive\"", "Adaptive"),
        ],
    ),
    toggle("input.natural_scroll", "Natural Scrolling", INPUT),
    number(
        "input.repeat_rate",
        "Key Repeat Rate",
        INPUT,
        (5.0, 1.0, 100.0),
    ),
    number(
        "input.repeat_delay",
        "Key Repeat Delay (ms)",
        INPUT,
        (50.0, 100.0, 2000.0),
    ),
    toggle("input.numlock_by_default", "Num Lock at Start", INPUT),
    toggle(
        "input.touchpad.natural_scroll",
        "Touchpad Natural Scrolling",
        TOUCHPAD,
    ),
    toggle("input.touchpad.tap_to_click", "Tap to Click", TOUCHPAD),
    toggle(
        "input.touchpad.disable_while_typing",
        "Touchpad Off While Typing",
        TOUCHPAD,
    ),
    choice(
        "misc.vrr",
        "Variable Refresh Rate",
        DISPLAY,
        &[
            ("0", "Off"),
            ("1", "On"),
            ("2", "Fullscreen only"),
            ("3", "Fullscreen games and video"),
        ],
    ),
    number(
        "cursor.inactive_timeout",
        "Hide Idle Cursor After (s)",
        DISPLAY,
        (1.0, 0.0, 60.0),
    ),
    toggle(
        "cursor.hide_on_key_press",
        "Hide Cursor While Typing",
        DISPLAY,
    ),
];

pub fn option(key: &str) -> Option<&'static HyprOption> {
    OPTIONS.iter().find(|o| o.key == key)
}

impl HyprOption {
    /// The value in a `getoption` reply, as Lua.
    fn value_from(&self, reply: &str) -> Option<String> {
        match self.kind {
            Kind::Toggle => option_flag(reply).map(|on| on.to_string()),
            Kind::Number { .. } => option_number(reply).map(number_text),
            Kind::Choice(values) => {
                let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
                let lua = match v.get("str").and_then(serde_json::Value::as_str) {
                    // How Hyprland prints an empty string.
                    Some("[[EMPTY]]") => "\"\"".to_owned(),
                    Some(s) => format!("\"{s}\""),
                    None => number_text(option_number(reply)?),
                };
                values.iter().any(|(value, _)| *value == lua).then_some(lua)
            }
        }
    }

    /// Whether `value` is one this option can have: what comes from the prefs file goes into
    /// Lua, so nothing else is let through.
    fn accepts(&self, value: &str) -> bool {
        match self.kind {
            Kind::Toggle => matches!(value, "true" | "false"),
            Kind::Number { min, max, .. } => value
                .parse::<f32>()
                .is_ok_and(|n| n.is_finite() && (min..=max).contains(&n)),
            Kind::Choice(values) => values.iter().any(|(v, _)| *v == value),
        }
    }

    /// The value after `value`: the other state, one step up or down, or the next choice.
    pub fn stepped(&self, value: &str, up: bool) -> String {
        match self.kind {
            Kind::Toggle => (value != "true").to_string(),
            Kind::Number { step, min, max } => {
                let now = value.parse::<f32>().unwrap_or(min);
                let next = if up { now + step } else { now - step };
                // Steps of 0.05 and 0.1 stay on round numbers.
                number_text(((next * 100.0).round() / 100.0).clamp(min, max))
            }
            Kind::Choice(values) => {
                let n = values.len();
                let at = values
                    .iter()
                    .position(|(v, _)| *v == value)
                    .unwrap_or(n - 1);
                values[(at + if up { 1 } else { n - 1 }) % n].0.to_owned()
            }
        }
    }

    /// The value in words.
    pub fn label(&self, value: &str) -> String {
        match self.kind {
            Kind::Toggle => if value == "true" { "On" } else { "Off" }.to_owned(),
            Kind::Number { .. } => value.to_owned(),
            Kind::Choice(values) => values
                .iter()
                .find(|(v, _)| *v == value)
                .map_or(value, |(_, name)| name)
                .to_owned(),
        }
    }

    /// The line for the user's own config.
    pub fn lua_line(&self, value: &str) -> String {
        format!("hl.config({{ [\"{}\"] = {value} }})", self.key)
    }
}

fn number_text(n: f32) -> String {
    let rounded = (f64::from(n) * 100.0).round() / 100.0;
    // `-0` reads oddly.
    if rounded == 0.0 {
        "0".to_owned()
    } else {
        rounded.to_string()
    }
}

/// Every option this Hyprland knows, with its current value.
pub fn current() -> Vec<(&'static HyprOption, String)> {
    let request = OPTIONS
        .iter()
        .map(|o| format!("j/getoption {}", o.key.replace('.', ":")))
        .collect::<Vec<_>>()
        .join(";");
    parse_current(&query(&format!("[[BATCH]]{request}")).unwrap_or_default())
}

/// Reads the batch's replies one by one: an option an older or newer Hyprland doesn't have
/// answers with plain text, which is skipped.
fn parse_current(reply: &str) -> Vec<(&'static HyprOption, String)> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for part in reply.split("{\"option\"").skip(1) {
        let Some(end) = part.find('}') else { continue };
        let json = format!("{{\"option\"{}", &part[..=end]);
        let name = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| Some(v.get("option")?.as_str()?.replace(':', ".")));
        if let Some(name) = name {
            found.insert(name, json);
        }
    }
    OPTIONS
        .iter()
        .filter_map(|o| Some((o, o.value_from(found.get(o.key)?)?)))
        .collect()
}

/// The options changed from Launch, as set by [`set_overrides`].
static OVERRIDES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn overrides() -> std::sync::MutexGuard<'static, BTreeMap<String, String>> {
    OVERRIDES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tells this module which options the prefs hold.
pub fn set_overrides(options: &BTreeMap<String, String>) {
    overrides().clone_from(options);
}

/// Sets one option in the running Hyprland.
pub fn set(option: &HyprOption, value: &str) -> Result<(), String> {
    if !option.accepts(value) {
        return Err(format!("{} can't be {value}", option.title));
    }
    super::eval(&option.lua_line(value))
}

/// Sets every remembered option again: at start and after a config reload.
pub fn reapply() {
    let lua = apply_script(&overrides());
    if let Some(lua) = lua
        && let Err(err) = super::eval(&lua)
    {
        eprintln!("launch: Hyprland settings: {err}");
    }
}

fn apply_script(options: &BTreeMap<String, String>) -> Option<String> {
    let lines: Vec<String> = options
        .iter()
        .filter_map(|(key, value)| option(key).filter(|o| o.accepts(value)).map(|o| (o, value)))
        // On its own, so one option a newer Hyprland dropped doesn't stop the others.
        .map(|(o, value)| format!("pcall(function() {} end)", o.lua_line(value)))
        .collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// Sample values for headless scenes and tests.
pub fn sample() -> Vec<(&'static HyprOption, String)> {
    parse_current(
        r#"{"option": "general:layout", "str": "dwindle", "set": true }
           {"option": "general:gaps_in", "css": "5 5 5 5", "set": true }
           {"option": "decoration:rounding", "int": 10, "set": true }
           no such option
           {"option": "decoration:blur:enabled", "bool": true, "set": true }
           {"option": "decoration:active_opacity", "float": 0.950000, "set": true }
           {"option": "input:accel_profile", "str": "[[EMPTY]]", "set": false }"#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_step_and_read_as_words() {
        let values: BTreeMap<&str, String> =
            sample().into_iter().map(|(o, v)| (o.key, v)).collect();
        assert_eq!(values.len(), 6);
        assert_eq!(values["general.layout"], "\"dwindle\"");
        assert_eq!(values["general.gaps_in"], "5");
        assert_eq!(values["decoration.active_opacity"], "0.95");
        assert_eq!(values["input.accel_profile"], "\"\"");

        let step = |key: &str, value: &str, up| option(key).unwrap().stepped(value, up);
        assert_eq!(step("general.gaps_in", "5", true), "6");
        assert_eq!(step("general.gaps_in", "0", false), "0");
        assert_eq!(step("decoration.active_opacity", "0.95", true), "1");
        assert_eq!(step("input.sensitivity", "0.1", false), "0");
        assert_eq!(step("decoration.blur.enabled", "true", true), "false");
        assert_eq!(step("general.layout", "\"dwindle\"", true), "\"master\"");
        assert_eq!(step("general.layout", "\"dwindle\"", false), "\"monocle\"");
        assert_eq!(option("misc.vrr").unwrap().label("2"), "Fullscreen only");
    }

    #[test]
    fn only_known_options_and_values_reach_lua() {
        let options = BTreeMap::from(
            [
                ("general.gaps_in", "8"),
                ("general.gaps_out", "8 }) os.execute('x') --"),
                ("general.made_up", "1"),
                ("misc.vrr", "9"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        assert_eq!(
            apply_script(&options).as_deref(),
            Some("pcall(function() hl.config({ [\"general.gaps_in\"] = 8 }) end)")
        );
        assert_eq!(apply_script(&BTreeMap::new()), None);
    }

    #[test]
    fn keys_are_unique() {
        for o in OPTIONS {
            assert_eq!(
                OPTIONS.iter().filter(|x| x.key == o.key).count(),
                1,
                "{}",
                o.key
            );
        }
    }
}
