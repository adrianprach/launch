//! Connected displays and their picture settings: the monitor's own controls (DDC/CI, or a
//! built-in panel's backlight), software adjustments through the graphics card's gamma table,
//! and, on macOS and Windows, a dark overlay for displays that take neither.
//!
//! [`Displays`] talks to hardware and may take a while (a DDC/CI exchange is about 50 ms), so
//! it lives on a worker thread of the app's. Dropping it restores software adjustments, which
//! Windows and GNOME would otherwise keep after Launch has quit. What a monitor was told over
//! DDC/CI it remembers itself.

// Windows speaks DDC/CI itself.
#[cfg_attr(target_os = "windows", allow(dead_code))]
mod ddc;
mod edid;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod matching;
#[cfg(target_os = "linux")]
mod mutter;
mod tone;
#[cfg(target_os = "windows")]
mod win32;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(target_os = "windows")]
use win32 as imp;

pub use tone::{
    MAX_GAMMA, MAX_KELVIN, MIN_BRIGHTNESS, MIN_GAMMA, MIN_KELVIN, NEUTRAL_KELVIN, Tone,
};

/// A picture setting a monitor may have itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Brightness,
    Contrast,
}

impl Control {
    /// Its VCP code in the MCCS standard.
    fn code(self) -> u8 {
        match self {
            Control::Brightness => 0x10,
            Control::Contrast => 0x12,
        }
    }
}

/// How a display's own controls are reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hardware {
    /// A built-in panel (or an Apple display) through the system.
    Panel,
    /// An external monitor over DDC/CI. It may still not answer: reading tells.
    Monitor,
    /// Not reachable, with the reason when there is something to say about it.
    None(Option<&'static str>),
}

/// One connected display.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    /// Identifies the display across restarts and, when it has a serial number, ports.
    pub key: String,
    /// The model name ("G34WQC A").
    pub name: String,
    /// The port it is on ("DP-2"), when known.
    pub connection: String,
    pub hardware: Hardware,
    /// Software adjustments ([`Displays::set_tone`]) work here.
    pub ramp: bool,
    /// The dark overlay ([`Displays::set_shade`]) works here.
    pub shade: bool,
}

/// Access to the connected displays. Blocking: keep it off the UI thread.
pub struct Displays(imp::Backend);

impl Default for Displays {
    fn default() -> Self {
        Self::new()
    }
}

impl Displays {
    /// Whether software adjustments can dim as far as [`MIN_BRIGHTNESS`]. Windows stops them at
    /// about half, so the overlay is the better way to dim there.
    pub const RAMP_DIMS_FULLY: bool = !cfg!(target_os = "windows");

    pub fn new() -> Self {
        Self(imp::Backend::new())
    }

    /// Looks for connected displays again. The other calls take the keys returned here.
    pub fn refresh(&mut self) -> Vec<DisplayInfo> {
        self.0.refresh()
    }

    /// What the display itself is set to, 0..=1. `None` when it has no such control or
    /// doesn't answer.
    pub fn read(&mut self, key: &str, control: Control) -> Option<f32> {
        self.0.read(key, control)
    }

    /// Changes the display's own setting. Returns whether the message got through (some
    /// monitors take settings without ever answering [`Displays::read`]).
    pub fn write(&mut self, key: &str, control: Control, level: f32) -> bool {
        self.0.write(key, control, level)
    }

    /// Adjusts the picture in software; a neutral [`Tone`] restores it.
    pub fn set_tone(&mut self, key: &str, tone: &Tone) -> bool {
        self.0.set_tone(key, &tone.clamped())
    }

    /// Covers the display with a click-through black window of `opacity` (0 removes it; never
    /// more than leaves [`MIN_BRIGHTNESS`]).
    pub fn set_shade(&mut self, key: &str, opacity: f32) -> bool {
        let opacity = if opacity.is_finite() { opacity } else { 0.0 };
        self.0
            .set_shade(key, opacity.clamp(0.0, 1.0 - MIN_BRIGHTNESS))
    }
}

/// Calls `f` when displays are connected, disconnected or wake up, which is when software
/// adjustments have to be applied again. Call it once, on the main thread; it lasts until
/// Launch quits. Returns whether changes are being watched.
pub fn watch_displays(f: impl Fn() + Send + 'static) -> bool {
    imp::watch(f)
}

/// Where Windows keeps what it knows about the monitor with this device path
/// (`\\\\?\\DISPLAY#GSM5B09#5&2a3b&0&UID4352#{…}`), below `HKEY_LOCAL_MACHINE`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn enum_key(device_path: &str) -> Option<String> {
    let mut parts = device_path.strip_prefix(r"\\?\")?.split('#');
    let (class, model, instance) = (parts.next()?, parts.next()?, parts.next()?);
    let plain = [class, model, instance]
        .iter()
        .all(|p| !p.is_empty() && !p.contains(['\\', '/']));
    plain.then(|| {
        format!(r"SYSTEM\CurrentControlSet\Enum\{class}\{model}\{instance}\Device Parameters")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_path_names_its_registry_entry() {
        let path = r"\\?\DISPLAY#GSM5B09#5&2a3b4c&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(
            enum_key(path).as_deref(),
            Some(
                r"SYSTEM\CurrentControlSet\Enum\DISPLAY\GSM5B09\5&2a3b4c&0&UID4352\Device Parameters"
            )
        );
        for bad in ["", r"\\?\", r"\\?\DISPLAY#GSM5B09", r"\\?\DISPLAY##x#y"] {
            assert_eq!(enum_key(bad), None, "{bad}");
        }
    }

    /// The system calls themselves, on whatever displays this machine has (CI's are virtual).
    /// Changes nothing that lasts. Not on Linux, where tests often run in a live session.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn displays_can_be_listed_and_restored() {
        let mut displays = Displays::new();
        let found = displays.refresh();
        println!("{found:#?}");
        for d in &found {
            assert!(displays.set_shade(&d.key, 0.0));
            assert!(displays.set_tone(&d.key, &Tone::default()));
        }
        #[cfg(target_os = "windows")]
        for d in &found {
            assert!(displays.set_shade(&d.key, 0.2), "{d:?}");
            assert!(displays.set_shade(&d.key, 0.0), "{d:?}");
            let warm = Tone {
                kelvin: 6000,
                ..Tone::default()
            };
            println!(
                "{}: gamma table {}",
                d.name,
                displays.set_tone(&d.key, &warm)
            );
            displays.set_tone(&d.key, &Tone::default());
        }
        assert_eq!(displays.refresh(), found);
    }
}
