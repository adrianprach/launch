//! The user's key bindings, from `j/binds`, for the searchable cheat sheet.

use super::query;

/// One key binding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bind {
    /// Modifier names in display order (`SUPER`, `CTRL`, `ALT`, `SHIFT`, …).
    pub mods: Vec<&'static str>,
    pub key: String,
    /// The description the user gave it (`hl.bind(…, { description = "…" })`), else empty.
    pub description: String,
    /// What it runs: the dispatcher's name.
    pub dispatcher: String,
    pub arg: String,
    /// The submap it belongs to; empty for the global map.
    pub submap: String,
    pub mouse: bool,
}

impl Bind {
    /// The keys as keycaps: `["SUPER", "SHIFT", "Q"]`.
    pub fn keycaps(&self) -> Vec<String> {
        self.mods
            .iter()
            .map(|m| (*m).to_owned())
            .chain(std::iter::once(key_label(&self.key)))
            .collect()
    }

    /// `SUPER + SHIFT + Q`.
    pub fn keys_label(&self) -> String {
        self.keycaps().join(" + ")
    }

    /// What it does, in words: the description, else the dispatcher and its argument.
    pub fn title(&self) -> String {
        if self.description.trim().is_empty() {
            self.action_label()
        } else {
            self.description.trim().to_owned()
        }
    }

    pub fn action_label(&self) -> String {
        let dispatcher = self
            .dispatcher
            .trim_start_matches("hl.dsp.")
            .replace('_', " ");
        match self.arg.trim() {
            "" => dispatcher,
            arg => format!("{dispatcher} {arg}"),
        }
    }

    /// The shell command, when the binding runs one (`exec` / `exec_cmd`).
    pub fn command(&self) -> Option<&str> {
        let exec = matches!(
            self.dispatcher.trim_start_matches("hl.dsp."),
            "exec" | "exec_cmd" | "execr" | "exec_raw"
        );
        (exec && !self.arg.trim().is_empty()).then(|| self.arg.trim())
    }
}

/// Modifier bits as Hyprland (wlroots) reports them, in display order.
const MODS: [(u32, &str); 8] = [
    (64, "SUPER"),
    (4, "CTRL"),
    (8, "ALT"),
    (1, "SHIFT"),
    (2, "CAPS"),
    (16, "MOD2"),
    (32, "MOD3"),
    (128, "MOD5"),
];

fn mods_of(mask: u32) -> Vec<&'static str> {
    MODS.iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, name)| *name)
        .collect()
}

/// A readable key name: `mouse:272` → `Left Click`, `XF86AudioMute` → `Mute`, letters upper.
fn key_label(key: &str) -> String {
    match key {
        "mouse:272" => "Left Click".to_owned(),
        "mouse:273" => "Right Click".to_owned(),
        "mouse:274" => "Middle Click".to_owned(),
        "mouse_down" => "Scroll Down".to_owned(),
        "mouse_up" => "Scroll Up".to_owned(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.strip_prefix("XF86").unwrap_or(k).to_owned(),
    }
}

/// Every binding, global ones first, in Hyprland's order.
pub fn binds() -> Vec<Bind> {
    query("j/binds")
        .map(|json| parse_binds(&json))
        .unwrap_or_default()
}

/// `exec_cmd` from `HL.Dispatcher(exec_cmd)`, how Hyprland names a Lua bind's dispatcher.
fn lua_dispatcher(dispatcher: &str) -> Option<&str> {
    dispatcher.strip_prefix("HL.Dispatcher(")?.strip_suffix(')')
}

fn parse_binds(json: &str) -> Vec<Bind> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    let mut out: Vec<Bind> = list
        .iter()
        .filter_map(|b| {
            let text = |key: &str| b.get(key).and_then(|v| v.as_str()).unwrap_or("").to_owned();
            let key = text("key");
            if key.is_empty() {
                return None;
            }
            let dispatcher = match text("dispatcher") {
                d if d.is_empty() => text("handler"),
                d => d,
            };
            // Lua binds report `HL.Dispatcher(exec_cmd)` and an internal reference number
            // instead of the real argument, so there is nothing to show or run.
            let (dispatcher, arg) = match lua_dispatcher(&dispatcher) {
                Some(name) => (name.to_owned(), String::new()),
                None => (dispatcher, text("arg")),
            };
            Some(Bind {
                mods: mods_of(
                    b.get("modmask")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|m| u32::try_from(m).ok())
                        .unwrap_or(0),
                ),
                key,
                description: text("description"),
                dispatcher,
                arg,
                submap: text("submap"),
                mouse: b.get("mouse").and_then(serde_json::Value::as_bool) == Some(true),
            })
        })
        .collect();
    out.sort_by_key(|b| !b.submap.is_empty());
    out
}

/// Sample bindings for headless scenes and tests.
pub fn sample_binds() -> Vec<Bind> {
    parse_binds(
        r#"[
        {"modmask": 64, "key": "Q", "description": "Terminal", "dispatcher": "exec", "arg": "foot"},
        {"modmask": 64, "key": "SPACE", "description": "Launch", "dispatcher": "exec", "arg": "launch --toggle"},
        {"modmask": 64, "key": "C", "description": "", "dispatcher": "hl.dsp.window.close", "arg": ""},
        {"modmask": 64, "key": "V", "description": "Toggle floating", "dispatcher": "hl.dsp.window.float", "arg": ""},
        {"modmask": 65, "key": "S", "description": "Move to scratchpad", "dispatcher": "hl.dsp.window.move", "arg": "special:magic"},
        {"modmask": 64, "key": "mouse:272", "description": "Move window", "dispatcher": "hl.dsp.window.drag", "arg": "", "mouse": true},
        {"modmask": 0, "key": "XF86AudioMute", "description": "Mute", "dispatcher": "exec", "arg": "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"}
    ]"#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_parse_mods_keys_and_commands() {
        let binds = sample_binds();
        assert_eq!(binds.len(), 7);
        assert_eq!(binds[0].keys_label(), "SUPER + Q");
        assert_eq!(binds[0].command(), Some("foot"));
        assert_eq!(binds[2].title(), "window.close");
        assert_eq!(binds[2].command(), None);
        assert_eq!(binds[4].keys_label(), "SUPER + SHIFT + S");
        assert_eq!(binds[5].keys_label(), "SUPER + Left Click");
        assert!(binds[5].mouse);
        assert_eq!(binds[6].keys_label(), "AudioMute");
        assert!(parse_binds("nope").is_empty());
    }

    #[test]
    fn lua_binds_show_the_dispatcher_without_its_reference_number() {
        let binds = parse_binds(
            r#"[{"modmask": 64, "key": "Return", "description": "", "dispatcher": "HL.Dispatcher(exec_cmd)", "arg": "7"},
                {"modmask": 64, "key": "E", "description": "Files", "dispatcher": "HL.Dispatcher(exec_cmd)", "arg": "19"}]"#,
        );
        assert_eq!(binds[0].title(), "exec cmd");
        assert_eq!(binds[0].command(), None);
        assert_eq!(binds[1].title(), "Files");
        assert_eq!(binds[1].action_label(), "exec cmd");
    }

    #[test]
    fn submap_binds_go_last_and_handler_is_a_fallback() {
        let binds = parse_binds(
            r#"[{"modmask": 0, "key": "r", "submap": "resize", "handler": "lua", "arg": ""},
                {"modmask": 8, "key": "Tab", "dispatcher": "cyclenext", "arg": ""}]"#,
        );
        assert_eq!(binds[0].key, "Tab");
        assert_eq!(binds[0].mods, ["ALT"]);
        assert_eq!(binds[1].dispatcher, "lua");
        assert_eq!(binds[1].keys_label(), "R");
    }
}
