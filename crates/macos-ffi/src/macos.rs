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
    NSNotification, NSNotificationCenter, NSNumber, NSObject, NSObjectProtocol, NSOperationQueue,
    NSRect, NSString,
};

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

pub(crate) fn observe(center: Center, name: &str, f: Box<dyn Fn()>) -> Option<ObserverInner> {
    // Registering from the main thread with the main queue means the block only ever runs on
    // the main thread, so the closure need not be `Send`.
    let _mtm = MainThreadMarker::new()?;
    let center = match center {
        Center::App => NSNotificationCenter::defaultCenter(),
        Center::Workspace => NSWorkspace::sharedWorkspace().notificationCenter(),
    };
    // The notification-name constants are `extern` statics (reading them is `unsafe`); their
    // values are documented to equal their identifiers, so build the same `NSString`.
    let name = NSString::from_str(name);
    let block = RcBlock::new(move |_note: NonNull<NSNotification>| f());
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

fn display_id(screen: &NSScreen) -> Option<u32> {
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
