//! hyprsunset over its own socket (`<instance dir>/.hyprsunset.sock`, the requests
//! `hyprctl hyprsunset …` sends): night light (colour temperature) and, for screens without a
//! backlight, a software brightness through gamma. Only when hyprsunset is running; Launch
//! never starts it.

use super::{companion_socket, request};

const SOCKET: &str = ".hyprsunset.sock";

/// The colour temperature hyprsunset treats as "no filter".
pub const NEUTRAL_KELVIN: u32 = 6000;

pub fn available() -> bool {
    companion_socket(SOCKET).is_some()
}

fn send(req: &str) -> Result<String, String> {
    let socket = companion_socket(SOCKET).ok_or("hyprsunset isn't running")?;
    request(&socket, req).map_err(|e| e.to_string())
}

fn send_ok(req: &str) -> Result<(), String> {
    let reply = send(req)?;
    if reply.to_ascii_lowercase().contains("err") || reply.contains("invalid") {
        Err(format!("hyprsunset: {}", reply.trim()))
    } else {
        Ok(())
    }
}

/// The first number in a reply (`6000`, `temperature: 4500`, `100%`).
fn first_number(reply: &str) -> Option<f32> {
    reply
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|p| !p.is_empty())?
        .parse()
        .ok()
}

/// The current colour temperature in kelvin.
pub fn temperature() -> Option<u32> {
    first_number(&send("temperature").ok()?).map(|k| k as u32)
}

/// Whether night light is on (warmer than neutral).
pub fn night_light_on() -> Option<bool> {
    temperature().map(|k| k < NEUTRAL_KELVIN)
}

pub fn set_temperature(kelvin: u32) -> Result<(), String> {
    send_ok(&format!("temperature {}", kelvin.clamp(1000, 20000)))
}

/// Night light off: back to neutral colours (gamma stays as it is).
pub fn neutral() -> Result<(), String> {
    set_temperature(NEUTRAL_KELVIN)
}

/// The software brightness, 0–1 (gamma 100 % = 1).
pub fn gamma() -> Option<f32> {
    first_number(&send("gamma").ok()?).map(|g| (g / 100.0).clamp(0.0, 1.0))
}

/// Sets the software brightness (never below 10 %, so the screen stays readable).
pub fn set_gamma(level: f32) -> Result<(), String> {
    let percent = (level.clamp(0.1, 1.0) * 100.0).round() as u32;
    send_ok(&format!("gamma {percent}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_as_numbers() {
        assert_eq!(first_number("6000"), Some(6000.0));
        assert_eq!(first_number("temperature: 4500K\n"), Some(4500.0));
        assert_eq!(first_number("85%"), Some(85.0));
        assert_eq!(first_number("nope"), None);
    }
}
