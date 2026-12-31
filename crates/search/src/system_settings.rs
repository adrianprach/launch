//! macOS System Settings panes as launcher results ("wifi", "night shift", "full disk access").
//!
//! Each opens through its `x-apple.systempreferences:` link: the pane's bundle id, plus the
//! anchor of a section inside it. Both come from macOS itself (27.3): the ids from
//! `/System/Library/ExtensionKit/Extensions/*.appex/Contents/Info.plist`, the anchors from the
//! keys of those bundles' `.searchTerms` files. An anchor macOS doesn't know still opens
//! its pane.

use launch_core::{Action, IconRef, ItemId, ItemKind, SearchItem};

const SCHEME: &str = "x-apple.systempreferences:";

struct Pane {
    /// Stable: recents, pins and aliases store it.
    id: &'static str,
    title: &'static str,
    /// The pane this section sits in; empty for the sidebar's own entries.
    parent: &'static str,
    /// Bundle id, with `?anchor` for a section.
    target: &'static str,
    /// Icon name the app maps to a glyph.
    icon: &'static str,
    keywords: &'static [&'static str],
}

const fn pane(
    id: &'static str,
    title: &'static str,
    parent: &'static str,
    target: &'static str,
    icon: &'static str,
    keywords: &'static [&'static str],
) -> Pane {
    Pane {
        id,
        title,
        parent,
        target,
        icon,
        keywords,
    }
}

#[rustfmt::skip]
const PANES: &[Pane] = &[
    pane("apple-account", "Apple Account", "", "com.apple.systempreferences.AppleIDSettings", "user", &["apple id", "icloud account", "sign in", "subscriptions"]),
    pane("icloud", "iCloud", "", "com.apple.systempreferences.AppleIDSettings?iCloud", "user", &["icloud drive", "sync", "cloud storage"]),
    pane("family", "Family", "", "com.apple.Family-Settings.extension", "user", &["family sharing", "parental controls"]),
    pane("wifi", "Wi-Fi", "", "com.apple.wifi-settings-extension", "network", &["wifi", "wireless", "internet", "wlan", "hotspot"]),
    pane("bluetooth", "Bluetooth", "", "com.apple.BluetoothSettings", "link", &["airpods", "headphones", "pair device"]),
    pane("network", "Network", "", "com.apple.Network-Settings.extension", "network", &["ethernet", "ip address", "internet", "thunderbolt bridge"]),
    pane("vpn", "VPN", "", "com.apple.NetworkExtensionSettingsUI.NESettingsUIExtension", "network", &["virtual private network", "wireguard", "ikev2"]),
    pane("firewall", "Firewall", "Network", "com.apple.Network-Settings.extension?Firewall", "privacy", &["stealth mode", "block incoming connections"]),
    pane("dns", "DNS Servers", "Network", "com.apple.Network-Settings.extension?DNS", "network", &["nameserver", "domain name"]),
    pane("proxies", "Proxies", "Network", "com.apple.Network-Settings.extension?Proxies", "network", &["proxy", "http proxy", "socks"]),
    pane("battery", "Battery", "", "com.apple.Battery-Settings.extension", "power", &["energy", "power", "low power mode", "charging", "energy saver"]),
    pane("battery-health", "Battery Health", "Battery", "com.apple.Battery-Settings.extension?batteryhealth", "power", &["maximum capacity", "cycle count", "optimized charging", "charge limit"]),
    pane("general", "General", "", "com.apple.systempreferences.GeneralSettings", "gear", &[]),
    pane("about", "About This Mac", "General", "com.apple.SystemProfiler.AboutExtension", "info", &["about", "macos version", "serial number", "memory", "chip", "computer name"]),
    pane("software-update", "Software Update", "General", "com.apple.Software-Update-Settings.extension", "update", &["update macos", "upgrade", "automatic updates", "system update"]),
    pane("storage", "Storage", "General", "com.apple.settings.Storage", "storage", &["disk space", "free space", "hard drive"]),
    pane("applecare", "AppleCare & Warranty", "General", "com.apple.Coverage-Settings.extension", "info", &["coverage", "repair"]),
    pane("airdrop-handoff", "AirDrop & Handoff", "General", "com.apple.AirDrop-Handoff-Settings.extension", "link", &["continuity", "airdrop", "handoff", "universal clipboard"]),
    pane("airplay-receiver", "AirPlay Receiver", "AirDrop & Handoff", "com.apple.AirDrop-Handoff-Settings.extension?AirPlay_Receiver", "link", &["airplay"]),
    pane("date-time", "Date & Time", "General", "com.apple.Date-Time-Settings.extension", "calendar", &["clock", "24-hour time", "set time"]),
    pane("time-zone", "Time Zone", "Date & Time", "com.apple.Date-Time-Settings.extension?TimeZonePref", "calendar", &["timezone"]),
    pane("language-region", "Language & Region", "General", "com.apple.Localization-Settings.extension", "network", &["locale", "translation", "temperature unit", "first day of week", "currency format"]),
    pane("login-items", "Login Items & Extensions", "General", "com.apple.LoginItems-Settings.extension", "gear", &["startup apps", "open at login", "launch at login", "background items", "autostart"]),
    pane("extensions", "Extensions", "Login Items & Extensions", "com.apple.LoginItems-Settings.extension?ExtensionItems", "gear", &["quick look", "finder extensions", "share menu", "system extensions"]),
    pane("sharing", "Sharing", "General", "com.apple.Sharing-Settings.extension", "link", &["computer name", "hostname"]),
    pane("file-sharing", "File Sharing", "Sharing", "com.apple.Sharing-Settings.extension?Services_PersonalFileSharing", "link", &["smb", "shared folder", "network share"]),
    pane("screen-sharing", "Screen Sharing", "Sharing", "com.apple.Sharing-Settings.extension?Services_ScreenSharing", "display", &["vnc", "remote desktop"]),
    pane("remote-login", "Remote Login", "Sharing", "com.apple.Sharing-Settings.extension?Services_RemoteLogin", "link", &["ssh", "sftp"]),
    pane("remote-management", "Remote Management", "Sharing", "com.apple.Sharing-Settings.extension?Services_ARDService", "link", &["apple remote desktop"]),
    pane("internet-sharing", "Internet Sharing", "Sharing", "com.apple.Sharing-Settings.extension?Internet", "network", &["share connection", "tethering", "hotspot"]),
    pane("startup-disk", "Startup Disk", "General", "com.apple.Startup-Disk-Settings.extension", "storage", &["boot disk", "boot volume"]),
    pane("time-machine", "Time Machine Settings", "General", "com.apple.Time-Machine-Settings.extension", "storage", &["backup", "back up", "restore files"]),
    pane("device-management", "Device Management", "General", "com.apple.Profiles-Settings.extension", "privacy", &["profiles", "mdm", "configuration profile"]),
    pane("transfer-reset", "Transfer or Reset", "General", "com.apple.Transfer-Reset-Settings.extension", "gear", &["erase mac", "factory reset", "erase all content", "migration"]),
    pane("accessibility", "Accessibility", "", "com.apple.Accessibility-Settings.extension", "accessibility", &["a11y", "assistive", "vision", "hearing"]),
    pane("voiceover", "VoiceOver", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_VOICEOVER_ENABLED", "accessibility", &["screen reader"]),
    pane("zoom", "Accessibility Zoom", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_FEATURE_ZOOM", "accessibility", &["magnify screen", "magnifier"]),
    pane("reduce-motion", "Reduce Motion", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_REDUCE_MOTION", "accessibility", &["disable animations", "motion"]),
    pane("reduce-transparency", "Reduce Transparency", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_REDUCE_TRANSPARENCY", "accessibility", &["disable blur", "opaque", "liquid glass"]),
    pane("increase-contrast", "Increase Contrast", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_INCREASE_CONTRAST", "accessibility", &["high contrast"]),
    pane("color-filters", "Color Filters", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_DISPLAY_FILTER_ENABLED", "accessibility", &["colour filters", "color blind", "colour blind", "grayscale", "greyscale"]),
    pane("pointer-size", "Pointer Size", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_CURSOR_SIZE", "accessibility", &["cursor size", "big cursor", "mouse pointer"]),
    pane("read-speak", "Read & Speak", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_FEATURE_SPOKENCONTENT", "accessibility", &["spoken content", "text to speech", "tts", "system voice", "speak selection"]),
    pane("background-sounds", "Background Sounds", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_BACKGROUND_SOUNDS", "sound", &["white noise", "rain sounds"]),
    pane("mono-audio", "Mono Audio", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_MONO_AUDIO", "sound", &["play stereo as mono"]),
    pane("live-captions", "Live Captions", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_SYSTEM_TRANSCRIPTION_ENABLED", "accessibility", &["subtitles", "transcribe audio"]),
    pane("voice-control", "Voice Control", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_VOICE_CONTROL_ENABLED", "accessibility", &["control by voice"]),
    pane("pointer-control", "Pointer Control", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_FEATURE_POINTERCONTROL", "accessibility", &["mouse keys", "head pointer", "spring-loading"]),
    pane("three-finger-drag", "Three Finger Drag", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_TRACKPAD_OPTIONS", "accessibility", &["trackpad options", "dragging style", "drag lock"]),
    pane("sticky-keys", "Sticky Keys", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_STICKY_KEYS", "keyboard", &["slow keys", "modifier keys sticky"]),
    pane("full-keyboard-access", "Full Keyboard Access", "Accessibility", "com.apple.Accessibility-Settings.extension?AX_FKA_ENABLE_CHECKBOX", "keyboard", &["navigate with keyboard"]),
    pane("appearance", "Appearance", "", "com.apple.Appearance-Settings.extension", "palette", &["dark mode", "light mode", "accent color", "accent colour", "highlight color", "liquid glass", "scroll bars"]),
    pane("siri", "Apple Intelligence & Siri", "", "com.apple.Siri-Settings.extension", "sparkle", &["siri", "voice assistant", "chatgpt", "writing tools"]),
    pane("control-center", "Control Center", "", "com.apple.ControlCenter-Settings.extension", "gear", &["control centre", "menu bar icons", "menu bar"]),
    pane("desktop-dock", "Desktop & Dock", "", "com.apple.Desktop-Settings.extension", "display", &["dock size", "auto-hide dock", "mission control", "stage manager", "hot corners", "window tiling", "default browser", "widgets"]),
    pane("displays", "Displays", "", "com.apple.Displays-Settings.extension", "display", &["display", "monitor", "screen", "external monitor", "brightness", "scaling"]),
    pane("night-shift", "Night Shift", "Displays", "com.apple.Displays-Settings.extension?nightShiftSection", "brightness", &["blue light", "warm colors", "warm colours"]),
    pane("resolution", "Screen Resolution", "Displays", "com.apple.Displays-Settings.extension?resolutionSection", "display", &["display scale", "more space", "larger text"]),
    pane("arrange-displays", "Arrange Displays", "Displays", "com.apple.Displays-Settings.extension?arrangementSection", "display", &["display arrangement", "mirror displays", "main display", "extend display"]),
    pane("refresh-rate", "Refresh Rate & HDR", "Displays", "com.apple.Displays-Settings.extension?miscellaneousSection", "display", &["hz", "promotion", "120hz", "high dynamic range"]),
    pane("color-profile", "Display Color Profile", "Displays", "com.apple.Displays-Settings.extension?profileSection", "display", &["calibrate display", "colour profile", "icc profile"]),
    pane("sidecar", "Sidecar", "Displays", "com.apple.Displays-Settings.extension?sidecarSection", "display", &["ipad display", "second screen"]),
    pane("spotlight", "Spotlight", "", "com.apple.Spotlight-Settings.extension", "search", &["search results", "indexing", "search privacy"]),
    pane("wallpaper", "Wallpaper", "", "com.apple.Wallpaper-Settings.extension", "image", &["desktop background", "desktop picture"]),
    pane("screen-saver", "Screen Saver Settings", "Wallpaper", "com.apple.Wallpaper-Settings.extension?ScreenSaver", "image", &["screensaver"]),
    pane("notifications", "Notifications", "", "com.apple.Notifications-Settings.extension", "bell", &["alerts", "banners", "badges", "notification center"]),
    pane("sound", "Sound", "", "com.apple.Sound-Settings.extension", "sound", &["audio", "volume", "alert sound", "startup sound"]),
    pane("sound-output", "Sound Output", "Sound", "com.apple.Sound-Settings.extension?output", "sound", &["output device", "speakers", "headphones"]),
    pane("sound-input", "Sound Input", "Sound", "com.apple.Sound-Settings.extension?input", "sound", &["input device", "microphone", "mic"]),
    pane("focus", "Focus", "", "com.apple.Focus-Settings.extension", "moon", &["do not disturb", "dnd", "silence notifications"]),
    pane("screen-time", "Screen Time", "", "com.apple.Screen-Time-Settings.extension", "moon", &["app limits", "downtime", "usage"]),
    pane("lock-screen", "Lock Screen Settings", "", "com.apple.Lock-Screen-Settings.extension", "lock", &["turn display off", "display sleep", "require password", "login window"]),
    pane("touch-id", "Touch ID & Password", "", "com.apple.Touch-ID-Settings.extension", "lock", &["fingerprint", "login password", "change password", "apple watch unlock"]),
    pane("users-groups", "Users & Groups", "", "com.apple.Users-Groups-Settings.extension", "user", &["accounts", "add user", "guest user", "automatic login", "admin"]),
    pane("internet-accounts", "Internet Accounts", "", "com.apple.Internet-Accounts-Settings.extension", "user", &["email account", "google account", "exchange", "add account"]),
    pane("game-center", "Game Center", "", "com.apple.Game-Center-Settings.extension", "gear", &["gaming", "achievements"]),
    pane("wallet", "Wallet & Apple Pay", "", "com.apple.WalletSettingsExtension", "lock", &["apple pay", "payment cards"]),
    pane("keyboard", "Keyboard", "", "com.apple.Keyboard-Settings.extension", "keyboard", &["key repeat", "keyboard brightness", "backlight", "globe key", "fn key"]),
    pane("keyboard-shortcuts", "Keyboard Shortcuts", "Keyboard", "com.apple.Keyboard-Settings.extension?Shortcuts", "keyboard", &["hotkeys", "key bindings", "app shortcuts"]),
    pane("modifier-keys", "Modifier Keys", "Keyboard", "com.apple.Keyboard-Settings.extension?CustomizeModifierKeys", "keyboard", &["caps lock", "remap keys", "swap control command"]),
    pane("input-sources", "Input Sources", "Keyboard", "com.apple.Keyboard-Settings.extension?InputSources", "keyboard", &["keyboard layout", "input method", "keyboard language"]),
    pane("text-replacements", "Text Replacements", "Keyboard", "com.apple.Keyboard-Settings.extension?TextReplacements", "keyboard", &["autocorrect", "text substitution"]),
    pane("dictation", "Dictation", "Keyboard", "com.apple.Keyboard-Settings.extension?Dictation", "keyboard", &["speech to text", "voice typing"]),
    pane("function-keys", "Function Keys", "Keyboard", "com.apple.Keyboard-Settings.extension?FunctionKeys", "keyboard", &["f1 f2", "standard function keys"]),
    pane("mouse", "Mouse", "", "com.apple.Mouse-Settings.extension", "pointer", &["tracking speed", "pointer speed", "natural scrolling", "scroll direction"]),
    pane("trackpad", "Trackpad", "", "com.apple.Trackpad-Settings.extension", "pointer", &["gestures", "tap to click", "natural scrolling", "force click"]),
    pane("printers", "Printers & Scanners", "", "com.apple.Print-Scan-Settings.extension", "document", &["printer", "scanner", "add printer", "print queue"]),
    pane("privacy", "Privacy & Security", "", "com.apple.settings.PrivacySecurity.extension", "privacy", &["privacy", "security", "permissions", "gatekeeper", "allow apps from"]),
    pane("filevault", "FileVault", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?FileVault", "lock", &["disk encryption", "encrypt"]),
    pane("lockdown-mode", "Lockdown Mode", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?LockdownMode", "lock", &["extreme protection"]),
    pane("privacy-accessibility", "Accessibility Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility", "privacy", &["accessibility permission", "control your computer"]),
    pane("privacy-full-disk", "Full Disk Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles", "privacy", &["all files"]),
    pane("privacy-files", "Files & Folders Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_FilesAndFolders", "privacy", &["folder permission"]),
    pane("privacy-app-management", "App Management", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_AppBundles", "privacy", &["modify apps"]),
    pane("privacy-screen-recording", "Screen Recording", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_ScreenCapture", "privacy", &["screen capture permission", "screen & system audio recording"]),
    pane("privacy-input-monitoring", "Input Monitoring", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_ListenEvent", "privacy", &["keystroke permission", "keyboard monitoring"]),
    pane("privacy-automation", "Automation Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Automation", "privacy", &["apple events", "control other apps"]),
    pane("privacy-location", "Location Services", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_LocationServices", "privacy", &["gps", "location access"]),
    pane("privacy-camera", "Camera Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Camera", "privacy", &["camera permission", "webcam"]),
    pane("privacy-microphone", "Microphone Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Microphone", "privacy", &["microphone permission", "mic access"]),
    pane("privacy-calendars", "Calendar Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Calendars", "privacy", &["calendar permission"]),
    pane("privacy-contacts", "Contacts Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Contacts", "privacy", &["contacts permission", "address book"]),
    pane("privacy-reminders", "Reminders Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Reminders", "privacy", &["reminders permission"]),
    pane("privacy-photos", "Photos Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Photos", "privacy", &["photos permission"]),
    pane("privacy-bluetooth", "Bluetooth Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Bluetooth", "privacy", &["bluetooth permission"]),
    pane("privacy-speech", "Speech Recognition", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_SpeechRecognition", "privacy", &["speech permission"]),
    pane("privacy-media", "Media & Apple Music Access", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Media", "privacy", &["media library permission"]),
    pane("privacy-developer-tools", "Developer Tools", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_DevTools", "privacy", &["run unsigned software", "devtools"]),
    pane("privacy-analytics", "Analytics & Improvements", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Analytics", "privacy", &["diagnostics", "usage data", "telemetry"]),
    pane("privacy-advertising", "Apple Advertising", "Privacy & Security", "com.apple.settings.PrivacySecurity.extension?Privacy_Advertising", "privacy", &["personalized ads", "tracking"]),
];

/// Every pane and section, in System Settings' sidebar order.
pub fn items() -> Vec<SearchItem> {
    PANES
        .iter()
        .map(|p| SearchItem {
            id: ItemId(format!("setting:{}", p.id)),
            kind: ItemKind::SystemSetting,
            title: p.title.to_owned(),
            subtitle: if p.parent.is_empty() {
                "System Settings".to_owned()
            } else {
                format!("System Settings › {}", p.parent)
            },
            icon: IconRef::Symbol(p.icon),
            keywords: p.keywords.iter().map(|k| (*k).to_owned()).collect(),
            actions: vec![Action::OpenSystemSetting(format!("{SCHEME}{}", p.target))],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use launch_core::SearchSensitivity;
    use nucleo_matcher::{Config, Matcher};

    use super::*;
    use crate::apps::filter_items_with_options;

    fn top(items: &[SearchItem], query: &str) -> String {
        let mut matcher = Matcher::new(Config::DEFAULT);
        filter_items_with_options(
            &mut matcher,
            items,
            query,
            SearchSensitivity::Medium,
            &HashMap::new(),
        )
        .first()
        .map(|&i| items[i].id.0.clone())
        .unwrap_or_default()
    }

    #[test]
    fn panes_are_well_formed() {
        let items = items();
        let mut ids = HashSet::new();
        let mut urls = HashSet::new();
        for item in &items {
            assert!(ids.insert(item.id.0.clone()), "duplicate {}", item.id.0);
            let Some(Action::OpenSystemSetting(url)) = item.actions.first() else {
                panic!("{} has no link", item.id.0);
            };
            assert!(
                url.starts_with("x-apple.systempreferences:com.apple."),
                "{url}"
            );
            assert!(!url.contains(char::is_whitespace), "{url}");
            assert!(urls.insert(url.clone()), "duplicate {url}");
        }
    }

    #[test]
    fn common_words_find_the_right_pane() {
        let items = items();
        for (query, id) in [
            ("wifi", "wifi"),
            ("wi-fi", "wifi"),
            ("blue", "bluetooth"),
            ("dark mode", "appearance"),
            ("night shift", "night-shift"),
            ("dnd", "focus"),
            ("hot corners", "desktop-dock"),
            ("ssh", "remote-login"),
            ("displays", "displays"),
            ("display", "displays"),
            ("sound", "sound"),
            ("keyboard", "keyboard"),
            ("privacy", "privacy"),
            ("accessibility", "accessibility"),
            ("full disk", "privacy-full-disk"),
            ("tap to click", "trackpad"),
            ("software update", "software-update"),
            ("screen recording", "privacy-screen-recording"),
            ("default browser", "desktop-dock"),
        ] {
            assert_eq!(top(&items, query), format!("setting:{id}"), "query {query}");
        }
    }

    #[test]
    fn apps_and_commands_come_before_settings_that_match_as_well() {
        let app = |title: &str| SearchItem {
            id: ItemId(format!("app:{title}")),
            kind: ItemKind::App,
            title: title.to_owned(),
            subtitle: String::new(),
            icon: IconRef::Symbol("A"),
            keywords: Vec::new(),
            actions: vec![Action::OpenPath(PathBuf::from("/Applications/X.app"))],
        };
        // Settings first, so only the ranking can put the apps on top.
        let mut all = items();
        all.push(SearchItem {
            title: "Start Screen Saver".to_owned(),
            keywords: vec!["screen saver".to_owned(), "screensaver".to_owned()],
            ..app("Start Screen Saver")
        });
        all.extend(
            [
                "Calendar",
                "Photos",
                "Contacts",
                "Reminders",
                "Time Machine",
                "Siri",
                "Screen Sharing",
                "System Settings",
                "Developer",
                "Clock",
                "Focus",
            ]
            .map(app),
        );
        for query in [
            "calendar",
            "photos",
            "contacts",
            "reminders",
            "time machine",
            "siri",
            "clock",
            "screen sharing",
            "system settings",
            "screen saver",
            "screensaver",
            "cal",
            "focus",
        ] {
            assert!(
                top(&all, query).starts_with("app:"),
                "{query}: {}",
                top(&all, query)
            );
        }
    }
}
