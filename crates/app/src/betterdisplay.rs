//! Display brightness through BetterDisplay's integration API.
//!
//! Launch never touches display hardware itself. It posts a JSON request as a distributed
//! notification to the running BetterDisplay (which handles the built-in panel and DDC on
//! external monitors), and BetterDisplay answers with another distributed notification. No
//! process is launched and no private API is used; if BetterDisplay isn't running, or its
//! "notification based integration" setting is off, there is simply no reply.
//!
//! Requests address a display by its `displayID`, the same `CGDirectDisplayID` the notch uses
//! for its slots. Brightness is BetterDisplay's normalised 0..=1 value.

// Linux sets the backlight through logind instead; only the reply parsing is wired there.

use serde_json::{Value, json};

pub const REQUEST: &str = "pro.betterdisplay.BetterDisplay.request";
pub const RESPONSE: &str = "pro.betterdisplay.BetterDisplay.response";

const GET_PREFIX: &str = "launch-notch-get-";
const SET_PREFIX: &str = "launch-notch-set-";

/// Asks for `display_id`'s brightness. `seq` keeps replies to older requests distinguishable.
pub fn get_request(display_id: u32, seq: u64) -> String {
    json!({
        "uuid": format!("{GET_PREFIX}{display_id}-{seq}"),
        "commands": ["get"],
        "parameters": { "displayID": display_id.to_string(), "brightness": null },
    })
    .to_string()
}

/// Sets `display_id`'s brightness (clamped to 0..=1, two decimals).
pub fn set_request(display_id: u32, level: f32) -> String {
    json!({
        "uuid": format!("{SET_PREFIX}{display_id}"),
        "commands": ["set"],
        "parameters": {
            "displayID": display_id.to_string(),
            "brightness": format!("{:.2}", level.clamp(0.0, 1.0)),
        },
    })
    .to_string()
}

/// A reply to one of our brightness reads: the display and its brightness. Anything else
/// (other apps' requests, our set confirmations, failures, malformed JSON) is `None`.
pub fn parse_get_reply(object: &str) -> Option<(u32, f32)> {
    let reply: Value = serde_json::from_str(object).ok()?;
    let uuid = reply.get("uuid")?.as_str()?;
    let rest = uuid.strip_prefix(GET_PREFIX)?;
    let display_id: u32 = rest.split('-').next()?.parse().ok()?;
    if reply.get("result").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let level: f32 = reply.get("payload")?.as_str()?.trim().parse().ok()?;
    level
        .is_finite()
        .then_some((display_id, level.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_address_one_display_by_id() {
        let get: Value = serde_json::from_str(&get_request(1, 7)).expect("json");
        assert_eq!(get["uuid"], "launch-notch-get-1-7");
        assert_eq!(get["commands"], json!(["get"]));
        assert_eq!(get["parameters"]["displayID"], "1");
        assert!(get["parameters"]["brightness"].is_null());

        let set: Value = serde_json::from_str(&set_request(2, 0.6254)).expect("json");
        assert_eq!(set["commands"], json!(["set"]));
        assert_eq!(set["parameters"]["displayID"], "2");
        assert_eq!(set["parameters"]["brightness"], "0.63");
        let clamped: Value = serde_json::from_str(&set_request(2, 4.0)).expect("json");
        assert_eq!(clamped["parameters"]["brightness"], "1.00");
    }

    #[test]
    fn parses_betterdisplay_replies() {
        // Captured from BetterDisplay 4.3.4.
        assert_eq!(
            parse_get_reply(r#"{"uuid":"launch-notch-get-1-3","result":true,"payload":"0.62"}"#),
            Some((1, 0.62))
        );
        assert_eq!(
            parse_get_reply(r#"{"uuid":"launch-notch-get-2-9","result":true,"payload":"0.5"}"#),
            Some((2, 0.5))
        );
        // Failures, our own set confirmations and other apps' traffic are ignored.
        for other in [
            r#"{"uuid":"launch-notch-get-1-3","result":false,"payload":"Display not found"}"#,
            r#"{"uuid":"launch-notch-set-1","result":true,"payload":""}"#,
            r#"{"uuid":"someone-else","result":true,"payload":"0.4"}"#,
            r#"{"result":true,"payload":"0.4"}"#,
            "not json",
        ] {
            assert_eq!(parse_get_reply(other), None, "{other}");
        }
    }
}
