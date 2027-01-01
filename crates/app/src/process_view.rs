//! System Monitor & Kill Process: one screen listing running apps with live CPU and memory
//! use, which quits (↵) or force quits (⌘↵) the picked app. "Kill Process" opens it sorted by
//! name, "System Monitor" sorted by CPU; ⌘S switches the sort. Also its ⌘K actions and
//! headless scenes.

use std::time::{Duration, Instant};

use std::sync::{Arc, Mutex};

use rune::{
    Color, El, Key, KeyEvent, Latest, ScrollSpec, TextEdit, TextStyle, Tx, Waker, col, el, row,
    spacer, text, text_input,
};

use crate::icons::{Glyph, render_tile_glyph};
use crate::processes::{self, ProcessEntry, UsageSampler, UsageSnapshot, format_bytes};
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_key};

/// Tile colour slot for Kill Process and app rows without an icon.
pub(crate) const KILL_TILE: usize = 0;
/// Tile colour slot for System Monitor.
pub(crate) const MONITOR_TILE: usize = 2;

/// How often usage refreshes while the screen is showing.
const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
/// The first refresh comes sooner, since CPU % needs two samples.
const FIRST_SAMPLE_DELAY: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProcessSort {
    #[default]
    Name,
    Cpu,
    Memory,
}

impl ProcessSort {
    fn next(self) -> Self {
        match self {
            Self::Name => Self::Cpu,
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Name,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
        }
    }
}

/// Launcher-side state for the processes screen (lives in `Launcher::procs`).
#[derive(Default)]
pub(crate) struct ProcessUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) sort: ProcessSort,
    /// Running apps; refreshed with each usage sample. Quitting removes rows right away.
    pub(crate) entries: Vec<ProcessEntry>,
    pub(crate) usage: UsageSnapshot,
    /// Shared with the background sampler: CPU % compares each sample with the previous one.
    sampler: Arc<Mutex<UsageSampler>>,
    /// Samples run off the UI thread (they walk `/proc` on Linux).
    samples: Latest<(Vec<ProcessEntry>, UsageSnapshot)>,
    next_sample: Option<Instant>,
    /// Footer message after a quit, or the error macOS returned.
    pub(crate) flash: Option<String>,
}

impl ProcessUi {
    pub(crate) fn reset(&mut self) {
        let samples = std::mem::take(&mut self.samples);
        samples.cancel();
        *self = Self {
            samples,
            ..Self::default()
        };
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.samples.set_waker(waker);
    }

    /// Re-reads the running apps and their usage, here and now.
    fn refresh(&mut self) {
        (self.entries, self.usage) = sample(&self.sampler);
    }
}

/// The running apps and a usage sample for them.
fn sample(sampler: &Mutex<UsageSampler>) -> (Vec<ProcessEntry>, UsageSnapshot) {
    let entries = processes::list();
    let usage = sampler
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sample(entries.iter().map(|e| e.pid));
    (entries, usage)
}

fn matches(entry: &ProcessEntry, query: &str) -> bool {
    query.is_empty()
        || entry.name.to_lowercase().contains(query)
        || entry
            .bundle_id
            .as_deref()
            .is_some_and(|id| id.to_lowercase().contains(query))
        || entry.pid.to_string() == query
}

/// Indices into `entries` of the rows shown for the current query, in display order.
fn visible_rows(s: &Launcher) -> Vec<usize> {
    let query = s.procs.query.text.trim().to_lowercase();
    let mut rows: Vec<usize> = s
        .procs
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| matches(e, &query))
        .map(|(i, _)| i)
        .collect();
    let usage = |i: usize| s.procs.usage.apps.get(&s.procs.entries[i].pid);
    match s.procs.sort {
        // `entries` is already grouped (foreground first) and sorted by name.
        ProcessSort::Name => {}
        ProcessSort::Cpu => rows.sort_by(|&a, &b| {
            let cpu = |i| usage(i).and_then(|u| u.cpu_percent).unwrap_or(-1.0);
            cpu(b).total_cmp(&cpu(a))
        }),
        ProcessSort::Memory => {
            rows.sort_by_key(|&i| std::cmp::Reverse(usage(i).map_or(0, |u| u.memory_bytes)));
        }
    }
    rows
}

fn picked_entry(s: &Launcher) -> Option<&ProcessEntry> {
    let rows = visible_rows(s);
    let idx = *rows.get(s.procs.picked.min(rows.len().checked_sub(1)?))?;
    s.procs.entries.get(idx)
}

impl Launcher {
    pub(crate) fn enter_process_mode(&mut self, sort: ProcessSort, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Processes;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.procs.reset();
        self.procs.sort = sort;
        self.procs.refresh();
        self.procs.next_sample = Some(Instant::now() + FIRST_SAMPLE_DELAY);
        self.procs.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("proc-query", false);
            tx.wake_after(FIRST_SAMPLE_DELAY);
        }
    }

    pub(crate) fn exit_process_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.procs.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Re-reads apps and usage, keeping the same app picked when it is still there. Runs in
    /// the background (results land through [`Self::poll_process_usage`]) except in tests and
    /// headless scenes.
    pub(crate) fn reload_processes(&mut self) {
        if self.use_latest && processes::LIST_OFF_MAIN_THREAD {
            let sampler = Arc::clone(&self.procs.sampler);
            self.procs.samples.request((), move |()| sample(&sampler));
        } else {
            let picked_pid = picked_entry(self).map(|e| e.pid);
            self.procs.refresh();
            self.repick(picked_pid);
        }
    }

    fn apply_process_sample(&mut self, (entries, usage): (Vec<ProcessEntry>, UsageSnapshot)) {
        let picked_pid = picked_entry(self).map(|e| e.pid);
        self.procs.entries = entries;
        self.procs.usage = usage;
        self.repick(picked_pid);
    }

    /// Picks the row showing `pid`, or the first row when it is not shown.
    fn repick(&mut self, pid: Option<i32>) {
        let rows = visible_rows(self);
        self.procs.picked = pid
            .and_then(|pid| rows.iter().position(|&i| self.procs.entries[i].pid == pid))
            .unwrap_or(0);
    }

    /// Poll hook: refreshes usage every [`SAMPLE_INTERVAL`] while the screen is showing.
    /// Nothing is sampled while the launcher is hidden or on another screen.
    pub(crate) fn poll_process_usage(&mut self, tx: &mut Tx) -> bool {
        if self.mode != LauncherMode::Processes {
            return false;
        }
        let landed = self
            .procs
            .samples
            .take()
            .map(|sample| self.apply_process_sample(sample));
        if !self.me.is_visible() {
            return landed.is_some();
        }
        let Some(due) = self.procs.next_sample else {
            return landed.is_some();
        };
        let now = Instant::now();
        if now < due {
            tx.wake_after(due - now);
            return landed.is_some();
        }
        self.reload_processes();
        self.procs.next_sample = Some(now + SAMPLE_INTERVAL);
        tx.wake_after(SAMPLE_INTERVAL);
        // A background sample redraws when it lands.
        landed.is_some() || !(self.use_latest && processes::LIST_OFF_MAIN_THREAD)
    }

    /// Resumes sampling when the launcher is shown again on this screen.
    pub(crate) fn resume_process_sampling(&mut self, tx: Option<&mut Tx>) {
        self.reload_processes();
        self.procs.next_sample = Some(Instant::now() + FIRST_SAMPLE_DELAY);
        if let Some(tx) = tx {
            tx.wake_after(FIRST_SAMPLE_DELAY);
        }
    }

    pub(crate) fn cycle_process_sort(&mut self) {
        let picked_pid = picked_entry(self).map(|e| e.pid);
        self.procs.sort = self.procs.sort.next();
        self.repick(picked_pid);
    }

    /// Quits (or force quits) the picked app and drops it from the list; the screen stays
    /// open so several apps can be quit in a row.
    pub(crate) fn kill_picked_process(&mut self, force: bool) {
        let Some(entry) = picked_entry(self).cloned() else {
            return;
        };
        match processes::terminate_entry(&entry, force) {
            Ok(()) => {
                self.procs.entries.retain(|e| e.pid != entry.pid);
                let verb = if force { "Force quit" } else { "Asked to quit" };
                self.procs.flash = Some(format!("{verb} {}", entry.name));
                let n = visible_rows(self).len();
                self.procs.picked = self.procs.picked.min(n.saturating_sub(1));
            }
            Err(err) => self.procs.flash = Some(err),
        }
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::Processes`.
pub(crate) fn process_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let picked = picked_entry(s);
    if let Some(entry) = picked {
        actions.push(PanelActionItem {
            id: PanelActionId::ProcQuit,
            group: 0,
            label: format!("Quit {}", entry.name),
            keycaps: &["↵"],
            destructive: false,
        });
        actions.push(PanelActionItem {
            id: PanelActionId::ProcForceQuit,
            group: 0,
            label: format!("Force Quit {}", entry.name),
            keycaps: &["⌘", "↵"],
            destructive: true,
        });
        if let Some(path) = entry.bundle_path.clone() {
            actions.push(PanelActionItem {
                id: PanelActionId::RootRevealInFinder(path),
                group: 1,
                label: if cfg!(target_os = "macos") {
                    "Show in Finder"
                } else {
                    "Show in Files"
                }
                .to_owned(),
                keycaps: &[],
                destructive: false,
            });
        }
    }
    actions.push(PanelActionItem {
        id: PanelActionId::ProcCycleSort,
        group: 1,
        label: format!("Sort by {}", s.procs.sort.next().label()),
        keycaps: &["⌘", "S"],
        destructive: false,
    });
    actions.push(PanelActionItem {
        id: PanelActionId::ProcReload,
        group: 1,
        label: "Reload List".to_owned(),
        keycaps: &["⌘", "R"],
        destructive: false,
    });
    let title = picked.map_or_else(|| "Processes".to_owned(), |e| e.name.clone());
    (title, actions)
}

/// Runs a processes-screen ⌘K panel action.
pub(crate) fn execute_process_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::ProcQuit => s.kill_picked_process(false),
        PanelActionId::ProcForceQuit => s.kill_picked_process(true),
        PanelActionId::ProcCycleSort => s.cycle_process_sort(),
        PanelActionId::ProcReload => {
            s.procs.flash = None;
            s.reload_processes();
        }
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_process_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_key(ev, Key::Enter) {
        s.kill_picked_process(true);
        return true;
    }
    if is_cmd_char(ev, 'r') {
        s.procs.flash = None;
        s.reload_processes();
        return true;
    }
    if is_cmd_char(ev, 's') {
        s.cycle_process_sort();
        tx.scroll_into_view(format!("proc-row-{}", s.procs.picked));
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
            s.procs.picked = (s.procs.picked as isize + step).rem_euclid(n as isize) as usize;
            tx.scroll_into_view(format!("proc-row-{}", s.procs.picked));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.procs.query.text.is_empty() {
            s.exit_process_mode(Some(tx));
        } else {
            s.procs.query.clear();
            s.procs.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

fn format_cpu(cpu: Option<f32>) -> String {
    cpu.map_or_else(|| "—".to_owned(), |c| format!("{c:.1}%"))
}

/// A labelled gauge for the usage strip: `CPU  23%  ▰▰▱▱▱▱`.
fn render_gauge(
    key: &'static str,
    label: &'static str,
    value: String,
    fraction: Option<f32>,
    scale: f32,
    p: &Palette,
) -> El {
    let bar_w = (140.0 * scale).round();
    let bar_h = 6.0;
    let fraction = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
    let fill_color = if fraction >= 0.9 {
        p.danger
    } else if fraction >= 0.7 {
        p.warning
    } else {
        p.accent
    };
    row()
        .key(key)
        .role("meter")
        .label(format!("{label} {value}"))
        .gap(8.0)
        .center_y()
        .child(
            text(label)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        )
        .child(
            el().w(bar_w)
                .h(bar_h)
                .radius(bar_h / 2.0)
                .fill(p.separator)
                .child(
                    el().w((bar_w * fraction).round())
                        .h(bar_h)
                        .radius(bar_h / 2.0)
                        .fill(fill_color),
                ),
        )
        .child(
            text(value)
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text),
        )
}

fn render_usage_strip(s: &Launcher, scale: f32, p: &Palette) -> El {
    let usage = &s.procs.usage;
    let cpu = render_gauge(
        "proc-cpu",
        "CPU",
        format_cpu(usage.cpu_percent),
        usage.cpu_percent.map(|c| c / 100.0),
        scale,
        p,
    );
    let (mem_value, mem_fraction) = match usage.memory {
        Some(m) if m.total_bytes > 0 => (
            format!(
                "{} of {}",
                format_bytes(m.used_bytes),
                format_bytes(m.total_bytes)
            ),
            Some(m.used_bytes as f32 / m.total_bytes as f32),
        ),
        _ => ("—".to_owned(), None),
    };
    let mem = render_gauge("proc-mem", "Memory", mem_value, mem_fraction, scale, p);
    row()
        .key("proc-usage")
        .w_full()
        .h((36.0 * scale).round())
        .px(18.0)
        .gap(24.0)
        .center_y()
        .fill(p.surface)
        .child(cpu)
        .child(mem)
        .child(spacer())
        .child(
            text(format!("Sorted by {}", s.procs.sort.label()))
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        )
}

fn column(value: String, width: f32, scale: f32, color: Color) -> El {
    row().w(width).child(spacer()).child(
        text(value)
            .font(TextStyle::new(13.0 * scale, 400.0))
            .color(color),
    )
}

/// Renders the `LauncherMode::Processes` screen.
pub(crate) fn render_process_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();
    let col_w = (72.0 * scale).round();

    let query = text_input(
        &s.procs.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("proc-query")
    .label("Filter running apps")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder(
        "Filter running apps by name, bundle ID or PID…",
        p.text_faint,
    )
    .on_edit(|s: &mut Launcher| &mut s.procs.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.procs.picked = 0;
    })
    .on_input_key(handle_process_key)
    .on_submit(|s: &mut Launcher, _| s.kill_picked_process(false));

    let header = row()
        .key("proc-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "proc-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_process_mode(Some(tx)),
        ))
        .child(query);

    let rows = visible_rows(s);
    let picked_idx = s.procs.picked.min(rows.len().saturating_sub(1));

    let body = if rows.is_empty() {
        let message = if s.procs.entries.is_empty() {
            "No running apps"
        } else {
            "No matching app"
        };
        el().key("proc-empty")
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
            .key("proc-results")
            .role("listbox")
            .label("Running apps")
            .w_full()
            .px(8.0);
        // Column headings sit on the first section header.
        let section_header = |title: String| {
            // Same padding and gap as the rows below, so the column headings line up.
            row()
                .h((28.0 * scale).round())
                .px(10.0)
                .gap(10.0)
                .center_y()
                .child(
                    text(title)
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.text_muted),
                )
                .child(spacer())
                .child(column("CPU".to_owned(), col_w, scale, p.text_muted))
                .child(column("Memory".to_owned(), col_w, scale, p.text_muted))
        };
        let mut last_section: Option<bool> = None;

        for (i, &entry_idx) in rows.iter().enumerate() {
            let entry = &s.procs.entries[entry_idx];
            // Sorted by name: foreground and background groups. Otherwise one ranked list.
            let section = s.procs.sort == ProcessSort::Name && entry.background;
            if last_section != Some(section) {
                let heading = match (s.procs.sort, section) {
                    (ProcessSort::Name, false) => "Applications",
                    (ProcessSort::Name, true) => "Menu Bar & Background",
                    (ProcessSort::Cpu, _) => "Applications by CPU",
                    (ProcessSort::Memory, _) => "Applications by Memory",
                };
                list = list.child(section_header(heading.to_owned()));
                last_section = Some(section);
            }

            let selected = i == picked_idx;
            let pid = entry.pid;
            let icon = entry
                .bundle_path
                .as_deref()
                .and_then(|path| s.app_icon_at(path))
                .filter(|img| img.size().is_some());
            let tile = match icon {
                Some(img) => el()
                    .size(tile_size, tile_size)
                    .radius(6.0)
                    .clip_rounded(6.0)
                    .pixels_fit(img.pixels(), rune::SurfaceFit::Fit),
                None => {
                    let (bg, fg) = p.tile_pair(KILL_TILE);
                    render_tile_glyph(Glyph::XCircle, tile_size, 6.0, bg, fg)
                }
            };
            let usage = s.procs.usage.apps.get(&entry.pid).copied();
            let cpu = usage.and_then(|u| u.cpu_percent);
            let cpu_color = match cpu {
                Some(c) if c >= 80.0 => p.danger,
                Some(c) if c >= 30.0 => p.warning,
                _ => p.text_muted,
            };
            let mem = usage.map_or_else(|| "—".to_owned(), |u| format_bytes(u.memory_bytes));

            let r = row()
                .key(format!("proc-row-{i}"))
                .role("option")
                .label(entry.name.clone())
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
                // Handlers target the PID, not the row index: a usage refresh can reorder
                // rows between the two clicks of a double-click.
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.repick(Some(pid));
                })
                .on_double_press_tx(move |s: &mut Launcher, _| {
                    s.repick(Some(pid));
                    if picked_entry(s).is_some_and(|e| e.pid == pid) {
                        s.kill_picked_process(false);
                    }
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.repick(Some(pid));
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(tile)
                .child(
                    text(entry.name.clone())
                        .font(TextStyle::new(14.0 * scale, 500.0))
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(format!("PID {}", entry.pid))
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(spacer())
                .child(column(format_cpu(cpu), col_w, scale, cpu_color))
                .child(column(mem, col_w, scale, p.text_muted));
            list = list.child(r);
        }

        col()
            .key("proc-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let context = s.procs.flash.clone().unwrap_or_else(|| {
        let n = s.procs.entries.len();
        crate::shortcut_ui::key_text(&format!(
            "{n} running app{} · ⌘↵ Force Quit · ⌘S Sort",
            if n == 1 { "" } else { "s" }
        ))
        .into_owned()
    });
    let footer = crate::render_action_bar(
        context,
        "Quit App",
        |s, _| s.kill_picked_process(false),
        scale,
        p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(render_usage_strip(s, scale, p))
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

// ----- headless scenes -----------------------------------------------------------------------

/// Headless scene: Kill Process (sorted by name) with the sample app list.
pub(crate) fn load_kill_process_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_process_mode(ProcessSort::Name, None);
}

/// Headless scene: System Monitor (sorted by CPU) with sample usage.
pub(crate) fn load_system_monitor_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_process_mode(ProcessSort::Cpu, None);
}
