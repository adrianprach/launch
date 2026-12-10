//! Config health and quick toggles: `j/configerrors`, `reload`, and switching gaps and
//! animations off and back on through `eval hl.config({ … })` (Hyprland 0.57's Lua config).
//! A toggle lasts until the config is reloaded, like `hyprctl keyword` did.

use std::sync::Mutex;

use super::{get_options, option_number, query, request, socket};

/// The config's parse errors; empty when it loaded cleanly (or off Hyprland).
pub fn errors() -> Vec<String> {
    query("j/configerrors")
        .map(|json| parse_errors(&json))
        .unwrap_or_default()
}

fn parse_errors(json: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(serde_json::Value::as_str)
        .flat_map(str::lines)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn ok_reply(req: &str) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    let reply = request(&socket, req).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" | "" => Ok(()),
        other => Err(format!("Hyprland: {other}")),
    }
}

/// Reloads the config file.
pub fn reload() -> Result<(), String> {
    ok_reply("reload")
}

/// Runs a Lua `hl.config({ … })` call.
fn set_config(table: &str) -> Result<(), String> {
    ok_reply(&format!("eval hl.config({table})"))
}

/// Animations on → off, off → on. The new state (`true` = on).
pub fn toggle_animations() -> Result<bool, String> {
    let [reply] = get_options(["animations:enabled"]);
    let on = reply.as_deref().and_then(option_number).unwrap_or(1.0) != 0.0;
    set_config(&format!("{{ animations = {{ enabled = {} }} }}", !on))?;
    Ok(!on)
}

/// The gaps before they were switched off, so they come back as they were.
static SAVED_GAPS: Mutex<Option<(String, String)>> = Mutex::new(None);

/// A gap value as Lua: a number when all sides match, else the CSS-style string.
fn gap_value(css: &str) -> String {
    let parts: Vec<&str> = css.split_whitespace().collect();
    match parts.as_slice() {
        [one] => (*one).to_owned(),
        [first, rest @ ..] if rest.iter().all(|p| p == first) => (*first).to_owned(),
        _ => format!("\"{}\"", parts.join(" ")),
    }
}

/// The `css` (or `int`) of a `getoption` reply, as text.
fn gap_css(reply: Option<&str>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(reply?.trim()).ok()?;
    if let Some(css) = v.get("css").and_then(serde_json::Value::as_str) {
        return Some(css.to_owned());
    }
    v.get("int")
        .and_then(serde_json::Value::as_i64)
        .map(|n| n.to_string())
}

/// Gaps on → off (remembering them), off → back on. Whether gaps are now on.
pub fn toggle_gaps() -> Result<bool, String> {
    let [inner, outer] = get_options(["general:gaps_in", "general:gaps_out"]);
    let inner = gap_css(inner.as_deref()).unwrap_or_else(|| "5".to_owned());
    let outer = gap_css(outer.as_deref()).unwrap_or_else(|| "20".to_owned());
    let zero = |css: &str| css.split_whitespace().all(|p| p.parse::<f32>() == Ok(0.0));
    let mut saved = SAVED_GAPS.lock().unwrap_or_else(|e| e.into_inner());
    if zero(&inner) && zero(&outer) {
        let (inner, outer) = saved
            .take()
            .unwrap_or_else(|| ("5".to_owned(), "20".to_owned()));
        set_config(&gaps_table(&inner, &outer))?;
        Ok(true)
    } else {
        set_config(&gaps_table("0", "0"))?;
        *saved = Some((inner, outer));
        Ok(false)
    }
}

fn gaps_table(inner: &str, outer: &str) -> String {
    format!(
        "{{ general = {{ gaps_in = {}, gaps_out = {} }} }}",
        gap_value(inner),
        gap_value(outer)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_errors_split_into_lines() {
        assert_eq!(
            parse_errors(r#"["line 3: bad value\nline 9: unknown key", ""]"#),
            ["line 3: bad value", "line 9: unknown key"]
        );
        assert!(parse_errors(r#"[""]"#).is_empty());
        assert!(parse_errors("nope").is_empty());
    }

    #[test]
    fn gaps_tables_keep_per_side_values() {
        assert_eq!(
            gaps_table("5 5 5 5", "10 20 10 20"),
            r#"{ general = { gaps_in = 5, gaps_out = "10 20 10 20" } }"#
        );
        assert_eq!(
            gap_css(Some(r#"{"option": "general:gaps_in", "css": "5 5 5 5"}"#)).as_deref(),
            Some("5 5 5 5")
        );
        assert_eq!(gap_css(Some(r#"{"int": 3}"#)).as_deref(), Some("3"));
    }
}
