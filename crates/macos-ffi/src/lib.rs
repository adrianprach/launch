//! `launch-macos-ffi`: the one crate in Launch that may use `unsafe`.
//!
//! Every other crate keeps `unsafe_code = "forbid"`. This crate sets `unsafe_code = "deny"` and
//! allows it only on the narrow items below, each with a `// SAFETY:` comment:
//!
//! - [`track_hover`]: an `NSTrackingArea` (`MouseEnteredAndExited | ActiveAlways |
//!   InVisibleRect`) on a window's content view, so hover is heard while Launch is inactive,
//!   without polling, timers or a global event monitor.
//! - [`on_screen_parameters_change`] / [`on_active_space_change`]: `NSNotificationCenter`
//!   observers for `NSApplicationDidChangeScreenParametersNotification` and
//!   `NSWorkspaceActiveSpaceDidChangeNotification`, delivered on the main queue.
//! - [`post_distributed_notification`] / [`on_distributed_notification`]: talk to another app
//!   (BetterDisplay, for display brightness) without launching a process.
//! - [`output_volume`] / [`set_output_volume`] / [`set_output_muted`]: CoreAudio property calls
//!   on the default output device.
//! - [`cpu_ticks`] / [`memory_usage`] / [`process_usage`]: read-only `host_statistics`,
//!   `host_statistics64` and `proc_pid_rusage` counters for the System Monitor. These are
//!   plain syscalls and work from any thread; the app decides when to sample.
//! - [`open_sockets`] / [`process_name`] / [`signal_process`]: read the TCP/UDP sockets of
//!   the user's processes (`proc_pidinfo` / `proc_pidfdinfo`) for the Open Ports screen, and
//!   send `SIGTERM` / `SIGKILL` to one process the user owns.
//! - [`dictionary_definition`]: `DCSCopyTextDefinition`, the macOS dictionary as plain text.
//!   Read-only and offline; works from any thread.
//! - [`calendar_access`] / [`request_calendar_access`] / [`calendar_events`]: EventKit read of
//!   the user's calendars for My Schedule. Access is requested only when the screen is opened;
//!   listing is read-only and works from any thread once granted.
//! - [`tab_titles`]: Accessibility (`AXUIElementCopyAttributeValue`) reads of another app's
//!   tab buttons, so the notch can find a browser's YouTube Music tab. Web page content is
//!   never read. Works from any thread; needs Launch's existing Accessibility permission.
//! - [`displays`]: brightness, contrast and colour of the connected displays. On macOS: gamma
//!   tables, a click-through dimming window, `DisplayServices` for Apple panels and DDC/CI over
//!   `IOAVService` (both private, looked up at run time). On Linux: DDC/CI over `/dev/i2c-*`,
//!   the kernel backlight, and `wlr-gamma-control` or Mutter's D-Bus interface. On Windows:
//!   `dxva2` DDC/CI, WMI, `SetDeviceGammaRamp` and a click-through dimming window.
//! - `focus_grab` (Linux): Hyprland's focus-grab protocol on winit's Wayland connection, so the
//!   launcher keeps the keyboard while the pointer crosses other windows.
//! - [`clipboard`] / [`foreground`] (Windows): the clipboard history listener
//!   (`AddClipboardFormatListener` on a message-only window) and raw clipboard reads, and paste
//!   into the previous app (`GetForegroundWindow` / `SetForegroundWindow`, token elevation,
//!   `SendInput` Ctrl+V).
//!
//! On Windows the same API is backed by Win32 (`windows_usage`, `windows_sockets`,
//! `windows_power`, `windows_session`): CPU/memory counters, the TCP/UDP owner tables,
//! `WM_CLOSE` / `TerminateProcess`, a power request for Caffeinate, lock / sleep / restart /
//! shut down / sign out, the Recycle Bin and the `Run` key for launch at login. Their pure
//! parts (`windows_logic`) build everywhere so their unit tests run on every platform.
//!
//! - Windows ([`output_volume`], [`backlight_level`], [`screens`], [`media_sessions`] and
//!   [`on_media_change`]): Core Audio's default endpoint, DDC/CI and WMI brightness for the
//!   primary display, its size, and WinRT's system media sessions (`windows_*.rs`).
//!
//! - [`apps_folder_entries`] / [`request_shell_icon`] / [`shell_open`] / [`activate_app`]
//!   (Windows): the `shell:AppsFolder` app list, shell icons (`IShellItemImageFactory`),
//!   `ShellExecuteExW` and `IApplicationActivationManager`, on STA worker threads of their own.
//!   The shell starts what is opened, as NSWorkspace does on macOS.
//!
//! The rest (screen geometry, collection behaviour) is safe AppKit code that lives here so the
//! app sees plain Rust values. Everything is a no-op off the main thread (unit tests, headless
//! runs) and on other platforms: constructors return `None` and queries return empty lists.
//! No child processes, no network, no polling.

pub mod clipboard;
#[cfg(target_os = "macos")]
mod dictionary;
pub mod displays;
#[cfg(target_os = "macos")]
mod events;
#[cfg(target_os = "linux")]
pub mod focus_grab;
pub mod foreground;
mod geometry;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_audio;
#[cfg(target_os = "linux")]
mod linux_logind;
#[cfg(target_os = "linux")]
pub mod linux_session;
pub mod single_instance;
#[cfg(target_os = "linux")]
pub use linux_logind::{
    PowerAction, PowerPermission, SleepInhibitor, inhibit_sleep, power, power_permission,
};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod sockets;
#[cfg(target_os = "macos")]
mod tabs;
#[cfg(target_os = "macos")]
mod usage;
#[cfg(target_os = "windows")]
mod windows_clipboard;
#[cfg(target_os = "windows")]
mod windows_foreground;
#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod windows_logic;
#[cfg(target_os = "windows")]
mod windows_power;
#[cfg(target_os = "windows")]
pub use windows_power::{SleepInhibitor, inhibit_sleep};
#[cfg(target_os = "windows")]
mod windows_session;
#[cfg(target_os = "windows")]
pub use windows_session::{
    AppWindow, PowerAction, app_windows, close_all_app_windows, close_app_windows,
    empty_recycle_bin, launch_at_login, power, set_launch_at_login,
};
#[cfg(any(target_os = "windows", test))]
mod windows_audio;
#[cfg(target_os = "windows")]
mod windows_com;
#[cfg(any(target_os = "windows", test))]
mod windows_display;
#[cfg(any(target_os = "windows", test))]
mod windows_media;
#[cfg(target_os = "windows")]
mod windows_shell;
#[cfg(target_os = "windows")]
mod windows_single_instance;
#[cfg(target_os = "windows")]
mod windows_sockets;
#[cfg(target_os = "windows")]
mod windows_usage;

/// Whether the Windows taskbar uses a light theme (`SystemUsesLightTheme == 1`). False elsewhere.
pub fn windows_taskbar_is_light() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_session::taskbar_is_light()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub use geometry::{NotchRect, ScreenInfo, notch_from_areas};

/// Keeps an `NSTrackingArea` installed; dropping it removes the area.
pub struct HoverTracker {
    #[cfg(target_os = "macos")]
    _inner: macos::HoverInner,
}

/// Keeps a notification observer registered; dropping it unregisters it.
pub struct Observer {
    #[cfg(target_os = "macos")]
    _inner: macos::ObserverInner,
    #[cfg(target_os = "windows")]
    _inner: windows_media::ObserverInner,
}

/// Calls `on_change(true)` when the pointer enters the window with this window number
/// (`OverlayHandle::window_number`) and `on_change(false)` when it leaves. Works while Launch is
/// not the active app. `None` off the main thread, on other platforms, or if no such window.
#[allow(unused_variables)]
pub fn track_hover(window_number: u32, on_change: impl Fn(bool) + 'static) -> Option<HoverTracker> {
    #[cfg(target_os = "macos")]
    {
        macos::track_hover(window_number, Box::new(on_change))
            .map(|inner| HoverTracker { _inner: inner })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Calls `f` on the main thread whenever displays are added, removed, rearranged or resized.
#[allow(unused_variables)]
pub fn on_screen_parameters_change(f: impl Fn() + 'static) -> Option<Observer> {
    #[cfg(target_os = "macos")]
    {
        macos::observe(
            macos::Center::App,
            "NSApplicationDidChangeScreenParametersNotification",
            Box::new(move |_| f()),
        )
        .map(|inner| Observer { _inner: inner })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Calls `f` on the main thread whenever the active Space changes (including entering or
/// leaving a fullscreen app's Space).
#[allow(unused_variables)]
pub fn on_active_space_change(f: impl Fn() + 'static) -> Option<Observer> {
    #[cfg(target_os = "macos")]
    {
        macos::observe(
            macos::Center::Workspace,
            "NSWorkspaceActiveSpaceDidChangeNotification",
            Box::new(move |_| f()),
        )
        .map(|inner| Observer { _inner: inner })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// The connected screens with their menu-bar height and hardware notch, in AppKit order (the
/// first holds the menu bar). On Windows only the primary display, in points, with no menu bar
/// or notch (any thread). Empty off the main thread on macOS, or on other platforms.
pub fn screens() -> Vec<ScreenInfo> {
    #[cfg(target_os = "macos")]
    {
        macos::screens()
    }
    #[cfg(target_os = "windows")]
    {
        windows_display::primary_screen().into_iter().collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// The `CGDirectDisplayID` of the screen under the mouse pointer (what Rune's
/// `NativeDisplayId::MacOS` takes). `None` off the main thread or on other platforms.
pub fn pointer_display() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        macos::pointer_display()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Whether the window may show over fullscreen apps' Spaces. `false` drops
/// `FullScreenAuxiliary` from its collection behaviour, so a window on every Space stays off
/// fullscreen Spaces (where the menu bar is hidden). Returns whether the window was found.
#[allow(unused_variables)]
pub fn set_shows_in_fullscreen(window_number: u32, shows: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::set_shows_in_fullscreen(window_number, shows)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Whether showing or activating the window moves it to the Space the user is on
/// (`MoveToActiveSpace`). Turned on just before a window that lives on one Space is shown, so it
/// comes to the current desktop instead of macOS switching back to the old one, and off again
/// once it's in front, so it can still be moved to another desktop. Returns whether the window
/// was found.
#[allow(unused_variables)]
pub fn set_moves_to_active_space(window_number: u32, moves: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::set_moves_to_active_space(window_number, moves)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Whether the window is on the Space the user is on. `None` when the window isn't found, off
/// the main thread and on other platforms.
#[allow(unused_variables)]
pub fn is_on_active_space(window_number: u32) -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::is_on_active_space(window_number)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Puts a window meant for every Space (`CanJoinAllSpaces`) back on all of them when macOS has
/// tied it to a single one, where it would keep opening whatever desktop the user is on. Does
/// nothing when the window is already on the current Space. Returns whether it was reset.
#[allow(unused_variables)]
pub fn rejoin_all_spaces(window_number: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::rejoin_all_spaces(window_number)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The default output device's volume (0..=1) and mute state. `None` without an output device
/// or on other platforms. Safe from any thread (CoreAudio is thread-safe).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputVolume {
    pub level: f32,
    pub muted: bool,
}

pub fn output_volume() -> Option<OutputVolume> {
    #[cfg(target_os = "macos")]
    {
        let level = macos::audio::volume()?;
        Some(OutputVolume {
            level,
            muted: macos::audio::muted().unwrap_or(false),
        })
    }
    #[cfg(target_os = "linux")]
    {
        let (level, muted) = linux_audio::volume()?;
        Some(OutputVolume { level, muted })
    }
    #[cfg(target_os = "windows")]
    {
        let (level, muted) = windows_audio::volume()?;
        Some(OutputVolume { level, muted })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Sets the default output device's volume (clamped to 0..=1). Returns whether it took.
#[allow(unused_variables)]
pub fn set_output_volume(level: f32) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::audio::set_volume(level)
    }
    #[cfg(target_os = "linux")]
    {
        linux_audio::set_volume(level)
    }
    #[cfg(target_os = "windows")]
    {
        windows_audio::set_volume(level)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

/// Closes the sound-server connection the volume calls keep on this thread (Linux); no-op
/// elsewhere.
pub fn release_output_volume_connection() {
    #[cfg(target_os = "linux")]
    linux_audio::release();
}

/// Mutes or unmutes the default output device. Returns whether it took.
#[allow(unused_variables)]
pub fn set_output_muted(muted: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::audio::set_muted(muted)
    }
    #[cfg(target_os = "linux")]
    {
        linux_audio::set_muted(muted)
    }
    #[cfg(target_os = "windows")]
    {
        windows_audio::set_muted(muted)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

/// The display brightness (0..=1): on Linux the built-in panel's backlight
/// (`/sys/class/backlight`); on Windows the primary display's, over DDC/CI for an external
/// monitor or WMI for a laptop panel (slow-ish: call it off the UI thread). `None` with
/// neither, and always on macOS (brightness goes through BetterDisplay there).
pub fn backlight_level() -> Option<f32> {
    #[cfg(target_os = "linux")]
    {
        linux_logind::brightness()
    }
    #[cfg(target_os = "windows")]
    {
        windows_display::brightness()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Sets the brightness [`backlight_level`] reads: through logind on Linux, DDC/CI or WMI on
/// Windows. Returns whether it took; always `false` on macOS.
#[allow(unused_variables)]
pub fn set_backlight_level(level: f32) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_logind::set_brightness(level)
    }
    #[cfg(target_os = "windows")]
    {
        windows_display::set_brightness(level)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

/// Playback state of a system media session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaStatus {
    Playing,
    Paused,
    /// Opened or switching tracks.
    Changing,
    /// Stopped or closed: nothing to show.
    Stopped,
}

/// A transport button for a media session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCommand {
    Previous,
    PlayPause,
    Next,
}

/// One app's system media session (Windows' media flyout).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSession {
    /// The app's AppUserModelID (`Spotify.exe`, `Chrome`, `Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic`).
    pub app_id: String,
    pub status: MediaStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 0 when the app reports no length.
    pub duration_secs: f64,
    /// Seconds in, counted on to now while it plays.
    pub position_secs: f64,
}

/// The system media sessions, the system's current one first. Blocks briefly on WinRT, so
/// call it off the UI thread. Empty off Windows (macOS asks players itself: `now_playing`).
pub fn media_sessions() -> Vec<MediaSession> {
    #[cfg(target_os = "windows")]
    {
        windows_media::list()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// The encoded thumbnail (PNG/JPEG bytes) of the session of `app_id` (else the current one).
/// `None` without one, or off Windows. Blocks; call it off the UI thread.
#[allow(unused_variables)]
pub fn media_thumbnail(app_id: &str) -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    {
        windows_media::thumbnail(app_id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Sends `command` to the session of `app_id` (else the current one). Returns whether the app
/// took it. Blocks; call it off the UI thread. `false` off Windows.
#[allow(unused_variables)]
pub fn media_command(app_id: &str, command: MediaCommand) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_media::command(app_id, command)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Calls `f` (on a WinRT thread-pool thread) whenever a media session appears or goes, or one
/// changes track or play state; once more right after subscribing. `None` off Windows or if the
/// subscriber thread can't start. Don't call it in headless runs or tests.
#[allow(unused_variables)]
pub fn on_media_change(f: impl Fn() + Send + Sync + 'static) -> Option<Observer> {
    #[cfg(target_os = "windows")]
    {
        windows_media::observe(std::sync::Arc::new(f)).map(|inner| Observer { _inner: inner })
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Posts a distributed notification (seen by other apps of this user) with a string `object`,
/// delivered immediately. How Launch asks BetterDisplay to change brightness.
#[allow(unused_variables)]
pub fn post_distributed_notification(name: &str, object: &str) {
    #[cfg(target_os = "macos")]
    macos::post_distributed(name, object);
}

/// Calls `f` on the main thread with the string `object` of every distributed notification
/// named `name` (BetterDisplay's replies). `None` off the main thread or on other platforms.
#[allow(unused_variables)]
pub fn on_distributed_notification(
    name: &str,
    f: impl Fn(Option<String>) + 'static,
) -> Option<Observer> {
    #[cfg(target_os = "macos")]
    {
        macos::observe(macos::Center::Distributed, name, Box::new(f))
            .map(|inner| Observer { _inner: inner })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Titles of the tabs in the windows of the app with process id `pid`, read through the
/// Accessibility API (tab buttons only, never page content). Empty when Launch isn't trusted
/// for Accessibility, the app exposes no tabs, or on other platforms. Blocks while the app
/// answers (≤0.5 s a request), so call it off the main thread.
#[allow(unused_variables)]
pub fn tab_titles(pid: i32) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        tabs::tab_titles(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Cumulative CPU ticks across all cores since boot. Usage over an interval is
/// `Δbusy / Δtotal` between two samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTicks {
    pub busy: u64,
    pub total: u64,
}

/// System memory in bytes: `used` matches Activity Monitor's "Memory Used" (app memory +
/// wired + compressed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

/// One process's cumulative CPU time and current memory footprint (Activity Monitor's
/// "Memory" column).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessUsage {
    pub cpu_time_ns: u64,
    pub footprint_bytes: u64,
}

/// Cumulative system CPU ticks, or `None` on failure or other platforms.
pub fn cpu_ticks() -> Option<CpuTicks> {
    #[cfg(target_os = "macos")]
    {
        usage::cpu_ticks()
    }
    #[cfg(target_os = "linux")]
    {
        linux::cpu_ticks()
    }
    #[cfg(target_os = "windows")]
    {
        windows_usage::cpu_ticks()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// System memory use, or `None` on failure or other platforms.
pub fn memory_usage() -> Option<MemoryUsage> {
    #[cfg(target_os = "macos")]
    {
        usage::memory()
    }
    #[cfg(target_os = "linux")]
    {
        linux::memory()
    }
    #[cfg(target_os = "windows")]
    {
        windows_usage::memory()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// CPU time and memory of the process `pid`, or `None` when it is gone, belongs to another
/// user, or on other platforms.
#[allow(unused_variables)]
pub fn process_usage(pid: i32) -> Option<ProcessUsage> {
    #[cfg(target_os = "macos")]
    {
        usage::process(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::process(pid)
    }
    #[cfg(target_os = "windows")]
    {
        windows_usage::process(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Transport of an open socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SocketProtocol {
    Tcp,
    Udp,
}

/// TCP connection state (`TSI_S_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TcpState {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    CloseWait,
    FinWait1,
    Closing,
    LastAck,
    FinWait2,
    TimeWait,
    Other(i32),
}

impl TcpState {
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            0 => Self::Closed,
            1 => Self::Listen,
            2 => Self::SynSent,
            3 => Self::SynReceived,
            4 => Self::Established,
            5 => Self::CloseWait,
            6 => Self::FinWait1,
            7 => Self::Closing,
            8 => Self::LastAck,
            9 => Self::FinWait2,
            10 => Self::TimeWait,
            other => Self::Other(other),
        }
    }
}

/// One IPv4/IPv6 socket held by a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketInfo {
    pub pid: i32,
    pub protocol: SocketProtocol,
    pub local_addr: std::net::IpAddr,
    pub local_port: u16,
    /// `None` for listeners and unconnected UDP sockets.
    pub remote_addr: Option<std::net::IpAddr>,
    pub remote_port: u16,
    /// `None` for UDP.
    pub tcp_state: Option<TcpState>,
}

/// Why [`signal_process`] did not deliver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalError {
    /// The process is already gone.
    NoSuchProcess,
    /// Another user's (or a protected) process.
    NotPermitted,
    /// PID 0/1 (and 4 on Windows), a negative PID, Launch itself, or another platform.
    Refused,
}

/// TCP and UDP sockets of every process the user can inspect (their own, without root).
/// Empty on other platforms.
pub fn open_sockets() -> Vec<SocketInfo> {
    #[cfg(target_os = "macos")]
    {
        sockets::open_sockets()
    }
    #[cfg(target_os = "linux")]
    {
        linux::open_sockets()
    }
    #[cfg(target_os = "windows")]
    {
        windows_sockets::open_sockets()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// The short name of process `pid` (e.g. `node`), or `None` when it is gone or unreadable.
#[allow(unused_variables)]
pub fn process_name(pid: i32) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        sockets::process_name(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::process_name(pid)
    }
    #[cfg(target_os = "windows")]
    {
        windows_usage::process_name(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// This user's process IDs (Linux: from `/proc`; Windows: the processes in Launch's own
/// session, from a Toolhelp snapshot).
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn own_process_ids() -> Vec<i32> {
    #[cfg(target_os = "linux")]
    {
        linux::own_pids()
    }
    #[cfg(target_os = "windows")]
    {
        windows_usage::own_pids()
    }
}

/// Full path of process `pid`'s executable (Windows, `QueryFullProcessImageNameW`).
#[cfg(target_os = "windows")]
pub fn process_path(pid: i32) -> Option<std::path::PathBuf> {
    windows_usage::image_path(pid)
}

/// The `FileDescription` from an exe's version resource ("Google Chrome"), Windows only.
#[cfg(target_os = "windows")]
pub fn exe_description(exe: &std::path::Path) -> Option<String> {
    windows_usage::file_description(exe)
}

/// Sends `SIGTERM` (or `SIGKILL` when `force`) to exactly one process. Refuses PID <= 1 and
/// Launch itself; the kernel refuses other users' processes. On Windows, without `force` an
/// app with windows gets `WM_CLOSE`, anything else `TerminateProcess`; PID 4 (System) is
/// refused too.
#[allow(unused_variables)]
pub fn signal_process(pid: i32, force: bool) -> Result<(), SignalError> {
    // Never 0 / negative (process groups) or init; never Launch itself. Checked here, before
    // any platform backend.
    if pid <= 1
        || (cfg!(target_os = "windows") && pid == 4)
        || u32::try_from(pid).is_ok_and(|p| p == std::process::id())
    {
        return Err(SignalError::Refused);
    }
    #[cfg(target_os = "macos")]
    {
        sockets::signal(pid, force)
    }
    #[cfg(target_os = "linux")]
    {
        linux::signal(pid, force)
    }
    #[cfg(target_os = "windows")]
    {
        windows_session::signal(pid, force)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Err(SignalError::Refused)
    }
}

/// The entry for `term` from the dictionaries the user has turned on in Dictionary.app, as
/// plain text (`word | pronunciation | noun 1 …`). `None` when nothing matches, when no
/// dictionary has been downloaded yet, or on other platforms. Safe from any thread.
#[allow(unused_variables)]
pub fn dictionary_definition(term: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        dictionary::define(term)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Whether Launch may read the user's calendars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarAccess {
    NotDetermined,
    Restricted,
    Denied,
    /// Write-only (macOS 14+); not enough to list events.
    WriteOnly,
    Full,
}

/// One occurrence from the user's calendars.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub start_unix: i64,
    pub end_unix: i64,
    pub all_day: bool,
    pub calendar_name: String,
    /// sRGB components in 0..=1.
    pub color_rgba: [f32; 4],
    pub location: Option<String>,
    pub url: Option<String>,
}

/// Current Calendar authorization for events.
pub fn calendar_access() -> CalendarAccess {
    #[cfg(target_os = "macos")]
    {
        events::access()
    }
    #[cfg(not(target_os = "macos"))]
    {
        CalendarAccess::Denied
    }
}

/// Prompts for Calendar access when status is not determined. `on_done` may run off the
/// main thread.
#[allow(unused_variables)]
pub fn request_calendar_access(on_done: impl FnOnce(bool) + Send + 'static) {
    #[cfg(target_os = "macos")]
    {
        events::request_access(on_done)
    }
    #[cfg(not(target_os = "macos"))]
    {
        on_done(false)
    }
}

/// Events overlapping `[start_unix, end_unix)` from the user's calendars. Empty without
/// access or on other platforms. Safe from any thread.
#[allow(unused_variables)]
pub fn calendar_events(start_unix: i64, end_unix: i64) -> Vec<CalendarEvent> {
    #[cfg(target_os = "macos")]
    {
        events::events(start_unix, end_unix)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// An app in the Windows Start menu's "All apps" list (`shell:AppsFolder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppsFolderEntry {
    /// The name the Start menu shows.
    pub name: String,
    /// The AppUserModelID of a Store/UWP app (`Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`),
    /// or a desktop app's parsing name (an AUMID, or a known-folder path to its `.exe`).
    pub parsing_name: String,
}

/// Every app in `shell:AppsFolder` (Windows). Blocks for up to a few seconds while the shell
/// lists them; empty on other platforms or when the shell can't list them.
pub fn apps_folder_entries() -> Vec<AppsFolderEntry> {
    #[cfg(target_os = "windows")]
    {
        windows_shell::apps_folder_entries()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// A rasterised icon: straight-alpha sRGB RGBA8, rows top first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Asks the Windows shell for the icon of `item` (a file, `.lnk` shortcut, `.exe`, or a parsing
/// name such as `shell:AppsFolder\<AUMID>`) at about `px` pixels square. `on_done` runs on a
/// worker thread with the icon, or `None` when there is none. Returns `false` (and never calls
/// `on_done`) when the request couldn't be queued, and always off Windows.
#[allow(unused_variables)]
pub fn request_shell_icon(
    item: &std::path::Path,
    px: u32,
    on_done: impl FnOnce(Option<ShellIcon>) + Send + 'static,
) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_shell::request_shell_icon(item.to_path_buf(), px, on_done)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Opens `target` (a file, folder, shortcut, or URL of any scheme) with its default handler,
/// or with `program` (an `.exe` path, or a name registered under App Paths such as
/// `chrome.exe`) given `target` as its one argument, via `ShellExecuteExW` (Windows). Waits at
/// most a second for the shell. An error off Windows.
#[allow(unused_variables)]
pub fn shell_open(
    target: &std::ffi::OsStr,
    program: Option<&std::ffi::OsStr>,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows_shell::shell_open(target, program)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Opening through the Windows shell is only supported on Windows.".to_owned())
    }
}

/// Starts the app with this AppUserModelID or AppsFolder parsing name (Windows): packaged apps
/// through `IApplicationActivationManager`, others as `shell:AppsFolder\<id>`. Returns once the
/// request is queued, without waiting for the app; `false` off Windows.
#[allow(unused_variables)]
pub fn activate_app(app_id: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        !app_id.trim().is_empty() && windows_shell::activate_app(app_id.trim())
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Quotes one command-line argument so `CommandLineToArgvW` (and the MSVC runtime) reads it
/// back unchanged: wrapped in quotes when it has spaces, tabs or quotes, with `"` escaped and
/// the backslashes before a quote doubled.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Premultiplied BGRA8 in place to straight-alpha RGBA8. A bitmap whose alpha is zero
/// everywhere has no alpha channel and becomes opaque.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn unpremultiply_bgra(pixels: &mut [u8]) {
    let no_alpha = pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        if no_alpha {
            p[3] = 255;
            continue;
        }
        let a = u32::from(p[3]);
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_a_no_op_off_the_main_thread() {
        // `cargo test` runs tests on worker threads, where AppKit must not be touched.
        let handle = std::thread::spawn(|| {
            assert!(track_hover(1, |_| {}).is_none());
            assert!(on_screen_parameters_change(|| {}).is_none());
            assert!(on_active_space_change(|| {}).is_none());
            // Windows reads the primary display from any thread.
            assert!(cfg!(target_os = "windows") || screens().is_empty());
            assert!(!set_shows_in_fullscreen(1, false));
            assert!(!rejoin_all_spaces(1));
            assert!(on_distributed_notification("launch.test", |_| {}).is_none());
        });
        handle.join().expect("no panic off the main thread");
    }

    #[test]
    fn windows_args_are_quoted_for_command_line_to_argv() {
        assert_eq!(
            quote_windows_arg("https://example.com/?q=1"),
            "https://example.com/?q=1"
        );
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(
            quote_windows_arg(r"C:\Users\Me\My Notes.txt"),
            r#""C:\Users\Me\My Notes.txt""#
        );
        assert_eq!(quote_windows_arg(r"C:\My Dir\"), r#""C:\My Dir\\""#);
        assert_eq!(quote_windows_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_windows_arg(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn shell_bitmaps_become_straight_rgba() {
        // Premultiplied half-transparent blue (BGRA) and an opaque red pixel.
        let mut px = vec![64, 0, 0, 128, 0, 0, 255, 255];
        unpremultiply_bgra(&mut px);
        assert_eq!(px, vec![0, 0, 128, 128, 255, 0, 0, 255]);
        // No alpha channel at all: opaque.
        let mut px = vec![10, 20, 30, 0];
        unpremultiply_bgra(&mut px);
        assert_eq!(px, vec![30, 20, 10, 255]);
    }

    #[test]
    fn windows_shell_calls_are_no_ops_elsewhere() {
        if cfg!(target_os = "windows") {
            return;
        }
        assert!(apps_folder_entries().is_empty());
        assert!(!request_shell_icon(
            std::path::Path::new("x.lnk"),
            32,
            |_| {}
        ));
        assert!(shell_open(std::ffi::OsStr::new("https://example.com"), None).is_err());
        assert!(!activate_app(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
    }

    #[test]
    fn instance_command_values_round_trip() {
        for (raw, expected) in [
            (1, Some(single_instance::InstanceCommand::Show)),
            (2, Some(single_instance::InstanceCommand::Toggle)),
            (3, Some(single_instance::InstanceCommand::Clipboard)),
            (4, Some(single_instance::InstanceCommand::Snippets)),
            (5, Some(single_instance::InstanceCommand::Panel)),
            (0, None),
            (6, None),
        ] {
            assert_eq!(single_instance::InstanceCommand::from_usize(raw), expected);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn usage_counters_read_real_values_from_any_thread() {
        let handle = std::thread::spawn(|| {
            let a = cpu_ticks().expect("host CPU ticks");
            assert!(a.total > 0 && a.busy <= a.total);
            let mem = memory_usage().expect("host memory");
            assert!(mem.total_bytes > 0);
            assert!(mem.used_bytes > 0 && mem.used_bytes <= mem.total_bytes);
            let me = process_usage(std::process::id() as i32).expect("own rusage");
            assert!(me.footprint_bytes > 0);
            assert!(process_usage(-1).is_none(), "bad PID fails cleanly");
        });
        handle.join().expect("no panic off the main thread");
    }
}
