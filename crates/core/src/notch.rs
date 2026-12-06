//! Virtual-notch preferences, stored under `UserPrefs::notch`.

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

/// Screen edge where the virtual notch / taskbar docks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchPosition {
    #[default]
    Top,
    Left,
    Right,
    Bottom,
}

/// Alignment along the chosen screen edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchAlignment {
    Start,
    #[default]
    Center,
    End,
}

/// What a display without a hardware notch shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchWithoutNotch {
    #[default]
    FloatingPill,
    EdgeBar,
    Hide,
}

pub const DEFAULT_NOTCH_SHORTCUT: &str = "alt+shift+space";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotchSettings {
    pub enabled: bool,
    pub displays: NotchDisplays,
    pub open_on: NotchOpenOn,
    /// Screen edge for the virtual notch or side taskbar.
    pub position: NotchPosition,
    /// Alignment along the screen edge (`Top`/`Bottom` -> Left/Center/Right; `Left`/`Right` -> Top/Center/Bottom).
    pub alignment: NotchAlignment,
    /// Accelerator for the panel; empty = unbound.
    pub shortcut: String,
    pub show_caffeinate: bool,
    pub show_copies: bool,
    pub show_snippets: bool,
    /// Volume and (through BetterDisplay) display brightness sliders in the panel.
    pub show_media: bool,
    pub without_notch: NotchWithoutNotch,
}

impl Default for NotchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            displays: NotchDisplays::BuiltIn,
            open_on: NotchOpenOn::Hover,
            position: NotchPosition::Top,
            alignment: NotchAlignment::Center,
            shortcut: DEFAULT_NOTCH_SHORTCUT.to_owned(),
            show_caffeinate: true,
            show_copies: true,
            show_snippets: false,
            show_media: true,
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
        assert_eq!(s.position, NotchPosition::Top);
        assert_eq!(s.alignment, NotchAlignment::Center);
        assert!(s.enabled && s.show_caffeinate && s.show_copies && !s.show_snippets);
        assert!(s.show_media, "sound and brightness are on by default");
        assert_eq!(s.shortcut, DEFAULT_NOTCH_SHORTCUT);
        assert_eq!(s.without_notch, NotchWithoutNotch::FloatingPill);
    }

    #[test]
    fn round_trips_snake_case() {
        let s = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Left,
            alignment: NotchAlignment::End,
            without_notch: NotchWithoutNotch::EdgeBar,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("json");
        assert!(
            json.contains("\"all\"")
                && json.contains("\"left\"")
                && json.contains("\"end\"")
                && json.contains("\"edge_bar\"")
        );
        assert_eq!(
            serde_json::from_str::<NotchSettings>(&json).expect("parse"),
            s
        );
    }
}
