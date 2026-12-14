//! Keeps macOS's App Intents daemon from quitting Launch.
//!
//! When Apple Intelligence gathers on-screen context it asks `linkd` about the app on screen.
//! `linkd` can't identify a locally signed Launch (no Team ID), so it "cold launches" it in the
//! background, which attaches a lease to the copy that is already running. Thirty seconds after
//! the lease ends it sends a Quit Apple Event ("idle grace period elapsed … terminate if
//! appropriate"), and Launch would quit with no crash and no trace. This hook turns down a
//! quit sent by `linkd`. Logout, restart, shutdown, Activity Monitor and `osascript … to quit`
//! still quit, and the tray's Quit Launch (`AppHandle::quit`) never asks.

use rune::QuitResponse;

/// `App::on_quit_request` hook for the launcher host.
pub(crate) fn on_quit_request<S>(_: &mut S, _: &mut rune::Tx) -> QuitResponse {
    if quit_sender_name().as_deref() == Some("linkd") {
        eprintln!("launch: ignored an idle quit from linkd (App Intents)");
        QuitResponse::Defer
    } else {
        QuitResponse::Quit
    }
}

/// The process name of whoever sent the Quit Apple Event being handled, if one is.
///
/// Rune answers `applicationShouldTerminate:` with `NSTerminateLater` and runs the hooks while
/// AppKit is still inside its quit Apple Event handler, so the event is still current.
#[cfg(target_os = "macos")]
fn quit_sender_name() -> Option<String> {
    use objc2_foundation::NSAppleEventManager;

    const AEVT: u32 = u32::from_be_bytes(*b"aevt");
    const QUIT: u32 = u32::from_be_bytes(*b"quit");
    const SENDER_PID: u32 = u32::from_be_bytes(*b"spid");

    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
    if event.eventClass() != AEVT || event.eventID() != QUIT {
        return None;
    }
    let pid = event
        .attributeDescriptorForKeyword(SENDER_PID)?
        .int32Value();
    if pid <= 0 {
        return None;
    }
    launch_macos_ffi::process_name(pid)
}

#[cfg(not(target_os = "macos"))]
fn quit_sender_name() -> Option<String> {
    None
}
