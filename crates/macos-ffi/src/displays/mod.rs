//! Connected displays and their picture settings: the monitor's own controls (DDC/CI, or a
//! built-in panel's backlight), software adjustments through the graphics card's gamma table,
//! and, on macOS, a dark overlay for displays that take neither.
//!
//! [`Displays`] talks to hardware and may take a while (a DDC/CI exchange is about 50 ms), so
//! it lives on a worker thread of the app's. Dropping it, or Launch ending for any reason,
//! restores software adjustments; what a monitor was told over DDC/CI it remembers itself.

#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
mod ddc;
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
mod edid;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod matching;
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
mod tone;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use none as imp;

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
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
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
    /// Whether this platform has display controls.
    pub const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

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

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod none {
    use super::{Control, DisplayInfo, Tone};

    pub(super) struct Backend;

    impl Backend {
        pub(super) fn new() -> Self {
            Self
        }
        pub(super) fn refresh(&mut self) -> Vec<DisplayInfo> {
            Vec::new()
        }
        pub(super) fn read(&mut self, _: &str, _: Control) -> Option<f32> {
            None
        }
        pub(super) fn write(&mut self, _: &str, _: Control, _: f32) -> bool {
            false
        }
        pub(super) fn set_tone(&mut self, _: &str, _: &Tone) -> bool {
            false
        }
        pub(super) fn set_shade(&mut self, _: &str, _: f32) -> bool {
            false
        }
    }

    pub(super) fn watch(_: impl Fn() + Send + 'static) -> bool {
        false
    }
}
