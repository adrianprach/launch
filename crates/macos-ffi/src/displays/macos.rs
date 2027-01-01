//! macOS displays. Public CoreGraphics calls list the displays and set their gamma tables.
//! macOS has no public call for brightness, so the rest goes through the same private ones
//! MonitorControl, m1ddc and BetterDisplay rely on, looked up at run time so that Launch still
//! starts (with software adjustments only) if Apple removes them:
//!
//! - `DisplayServices*Brightness` for the built-in panel and Apple's own displays;
//! - `IOAVService*I2C` for DDC/CI to other monitors, on Apple silicon;
//! - `CoreDisplay_DisplayCreateInfoDictionary` for a display's name and registry path.
//!
//! A display that takes neither DDC/CI nor a gamma table (DisplayLink docks, AirPlay, Sidecar)
//! can still be dimmed with a click-through black window over it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSScreen, NSWindow, NSWindowCollectionBehavior,
    NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDisplayGammaTableCapacity, CGDisplayIsBuiltin, CGDisplayModelNumber, CGDisplaySerialNumber,
    CGDisplayVendorNumber, CGError, CGGetDisplayTransferByTable, CGGetOnlineDisplayList,
    CGSetDisplayTransferByTable, CGShieldingWindowLevel,
};
use objc2_foundation::NSOperationQueue;

use super::ddc::{self, Reply, Value};
use super::edid::Edid;
use super::matching::{Channel, Screen, pair};
use super::tone::{Tone, over};
use super::{Control, DisplayInfo, Hardware};

const MAX_DISPLAYS: usize = 16;
const READ_ATTEMPTS: u32 = 4;
/// Before each write, and the wait DDC/CI asks for before reading a reply.
const WRITE_WAIT: Duration = Duration::from_millis(10);
const READ_WAIT: Duration = Duration::from_millis(50);

// ---------------------------------------------------------------------------------------------
// Private system calls
// ---------------------------------------------------------------------------------------------

type GetBrightness = unsafe extern "C" fn(u32, *mut f32) -> i32;
type SetBrightness = unsafe extern "C" fn(u32, f32) -> i32;
type DisplayInfoDictionary = unsafe extern "C" fn(u32) -> *mut CFType;
type CreateService = unsafe extern "C" fn(*const c_void, u32) -> *mut CFType;
type ReadI2c = unsafe extern "C" fn(*const CFType, u32, u32, *mut c_void, u32) -> i32;
type WriteI2c = unsafe extern "C" fn(*const CFType, u32, u32, *const c_void, u32) -> i32;

#[derive(Clone, Copy)]
struct I2c {
    create: CreateService,
    read: ReadI2c,
    write: WriteI2c,
}

/// The private functions that exist on this Mac.
struct Private {
    get_brightness: Option<GetBrightness>,
    set_brightness: Option<SetBrightness>,
    info: Option<DisplayInfoDictionary>,
    i2c: Option<I2c>,
}

fn symbol(library: &CStr, name: &CStr) -> Option<NonNull<c_void>> {
    // SAFETY: both strings are NUL-terminated. The libraries are system frameworks; the handle
    // is never closed, so the address stays valid for the life of the process.
    #[allow(unsafe_code)]
    unsafe {
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            return None;
        }
        NonNull::new(libc::dlsym(handle, name.as_ptr()))
    }
}

fn private() -> &'static Private {
    static PRIVATE: OnceLock<Private> = OnceLock::new();
    PRIVATE.get_or_init(|| {
        let services =
            c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
        let core_display = c"/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay";
        let iokit = c"/System/Library/Frameworks/IOKit.framework/IOKit";
        // SAFETY: each symbol is turned into a pointer to a C function with the signature the
        // projects named above use for it on every macOS release they support.
        #[allow(unsafe_code)]
        unsafe {
            use std::mem::transmute;
            let i2c = match (
                symbol(iokit, c"IOAVServiceCreateWithService"),
                symbol(iokit, c"IOAVServiceReadI2C"),
                symbol(iokit, c"IOAVServiceWriteI2C"),
            ) {
                (Some(create), Some(read), Some(write)) => Some(I2c {
                    create: transmute::<NonNull<c_void>, CreateService>(create),
                    read: transmute::<NonNull<c_void>, ReadI2c>(read),
                    write: transmute::<NonNull<c_void>, WriteI2c>(write),
                }),
                _ => None,
            };
            Private {
                get_brightness: symbol(services, c"DisplayServicesGetBrightness")
                    .map(|f| transmute::<NonNull<c_void>, GetBrightness>(f)),
                set_brightness: symbol(services, c"DisplayServicesSetBrightness")
                    .map(|f| transmute::<NonNull<c_void>, SetBrightness>(f)),
                info: symbol(core_display, c"CoreDisplay_DisplayCreateInfoDictionary")
                    .map(|f| transmute::<NonNull<c_void>, DisplayInfoDictionary>(f)),
                i2c,
            }
        }
    })
}

fn panel_brightness(id: u32) -> Option<f32> {
    let get = private().get_brightness?;
    let mut level = -1.0f32;
    // SAFETY: `level` is a live local the call writes one float to.
    #[allow(unsafe_code)]
    let status = unsafe { get(id, &raw mut level) };
    (status == 0 && (0.0..=1.0).contains(&level)).then_some(level)
}

fn set_panel_brightness(id: u32, level: f32) -> bool {
    private().set_brightness.is_some_and(|set| {
        // SAFETY: plain values only.
        #[allow(unsafe_code)]
        unsafe {
            set(id, level.clamp(0.0, 1.0)) == 0
        }
    })
}

/// Takes ownership of a CoreFoundation object returned under the Create rule.
fn owned(object: *mut CFType) -> Option<CFRetained<CFType>> {
    let object = NonNull::new(object)?;
    // SAFETY: callers pass the non-null result of a Create/Copy function, which the caller
    // owns (+1); `CFRetained` releases it.
    #[allow(unsafe_code)]
    Some(unsafe { CFRetained::from_raw(object) })
}

/// One of the system's display dictionaries: string keys, any kind of value.
fn typed(dictionary: &CFDictionary) -> &CFDictionary<CFString, CFType> {
    // SAFETY: only the key and value types change, which are markers. The dictionaries passed
    // here have string keys, and values are CoreFoundation objects whose type every caller
    // checks before use.
    #[allow(unsafe_code)]
    unsafe {
        &*ptr::from_ref(dictionary).cast()
    }
}

fn entry(dictionary: &CFDictionary, key: &str) -> Option<CFRetained<CFType>> {
    typed(dictionary).get(&CFString::from_str(key))
}

fn text(value: CFRetained<CFType>) -> Option<String> {
    Some(value.downcast::<CFString>().ok()?.to_string())
}

fn truthy(value: &CFType) -> bool {
    value
        .downcast_ref::<CFBoolean>()
        .map(CFBoolean::as_bool)
        .or_else(|| Some(value.downcast_ref::<CFNumber>()?.as_i64()? != 0))
        .unwrap_or(false)
}

/// What CoreDisplay says about a display.
#[derive(Default)]
struct Description {
    name: Option<String>,
    location: Option<String>,
    /// Drawn by software (DisplayLink, AirPlay, Sidecar): gamma tables do nothing there.
    virtual_device: bool,
}

fn describe(id: u32) -> Description {
    let Some(info) = private().info else {
        return Description::default();
    };
    // SAFETY: takes a display id and returns an owned dictionary, or null for unknown ids.
    #[allow(unsafe_code)]
    let raw = unsafe { info(id) };
    let Some(dict) = owned(raw).and_then(|d| d.downcast::<CFDictionary>().ok()) else {
        return Description::default();
    };
    // The names by language; English, else whichever there is.
    let name = entry(&dict, "DisplayProductName").and_then(|names| {
        let names = names.downcast::<CFDictionary>().ok()?;
        entry(&names, "en_US").and_then(text).or_else(|| {
            let (_, values) = typed(&names).to_vecs();
            values.into_iter().find_map(text)
        })
    });
    let flag = |key| entry(&dict, key).is_some_and(|v| truthy(&v));
    Description {
        name: name.filter(|n| !n.trim().is_empty()),
        location: entry(&dict, "IODisplayLocation").and_then(text),
        virtual_device: flag("kCGDisplayIsVirtualDevice") || flag("kCGDisplayIsAirPlay"),
    }
}

// ---------------------------------------------------------------------------------------------
// DDC/CI channels in the I/O Registry
// ---------------------------------------------------------------------------------------------

/// Public IOKit calls.
#[allow(unsafe_code)]
mod iokit {
    use super::{CFString, CFType, c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        pub(super) fn IORegistryGetRootEntry(main_port: u32) -> u32;
        pub(super) fn IORegistryEntryCreateIterator(
            entry: u32,
            plane: *const c_char,
            options: u32,
            iterator: *mut u32,
        ) -> i32;
        pub(super) fn IOIteratorNext(iterator: u32) -> u32;
        pub(super) fn IOObjectRelease(object: u32) -> i32;
        pub(super) fn IORegistryEntryGetName(entry: u32, name: *mut c_char) -> i32;
        pub(super) fn IORegistryEntryGetPath(
            entry: u32,
            plane: *const c_char,
            path: *mut c_char,
        ) -> i32;
        pub(super) fn IORegistryEntryGetParentEntry(
            entry: u32,
            plane: *const c_char,
            parent: *mut u32,
        ) -> i32;
        pub(super) fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: &CFString,
            allocator: *const c_void,
            options: u32,
        ) -> *mut CFType;
    }
}

const SERVICE_PLANE: &CStr = c"IOService";
/// `kIORegistryIterateRecursively`.
const RECURSIVELY: u32 = 1;

/// An I/O Registry object, released when dropped.
struct Node(u32);

impl Drop for Node {
    fn drop(&mut self) {
        // SAFETY: the object came from a call that returned a reference to us, released once.
        #[allow(unsafe_code)]
        unsafe {
            iokit::IOObjectRelease(self.0);
        }
    }
}

impl Node {
    fn root() -> Option<Self> {
        // SAFETY: port 0 is the default main port.
        #[allow(unsafe_code)]
        let root = unsafe { iokit::IORegistryGetRootEntry(0) };
        (root != 0).then_some(Self(root))
    }

    fn parent(&self) -> Option<Self> {
        let mut parent = 0;
        // SAFETY: `parent` is a live local the call writes one object to.
        #[allow(unsafe_code)]
        let status = unsafe {
            iokit::IORegistryEntryGetParentEntry(self.0, SERVICE_PLANE.as_ptr(), &raw mut parent)
        };
        (status == 0 && parent != 0).then_some(Self(parent))
    }

    fn name(&self) -> String {
        // `io_name_t` is 128 characters.
        let mut buffer = [0 as c_char; 128];
        // SAFETY: the buffer has the size the call is documented to write at most.
        #[allow(unsafe_code)]
        let status = unsafe { iokit::IORegistryEntryGetName(self.0, buffer.as_mut_ptr()) };
        if status == 0 {
            c_text(&buffer)
        } else {
            String::new()
        }
    }

    fn path(&self) -> Option<String> {
        // `io_string_t` is 512 characters.
        let mut buffer = [0 as c_char; 512];
        // SAFETY: the buffer has the size the call is documented to write at most.
        #[allow(unsafe_code)]
        let status = unsafe {
            iokit::IORegistryEntryGetPath(self.0, SERVICE_PLANE.as_ptr(), buffer.as_mut_ptr())
        };
        (status == 0).then(|| c_text(&buffer))
    }

    fn text_property(&self, key: &str, options: u32) -> Option<String> {
        let key = CFString::from_str(key);
        // SAFETY: `key` outlives the call; a null allocator means the default one.
        #[allow(unsafe_code)]
        let value =
            unsafe { iokit::IORegistryEntryCreateCFProperty(self.0, &key, ptr::null(), options) };
        owned(value).and_then(text)
    }
}

fn c_text(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An open DDC/CI channel to an external monitor.
struct Service {
    object: CFRetained<CFType>,
    /// Where the channel expects DDC/CI: [`ddc::ADDRESS`], or a converter's own address.
    address: u32,
    i2c: I2c,
}

impl Service {
    fn read_bytes(&self, address: u32, offset: u32, into: &mut [u8]) -> bool {
        // SAFETY: `object` is a live IOAVService; the buffer is writable for the length given.
        #[allow(unsafe_code)]
        let status = unsafe {
            (self.i2c.read)(
                CFRetained::as_ptr(&self.object).as_ptr(),
                address,
                offset,
                into.as_mut_ptr().cast(),
                into.len() as u32,
            )
        };
        status == 0
    }

    /// Sent twice: many monitors miss the first message after a pause.
    fn send(&self, message: &[u8]) -> bool {
        let mut sent = false;
        for _ in 0..2 {
            std::thread::sleep(WRITE_WAIT);
            // SAFETY: `object` is a live IOAVService; the buffer is readable for its length.
            #[allow(unsafe_code)]
            let status = unsafe {
                (self.i2c.write)(
                    CFRetained::as_ptr(&self.object).as_ptr(),
                    self.address,
                    u32::from(ddc::HOST),
                    message.as_ptr().cast(),
                    message.len() as u32,
                )
            };
            sent |= status == 0;
        }
        sent
    }

    fn edid(&self) -> Option<Edid> {
        let mut raw = [0u8; 128];
        (0..2).find_map(|_| {
            self.read_bytes(0x50, 0, &mut raw)
                .then(|| Edid::parse(&raw))
                .flatten()
        })
    }

    fn get(&self, code: u8) -> Option<Value> {
        for _ in 0..READ_ATTEMPTS {
            if self.send(&ddc::get_request(code)) {
                std::thread::sleep(READ_WAIT);
                let mut reply = [0u8; ddc::REPLY_LEN];
                if self.read_bytes(self.address, u32::from(ddc::HOST), &mut reply) {
                    match ddc::parse_reply(code, &reply) {
                        Reply::Value(v) => return Some(v),
                        Reply::Unsupported => return None,
                        Reply::Invalid => {}
                    }
                }
            }
            std::thread::sleep(WRITE_WAIT);
        }
        None
    }
}

/// Every external monitor's channel, with what is known for telling whose it is.
fn channels() -> Vec<(Channel, Service)> {
    let (Some(i2c), Some(root)) = (private().i2c, Node::root()) else {
        return Vec::new();
    };
    let mut iterator = 0;
    // SAFETY: `iterator` is a live local the call writes one object to.
    #[allow(unsafe_code)]
    let status = unsafe {
        iokit::IORegistryEntryCreateIterator(
            root.0,
            SERVICE_PLANE.as_ptr(),
            RECURSIVELY,
            &raw mut iterator,
        )
    };
    if status != 0 {
        return Vec::new();
    }
    let iterator = Node(iterator);
    let mut framebuffer = None;
    let mut out = Vec::new();
    loop {
        // SAFETY: a live iterator; it returns 0 at the end, else an object we own.
        #[allow(unsafe_code)]
        let next = unsafe { iokit::IOIteratorNext(iterator.0) };
        if next == 0 {
            return out;
        }
        let node = Node(next);
        match node.name().as_str() {
            // The registry lists a framebuffer before the channel that belongs to it.
            "AppleCLCD2" | "IOMobileFramebufferShim" => framebuffer = node.path(),
            "DCPAVServiceProxy"
                if node.text_property("Location", RECURSIVELY).as_deref() == Some("External") =>
            {
                // SAFETY: a null allocator is the default one; `node` is a live registry
                // entry. Returns an owned object or null.
                #[allow(unsafe_code)]
                let object = unsafe { (i2c.create)(ptr::null(), node.0) };
                let Some(object) = owned(object) else {
                    continue;
                };
                // The HDMI port of some Macs has a DisplayPort converter in front of it that
                // passes DDC/CI on at an address of its own.
                let converter = node
                    .parent()
                    .and_then(|p| p.text_property("EPICProviderClass", 0))
                    .is_some_and(|class| class == "AppleDCPMCDP29XX");
                let service = Service {
                    object,
                    address: if converter { 0xB7 } else { ddc::ADDRESS.into() },
                    i2c,
                };
                let channel = Channel {
                    location: framebuffer.clone(),
                    edid: service.edid(),
                };
                out.push((channel, service));
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Gamma tables
// ---------------------------------------------------------------------------------------------

type Table = [Vec<f32>; 3];

fn gamma_table(id: u32) -> Option<Table> {
    let capacity = CGDisplayGammaTableCapacity(id);
    if capacity < 2 {
        return None;
    }
    let mut table: Table = std::array::from_fn(|_| vec![0.0; capacity as usize]);
    let mut count = 0;
    let [red, green, blue] = &mut table;
    // SAFETY: three buffers of `capacity` floats and a live counter.
    #[allow(unsafe_code)]
    let status = unsafe {
        CGGetDisplayTransferByTable(
            id,
            capacity,
            red.as_mut_ptr(),
            green.as_mut_ptr(),
            blue.as_mut_ptr(),
            &raw mut count,
        )
    };
    if status != CGError::Success || count < 2 {
        return None;
    }
    for curve in &mut table {
        curve.truncate(count as usize);
    }
    Some(table)
}

fn set_gamma_table(id: u32, [red, green, blue]: &Table) -> bool {
    // SAFETY: the three curves have the same length, which is the size passed.
    #[allow(unsafe_code)]
    let status = unsafe {
        CGSetDisplayTransferByTable(
            id,
            red.len() as u32,
            red.as_ptr(),
            green.as_ptr(),
            blue.as_ptr(),
        )
    };
    status == CGError::Success
}

// ---------------------------------------------------------------------------------------------
// The overlay
// ---------------------------------------------------------------------------------------------

thread_local! {
    /// The overlay windows by display; only ever touched on the main thread.
    static SHADES: RefCell<HashMap<u32, Retained<NSWindow>>> = RefCell::default();
}

/// Shows, updates or removes a display's overlay. AppKit windows belong to the main thread, so
/// this queues the work there.
fn queue_shade(id: u32, opacity: f32) {
    let block = RcBlock::new(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            shade(mtm, id, opacity);
        }
    });
    // SAFETY: the block owns only a display id and a number, so it may run on another thread.
    #[allow(unsafe_code)]
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

/// Removes the overlays of displays that are gone; macOS would move them to another display.
fn queue_shade_cleanup() {
    let block = RcBlock::new(|| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let ids: Vec<u32> = NSScreen::screens(mtm)
            .iter()
            .filter_map(|s| crate::macos::display_id(&s))
            .collect();
        SHADES.with_borrow_mut(|shades| {
            shades.retain(|id, window| {
                let keep = ids.contains(id);
                if !keep {
                    window.orderOut(None);
                }
                keep
            });
        });
    });
    // SAFETY: the block owns nothing, so it may run on another thread.
    #[allow(unsafe_code)]
    unsafe {
        NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

fn shade(mtm: MainThreadMarker, id: u32, opacity: f32) {
    let screen = NSScreen::screens(mtm)
        .iter()
        .find(|s| crate::macos::display_id(s) == Some(id));
    SHADES.with_borrow_mut(|shades| {
        let Some(screen) = screen.filter(|_| opacity > 0.0) else {
            if let Some(window) = shades.remove(&id) {
                window.orderOut(None);
            }
            return;
        };
        let window = shades
            .entry(id)
            .or_insert_with(|| shade_window(mtm, &screen));
        window.setFrame_display(screen.frame(), true);
        window.setAlphaValue(f64::from(opacity));
        window.orderFrontRegardless();
    });
}

fn shade_window(mtm: MainThreadMarker, screen: &NSScreen) -> Retained<NSWindow> {
    // SAFETY: the designated initialiser, on the main thread, with plain values.
    #[allow(unsafe_code)]
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            screen.frame(),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: we hold the window ourselves, so AppKit must not release it on close.
    #[allow(unsafe_code)]
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    // Above full-screen apps, the menu bar and the Dock, on every Space, and not in
    // screenshots or screen sharing.
    window.setLevel(CGShieldingWindowLevel() as isize);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setSharingType(NSWindowSharingType::None);
    window
}

// ---------------------------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------------------------

struct Display {
    key: String,
    id: u32,
    panel: bool,
    service: Option<Service>,
    /// Each feature's maximum, from its last reading.
    max: HashMap<u8, u16>,
}

pub(super) struct Backend {
    displays: Vec<Display>,
    /// The calibrated tables of the displays adjusted right now, to adjust from and go back to.
    calibrated: HashMap<String, Table>,
}

fn online_displays() -> Vec<u32> {
    let mut ids = [0u32; MAX_DISPLAYS];
    let mut count = 0;
    // SAFETY: a buffer of `MAX_DISPLAYS` ids and a live counter.
    #[allow(unsafe_code)]
    let status =
        unsafe { CGGetOnlineDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &raw mut count) };
    if status != CGError::Success {
        return Vec::new();
    }
    ids[..(count as usize).min(MAX_DISPLAYS)].to_vec()
}

impl Backend {
    pub(super) fn new() -> Self {
        Self {
            displays: Vec::new(),
            calibrated: HashMap::new(),
        }
    }

    pub(super) fn refresh(&mut self) -> Vec<DisplayInfo> {
        queue_shade_cleanup();
        let mut ids = online_displays();
        ids.sort_by_key(|id| !CGDisplayIsBuiltin(*id));
        let descriptions: Vec<Description> = ids.iter().map(|id| describe(*id)).collect();
        let panels: Vec<bool> = ids
            .iter()
            .map(|id| CGDisplayIsBuiltin(*id) || panel_brightness(*id).is_some())
            .collect();

        // Hand the DDC/CI channels to the displays that aren't Apple panels.
        let externals: Vec<usize> = (0..ids.len()).filter(|i| !panels[*i]).collect();
        let mut services: Vec<Option<Service>> = Vec::new();
        let mut facts = Vec::new();
        if !externals.is_empty() {
            for (channel, service) in channels() {
                facts.push(channel);
                services.push(Some(service));
            }
        }
        let screens: Vec<Screen> = externals
            .iter()
            .map(|&i| Screen {
                location: descriptions[i].location.clone(),
                vendor: CGDisplayVendorNumber(ids[i]),
                model: CGDisplayModelNumber(ids[i]),
                serial: CGDisplaySerialNumber(ids[i]),
            })
            .collect();
        let mut channel_of: HashMap<usize, usize> = HashMap::new();
        for (&i, channel) in externals.iter().zip(pair(&screens, &facts)) {
            if let Some(channel) = channel {
                channel_of.insert(i, channel);
            }
        }

        self.displays.clear();
        let mut out: Vec<DisplayInfo> = Vec::new();
        for (i, (&id, about)) in ids.iter().zip(descriptions).enumerate() {
            let builtin = CGDisplayIsBuiltin(id);
            let mut key = if builtin {
                "builtin".to_owned()
            } else {
                format!(
                    "{:04x}-{:04x}-{:08x}",
                    CGDisplayVendorNumber(id),
                    CGDisplayModelNumber(id),
                    CGDisplaySerialNumber(id)
                )
            };
            if out.iter().any(|d| d.key == key) {
                // Two of the same monitor without serial numbers.
                key = format!("{key}@{id}");
            }
            let service = channel_of.get(&i).and_then(|&c| services[c].take());
            let hardware = if panels[i] {
                Hardware::Panel
            } else if service.is_some() {
                Hardware::Monitor
            } else if private().i2c.is_none() {
                Hardware::None(Some("its own controls need an Apple silicon Mac"))
            } else {
                Hardware::None(Some("this connection doesn't carry its own controls"))
            };
            out.push(DisplayInfo {
                key: key.clone(),
                name: match about.name {
                    Some(name) => name,
                    None if builtin => "Built-in Display".to_owned(),
                    None => format!("Display {}", i + 1),
                },
                connection: if builtin { "Built-in" } else { "" }.to_owned(),
                hardware,
                ramp: !about.virtual_device && CGDisplayGammaTableCapacity(id) > 1,
                shade: true,
            });
            self.displays.push(Display {
                key,
                id,
                panel: panels[i],
                service,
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
                .then(|| panel_brightness(d.id))
                .flatten();
        }
        let code = control.code();
        let value = d.service.as_ref()?.get(code)?;
        d.max.insert(code, value.max);
        Some(ddc::to_level(value))
    }

    pub(super) fn write(&mut self, key: &str, control: Control, level: f32) -> bool {
        let Some(d) = self.display(key) else {
            return false;
        };
        if d.panel {
            return control == Control::Brightness && set_panel_brightness(d.id, level);
        }
        let code = control.code();
        let max = d.max.get(&code).copied().unwrap_or(100);
        d.service
            .as_ref()
            .is_some_and(|s| s.send(&ddc::set_request(code, ddc::from_level(level, max))))
    }

    pub(super) fn set_tone(&mut self, key: &str, tone: &Tone) -> bool {
        let Some(id) = self.display(key).map(|d| d.id) else {
            return false;
        };
        if tone.is_neutral() {
            return match self.calibrated.remove(key) {
                Some(table) => set_gamma_table(id, &table),
                None => true,
            };
        }
        let table = match self.calibrated.get(key) {
            Some(table) => table,
            None => {
                let Some(table) = gamma_table(id) else {
                    return false;
                };
                self.calibrated.entry(key.to_owned()).or_insert(table)
            }
        };
        set_gamma_table(id, &over(tone, table))
    }

    pub(super) fn set_shade(&mut self, key: &str, opacity: f32) -> bool {
        let Some(id) = self.display(key).map(|d| d.id) else {
            return false;
        };
        queue_shade(id, opacity);
        true
    }
}

pub(super) fn watch(f: impl Fn() + Send + 'static) -> bool {
    let f = std::rc::Rc::new(f);
    let waking = f.clone();
    let observers = [
        crate::on_screen_parameters_change(move || f()),
        crate::macos::observe(
            crate::macos::Center::Workspace,
            "NSWorkspaceScreensDidWakeNotification",
            Box::new(move |_| waking()),
        )
        .map(|inner| crate::Observer { _inner: inner }),
    ];
    let watching = observers.iter().all(Option::is_some);
    // They last as long as Launch does.
    std::mem::forget(observers);
    watching
}
