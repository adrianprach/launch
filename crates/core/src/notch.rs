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

/// Colour variant for the virtual notch, derived from the active theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchColorVariant {
    #[default]
    Black,
    Theme,
    Tinted,
    Accent,
}

impl NotchColorVariant {
    pub const ALL: [NotchColorVariant; 4] = [Self::Black, Self::Theme, Self::Tinted, Self::Accent];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::Theme => "theme",
            Self::Tinted => "tinted",
            Self::Accent => "accent",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "black" => Some(Self::Black),
            "theme" => Some(Self::Theme),
            "tinted" => Some(Self::Tinted),
            "accent" => Some(Self::Accent),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Black => "Black",
            Self::Theme => "Theme",
            Self::Tinted => "Tinted",
            Self::Accent => "Accent",
        }
    }
}

pub const DEFAULT_NOTCH_SHORTCUT: &str = "alt+shift+space";
pub const DEFAULT_NIGHT_LIGHT_KELVIN: u32 = 4000;

/// A section of the expanded panel. People pick which ones it keeps and in what order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchWidget {
    /// The Caffeinate card, duration chips and "Display on".
    Caffeinate,
    /// The track Music or Spotify is playing, with artwork and transport buttons.
    NowPlaying,
    /// Upcoming Calendar.app events for the next few hours / days.
    Schedule,
    /// Volume and (through BetterDisplay) display brightness sliders.
    Sound,
    /// The quick-launch tiles.
    QuickLaunch,
    /// The "Last copied" row that pastes it.
    LastCopied,
}

/// Every widget, in the default order.
pub const NOTCH_WIDGETS: [NotchWidget; 6] = [
    NotchWidget::Caffeinate,
    NotchWidget::NowPlaying,
    NotchWidget::Schedule,
    NotchWidget::Sound,
    NotchWidget::QuickLaunch,
    NotchWidget::LastCopied,
];

impl NotchWidget {
    pub fn label(self) -> &'static str {
        match self {
            NotchWidget::Caffeinate => "Caffeinate controls",
            NotchWidget::NowPlaying => "Now playing",
            NotchWidget::Schedule => "Schedule",
            NotchWidget::Sound => "Sound and brightness",
            NotchWidget::QuickLaunch => "Quick launch tiles",
            NotchWidget::LastCopied => "Last copied",
        }
    }
}

/// A quick-launch tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchTile {
    Clipboard,
    Snippets,
    Notes,
    Quicklinks,
}

/// Every tile, in the default order.
pub const NOTCH_TILES: [NotchTile; 4] = [
    NotchTile::Clipboard,
    NotchTile::Snippets,
    NotchTile::Notes,
    NotchTile::Quicklinks,
];

/// One entry of an ordered, individually hideable list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NotchItem<T> {
    pub item: T,
    pub shown: bool,
}

/// `list` with duplicates dropped (first wins) and anything missing from `all` appended,
/// shown, in its default position order. Keeps old or hand-edited prefs usable.
fn normalized<T: Copy + PartialEq>(list: &[NotchItem<T>], all: &[T]) -> Vec<NotchItem<T>> {
    let mut out: Vec<NotchItem<T>> = Vec::with_capacity(all.len());
    for entry in list {
        if all.contains(&entry.item) && !out.iter().any(|e| e.item == entry.item) {
            out.push(*entry);
        }
    }
    for &item in all {
        if !out.iter().any(|e| e.item == item) {
            out.push(NotchItem { item, shown: true });
        }
    }
    out
}

/// Reads a widget or tile list, skipping entries this version doesn't know (one saved by a
/// newer Launch, or hand-edited) instead of failing, which would reset every notch setting.
fn known_items<'de, D, T>(d: D) -> Result<Vec<NotchItem<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry<T> {
        Known(NotchItem<T>),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(Vec::<Entry<T>>::deserialize(d)?
        .into_iter()
        .filter_map(|e| match e {
            Entry::Known(item) => Some(item),
            Entry::Unknown(_) => None,
        })
        .collect())
}

/// Reads an enum or value, falling back to `Default::default()` when encountering an unknown
/// variant from a newer Launch version or hand-edited file.
fn known_or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value<T> {
        Known(T),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(match Value::<T>::deserialize(d)? {
        Value::Known(v) => v,
        Value::Unknown(_) => T::default(),
    })
}

fn defaults<T: Copy>(all: &[T]) -> Vec<NotchItem<T>> {
    all.iter()
        .map(|&item| NotchItem { item, shown: true })
        .collect()
}

fn set_shown<T: Copy + PartialEq>(list: &mut Vec<NotchItem<T>>, all: &[T], item: T, shown: bool) {
    *list = normalized(list, all);
    if let Some(e) = list.iter_mut().find(|e| e.item == item) {
        e.shown = shown;
    }
}

/// Moves `item` one place up (`-1`) or down (`1`); returns whether it moved.
fn move_item<T: Copy + PartialEq>(
    list: &mut Vec<NotchItem<T>>,
    all: &[T],
    item: T,
    by: i32,
) -> bool {
    *list = normalized(list, all);
    let Some(at) = list.iter().position(|e| e.item == item) else {
        return false;
    };
    let to = at as i64 + i64::from(by);
    if to < 0 || to >= list.len() as i64 {
        return false;
    }
    list.swap(at, to as usize);
    true
}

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
    /// The panel's sections, in order, each shown or hidden.
    #[serde(deserialize_with = "known_items")]
    pub widgets: Vec<NotchItem<NotchWidget>>,
    /// The quick-launch tiles, in order, each shown or hidden.
    #[serde(deserialize_with = "known_items")]
    pub tiles: Vec<NotchItem<NotchTile>>,
    pub without_notch: NotchWithoutNotch,
    /// Colour variant derived from the active theme.
    #[serde(default, deserialize_with = "known_or_default")]
    pub color_variant: NotchColorVariant,
    /// Linux: opt-in fallback to hyprsunset gamma when there is no laptop backlight.
    pub hyprsunset_brightness: bool,
    /// Linux: target colour temperature (K) when night light is toggled on.
    pub night_light_kelvin: u32,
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
            widgets: defaults(&NOTCH_WIDGETS),
            tiles: defaults(&NOTCH_TILES),
            without_notch: NotchWithoutNotch::FloatingPill,
            color_variant: NotchColorVariant::Black,
            hyprsunset_brightness: false,
            night_light_kelvin: DEFAULT_NIGHT_LIGHT_KELVIN,
        }
    }
}

impl NotchSettings {
    /// Every widget in its order, with whether it is shown.
    pub fn widget_list(&self) -> Vec<NotchItem<NotchWidget>> {
        normalized(&self.widgets, &NOTCH_WIDGETS)
    }

    /// Every tile in its order, with whether it is shown.
    pub fn tile_list(&self) -> Vec<NotchItem<NotchTile>> {
        normalized(&self.tiles, &NOTCH_TILES)
    }

    /// The widgets the panel shows, top to bottom.
    pub fn panel_widgets(&self) -> Vec<NotchWidget> {
        self.widget_list()
            .into_iter()
            .filter(|e| e.shown)
            .map(|e| e.item)
            .filter(|w| self.shows(*w))
            .collect()
    }

    /// The tiles the quick-launch widget shows, in order.
    pub fn panel_tiles(&self) -> Vec<NotchTile> {
        self.tile_list()
            .into_iter()
            .filter(|e| e.shown)
            .map(|e| e.item)
            .collect()
    }

    pub fn shows(&self, widget: NotchWidget) -> bool {
        // My Schedule reads the macOS calendar; there is none to show on Linux or Windows yet.
        if !cfg!(target_os = "macos") && widget == NotchWidget::Schedule {
            return false;
        }
        self.widget_list()
            .iter()
            .any(|e| e.item == widget && e.shown)
    }

    pub fn set_widget_shown(&mut self, widget: NotchWidget, shown: bool) {
        set_shown(&mut self.widgets, &NOTCH_WIDGETS, widget, shown);
    }

    pub fn set_tile_shown(&mut self, tile: NotchTile, shown: bool) {
        set_shown(&mut self.tiles, &NOTCH_TILES, tile, shown);
    }

    /// Moves a widget one place up (`-1`) or down (`1`).
    pub fn move_widget(&mut self, widget: NotchWidget, by: i32) -> bool {
        move_item(&mut self.widgets, &NOTCH_WIDGETS, widget, by)
    }

    /// Moves a tile one place earlier (`-1`) or later (`1`).
    pub fn move_tile(&mut self, tile: NotchTile, by: i32) -> bool {
        move_item(&mut self.tiles, &NOTCH_TILES, tile, by)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel's widgets as this platform shows them (only macOS has Schedule).
    fn shown_here(widgets: Vec<NotchWidget>) -> Vec<NotchWidget> {
        widgets
            .into_iter()
            .filter(|w| cfg!(target_os = "macos") || *w != NotchWidget::Schedule)
            .collect()
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let s: NotchSettings = serde_json::from_str(r#"{"open_on":"click"}"#).expect("parse");
        assert_eq!(s.open_on, NotchOpenOn::Click);
        assert_eq!(s.position, NotchPosition::Top);
        assert_eq!(s.alignment, NotchAlignment::Center);
        assert!(s.enabled && s.show_caffeinate && s.show_copies && !s.show_snippets);
        assert_eq!(
            s.panel_widgets(),
            shown_here(NOTCH_WIDGETS.to_vec()),
            "every widget by default"
        );
        assert_eq!(s.panel_tiles(), NOTCH_TILES.to_vec());
        assert_eq!(s.shortcut, DEFAULT_NOTCH_SHORTCUT);
        assert_eq!(s.without_notch, NotchWithoutNotch::FloatingPill);
        assert_eq!(s.color_variant, NotchColorVariant::Black);
        assert!(!s.hyprsunset_brightness);
        assert_eq!(s.night_light_kelvin, DEFAULT_NIGHT_LIGHT_KELVIN);
    }

    #[test]
    fn round_trips_snake_case() {
        let s = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Left,
            alignment: NotchAlignment::End,
            without_notch: NotchWithoutNotch::EdgeBar,
            color_variant: NotchColorVariant::Tinted,
            hyprsunset_brightness: true,
            night_light_kelvin: 3500,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("json");
        assert!(
            json.contains("\"all\"")
                && json.contains("\"left\"")
                && json.contains("\"end\"")
                && json.contains("\"edge_bar\"")
                && json.contains("\"tinted\"")
        );
        assert_eq!(
            serde_json::from_str::<NotchSettings>(&json).expect("parse"),
            s
        );
    }

    #[test]
    fn unknown_color_variant_falls_back_to_default() {
        let s: NotchSettings =
            serde_json::from_str(r#"{"enabled":false,"color_variant":"glass"}"#).expect("parse");
        assert!(!s.enabled);
        assert_eq!(s.color_variant, NotchColorVariant::Black);
    }

    #[test]
    fn widgets_hide_and_reorder() {
        let mut s = NotchSettings::default();
        s.set_widget_shown(NotchWidget::Sound, false);
        assert!(!s.shows(NotchWidget::Sound));
        s.set_widget_shown(NotchWidget::NowPlaying, false);
        assert!(s.move_widget(NotchWidget::LastCopied, -1));
        assert_eq!(
            s.panel_widgets(),
            shown_here(vec![
                NotchWidget::Caffeinate,
                NotchWidget::Schedule,
                NotchWidget::LastCopied,
                NotchWidget::QuickLaunch
            ])
        );
        // Hidden widgets keep their place in the order.
        assert_eq!(s.widget_list()[3].item, NotchWidget::Sound);
        assert!(!s.move_widget(NotchWidget::Caffeinate, -1), "already first");

        s.set_tile_shown(NotchTile::Notes, false);
        assert!(s.move_tile(NotchTile::Quicklinks, -1));
        assert_eq!(
            s.panel_tiles(),
            vec![
                NotchTile::Clipboard,
                NotchTile::Snippets,
                NotchTile::Quicklinks
            ]
        );
    }

    #[test]
    fn partial_or_duplicated_lists_are_completed() {
        let s: NotchSettings = serde_json::from_str(
            r#"{"widgets":[{"item":"last_copied","shown":true},{"item":"last_copied","shown":false},{"item":"sound","shown":false}]}"#,
        )
        .expect("parse");
        // Widgets missing from saved prefs (like one added in a later version) come at the end.
        assert_eq!(
            s.panel_widgets(),
            shown_here(vec![
                NotchWidget::LastCopied,
                NotchWidget::Caffeinate,
                NotchWidget::NowPlaying,
                NotchWidget::Schedule,
                NotchWidget::QuickLaunch,
            ])
        );
        // Entries from a newer version are skipped, not fatal.
        let s: NotchSettings = serde_json::from_str(
            r#"{"enabled":false,"widgets":[{"item":"weather","shown":true},{"item":"sound","shown":false}]}"#,
        )
        .expect("unknown widgets are skipped");
        assert!(!s.enabled && !s.shows(NotchWidget::Sound));
        let json = serde_json::to_string(&NotchSettings::default()).expect("json");
        assert!(
            json.contains(r#"{"item":"quick_launch","shown":true}"#),
            "{json}"
        );
    }
}
