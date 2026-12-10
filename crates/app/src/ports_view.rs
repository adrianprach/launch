//! Open Ports: which ports your processes listen on (and who can reach them), port forwards
//! and tunnels, UDP ports and outgoing connections. ↵ stops the process behind a port,
//! ⌘↵ force stops it, ⌘O opens a listener in the browser, ⌘C copies its address.

use std::time::{Duration, Instant};

use rune::{
    Color, El, Key, KeyEvent, Latest, ScrollSpec, TextEdit, TextStyle, Tx, Waker, col, el, row,
    spacer, text, text_input,
};

use crate::icons::{Glyph, render_tile_glyph};
use crate::ports::{self, Exposure, PortRow, PortSection};
use crate::process_view::ProcessSort;
use crate::processes;
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char};

/// Tile colour slot for Open Ports.
pub(crate) const PORTS_TILE: usize = 1;

/// How often the list refreshes while the screen is showing.
const SCAN_INTERVAL: Duration = Duration::from_secs(3);

/// Launcher-side state for the Open Ports screen (lives in `Launcher::ports`).
#[derive(Default)]
pub(crate) struct PortsUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) rows: Vec<PortRow>,
    next_scan: Option<Instant>,
    /// Footer message after an action, or the error it hit.
    pub(crate) flash: Option<String>,
    /// Rescans run off the UI thread (they walk `/proc` on Linux).
    scans: Latest<Vec<PortRow>>,
}

impl PortsUi {
    pub(crate) fn reset(&mut self) {
        let scans = std::mem::take(&mut self.scans);
        scans.cancel();
        *self = Self {
            scans,
            ..Self::default()
        };
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.scans.set_waker(waker);
    }
}

fn scan_now() -> Vec<PortRow> {
    ports::scan(&processes::list())
}

/// Identifies a row across rescans, so the selection follows it.
type RowKey = (PortSection, i32, u16, String);

fn row_key(r: &PortRow) -> RowKey {
    (r.section, r.pid, r.port, r.address_label())
}

fn matches(r: &PortRow, query: &str) -> bool {
    query.is_empty()
        || r.port
            .to_string()
            .starts_with(query.trim_start_matches(':'))
        || r.process.to_lowercase().contains(query)
        || r.address_label().to_lowercase().contains(query)
        || r.pid.to_string() == query
        || r.forward.is_some_and(|f| f.to_lowercase().contains(query))
        || r.section.title().to_lowercase().contains(query)
}

fn visible_rows(s: &Launcher) -> Vec<usize> {
    let query = s.ports.query.text.trim().to_lowercase();
    s.ports
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matches(r, &query))
        .map(|(i, _)| i)
        .collect()
}

fn picked_row(s: &Launcher) -> Option<&PortRow> {
    let rows = visible_rows(s);
    let idx = *rows.get(s.ports.picked.min(rows.len().checked_sub(1)?))?;
    s.ports.rows.get(idx)
}

/// What ↵ does on a row: listeners stop their process; on an outgoing connection that would
/// usually kill a browser, so ↵ copies the address instead (stopping stays in ⌘K).
fn enter_stops(r: &PortRow) -> bool {
    r.section != PortSection::Connections
}

impl Launcher {
    pub(crate) fn enter_ports_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Ports;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.ports.reset();
        self.ports.rows = scan_now();
        self.ports.next_scan = Some(Instant::now() + SCAN_INTERVAL);
        self.ports.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ports-query", false);
            tx.wake_after(SCAN_INTERVAL);
        }
    }

    pub(crate) fn exit_ports_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.ports.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Rescans, keeping the same row picked when it is still there. Runs in the background
    /// (the rows land through [`Self::poll_ports`]) except in tests and headless scenes.
    pub(crate) fn reload_ports(&mut self) {
        if self.use_latest && processes::LIST_OFF_MAIN_THREAD {
            self.ports.scans.request((), |()| scan_now());
        } else {
            self.apply_port_rows(scan_now());
        }
    }

    fn apply_port_rows(&mut self, rows: Vec<PortRow>) {
        let key = picked_row(self).map(row_key);
        self.ports.rows = rows;
        self.repick_port(key);
    }

    fn repick_port(&mut self, key: Option<RowKey>) {
        let rows = visible_rows(self);
        self.ports.picked = key
            .and_then(|k| rows.iter().position(|&i| row_key(&self.ports.rows[i]) == k))
            .unwrap_or(0);
    }

    /// Poll hook: rescans every [`SCAN_INTERVAL`] while the screen is showing.
    pub(crate) fn poll_ports(&mut self, tx: &mut Tx) -> bool {
        if self.mode != LauncherMode::Ports {
            return false;
        }
        let landed = self
            .ports
            .scans
            .take()
            .map(|rows| self.apply_port_rows(rows));
        if !self.me.is_visible() {
            return landed.is_some();
        }
        let Some(due) = self.ports.next_scan else {
            return landed.is_some();
        };
        let now = Instant::now();
        if now < due {
            tx.wake_after(due - now);
            return landed.is_some();
        }
        self.reload_ports();
        self.ports.next_scan = Some(now + SCAN_INTERVAL);
        tx.wake_after(SCAN_INTERVAL);
        // A background rescan redraws when it lands.
        landed.is_some() || !(self.use_latest && processes::LIST_OFF_MAIN_THREAD)
    }

    /// Resumes scanning when the launcher is shown again on this screen.
    pub(crate) fn resume_ports_scan(&mut self, tx: Option<&mut Tx>) {
        self.reload_ports();
        self.ports.next_scan = Some(Instant::now() + SCAN_INTERVAL);
        if let Some(tx) = tx {
            tx.wake_after(SCAN_INTERVAL);
        }
    }

    /// Stops the process behind the picked row and drops all of its rows.
    pub(crate) fn stop_picked_port_process(&mut self, force: bool) {
        let Some(row) = picked_row(self).cloned() else {
            return;
        };
        match ports::stop(&row, force) {
            Ok(()) => {
                self.ports.rows.retain(|r| r.pid != row.pid);
                let verb = match (force, row.is_app) {
                    (true, _) => "Force stopped",
                    (false, true) => "Asked to quit",
                    (false, false) => "Stopped",
                };
                self.ports.flash = Some(format!("{verb} {} (PID {})", row.process, row.pid));
                let n = visible_rows(self).len();
                self.ports.picked = self.ports.picked.min(n.saturating_sub(1));
            }
            Err(err) => self.ports.flash = Some(err),
        }
    }

    fn copy_picked_port_address(&mut self, tx: &mut Tx) {
        if let Some(row) = picked_row(self) {
            let addr = row.address_label();
            tx.copy(addr.clone());
            self.ports.flash = Some(format!("Copied {addr}"));
        }
    }

    fn open_picked_port(&mut self, tx: &mut Tx) {
        if let Some(url) = picked_row(self).and_then(PortRow::local_url) {
            crate::open_web_link(tx, &url);
            crate::reset_and_close_launching(self, tx);
        }
    }

    pub(crate) fn primary_port_action(&mut self, tx: &mut Tx) {
        match picked_row(self).map(enter_stops) {
            Some(true) => self.stop_picked_port_process(false),
            Some(false) => self.copy_picked_port_address(tx),
            None => {}
        }
    }

    /// Opens System Monitor filtered to the picked row's app.
    fn show_port_app_in_monitor(&mut self, tx: &mut Tx) {
        let Some(name) = picked_row(self)
            .filter(|r| r.is_app)
            .map(|r| r.process.clone())
        else {
            return;
        };
        self.enter_process_mode(ProcessSort::Cpu, Some(tx));
        self.procs.query = TextEdit::new(&name);
        self.procs.query.focused = true;
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::Ports`.
pub(crate) fn ports_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let picked = picked_row(s);
    if let Some(r) = picked {
        let stop = if r.is_app { "Quit" } else { "Stop" };
        let stop_keys: &'static [&'static str] = if enter_stops(r) { &["↵"] } else { &[] };
        let copy_keys: &'static [&'static str] = if enter_stops(r) {
            &["⌘", "C"]
        } else {
            &["↵"]
        };
        if r.local_url().is_some() {
            actions.push(PanelActionItem {
                id: PanelActionId::PortOpen,
                group: 0,
                label: format!("Open localhost:{} in Browser", r.port),
                keycaps: &["⌘", "O"],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::PortCopy,
            group: 0,
            label: format!("Copy {}", r.address_label()),
            keycaps: copy_keys,
            destructive: false,
        });
        if r.is_app {
            actions.push(PanelActionItem {
                id: PanelActionId::PortShowInMonitor,
                group: 1,
                label: "Show in System Monitor".to_owned(),
                keycaps: &[],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::PortStop,
            group: 2,
            label: format!("{stop} {} (PID {})", r.process, r.pid),
            keycaps: stop_keys,
            destructive: true,
        });
        actions.push(PanelActionItem {
            id: PanelActionId::PortForceStop,
            group: 2,
            label: format!("Force {} {}", stop.to_lowercase(), r.process),
            keycaps: if enter_stops(r) { &["⌘", "↵"] } else { &[] },
            destructive: true,
        });
    }
    actions.push(PanelActionItem {
        id: PanelActionId::PortReload,
        group: 1,
        label: "Reload".to_owned(),
        keycaps: &["⌘", "R"],
        destructive: false,
    });
    let title = picked.map_or_else(
        || "Open Ports".to_owned(),
        |r| format!("{} · {}", r.address_label(), r.process),
    );
    (title, actions)
}

/// Runs an Open Ports ⌘K panel action.
pub(crate) fn execute_ports_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::PortOpen => return s.open_picked_port(tx),
        PanelActionId::PortShowInMonitor => return s.show_port_app_in_monitor(tx),
        PanelActionId::PortCopy => s.copy_picked_port_address(tx),
        PanelActionId::PortStop => s.stop_picked_port_process(false),
        PanelActionId::PortForceStop => s.stop_picked_port_process(true),
        PanelActionId::PortReload => {
            s.ports.flash = None;
            s.reload_ports();
        }
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_ports_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if ev.key == Key::Enter && ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift {
        if picked_row(s).is_some_and(enter_stops) {
            s.stop_picked_port_process(true);
        }
        return true;
    }
    if is_cmd_char(ev, 'r') {
        s.ports.flash = None;
        s.reload_ports();
        return true;
    }
    if is_cmd_char(ev, 'o') {
        s.open_picked_port(tx);
        return true;
    }
    // ⌘C copies the address unless text is selected in the filter field.
    if is_cmd_char(ev, 'c') && s.ports.query.anchor == s.ports.query.focus {
        s.copy_picked_port_address(tx);
        return true;
    }
    let step = if crate::is_nav_down(ev, s.prefs.nav_style) {
        Some(1)
    } else if crate::is_nav_up(ev, s.prefs.nav_style) {
        Some(-1)
    } else {
        None
    };
    if let Some(step) = step {
        let n = visible_rows(s).len();
        if n > 0 {
            s.ports.picked = (s.ports.picked as isize + step).rem_euclid(n as isize) as usize;
            tx.scroll_into_view(format!("port-row-{}", s.ports.picked));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.ports.query.text.is_empty() {
            s.exit_ports_mode(Some(tx));
        } else {
            s.ports.query.clear();
            s.ports.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

fn badge(label: impl Into<String>, fg: Color, bg: Color, scale: f32) -> El {
    el().px(6.0).py(2.0).radius(4.0).fill(bg).child(
        text(label.into())
            .font(TextStyle::new(11.0 * scale, 500.0))
            .color(fg),
    )
}

fn render_row_tile(s: &Launcher, r: &PortRow, size: f32, p: &Palette) -> El {
    if let Some(img) = r
        .app_path
        .as_deref()
        .and_then(|path| s.app_icon_at(path))
        .filter(|img| img.size().is_some())
    {
        return el()
            .size(size, size)
            .radius(6.0)
            .clip_rounded(6.0)
            .pixels_fit(img.pixels(), rune::SurfaceFit::Fit);
    }
    let glyph = match r.section {
        PortSection::Forwarding => Glyph::Link,
        PortSection::Connections => Glyph::Globe,
        _ => Glyph::Terminal,
    };
    let (bg, fg) = p.tile_pair(PORTS_TILE);
    render_tile_glyph(glyph, size, 6.0, bg, fg)
}

/// Renders the `LauncherMode::Ports` screen.
pub(crate) fn render_ports_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.ports.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("ports-query")
    .label("Filter open ports")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Filter by port, process or address…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.ports.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.ports.picked = 0;
    })
    .on_input_key(handle_ports_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_port_action(tx));

    let header = row()
        .key("ports-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "ports-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_ports_mode(Some(tx)),
        ))
        .child(query);

    let rows = visible_rows(s);
    let picked_idx = s.ports.picked.min(rows.len().saturating_sub(1));

    let body = if rows.is_empty() {
        let message = if s.ports.rows.is_empty() {
            "None of your processes has an open port"
        } else {
            "No matching port"
        };
        el().key("ports-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(message)
                    .font(TextStyle::new(13.0 * scale, 400.0))
                    .color(p.text_muted),
            )
    } else {
        let mut list = col()
            .key("ports-results")
            .role("listbox")
            .label("Open ports")
            .w_full()
            .px(8.0);
        let mut last_section = None;
        for (i, &row_idx) in rows.iter().enumerate() {
            let r = &s.ports.rows[row_idx];
            if last_section != Some(r.section) {
                list = list.child(crate::render_section_header(r.section.title(), scale, p));
                last_section = Some(r.section);
            }
            let selected = i == picked_idx;
            let key = row_key(r);

            let (primary, secondary) = match r.section {
                PortSection::Connections => (
                    r.process.clone(),
                    format!("→ {}  ·  PID {}", r.address_label(), r.pid),
                ),
                _ => (
                    format!(":{}", r.port),
                    format!("{}  ·  PID {}", r.process, r.pid),
                ),
            };

            let mut accessories = row().gap(6.0).center_y();
            if let Some(kind) = r.forward {
                accessories = accessories.child(badge(kind, p.accent_text, p.accent, scale));
            }
            if r.section != PortSection::Connections {
                let (label, fg) = match r.exposure {
                    Exposure::Localhost => ("localhost".to_owned(), p.text_muted),
                    Exposure::AllInterfaces => ("All interfaces".to_owned(), p.warning),
                    Exposure::Specific => (r.address_label(), p.warning),
                };
                accessories = accessories
                    .child(badge(label, fg, p.surface, scale))
                    .child(badge(r.families(), p.text_faint, p.surface, scale));
            }
            if r.connections > 0 {
                let label = match (r.section, r.connections) {
                    (PortSection::Connections, n) => format!("×{n}"),
                    (_, 1) => "1 connection".to_owned(),
                    (_, n) => format!("{n} connections"),
                };
                accessories = accessories.child(
                    text(label)
                        .font(TextStyle::new(12.0 * scale, 400.0))
                        .color(p.text_faint),
                );
            }

            let k_press = key.clone();
            let k_double = key.clone();
            let k_menu = key;
            let line = row()
                .key(format!("port-row-{i}"))
                .role("option")
                .label(format!("{primary} {secondary}"))
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.row_hover(selected))
                .preserve_focus_on_press(true)
                // Handlers carry the row's identity, not its index: a rescan can reorder rows.
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.repick_port(Some(k_press.clone()));
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    s.repick_port(Some(k_double.clone()));
                    if picked_row(s).is_some_and(|r| row_key(r) == k_double) {
                        s.primary_port_action(tx);
                    }
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.repick_port(Some(k_menu.clone()));
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(render_row_tile(s, r, tile_size, p))
                .child(
                    text(primary)
                        .font(TextStyle::new(14.0 * scale, 600.0))
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(secondary)
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(spacer())
                .child(accessories);
            list = list.child(line);
        }
        col()
            .key("ports-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let listening = s
        .ports
        .rows
        .iter()
        .filter(|r| matches!(r.section, PortSection::Listening | PortSection::Forwarding))
        .count();
    let exposed = s
        .ports
        .rows
        .iter()
        .filter(|r| r.section != PortSection::Connections && r.exposure != Exposure::Localhost)
        .count();
    let context = s.ports.flash.clone().unwrap_or_else(|| {
        let mut c = format!(
            "{listening} listening port{}",
            if listening == 1 { "" } else { "s" }
        );
        if exposed > 0 {
            c.push_str(&format!(" · {exposed} reachable from the network"));
        }
        c.push_str(" · your processes only");
        c
    });
    let primary_label = match picked_row(s) {
        Some(r) if !enter_stops(r) => "Copy Address",
        Some(r) if r.is_app => "Quit App",
        _ => "Stop Process",
    };
    let footer = crate::render_action_bar(
        context,
        primary_label,
        |s, tx| s.primary_port_action(tx),
        scale,
        p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

// ----- headless scenes -----------------------------------------------------------------------

/// Headless scene: Open Ports with sample sockets.
pub(crate) fn load_ports_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_ports_mode(None);
}
