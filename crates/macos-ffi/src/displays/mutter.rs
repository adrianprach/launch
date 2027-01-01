//! Gamma tables on GNOME, whose compositor (Mutter) takes them over D-Bus instead of a Wayland
//! protocol. Mutter keeps the last table after the program that set it has ended, so the
//! original goes back when this is dropped.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use super::tone::{Curves, Tone, from_words, is_ours, linear, over, to_words};

const NAME: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";

type Properties = HashMap<String, OwnedValue>;
/// Id, hardware id, position and size, current mode, transform, transforms, properties.
type Crtc = (u32, i64, i32, i32, i32, i32, i32, u32, Vec<u32>, Properties);
/// Id, hardware id, current CRTC, possible CRTCs, connector name, modes, clones, properties.
type Output = (
    u32,
    i64,
    i32,
    Vec<u32>,
    String,
    Vec<u32>,
    Vec<u32>,
    Properties,
);
type Mode = (u32, i64, u32, u32, f64, u32);
type Resources = (u32, Vec<Crtc>, Vec<Output>, Vec<Mode>, i32, i32);
type Table = (Vec<u16>, Vec<u16>, Vec<u16>);

/// Whether two names mean the same connector: the kernel's "HDMI-A-1" is GNOME's "HDMI-1".
pub(super) fn same_connector(a: &str, b: &str) -> bool {
    fn plain(name: &str) -> (&str, &str) {
        match name.strip_prefix("HDMI-A-") {
            Some(port) => ("HDMI-", port),
            None => name.split_at(name.rfind('-').map_or(0, |i| i + 1)),
        }
    }
    plain(a) == plain(b)
}

pub(super) struct Mutter {
    bus: Connection,
    /// The tables of the displays adjusted right now, by connector, to adjust from and go back
    /// to.
    originals: HashMap<String, Curves>,
}

impl Mutter {
    /// `None` outside GNOME.
    pub(super) fn connect() -> Option<Self> {
        let this = Self {
            bus: Connection::session().ok()?,
            originals: HashMap::new(),
        };
        this.resources().is_some().then_some(this)
    }

    fn call<A, R>(&self, method: &str, arguments: &A) -> Option<R>
    where
        A: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        let reply = self
            .bus
            .call_method(Some(NAME), PATH, Some(NAME), method, arguments)
            .ok()?;
        reply.body().deserialize().ok()
    }

    fn resources(&self) -> Option<Resources> {
        self.call("GetResources", &())
    }

    /// The configuration's serial number, which every call needs, and the connector's CRTC.
    fn find(&self, connector: &str) -> Option<(u32, u32)> {
        let (serial, _, outputs, ..) = self.resources()?;
        let output = outputs.iter().find(|o| same_connector(&o.4, connector))?;
        Some((serial, u32::try_from(output.2).ok()?))
    }

    fn table(&self, at: (u32, u32)) -> Option<Curves> {
        let (red, green, blue): Table = self.call("GetCrtcGamma", &at)?;
        let usable = red.len() > 1 && red.len() == green.len() && red.len() == blue.len();
        usable.then(|| from_words(&[&red, &green, &blue]))
    }

    fn set_table(&self, (serial, crtc): (u32, u32), curves: &Curves) -> bool {
        let [red, green, blue] = to_words(curves);
        self.call::<_, ()>("SetCrtcGamma", &(serial, crtc, red, green, blue))
            .is_some()
    }

    pub(super) fn can_adjust(&self, connector: &str) -> bool {
        self.find(connector)
            .is_some_and(|at| self.table(at).is_some())
    }

    pub(super) fn set(&mut self, connector: &str, tone: &Tone) -> bool {
        if tone.is_neutral() && !self.originals.contains_key(connector) {
            return true;
        }
        let Some(at) = self.find(connector) else {
            return false;
        };
        if tone.is_neutral() {
            return match self.originals.remove(connector) {
                Some(original) => self.set_table(at, &original),
                None => true,
            };
        }
        if !self.originals.contains_key(connector) {
            let Some(now) = self.table(at) else {
                return false;
            };
            // Left behind by a Launch that was killed: not what to go back to.
            let original = if is_ours(tone, &now) {
                linear(now[0].len())
            } else {
                now
            };
            self.originals.insert(connector.to_owned(), original);
        }
        self.originals
            .get(connector)
            .is_some_and(|original| self.set_table(at, &over(tone, original)))
    }
}

impl Drop for Mutter {
    fn drop(&mut self) {
        for (connector, original) in std::mem::take(&mut self.originals) {
            if let Some(at) = self.find(&connector) {
                self.set_table(at, &original);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_names_match_across_kernel_and_gnome() {
        assert!(same_connector("HDMI-A-1", "HDMI-1"));
        assert!(same_connector("HDMI-A-1", "HDMI-A-1"));
        assert!(same_connector("DP-2", "DP-2"));
        assert!(!same_connector("HDMI-A-1", "HDMI-2"));
        assert!(!same_connector("DP-1", "eDP-1"));
        assert!(!same_connector("DVI-D-1", "DVI-I-1"));
    }

    #[test]
    fn the_replies_have_mutters_types() {
        use zbus::zvariant::Type;
        assert_eq!(
            Resources::SIGNATURE.to_string(),
            "(ua(uxiiiiiuaua{sv})a(uxiausauaua{sv})a(uxuudu)ii)"
        );
    }
}
