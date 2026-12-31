//! Keyboard layouts: the main keyboard's xkb layouts from `j/devices`, switched with
//! `switchxkblayout all <index>` (every keyboard, as a layout key binding would).

use super::{query, request, socket};

/// The layouts of the main keyboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layouts {
    /// The keyboard's device name.
    pub keyboard: String,
    /// Its xkb rules, model and options, as set in the config.
    pub rules: String,
    pub model: String,
    pub options: String,
    /// `(code, variant)` per layout, in xkb order (`("us", "")`, `("de", "neo")`).
    pub layouts: Vec<(String, String)>,
    /// The active layout's index, when Hyprland reports it.
    pub active: Option<usize>,
    /// The active layout's full name (`English (US)`).
    pub active_name: String,
}

impl Layouts {
    /// `US`, `DE (neo)`.
    pub fn label(index: &(String, String)) -> String {
        let code = index.0.to_uppercase();
        if index.1.is_empty() {
            code
        } else {
            format!("{code} ({})", index.1)
        }
    }
}

/// The main keyboard's layouts; `None` off Hyprland or without a keyboard.
pub fn layouts() -> Option<Layouts> {
    parse_layouts(&query("j/devices")?)
}

fn parse_layouts(json: &str) -> Option<Layouts> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let keyboards = value.get("keyboards")?.as_array()?;
    let keyboard = keyboards
        .iter()
        .find(|k| k.get("main").and_then(serde_json::Value::as_bool) == Some(true))
        .or_else(|| keyboards.first())?;
    let text = |key: &str| {
        keyboard
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned()
    };
    let variants: Vec<String> = text("variant").split(',').map(str::to_owned).collect();
    let layouts: Vec<(String, String)> = text("layout")
        .split(',')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(i, code)| {
            let variant = variants.get(i).map_or("", |v| v.trim()).to_owned();
            (code.to_owned(), variant)
        })
        .collect();
    let active = keyboard
        .get("active_layout_index")
        .and_then(serde_json::Value::as_u64)
        .and_then(|i| usize::try_from(i).ok())
        .filter(|i| *i < layouts.len());
    Some(Layouts {
        keyboard: text("name"),
        rules: text("rules"),
        model: text("model"),
        options: text("options"),
        layouts,
        active,
        active_name: text("active_keymap"),
    })
}

/// Switches every keyboard to layout `index`.
pub fn switch_to(index: usize) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    let reply =
        request(&socket, &format!("switchxkblayout all {index}")).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" => Ok(()),
        other => Err(format!("Hyprland: {other}")),
    }
}

/// Sample layouts for headless scenes and tests.
pub fn sample_layouts() -> Layouts {
    Layouts {
        keyboard: "at-translated-set-2-keyboard".to_owned(),
        rules: String::new(),
        model: String::new(),
        options: String::new(),
        layouts: vec![
            ("us".to_owned(), String::new()),
            ("de".to_owned(), "neo".to_owned()),
        ],
        active: Some(0),
        active_name: "English (US)".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_keyboard_layouts_and_variants() {
        let json = r#"{"mice": [], "keyboards": [
            {"name": "virtual", "layout": "us", "main": false},
            {"name": "kbd", "layout": "us,de", "variant": ",neo", "main": true,
             "active_keymap": "German (Neo 2)", "active_layout_index": 1}
        ]}"#;
        let l = parse_layouts(json).unwrap();
        assert_eq!(l.keyboard, "kbd");
        assert_eq!(
            l.layouts,
            [
                ("us".to_owned(), String::new()),
                ("de".to_owned(), "neo".to_owned())
            ]
        );
        assert_eq!(l.active, Some(1));
        assert_eq!(Layouts::label(&l.layouts[1]), "DE (neo)");
        assert!(parse_layouts(r#"{"keyboards": []}"#).is_none());
    }
}
