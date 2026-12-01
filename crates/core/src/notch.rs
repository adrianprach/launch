//! Virtual-notch preferences (WS 13), stored under `UserPrefs::notch`.

use serde::{Deserialize, Serialize};

/// Which displays show the virtual notch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchDisplays {
    #[default]
    BuiltIn,
    All,
}

/// How the expanded panel opens from the collapsed shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchOpenOn {
    #[default]
    Hover,
    Click,
}

/// What a display without a hardware notch shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchWithoutNotch {
    #[default]
    FloatingPill,
    Hide,
}

pub const DEFAULT_NOTCH_SHORTCUT: &str = "alt+shift+space";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotchSettings {
    pub enabled: bool,
    pub displays: NotchDisplays,
    pub open_on: NotchOpenOn,
    /// Accelerator for the panel; empty = unbound.
    pub shortcut: String,
    pub show_caffeinate: bool,
    pub show_copies: bool,
    pub show_snippets: bool,
    pub without_notch: NotchWithoutNotch,
}

impl Default for NotchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            displays: NotchDisplays::BuiltIn,
            open_on: NotchOpenOn::Hover,
            shortcut: DEFAULT_NOTCH_SHORTCUT.to_owned(),
            show_caffeinate: true,
            show_copies: true,
            show_snippets: false,
            without_notch: NotchWithoutNotch::FloatingPill,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let s: NotchSettings = serde_json::from_str(r#"{"open_on":"click"}"#).expect("parse");
        assert_eq!(s.open_on, NotchOpenOn::Click);
        assert!(s.enabled && s.show_caffeinate && s.show_copies && !s.show_snippets);
        assert_eq!(s.shortcut, DEFAULT_NOTCH_SHORTCUT);
        assert_eq!(s.without_notch, NotchWithoutNotch::FloatingPill);
    }

    #[test]
    fn round_trips_snake_case() {
        let s = NotchSettings {
            displays: NotchDisplays::All,
            without_notch: NotchWithoutNotch::Hide,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("json");
        assert!(json.contains("\"all\"") && json.contains("\"hide\""));
        assert_eq!(
            serde_json::from_str::<NotchSettings>(&json).expect("parse"),
            s
        );
    }
}
