//! AppKit glue. `unsafe` is allowed only on the items marked `#[allow(unsafe_code)]`.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSApplication, NSEvent, NSScreen, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSNumber, NSObject,
    NSObjectProtocol, NSOperationQueue, NSRect, NSString,
};
use objc2_quartz_core::CATransaction;

use crate::geometry::{ScreenInfo, notch_from_areas};

// ---------------------------------------------------------------------------------------------
// Hover: NSTrackingArea owner
// ---------------------------------------------------------------------------------------------

pub(crate) struct HoverIvars {
    on_change: Box<dyn Fn(bool)>,
}

// `define_class!` expands to `unsafe impl` blocks that register an Objective-C class.
#[allow(unsafe_code)]
mod owner {
    use super::*;

    define_class!(
        // SAFETY: `NSObject` has no subclassing requirements; the class only adds two
        // `NSResponder`-style mouse methods with the exact selectors and signatures AppKit uses
        // for tracking-area owners (`- (void)mouseEntered:(NSEvent *)event`).
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "LaunchNotchHoverOwner"]
        #[ivars = HoverIvars]
        pub(crate) struct HoverOwner;

        impl HoverOwner {
            #[unsafe(method(mouseEntered:))]
            fn mouse_entered(&self, _event: &NSEvent) {
                (self.ivars().on_change)(true);
            }

            #[unsafe(method(mouseExited:))]
            fn mouse_exited(&self, _event: &NSEvent) {
                (self.ivars().on_change)(false);
            }
        }
    );
}

use owner::HoverOwner;

pub(crate) struct HoverInner {
    view: Retained<NSView>,
    area: Retained<NSTrackingArea>,
    /// The tracking area does not retain its owner, so the owner lives exactly as long as the
    /// area stays installed (it is removed in `Drop` before this field drops).
    _owner: Retained<HoverOwner>,
}

impl Drop for HoverInner {
    fn drop(&mut self) {
        self.view.removeTrackingArea(&self.area);
    }
}

fn window_for(mtm: MainThreadMarker, window_number: u32) -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(mtm).windowWithWindowNumber(window_number as isize)
}

pub(crate) fn track_hover(window_number: u32, on_change: Box<dyn Fn(bool)>) -> Option<HoverInner> {
    let mtm = MainThreadMarker::new()?;
    let window = window_for(mtm, window_number)?;
    let view = window.contentView()?;
    let owner: Retained<HoverOwner> = {
        let this = HoverOwner::alloc(mtm).set_ivars(HoverIvars { on_change });
        // SAFETY: `this` is a freshly allocated `HoverOwner` with its ivars set; `init` is
        // `NSObject`'s designated initialiser and returns the same, now initialised, object.
        #[allow(unsafe_code)]
        unsafe {
            msg_send![super(this), init]
        }
    };
    let options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let owner_obj: &AnyObject = &owner;
    // SAFETY: called on the main thread (`mtm`). `owner` responds to `mouseEntered:` and
    // `mouseExited:`, the only messages these options send, and outlives the area (see
    // `HoverInner`). `InVisibleRect` makes AppKit ignore the rect, so a zero rect is valid;
    // `userInfo` may be nil.
    #[allow(unsafe_code)]
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            options,
            Some(owner_obj),
            None,
        )
    };
    view.addTrackingArea(&area);
    Some(HoverInner {
        view,
        area,
        _owner: owner,
    })
}

// ---------------------------------------------------------------------------------------------
// Notification observers
// ---------------------------------------------------------------------------------------------

pub(crate) enum Center {
    /// `NSNotificationCenter.defaultCenter` (application notifications).
    App,
    /// `NSWorkspace.sharedWorkspace.notificationCenter` (Space changes).
    Workspace,
    /// `NSDistributedNotificationCenter.defaultCenter` (messages from other apps).
    Distributed,
}

pub(crate) struct ObserverInner {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    /// Keeps the block (and the closure it owns) alive while registered.
    _block: RcBlock<dyn Fn(NonNull<NSNotification>)>,
}

impl Drop for ObserverInner {
    fn drop(&mut self) {
        let token: &AnyObject = self.token.as_ref();
        // SAFETY: `token` is the opaque observer `addObserverForName:object:queue:usingBlock:`
        // returned for this same center, which is exactly what `removeObserver:` expects.
        #[allow(unsafe_code)]
        unsafe {
            self.center.removeObserver(token);
        }
    }
}

/// Observes `name` on `center`; `f` gets the notification's `object` when it is a string (how
/// apps pass payloads over distributed notifications).
pub(crate) fn observe(
    center: Center,
    name: &str,
    f: Box<dyn Fn(Option<String>)>,
) -> Option<ObserverInner> {
    // Registering from the main thread with the main queue means the block only ever runs on
    // the main thread, so the closure need not be `Send`.
    let _mtm = MainThreadMarker::new()?;
    let center = match center {
        Center::App => NSNotificationCenter::defaultCenter(),
        Center::Workspace => NSWorkspace::sharedWorkspace().notificationCenter(),
        Center::Distributed => NSDistributedNotificationCenter::defaultCenter().into_super(),
    };
    // The notification-name constants are `extern` statics (reading them is `unsafe`); their
    // values are documented to equal their identifiers, so build the same `NSString`.
    let name = NSString::from_str(name);
    let block = RcBlock::new(move |note: NonNull<NSNotification>| {
        // SAFETY: AppKit passes a valid, retained-for-the-call `NSNotification` to the block.
        #[allow(unsafe_code)]
        let note = unsafe { note.as_ref() };
        let object = note
            .object()
            .and_then(|o| o.downcast::<NSString>().ok())
            .map(|s| s.to_string());
        f(object);
    });
    let queue = NSOperationQueue::mainQueue();
    // SAFETY: `name` is a valid notification name, `obj` is nil (any sender), and `queue` is
    // the main queue, so the block runs only on the main thread, where it was created; that
    // makes the non-`Send` closure sound. The returned token is removed in `Drop`.
    #[allow(unsafe_code)]
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(&name), None, Some(&queue), &block)
    };
    Some(ObserverInner {
        center,
        token,
        _block: block,
    })
}

// ---------------------------------------------------------------------------------------------
// Safe queries
// ---------------------------------------------------------------------------------------------

pub(crate) fn display_id(screen: &NSScreen) -> Option<u32> {
    let desc = screen.deviceDescription();
    let value = desc.objectForKey(&NSString::from_str("NSScreenNumber"))?;
    let number = value.downcast::<NSNumber>().ok()?;
    Some(number.unsignedIntValue())
}

/// Puts an auxiliary-area x into the screen's own space. macOS reports these rects relative
/// to the screen; tolerate a global rect too.
fn local_x(x: f64, w: f64, screen_x: f64, screen_w: f64) -> f64 {
    let global = screen_x != 0.0 && x >= screen_x && x + w <= screen_x + screen_w;
    if global { x - screen_x } else { x }
}

/// The `CGDirectDisplayID` of the screen the mouse pointer is on (AppKit global points, so
/// the frames and the location share one space). `None` off the main thread.
pub(crate) fn pointer_display() -> Option<u32> {
    let mtm = MainThreadMarker::new()?;
    let p = objc2_app_kit::NSEvent::mouseLocation();
    NSScreen::screens(mtm).iter().find_map(|screen| {
        let f = screen.frame();
        let inside = p.x >= f.origin.x
            && p.x < f.origin.x + f.size.width
            && p.y >= f.origin.y
            && p.y < f.origin.y + f.size.height;
        if inside { display_id(&screen) } else { None }
    })
}

pub(crate) fn screens() -> Vec<ScreenInfo> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for screen in NSScreen::screens(mtm).iter() {
        let Some(id) = display_id(&screen) else {
            continue;
        };
        let frame = screen.frame();
        let visible = screen.visibleFrame();
        let insets = screen.safeAreaInsets();
        let left = screen.auxiliaryTopLeftArea();
        let right = screen.auxiliaryTopRightArea();
        let (sx, sw) = (frame.origin.x, frame.size.width);
        let notch = notch_from_areas(
            sw,
            insets.top,
            (
                local_x(left.origin.x, left.size.width, sx, sw),
                left.size.width,
            ),
            (
                local_x(right.origin.x, right.size.width, sx, sw),
                right.size.width,
            ),
        );
        let reserved =
            (frame.origin.y + frame.size.height) - (visible.origin.y + visible.size.height);
        let menu_bar_height = if reserved > 0.0 {
            reserved.max(insets.top)
        } else {
            0.0
        };
        out.push(ScreenInfo {
            display_id: id,
            name: screen.localizedName().to_string(),
            builtin: objc2_core_graphics::CGDisplayIsBuiltin(id),
            width: frame.size.width as f32,
            height: frame.size.height as f32,
            menu_bar_height: menu_bar_height as f32,
            notch,
        });
    }
    out
}

pub(crate) fn set_shows_in_fullscreen(window_number: u32, shows: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(window) = window_for(mtm, window_number) else {
        return false;
    };
    let mut behaviour = window.collectionBehavior();
    behaviour.set(NSWindowCollectionBehavior::FullScreenAuxiliary, shows);
    window.setCollectionBehavior(behaviour);
    true
}

pub(crate) fn set_moves_to_active_space(window_number: u32, moves: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(window) = window_for(mtm, window_number) else {
        return false;
    };
    let mut behaviour = window.collectionBehavior();
    behaviour.set(NSWindowCollectionBehavior::MoveToActiveSpace, moves);
    window.setCollectionBehavior(behaviour);
    true
}

pub(crate) fn is_on_active_space(window_number: u32) -> Option<bool> {
    let mtm = MainThreadMarker::new()?;
    let window = window_for(mtm, window_number)?;
    Some(window.isOnActiveSpace())
}

pub(crate) fn rejoin_all_spaces(window_number: u32) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(window) = window_for(mtm, window_number) else {
        return false;
    };
    let behaviour = window.collectionBehavior();
    if !behaviour.contains(NSWindowCollectionBehavior::CanJoinAllSpaces) || window.isOnActiveSpace()
    {
        return false;
    }
    window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
    // Without this, AppKit merges the two changes into none and the window stays stuck.
    CATransaction::flush();
    window.setCollectionBehavior(behaviour);
    true
}

// ---------------------------------------------------------------------------------------------
// Distributed notifications (talking to other apps, e.g. BetterDisplay)
// ---------------------------------------------------------------------------------------------

pub(crate) fn post_distributed(name: &str, object: &str) {
    let center = NSDistributedNotificationCenter::defaultCenter();
    let name = NSString::from_str(name);
    let object = NSString::from_str(object);
    // SAFETY: `name` and `object` are valid `NSString`s; `userInfo` is nil, so there is no
    // dictionary whose generic types could be wrong.
    #[allow(unsafe_code)]
    unsafe {
        center.postNotificationName_object_userInfo_deliverImmediately(
            &name,
            Some(&object),
            None,
            true,
        );
    }
}

// ---------------------------------------------------------------------------------------------
// CoreAudio: default output device volume and mute
// ---------------------------------------------------------------------------------------------

pub(crate) mod audio {
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};

    use objc2_core_audio::{
        AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
        AudioObjectSetPropertyData, kAudioDevicePropertyMute, kAudioDevicePropertyVolumeScalar,
        kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    };

    /// `kAudioHardwareServiceDeviceProperty_VirtualMainVolume` (AudioToolbox): the volume the
    /// menu bar and the volume keys use, across all channels.
    const VIRTUAL_MAIN_VOLUME: u32 = u32::from_be_bytes(*b"vmvc");

    fn address(selector: u32, scope: u32, element: u32) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: scope,
            mElement: element,
        }
    }

    fn get<T: Copy + Default>(
        object: AudioObjectID,
        mut addr: AudioObjectPropertyAddress,
    ) -> Option<T> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        // SAFETY: `addr` and `size` are live locals; `value` is a `T`-sized buffer and `size`
        // says so; there is no qualifier (size 0, null). CoreAudio writes at most `size` bytes.
        #[allow(unsafe_code)]
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&mut addr),
                0,
                ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast::<c_void>(),
            )
        };
        (status == 0 && size as usize == std::mem::size_of::<T>()).then_some(value)
    }

    fn set<T: Copy>(object: AudioObjectID, mut addr: AudioObjectPropertyAddress, value: T) -> bool {
        let mut value = value;
        // SAFETY: `addr` is a live local; `value` is a `T`-sized buffer and the size passed
        // matches it; there is no qualifier. CoreAudio only reads the buffer.
        #[allow(unsafe_code)]
        let status = unsafe {
            AudioObjectSetPropertyData(
                object,
                NonNull::from(&mut addr),
                0,
                ptr::null(),
                std::mem::size_of::<T>() as u32,
                NonNull::from(&mut value).cast::<c_void>(),
            )
        };
        status == 0
    }

    fn default_output() -> Option<AudioObjectID> {
        let device: AudioObjectID = get(
            kAudioObjectSystemObject as AudioObjectID,
            address(
                kAudioHardwarePropertyDefaultOutputDevice,
                kAudioObjectPropertyScopeGlobal,
                kAudioObjectPropertyElementMain,
            ),
        )?;
        (device != 0).then_some(device)
    }

    fn out(selector: u32, element: u32) -> AudioObjectPropertyAddress {
        address(selector, kAudioObjectPropertyScopeOutput, element)
    }

    /// Volume 0..=1: the virtual main volume, else the main element, else the left/right
    /// channels averaged (devices differ in which they expose).
    pub(crate) fn volume() -> Option<f32> {
        let device = default_output()?;
        if let Some(v) = get::<f32>(
            device,
            out(VIRTUAL_MAIN_VOLUME, kAudioObjectPropertyElementMain),
        ) {
            return Some(v);
        }
        if let Some(v) = get::<f32>(
            device,
            out(
                kAudioDevicePropertyVolumeScalar,
                kAudioObjectPropertyElementMain,
            ),
        ) {
            return Some(v);
        }
        let channels: Vec<f32> = (1..=2)
            .filter_map(|ch| get::<f32>(device, out(kAudioDevicePropertyVolumeScalar, ch)))
            .collect();
        (!channels.is_empty()).then(|| channels.iter().sum::<f32>() / channels.len() as f32)
    }

    pub(crate) fn set_volume(level: f32) -> bool {
        let Some(device) = default_output() else {
            return false;
        };
        let level = level.clamp(0.0, 1.0);
        if set(
            device,
            out(VIRTUAL_MAIN_VOLUME, kAudioObjectPropertyElementMain),
            level,
        ) {
            return true;
        }
        if set(
            device,
            out(
                kAudioDevicePropertyVolumeScalar,
                kAudioObjectPropertyElementMain,
            ),
            level,
        ) {
            return true;
        }
        let mut any = false;
        for ch in 1..=2 {
            any |= set(device, out(kAudioDevicePropertyVolumeScalar, ch), level);
        }
        any
    }

    pub(crate) fn muted() -> Option<bool> {
        let device = default_output()?;
        get::<u32>(
            device,
            out(kAudioDevicePropertyMute, kAudioObjectPropertyElementMain),
        )
        .map(|m| m != 0)
    }

    pub(crate) fn set_muted(muted: bool) -> bool {
        default_output().is_some_and(|device| {
            set(
                device,
                out(kAudioDevicePropertyMute, kAudioObjectPropertyElementMain),
                u32::from(muted),
            )
        })
    }
}
