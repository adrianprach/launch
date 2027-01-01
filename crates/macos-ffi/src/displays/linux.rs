//! Linux displays: the monitors of the Wayland session, their own controls over DDC/CI
//! (`/dev/i2c-N`, which the `i2c` group may open) or the laptop backlight (logind), and
//! software adjustments through `wlr-gamma-control` (Hyprland, Sway and other wlroots-style
//! compositors) or GNOME's own interface. KDE offers neither.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::time::Duration;

use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

use super::ddc::{self, Reply, Value};
use super::edid::Edid;
use super::mutter::{Mutter, same_connector};
use super::tone::{Tone, curves};
use super::{Control, DisplayInfo, Hardware};

const DRM: &str = "/sys/class/drm";
/// The wait DDC/CI asks for between a request and its reply, and after a write.
const DDC_WAIT: Duration = Duration::from_millis(50);
const READ_ATTEMPTS: u32 = 3;

// ---------------------------------------------------------------------------------------------
// Connectors and DDC/CI
// ---------------------------------------------------------------------------------------------

/// A connected graphics-card output as sysfs describes it.
#[derive(Clone, Debug, PartialEq)]
struct Connector {
    /// "DP-2", as compositors name it.
    name: String,
    edid: Option<Edid>,
    /// The I²C bus its DDC lines are on.
    bus: Option<u32>,
}

/// Whether a connector is a built-in panel.
fn is_panel(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|kind| connector.starts_with(kind))
}

fn bus_number(name: &str) -> Option<u32> {
    name.strip_prefix("i2c-")?.parse().ok()
}

/// DisplayPort's AUX channel is a bus inside the connector's folder; elsewhere `ddc` links to
/// the bus.
fn bus_of(dir: &Path) -> Option<u32> {
    let aux = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find_map(|e| bus_number(e.file_name().to_str()?));
    aux.or_else(|| {
        bus_number(
            std::fs::read_link(dir.join("ddc"))
                .ok()?
                .file_name()?
                .to_str()?,
        )
    })
}

fn connectors(root: &Path) -> Vec<Connector> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<Connector> = entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            // "card1-DP-2" → "DP-2".
            let file = entry.file_name();
            let (card, name) = file.to_str()?.split_once('-')?;
            let status = std::fs::read_to_string(dir.join("status")).ok()?;
            if !card.starts_with("card") || status.trim() != "connected" {
                return None;
            }
            Some(Connector {
                name: name.to_owned(),
                edid: Edid::parse(&std::fs::read(dir.join("edid")).unwrap_or_default()),
                bus: bus_of(&dir),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// An open I²C bus with a monitor on it.
struct Bus(File);

impl Bus {
    fn open(number: u32) -> std::io::Result<Self> {
        /// `I2C_SLAVE` from `<linux/i2c-dev.h>`: which address `read` and `write` talk to.
        const I2C_SLAVE: rustix::ioctl::Opcode = 0x0703;
        let file = File::options()
            .read(true)
            .write(true)
            .open(format!("/dev/i2c-{number}"))?;
        // SAFETY: `I2C_SLAVE` takes the 7-bit address as its integer argument and touches no
        // memory; `file` is an open i2c-dev descriptor.
        #[allow(unsafe_code)]
        unsafe {
            let select = rustix::ioctl::IntegerSetter::<I2C_SLAVE>::new_usize(ddc::ADDRESS.into());
            rustix::ioctl::ioctl(&file, select)?;
        }
        Ok(Self(file))
    }

    fn send(&mut self, message: &[u8]) -> bool {
        let mut wire = vec![ddc::HOST];
        wire.extend_from_slice(message);
        // One write is one I²C transfer, so it must not be split up.
        self.0.write(&wire).is_ok_and(|n| n == wire.len())
    }

    /// `Ok(None)`: the monitor says it doesn't have the feature.
    fn get(&mut self, code: u8) -> Result<Option<Value>, ()> {
        for _ in 0..READ_ATTEMPTS {
            if self.send(&ddc::get_request(code)) {
                std::thread::sleep(DDC_WAIT);
                let mut reply = [0u8; ddc::REPLY_LEN];
                if self.0.read(&mut reply).is_ok_and(|n| n == reply.len()) {
                    match ddc::parse_reply(code, &reply) {
                        Reply::Value(v) => return Ok(Some(v)),
                        Reply::Unsupported => return Ok(None),
                        Reply::Invalid => {}
                    }
                }
            }
            std::thread::sleep(DDC_WAIT);
        }
        Err(())
    }

    fn set(&mut self, code: u8, value: u16) -> bool {
        let message = ddc::set_request(code, value);
        (0..READ_ATTEMPTS).any(|_| {
            let ok = self.send(&message);
            std::thread::sleep(DDC_WAIT);
            ok
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Gamma tables over Wayland
// ---------------------------------------------------------------------------------------------

struct Output {
    global: u32,
    proxy: wl_output::WlOutput,
    name: Option<String>,
}

#[derive(Default)]
struct WaylandState {
    outputs: Vec<Output>,
    manager: Option<ZwlrGammaControlManagerV1>,
    /// Gamma table sizes and refusals by output global, as the compositor reports them.
    sizes: HashMap<u32, u32>,
    failed: HashSet<u32>,
}

struct Wayland {
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    /// The displays Launch is adjusting right now. Destroying one restores its picture.
    controls: HashMap<u32, ZwlrGammaControlV1>,
}

impl Wayland {
    fn connect() -> Option<Self> {
        Self::on(Connection::connect_to_env().ok()?)
    }

    fn on(conn: Connection) -> Option<Self> {
        let queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut this = Self {
            queue,
            state: WaylandState::default(),
            controls: HashMap::new(),
        };
        // The globals, then what the outputs say about themselves.
        (this.sync() && this.sync()).then_some(this)
    }

    /// Handles everything the compositor has sent. `false` when the connection is gone.
    fn sync(&mut self) -> bool {
        let ok = self.queue.roundtrip(&mut self.state).is_ok();
        let state = &self.state;
        self.controls.retain(|global, control| {
            let keep =
                !state.failed.contains(global) && state.outputs.iter().any(|o| o.global == *global);
            if !keep {
                control.destroy();
            }
            keep
        });
        ok
    }

    fn global(&self, connector: &str) -> Option<u32> {
        let outputs = &self.state.outputs;
        let output = outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(connector))?;
        Some(output.global)
    }

    /// Asks for control of an output's gamma table; its size when the compositor agrees.
    fn take_control(&mut self, global: u32) -> Option<u32> {
        if !self.controls.contains_key(&global) {
            let manager = self.state.manager.as_ref()?;
            let output = self.state.outputs.iter().find(|o| o.global == global)?;
            self.state.failed.remove(&global);
            self.state.sizes.remove(&global);
            let control = manager.get_gamma_control(&output.proxy, &self.queue.handle(), global);
            self.controls.insert(global, control);
            self.sync();
        }
        let size = self.state.sizes.get(&global).copied()?;
        (self.controls.contains_key(&global) && size > 1).then_some(size)
    }

    fn release(&mut self, global: u32) {
        if let Some(control) = self.controls.remove(&global) {
            control.destroy();
            self.sync();
        }
    }

    /// Whether the compositor lets Launch adjust this output's picture.
    fn can_adjust(&mut self, global: u32) -> bool {
        let held = self.controls.contains_key(&global);
        let able = self.take_control(global).is_some();
        if !held {
            self.release(global);
        }
        able
    }

    fn set(&mut self, global: u32, tone: &Tone) -> bool {
        if tone.is_neutral() {
            self.release(global);
            return true;
        }
        let Some(size) = self.take_control(global) else {
            self.release(global);
            return false;
        };
        let Ok(table) = gamma_table(tone, size as usize) else {
            return false;
        };
        if let Some(control) = self.controls.get(&global) {
            control.set_gamma(table.as_fd());
        }
        self.sync() && self.controls.contains_key(&global)
    }
}

/// The table the protocol wants: an anonymous file with the red, green and blue curves as
/// native-endian 16-bit values, read from its start.
fn gamma_table(tone: &Tone, size: usize) -> std::io::Result<File> {
    let fd = rustix::fs::memfd_create("launch-gamma", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = File::from(fd);
    let bytes: Vec<u8> = curves(tone, size)
        .iter()
        .flatten()
        .flat_map(|v| ((v * f32::from(u16::MAX)).round() as u16).to_ne_bytes())
        .collect();
    file.write_all(&bytes)?;
    file.rewind()?;
    Ok(file)
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == wl_output::WlOutput::interface().name {
                    state.outputs.push(Output {
                        global: name,
                        proxy: registry.bind(name, version.min(4), qh, name),
                        name: None,
                    });
                } else if interface == ZwlrGammaControlManagerV1::interface().name {
                    state.manager = Some(registry.bind(name, 1, qh, ()));
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.outputs.retain(|o| {
                    if o.global == name && o.proxy.version() >= 3 {
                        o.proxy.release();
                    }
                    o.global != name
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(output) = state.outputs.iter_mut().find(|o| o.global == *global)
        {
            output.name = Some(name);
        }
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwlrGammaControlManagerV1,
        _: zwlr_gamma_control_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrGammaControlV1, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                state.sizes.insert(*global, size);
            }
            zwlr_gamma_control_v1::Event::Failed => {
                state.failed.insert(*global);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------------------------

struct Display {
    key: String,
    connector: String,
    panel: bool,
    bus: Option<Bus>,
    /// Each feature's maximum, from its last reading.
    max: HashMap<u8, u16>,
}

#[derive(Default)]
pub(super) struct Backend {
    wayland: Option<Wayland>,
    mutter: Option<Mutter>,
    displays: Vec<Display>,
}

impl Backend {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn refresh(&mut self) -> Vec<DisplayInfo> {
        if !self.wayland.as_mut().is_some_and(Wayland::sync) {
            self.wayland = Wayland::connect();
        }
        // A monitor that was just plugged in names itself one round trip later.
        if let Some(w) = &mut self.wayland {
            w.sync();
        }
        let wlr = (self.wayland.as_ref()).is_some_and(|w| w.state.manager.is_some());
        if self.mutter.is_none() && !wlr {
            self.mutter = Mutter::connect();
        }
        let connected = connectors(Path::new(DRM));
        // The session's own outputs, so a nested or headless output is never mistaken for a
        // real monitor. Without Wayland, or from a compositor too old to name them, whatever is
        // plugged in.
        let named: Vec<String> = (self.wayland.iter())
            .flat_map(|w| w.state.outputs.iter().filter_map(|o| o.name.clone()))
            .collect();
        let names = if named.is_empty() {
            connected.iter().map(|c| c.name.clone()).collect()
        } else {
            named
        };
        self.displays.clear();
        let mut out: Vec<DisplayInfo> = Vec::new();
        for name in names {
            let connector = connected.iter().find(|c| same_connector(&c.name, &name));
            let edid = connector.and_then(|c| c.edid.as_ref());
            let mut key = edid.map_or_else(|| name.clone(), Edid::key);
            if out.iter().any(|d| d.key == key) {
                // Two of the same monitor without serial numbers.
                key = format!("{key}@{name}");
            }
            let panel = is_panel(&name) && crate::linux_logind::brightness().is_some();
            let (bus, hardware) = match connector {
                _ if panel => (None, Hardware::Panel),
                Some(c) if !is_panel(&name) => open_bus(c.bus),
                _ => (None, Hardware::None(None)),
            };
            let ramp = match (&mut self.wayland, &self.mutter) {
                (_, Some(m)) => m.can_adjust(&name),
                (Some(w), None) => w.global(&name).is_some_and(|global| w.can_adjust(global)),
                (None, None) => false,
            };
            out.push(DisplayInfo {
                key: key.clone(),
                name: edid
                    .and_then(|e| e.name.clone())
                    .unwrap_or_else(|| match is_panel(&name) {
                        true => "Built-in display".to_owned(),
                        false => name.clone(),
                    }),
                connection: name.clone(),
                hardware,
                ramp,
                shade: false,
            });
            self.displays.push(Display {
                key,
                connector: name,
                panel,
                bus,
                max: HashMap::new(),
            });
        }
        out
    }

    fn display(&mut self, key: &str) -> Option<&mut Display> {
        self.displays.iter_mut().find(|d| d.key == key)
    }

    pub(super) fn read(&mut self, key: &str, control: Control) -> Option<f32> {
        let d = self.display(key)?;
        if d.panel {
            return (control == Control::Brightness)
                .then(crate::linux_logind::brightness)
                .flatten();
        }
        let code = control.code();
        let value = d.bus.as_mut()?.get(code).ok()??;
        d.max.insert(code, value.max);
        Some(ddc::to_level(value))
    }

    pub(super) fn write(&mut self, key: &str, control: Control, level: f32) -> bool {
        let Some(d) = self.display(key) else {
            return false;
        };
        if d.panel {
            return control == Control::Brightness && crate::linux_logind::set_brightness(level);
        }
        let code = control.code();
        let max = d.max.get(&code).copied().unwrap_or(100);
        d.bus
            .as_mut()
            .is_some_and(|bus| bus.set(code, ddc::from_level(level, max)))
    }

    pub(super) fn set_tone(&mut self, key: &str, tone: &Tone) -> bool {
        let Some(connector) = self.display(key).map(|d| d.connector.clone()) else {
            return false;
        };
        if let Some(m) = &mut self.mutter {
            return m.set(&connector, tone);
        }
        let Some(w) = &mut self.wayland else {
            return tone.is_neutral();
        };
        match w.global(&connector) {
            Some(global) => w.set(global, tone),
            None => false,
        }
    }

    #[allow(clippy::unused_self)]
    pub(super) fn set_shade(&mut self, _key: &str, opacity: f32) -> bool {
        opacity <= 0.0
    }
}

fn open_bus(number: Option<u32>) -> (Option<Bus>, Hardware) {
    let Some(number) = number else {
        return (None, Hardware::None(None));
    };
    match Bus::open(number) {
        Ok(bus) => (Some(bus), Hardware::Monitor),
        Err(err) => {
            let hint = match err.kind() {
                std::io::ErrorKind::PermissionDenied => {
                    "no access to its controls; join the i2c group"
                }
                std::io::ErrorKind::NotFound => "its controls need the i2c-dev kernel module",
                _ => "its controls can't be opened",
            };
            (None, Hardware::None(Some(hint)))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Hot-plugging
// ---------------------------------------------------------------------------------------------

struct OutputWatch<F> {
    outputs: HashSet<u32>,
    changed: bool,
    f: F,
}

impl<F: Fn() + 'static> Dispatch<wl_registry::WlRegistry, ()> for OutputWatch<F> {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.changed |= match event {
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == wl_output::WlOutput::interface().name => state.outputs.insert(name),
            wl_registry::Event::GlobalRemove { name } => state.outputs.remove(&name),
            _ => false,
        };
    }
}

/// Calls `f` whenever a monitor is plugged in or unplugged, from a thread of its own that
/// sleeps until the compositor says so. Ends with the Wayland session.
pub(super) fn watch(f: impl Fn() + Send + 'static) -> bool {
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    std::thread::Builder::new()
        .name("launch-display-watch".to_owned())
        .spawn(move || {
            let mut queue = conn.new_event_queue();
            conn.display().get_registry(&queue.handle(), ());
            let mut state = OutputWatch {
                outputs: HashSet::new(),
                changed: false,
                f,
            };
            if queue.roundtrip(&mut state).is_err() {
                return;
            }
            state.changed = false;
            while queue.blocking_dispatch(&mut state).is_ok() {
                if std::mem::take(&mut state.changed) {
                    (state.f)();
                }
            }
        })
        .is_ok()
}
