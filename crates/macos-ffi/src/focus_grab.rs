//! Hyprland: keeps the keyboard with one of Launch's windows while the pointer is elsewhere.
//!
//! With `input:follow_mouse` (Hyprland's default) the keyboard follows the pointer, so moving it
//! over another window on the way to the launcher would take focus from the launcher. A
//! `hyprland_focus_grab_v1` grab holds focus until something outside the window is clicked. The
//! protocol needs the window's own `wl_surface`, so this talks over the connection winit opened.

use raw_window_handle::{DisplayHandle, RawDisplayHandle, RawWindowHandle, WindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};

use protocol::hyprland_focus_grab_manager_v1::HyprlandFocusGrabManagerV1;
use protocol::hyprland_focus_grab_v1::{self, HyprlandFocusGrabV1};

/// Client code for `protocols/hyprland-focus-grab-v1.xml`.
#[allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    non_upper_case_globals,
    unused
)]
mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-focus-grab-v1.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/hyprland-focus-grab-v1.xml");
}

#[derive(Default)]
struct State {
    /// The grab in force, if any.
    grab: Option<HyprlandFocusGrabV1>,
    /// Hyprland ended the grab: the user clicked outside the window.
    cleared: bool,
}

impl Dispatch<HyprlandFocusGrabV1, ()> for State {
    fn event(
        state: &mut Self,
        grab: &HyprlandFocusGrabV1,
        event: hyprland_focus_grab_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let hyprland_focus_grab_v1::Event::Cleared = event;
        // One let go of earlier can still have the event on its way.
        if state.grab.as_ref() == Some(grab) {
            state.grab = None;
            state.cleared = true;
            grab.destroy();
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: HyprlandFocusGrabManagerV1);

/// Holds keyboard focus for one window at a time. Use it on the UI thread only, and drop it
/// before the display connection it was made from closes.
pub struct FocusGrab {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: HyprlandFocusGrabManagerV1,
}

impl FocusGrab {
    /// `None` when the compositor doesn't offer focus grabs (anything but Hyprland).
    pub fn connect(display: DisplayHandle<'_>) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = display.as_raw() else {
            return None;
        };
        // SAFETY: a `DisplayHandle` guarantees a live `wl_display`. It stays open until the event
        // loop ends, and the caller drops this value before then.
        #[allow(unsafe_code)]
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        let manager = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        Some(Self {
            conn,
            queue,
            state: State::default(),
            manager,
        })
    }

    /// Keeps the keyboard with `window` until [`release`](Self::release) or a click outside it.
    /// `window` must be on the display this was made from. False when it can't be held.
    pub fn hold(&mut self, window: WindowHandle<'_>) -> bool {
        let RawWindowHandle::Wayland(window) = window.as_raw() else {
            return false;
        };
        self.release();
        // SAFETY: a `WindowHandle` guarantees a live `wl_surface`, and the proxy made from it is
        // dropped before this function returns.
        #[allow(unsafe_code)]
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()) };
        let Ok(surface) = id.and_then(|id| WlSurface::from_id(&self.conn, id)) else {
            return false;
        };
        let grab = self.manager.create_grab(&self.queue.handle(), ());
        grab.add_surface(&surface);
        grab.commit();
        self.state.grab = Some(grab);
        self.conn.flush().is_ok()
    }

    /// Whether a grab is in force, as far as the events handled so far say.
    pub fn is_held(&self) -> bool {
        self.state.grab.is_some()
    }

    /// Lets focus go wherever Hyprland would put it.
    pub fn release(&mut self) {
        self.state.cleared = false;
        if let Some(grab) = self.state.grab.take() {
            grab.destroy();
            let _ = self.conn.flush();
        }
    }

    /// Whether events were read for this queue and wait for [`clicked_outside`](Self::clicked_outside).
    pub fn has_events(&self) -> bool {
        self.queue.prepare_read().is_none()
    }

    /// Handles the events read so far; true once after the user clicked outside the window.
    pub fn clicked_outside(&mut self) -> bool {
        let _ = self.queue.dispatch_pending(&mut self.state);
        let _ = self.conn.flush();
        std::mem::take(&mut self.state.cleared)
    }
}
