//! The connected displays' picture settings: what each can do, which way a setting is changed
//! (the monitor's own controls, the graphics card's gamma table, or a dark overlay), and the
//! worker thread that talks to the hardware. The screen itself is `displays_view`.
//!
//! What a monitor is told over DDC/CI it remembers by itself. Software adjustments last as long
//! as Launch runs, so they are saved in `<data>/displays.json` and applied again when Launch
//! starts, a monitor is plugged in, or the screens wake up.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use launch_macos_ffi::displays::{
    Control, DisplayInfo, Displays, Hardware, MAX_GAMMA, MAX_KELVIN, MIN_BRIGHTNESS, MIN_GAMMA,
    MIN_KELVIN, Tone, watch_displays,
};
use rune::Waker;
use serde::{Deserialize, Serialize};

const FILE: &str = "displays.json";
/// Displays settle for a moment after being plugged in or waking, and may drop what they were
/// just told, so adjustments are applied a second time this much later.
const SETTLE: Duration = Duration::from_secs(2);

/// One slider of a display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Brightness,
    Contrast,
    Gamma,
    Temperature,
}

impl Setting {
    pub(crate) const ALL: [Setting; 4] = [
        Setting::Brightness,
        Setting::Contrast,
        Setting::Gamma,
        Setting::Temperature,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Setting::Brightness => "Brightness",
            Setting::Contrast => "Contrast",
            Setting::Gamma => "Gamma",
            Setting::Temperature => "Colour temperature",
        }
    }

    /// The monitor's own control for it, if monitors have one.
    fn control(self) -> Option<Control> {
        match self {
            Setting::Brightness => Some(Control::Brightness),
            Setting::Contrast => Some(Control::Contrast),
            Setting::Gamma | Setting::Temperature => None,
        }
    }

    /// The setting's value at slider position `at` (0..=1): a fraction, a gamma, or kelvin.
    fn value_at(self, at: f32) -> f32 {
        let at = at.clamp(0.0, 1.0);
        match self {
            Setting::Brightness | Setting::Contrast => (at * 100.0).round() / 100.0,
            // Logarithmic, so that 1.0 (unchanged) sits in the middle.
            Setting::Gamma => {
                let gamma = MIN_GAMMA * (MAX_GAMMA / MIN_GAMMA).powf(at);
                (gamma * 100.0).round() / 100.0
            }
            Setting::Temperature => {
                let span = (MAX_KELVIN - MIN_KELVIN) as f32;
                ((MIN_KELVIN as f32 + at * span) / 100.0).round() * 100.0
            }
        }
    }

    /// The slider position of `value`; the reverse of [`Self::value_at`].
    fn position_of(self, value: f32) -> f32 {
        let at = match self {
            Setting::Brightness | Setting::Contrast => value,
            Setting::Gamma => (value / MIN_GAMMA).ln() / (MAX_GAMMA / MIN_GAMMA).ln(),
            Setting::Temperature => (value - MIN_KELVIN as f32) / (MAX_KELVIN - MIN_KELVIN) as f32,
        };
        if at.is_finite() {
            at.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// How far one arrow-key press moves the value.
    fn step(self, fine: bool) -> f32 {
        match (self, fine) {
            (Setting::Brightness | Setting::Contrast, false) => 0.05,
            (Setting::Brightness | Setting::Contrast, true) => 0.01,
            (Setting::Gamma, false) => 0.05,
            (Setting::Gamma, true) => 0.01,
            (Setting::Temperature, false) => 500.0,
            (Setting::Temperature, true) => 100.0,
        }
    }

    pub(crate) fn format(self, at: f32) -> String {
        let value = self.value_at(at);
        match self {
            Setting::Brightness | Setting::Contrast => format!("{:.0}%", value * 100.0),
            Setting::Gamma => format!("{value:.2}"),
            Setting::Temperature => format!("{value:.0} K"),
        }
    }

    /// The slider position for something typed: "40", "40%", "1.2", "5000K". `None` when it
    /// isn't a number this setting can have.
    pub(crate) fn parse(self, typed: &str) -> Option<f32> {
        let number: f32 = typed
            .trim()
            .trim_end_matches(['%', 'k', 'K', ' '])
            .replace(',', ".")
            .parse()
            .ok()?;
        let (value, range) = match self {
            Setting::Brightness | Setting::Contrast => (number / 100.0, 0.0..=1.0),
            Setting::Gamma => (number, MIN_GAMMA..=MAX_GAMMA),
            Setting::Temperature => (number, MIN_KELVIN as f32..=MAX_KELVIN as f32),
        };
        range.contains(&value).then(|| self.position_of(value))
    }

    /// The position one arrow-key press away, on a round value.
    pub(crate) fn stepped(self, at: f32, up: bool, fine: bool) -> f32 {
        let step = self.step(fine);
        let now = self.value_at(at) / step;
        // From between two round values, go to the next one rather than past it.
        let target = if up {
            (now + 0.001).floor() + 1.0
        } else {
            (now - 0.001).ceil() - 1.0
        };
        self.position_of((target * step).max(0.0))
    }
}

/// Which way the user wants a display changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Method {
    /// The monitor's own controls when it answers, otherwise software.
    #[default]
    Auto,
    /// The monitor's own controls even when it doesn't answer: some take settings silently.
    Monitor,
    /// The graphics card's gamma table.
    Software,
    /// A dark window over the display (macOS and Windows).
    Overlay,
}

/// The way a setting is changed on a display right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Own,
    Ramp,
    Shade,
    Nothing,
}

/// What Launch remembers about a display.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    pub(crate) method: Method,
    /// Software brightness, contrast, gamma and colour temperature (see `Tone`).
    brightness: f32,
    contrast: f32,
    gamma: f32,
    kelvin: u32,
    /// How dark the overlay is.
    shade: f32,
}

impl Default for Saved {
    fn default() -> Self {
        let mut saved = Self {
            method: Method::Auto,
            brightness: 1.0,
            contrast: 0.5,
            gamma: 1.0,
            kelvin: 0,
            shade: 0.0,
        };
        saved.set_tone(Tone::default());
        saved
    }
}

impl Saved {
    fn tone(&self) -> Tone {
        Tone {
            brightness: self.brightness,
            contrast: self.contrast,
            gamma: self.gamma,
            kelvin: self.kelvin,
        }
        .clamped()
    }

    fn set_tone(&mut self, tone: Tone) {
        self.brightness = tone.brightness;
        self.contrast = tone.contrast;
        self.gamma = tone.gamma;
        self.kelvin = tone.kelvin;
    }

    /// Whether software adjustments are in effect.
    fn adjusts(&self) -> bool {
        !self.tone().is_neutral() || self.shade > 0.0
    }

    fn soft(&self) -> Soft {
        Soft {
            tone: self.tone(),
            shade: if self.shade.is_finite() {
                self.shade.clamp(0.0, 1.0 - MIN_BRIGHTNESS)
            } else {
                0.0
            },
        }
    }
}

/// The software adjustments of one display.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Soft {
    pub(crate) tone: Tone,
    pub(crate) shade: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct SavedFile {
    /// Whether the screen shows every setting rather than only brightness.
    show_all: bool,
    displays: BTreeMap<String, Saved>,
}

/// A monitor's own setting as far as Launch knows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Reading {
    /// Asked; no answer yet.
    #[default]
    Waiting,
    Level(f32),
    /// It has no such control, or never answered.
    Missing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Own {
    reading: Reading,
    /// Set by the user since the monitor was last asked, so an older answer is dropped.
    touched: bool,
}

/// One connected display with its settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Display {
    pub(crate) info: DisplayInfo,
    pub(crate) saved: Saved,
    brightness: Own,
    contrast: Own,
}

impl Display {
    fn new(info: DisplayInfo, saved: Saved) -> Self {
        Self {
            info,
            saved,
            brightness: Own::default(),
            contrast: Own::default(),
        }
    }

    fn own(&self, control: Control) -> Own {
        match control {
            Control::Brightness => self.brightness,
            Control::Contrast => self.contrast,
        }
    }

    fn own_mut(&mut self, control: Control) -> &mut Own {
        match control {
            Control::Brightness => &mut self.brightness,
            Control::Contrast => &mut self.contrast,
        }
    }

    /// How `setting` is changed on this display.
    pub(crate) fn route(&self, setting: Setting) -> Route {
        let reachable = !matches!(self.info.hardware, Hardware::None(_));
        if let Some(control) = setting.control()
            && reachable
        {
            let missing = self.own(control).reading == Reading::Missing;
            let own = match self.saved.method {
                Method::Auto => !missing,
                // A silent monitor may still listen, but a panel has no contrast control.
                Method::Monitor => !missing || self.info.hardware == Hardware::Monitor,
                Method::Software | Method::Overlay => false,
            };
            if own {
                return Route::Own;
            }
        }
        let shade = self.info.shade && setting == Setting::Brightness;
        let overlay = match self.saved.method {
            Method::Overlay => true,
            Method::Software => false,
            Method::Auto | Method::Monitor => !Displays::RAMP_DIMS_FULLY,
        };
        if shade && (overlay || !self.info.ramp) {
            Route::Shade
        } else if self.info.ramp {
            Route::Ramp
        } else {
            Route::Nothing
        }
    }

    /// The slider position of `setting`; `None` while unknown.
    pub(crate) fn position(&self, setting: Setting) -> Option<f32> {
        let tone = self.saved.tone();
        match self.route(setting) {
            Route::Own => match self.own(setting.control()?).reading {
                Reading::Level(level) => Some(level),
                Reading::Waiting => None,
                // Never said: start from the middle, which is where a slider is easiest to use.
                Reading::Missing => Some(0.5),
            },
            Route::Ramp => Some(setting.position_of(match setting {
                Setting::Brightness => tone.brightness,
                Setting::Contrast => tone.contrast,
                Setting::Gamma => tone.gamma,
                Setting::Temperature => tone.kelvin as f32,
            })),
            Route::Shade => Some(1.0 - self.saved.soft().shade),
            Route::Nothing => None,
        }
    }

    /// Moves `setting` to `position`; the job that makes it happen.
    fn set(&mut self, setting: Setting, position: f32) -> Option<Job> {
        let value = setting.value_at(position);
        match self.route(setting) {
            Route::Own => {
                let control = setting.control()?;
                *self.own_mut(control) = Own {
                    reading: Reading::Level(value),
                    touched: true,
                };
                return Some(Job::Own {
                    key: self.info.key.clone(),
                    control,
                    level: value,
                });
            }
            Route::Ramp => {
                let mut tone = self.saved.tone();
                match setting {
                    Setting::Brightness => tone.brightness = value,
                    Setting::Contrast => tone.contrast = value,
                    Setting::Gamma => tone.gamma = value,
                    Setting::Temperature => tone.kelvin = value as u32,
                }
                self.saved.set_tone(tone.clamped());
            }
            Route::Shade => self.saved.shade = 1.0 - value.max(MIN_BRIGHTNESS),
            Route::Nothing => return None,
        }
        Some(self.soft_job())
    }

    fn soft_job(&self) -> Job {
        Job::Soft {
            key: self.info.key.clone(),
            soft: self.saved.soft(),
        }
    }

    /// Changes the method. Brightness left over from the old way would add to the new one, so
    /// it goes back to full; so does software contrast when the monitor takes over.
    fn set_method(&mut self, method: Method) -> Job {
        self.saved.method = method;
        self.tidy();
        self.soft_job()
    }

    /// Drops software values of settings that are no longer changed in software.
    fn tidy(&mut self) {
        let neutral = Saved::default();
        let brightness = self.route(Setting::Brightness);
        if brightness != Route::Ramp {
            self.saved.brightness = neutral.brightness;
        }
        if brightness != Route::Shade {
            self.saved.shade = neutral.shade;
        }
        if self.route(Setting::Contrast) != Route::Ramp {
            self.saved.contrast = neutral.contrast;
        }
    }

    /// Back to the unadjusted picture, keeping the method.
    fn reset(&mut self) -> Job {
        self.saved = Saved {
            method: self.saved.method,
            ..Saved::default()
        };
        self.soft_job()
    }
}

// ---------------------------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------------------------

/// Work for the thread that talks to the displays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Job {
    /// List the displays and ask each for its settings.
    Refresh,
    /// The displays changed: list them and apply the software adjustments again.
    Changed,
    Own {
        key: String,
        control: Control,
        level: f32,
    },
    Soft {
        key: String,
        soft: Soft,
    },
    /// Launch is quitting: take the software adjustments back and say when that's done.
    Quit,
}

/// The worker's queue, for [`restore`].
static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);
/// The signal that the worker has finished. Its sender is dropped with the worker.
static FINISHED: Mutex<Option<Receiver<()>>> = Mutex::new(None);

/// Takes software adjustments back before Launch quits. Windows and GNOME would keep them; the
/// others drop them with the process anyway.
pub(crate) fn restore() {
    let take = |job| {
        let worker = WORKER.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        worker.send(job).ok()
    };
    if take(Job::Quit).is_some()
        && let Some(finished) = FINISHED.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        // Returns as soon as the worker is gone.
        let _ = finished.recv_timeout(Duration::from_secs(2));
    }
}

#[derive(Debug)]
enum Event {
    Found(Vec<DisplayInfo>),
    Read {
        key: String,
        control: Control,
        level: Option<f32>,
    },
    /// The display didn't take a change.
    Refused {
        key: String,
    },
}

/// What is left to do of `jobs`: of several changes to one setting only the last matters (a
/// drag sends many), and looking for displays happens once, after the changes.
fn latest(jobs: Vec<Job>) -> Vec<Job> {
    let same = |a: &Job, b: &Job| match (a, b) {
        (
            Job::Own { key, control, .. },
            Job::Own {
                key: k, control: c, ..
            },
        ) => key == k && control == c,
        (Job::Soft { key, .. }, Job::Soft { key: k, .. }) => key == k,
        (Job::Refresh, Job::Refresh) | (Job::Changed, Job::Changed) => true,
        _ => false,
    };
    let mut out: Vec<Job> = Vec::new();
    for job in jobs {
        out.retain(|earlier| !same(earlier, &job));
        out.push(job);
    }
    out.sort_by_key(|job| matches!(job, Job::Refresh | Job::Changed));
    out
}

struct Worker {
    displays: Displays,
    /// The adjustments wanted on every display ever seen, connected or not.
    soft: HashMap<String, Soft>,
    events: Sender<Event>,
    waker: Waker,
}

impl Worker {
    fn run(mut self, jobs: &Receiver<Job>) {
        let mut settle: Option<Instant> = None;
        loop {
            let first = match settle {
                None => match jobs.recv() {
                    Ok(job) => job,
                    Err(_) => return,
                },
                Some(at) => match jobs.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => {
                        settle = None;
                        self.find();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            let mut batch = vec![first];
            batch.extend(jobs.try_iter());
            for job in latest(batch) {
                match job {
                    Job::Quit => return,
                    Job::Refresh => {
                        let found = self.find();
                        self.ask(&found);
                    }
                    Job::Changed => {
                        self.find();
                        settle = Some(Instant::now() + SETTLE);
                    }
                    Job::Own {
                        key,
                        control,
                        level,
                    } => {
                        if !self.displays.write(&key, control, level) {
                            self.tell(Event::Refused { key });
                        }
                    }
                    Job::Soft { key, soft } => {
                        if !self.apply(&key, soft) {
                            self.tell(Event::Refused { key: key.clone() });
                        }
                        self.soft.insert(key, soft);
                    }
                }
            }
        }
    }

    fn tell(&self, event: Event) {
        let _ = self.events.send(event);
        (self.waker)();
    }

    fn apply(&mut self, key: &str, soft: Soft) -> bool {
        let tone = self.displays.set_tone(key, &soft.tone);
        let shade = self.displays.set_shade(key, soft.shade);
        tone && shade
    }

    /// Lists the displays and applies their adjustments.
    fn find(&mut self) -> Vec<DisplayInfo> {
        let found = self.displays.refresh();
        self.tell(Event::Found(found.clone()));
        for info in &found {
            if let Some(soft) = self.soft.get(&info.key).copied()
                && !self.apply(&info.key, soft)
            {
                eprintln!("launch: {} didn't take its picture settings", info.name);
            }
        }
        found
    }

    fn ask(&mut self, found: &[DisplayInfo]) {
        for info in found {
            if matches!(info.hardware, Hardware::None(_)) {
                continue;
            }
            for control in [Control::Brightness, Control::Contrast] {
                let level = self.displays.read(&info.key, control);
                self.tell(Event::Read {
                    key: info.key.clone(),
                    control,
                    level,
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The launcher's side
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
thread_local! {
    /// The jobs a unit test would have sent to real displays.
    static SENT: std::cell::RefCell<Vec<Job>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn take_sent() -> Vec<Job> {
    SENT.with_borrow_mut(std::mem::take)
}

fn simulated() -> bool {
    cfg!(test) || rune::is_headless()
}

/// The displays as the launcher knows them, and its line to the worker.
#[derive(Default)]
pub(crate) struct DisplaysModel {
    pub(crate) list: Vec<Display>,
    /// Whether the displays were looked up yet.
    pub(crate) listed: bool,
    /// Whether the screen shows every setting; otherwise only brightness.
    pub(crate) show_all: bool,
    /// What `displays.json` holds.
    saved: SavedFile,
    waker: Option<Waker>,
    jobs: Option<Sender<Job>>,
    events: Option<Receiver<Event>>,
}

impl DisplaysModel {
    /// Loads the saved adjustments and, when there are any, applies them. On the main thread.
    pub(crate) fn start(&mut self, data_dir: &Path, waker: Waker) {
        self.waker = Some(waker);
        if simulated() {
            return;
        }
        self.saved = load(data_dir);
        self.show_all = self.saved.show_all;
        if self.saved.displays.values().any(Saved::adjusts) {
            self.send(Job::Changed);
        }
    }

    /// Asks the displays for their current settings.
    pub(crate) fn refresh(&mut self) {
        if simulated() {
            self.take(sample_events());
            return;
        }
        for d in &mut self.list {
            d.brightness.touched = false;
            d.contrast.touched = false;
        }
        self.send(Job::Refresh);
    }

    fn send(&mut self, job: Job) {
        #[cfg(test)]
        SENT.with_borrow_mut(|sent| sent.push(job.clone()));
        if simulated() {
            return;
        }
        if self.jobs.is_none() {
            self.spawn();
        }
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    fn spawn(&mut self) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let (jobs, job_queue) = channel();
        let (event_sender, events) = channel();
        let soft = self
            .saved
            .displays
            .iter()
            .filter(|(_, saved)| saved.adjusts())
            .map(|(key, saved)| (key.clone(), saved.soft()))
            .collect();
        let (finished, when_finished) = channel::<()>();
        let started = std::thread::Builder::new()
            .name("launch-displays".to_owned())
            .spawn(move || {
                // Dropped last, after the worker and the displays it holds.
                let _finished = finished;
                let worker = Worker {
                    displays: Displays::new(),
                    soft,
                    events: event_sender,
                    waker,
                };
                worker.run(&job_queue);
            });
        if started.is_err() {
            return;
        }
        let on_change = jobs.clone();
        watch_displays(move || {
            let _ = on_change.send(Job::Changed);
        });
        *WORKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(jobs.clone());
        *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(when_finished);
        self.jobs = Some(jobs);
        self.events = Some(events);
    }

    /// Takes what the worker found out. The outcome is `None` when there was nothing, else a
    /// message for the user if something went wrong.
    pub(crate) fn poll(&mut self) -> Option<Option<String>> {
        let events: Vec<Event> = self.events.as_ref()?.try_iter().collect();
        (!events.is_empty()).then(|| self.take(events))
    }

    fn take(&mut self, events: Vec<Event>) -> Option<String> {
        let mut problem = None;
        for event in events {
            match event {
                Event::Found(found) => {
                    self.listed = true;
                    let mut before = std::mem::take(&mut self.list);
                    for info in found {
                        let known = before.iter().position(|d| d.info.key == info.key);
                        self.list.push(match known {
                            Some(i) => Display {
                                info,
                                ..before.swap_remove(i)
                            },
                            None => {
                                let saved = self.saved.displays.get(&info.key).copied();
                                Display::new(info, saved.unwrap_or_default())
                            }
                        });
                    }
                }
                Event::Read {
                    key,
                    control,
                    level,
                } => {
                    if let Some(d) = self.list.iter_mut().find(|d| d.info.key == key)
                        && !d.own(control).touched
                    {
                        d.own_mut(control).reading = level.map_or(Reading::Missing, Reading::Level);
                    }
                }
                Event::Refused { key } => {
                    if let Some(d) = self.list.iter().find(|d| d.info.key == key) {
                        problem = Some(format!("{} didn't take the change", d.info.name));
                    }
                }
            }
        }
        problem
    }

    pub(crate) fn set(&mut self, display: usize, setting: Setting, position: f32) {
        let job = self
            .list
            .get_mut(display)
            .and_then(|d| d.set(setting, position));
        if let Some(job) = job {
            self.send(job);
        }
    }

    pub(crate) fn set_method(&mut self, display: usize, method: Method) {
        if let Some(job) = self.list.get_mut(display).map(|d| d.set_method(method)) {
            self.send(job);
        }
    }

    pub(crate) fn reset(&mut self, display: usize) {
        if let Some(job) = self.list.get_mut(display).map(Display::reset) {
            self.send(job);
        }
    }

    /// Whether brightness can be changed on more than one display at once.
    pub(crate) fn has_group(&self) -> bool {
        self.group().count() > 1
    }

    fn group(&self) -> impl Iterator<Item = (usize, &Display)> {
        self.list
            .iter()
            .enumerate()
            .filter(|(_, d)| d.route(Setting::Brightness) != Route::Nothing)
    }

    /// The average brightness, once every display's is known.
    pub(crate) fn group_position(&self) -> Option<f32> {
        let levels: Option<Vec<f32>> = self
            .group()
            .map(|(_, d)| d.position(Setting::Brightness))
            .collect();
        let levels = levels.filter(|l| !l.is_empty())?;
        Some(levels.iter().sum::<f32>() / levels.len() as f32)
    }

    pub(crate) fn set_group(&mut self, position: f32) {
        let displays: Vec<usize> = self.group().map(|(i, _)| i).collect();
        for i in displays {
            self.set(i, Setting::Brightness, position);
        }
    }

    /// Writes the software adjustments, chosen methods and `show_all` to the data folder.
    pub(crate) fn save(&mut self, data_dir: &Path) -> std::io::Result<()> {
        let before = self.saved.clone();
        self.saved.show_all = self.show_all;
        for d in &self.list {
            if d.saved == Saved::default() {
                self.saved.displays.remove(&d.info.key);
            } else {
                self.saved.displays.insert(d.info.key.clone(), d.saved);
            }
        }
        if self.saved == before {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&self.saved)?;
        launch_core::write_atomic(&data_dir.join(FILE), &json)
    }
}

fn load(data_dir: &Path) -> SavedFile {
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<SavedFile>(&bytes).ok())
        .unwrap_or_default()
}

/// Made-up displays for tests and headless scenes: one that answers, one that can't be
/// reached, and one without a gamma table either.
fn sample_events() -> Vec<Event> {
    let display = |key: &str, name: &str, connection: &str, hardware, ramp, shade| DisplayInfo {
        key: key.to_owned(),
        name: name.to_owned(),
        connection: connection.to_owned(),
        hardware,
        ramp,
        shade,
    };
    let no_link = Hardware::None(Some("this connection doesn't carry its own controls"));
    let read = |control, level| Event::Read {
        key: "desk".to_owned(),
        control,
        level: Some(level),
    };
    vec![
        Event::Found(vec![
            display("desk", "Studio 27", "DP-1", Hardware::Monitor, true, false),
            display("side", "Office 24", "HDMI-A-1", no_link, true, false),
            display("dock", "Travel 15", "", no_link, false, true),
        ]),
        read(Control::Brightness, 0.65),
        read(Control::Contrast, 0.5),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DisplaysModel {
        let _ = take_sent();
        let mut m = DisplaysModel::default();
        m.refresh();
        m
    }

    fn soft_of(job: &Job) -> Soft {
        match job {
            Job::Soft { soft, .. } => *soft,
            other => panic!("expected a software change, got {other:?}"),
        }
    }

    #[test]
    fn every_display_gets_a_way_to_change_brightness() {
        let m = sample();
        let routes: Vec<Route> = m
            .list
            .iter()
            .map(|d| d.route(Setting::Brightness))
            .collect();
        assert_eq!(routes, [Route::Own, Route::Ramp, Route::Shade]);
        // Monitors have no gamma control of their own, and an overlay only dims.
        assert_eq!(m.list[0].route(Setting::Gamma), Route::Ramp);
        assert_eq!(m.list[2].route(Setting::Gamma), Route::Nothing);
        assert_eq!(m.list[2].position(Setting::Gamma), None);
    }

    #[test]
    fn changes_go_to_the_right_place() {
        let mut m = sample();
        m.set(0, Setting::Brightness, 0.4);
        m.set(1, Setting::Brightness, 0.4);
        m.set(2, Setting::Brightness, 0.4);
        m.set(2, Setting::Gamma, 0.9);
        let sent = take_sent();
        assert_eq!(sent.len(), 3, "the overlay has no gamma");
        assert_eq!(
            sent[0],
            Job::Own {
                key: "desk".to_owned(),
                control: Control::Brightness,
                level: 0.4
            }
        );
        assert_eq!(soft_of(&sent[1]).tone.brightness, 0.4);
        assert!((soft_of(&sent[2]).shade - 0.6).abs() < 1e-5);
        for d in &m.list {
            let at = d.position(Setting::Brightness).expect("level");
            assert!((at - 0.4).abs() < 1e-5, "{}", d.info.name);
        }
    }

    #[test]
    fn software_brightness_stops_before_black() {
        let mut m = sample();
        m.set_group(0.0);
        let levels: Vec<f32> = m
            .list
            .iter()
            .map(|d| d.position(Setting::Brightness).expect("level"))
            .collect();
        assert_eq!(levels[0], 0.0, "the monitor's own minimum is still lit");
        assert!((levels[1] - MIN_BRIGHTNESS).abs() < 1e-5);
        assert!((levels[2] - MIN_BRIGHTNESS).abs() < 1e-5);
    }

    #[test]
    fn a_silent_monitor_falls_back_to_software_unless_told_otherwise() {
        let mut m = sample();
        m.take(vec![Event::Read {
            key: "desk".to_owned(),
            control: Control::Brightness,
            level: None,
        }]);
        assert_eq!(m.list[0].route(Setting::Brightness), Route::Ramp);
        assert_eq!(m.list[0].route(Setting::Contrast), Route::Own);
        m.set_method(0, Method::Monitor);
        assert_eq!(m.list[0].route(Setting::Brightness), Route::Own);
        assert_eq!(m.list[0].position(Setting::Brightness), Some(0.5));
    }

    #[test]
    fn changing_the_method_never_dims_twice() {
        let mut m = sample();
        m.set_method(0, Method::Software);
        m.set(0, Setting::Brightness, 0.3);
        m.set(0, Setting::Gamma, 0.8);
        let _ = take_sent();
        m.set_method(0, Method::Auto);
        let soft = soft_of(&take_sent()[0]);
        assert_eq!(soft.tone.brightness, 1.0);
        assert!(soft.tone.gamma > 1.0, "gamma is still a software setting");
        m.reset(0);
        assert_eq!(soft_of(&take_sent()[0]), Soft::default());
    }

    #[test]
    fn an_old_answer_doesnt_undo_a_change() {
        let mut m = sample();
        m.set(0, Setting::Brightness, 0.2);
        let answer = |level| {
            vec![Event::Read {
                key: "desk".to_owned(),
                control: Control::Brightness,
                level: Some(level),
            }]
        };
        m.take(answer(0.65));
        assert_eq!(m.list[0].position(Setting::Brightness), Some(0.2));
    }

    #[test]
    fn a_drag_is_reduced_to_its_last_position() {
        let own = |level| Job::Own {
            key: "a".to_owned(),
            control: Control::Brightness,
            level,
        };
        let soft = Job::Soft {
            key: "a".to_owned(),
            soft: Soft::default(),
        };
        assert_eq!(
            latest(vec![
                own(0.1),
                Job::Refresh,
                own(0.2),
                soft.clone(),
                own(0.3),
                Job::Refresh,
            ]),
            [soft, own(0.3), Job::Refresh]
        );
    }

    #[test]
    fn typed_values_and_arrow_keys() {
        let b = Setting::Brightness;
        assert_eq!(b.parse("40"), Some(0.4));
        assert_eq!(b.parse(" 40 % "), Some(0.4));
        assert_eq!(b.parse("140"), None);
        assert_eq!(b.parse("dim"), None);
        assert_eq!(b.format(b.stepped(0.62, true, false)), "65%");
        assert_eq!(b.format(b.stepped(0.65, false, false)), "60%");
        assert_eq!(b.format(b.stepped(0.65, true, true)), "66%");
        assert_eq!(b.format(b.stepped(1.0, true, false)), "100%");
        assert_eq!(b.format(b.stepped(0.0, false, false)), "0%");

        let g = Setting::Gamma;
        assert_eq!(g.format(0.5), "1.00");
        assert_eq!(g.format(g.parse("1.2").expect("gamma")), "1.20");
        assert_eq!(g.format(g.parse("1,2").expect("gamma")), "1.20");
        assert_eq!(g.format(g.stepped(0.5, true, false)), "1.05");
        assert_eq!(g.parse("3"), None);

        let t = Setting::Temperature;
        assert_eq!(t.format(t.parse("5000K").expect("kelvin")), "5000 K");
        assert_eq!(
            t.format(t.stepped(t.position_of(6500.0), false, false)),
            "6000 K"
        );
        // Every step on the way is a round value, in both directions.
        for setting in Setting::ALL {
            let mut at = 0.0;
            for _ in 0..200 {
                let next = setting.stepped(at, true, false);
                assert!(next > at || next == 1.0, "{setting:?} stuck at {at}");
                at = next;
            }
            assert_eq!(at, 1.0, "{setting:?}");
        }
    }

    #[test]
    fn adjustments_survive_a_restart() {
        let dir = launch_core::test_support::TempDir::new("displays");
        let mut m = sample();
        m.set(1, Setting::Temperature, 0.2);
        m.set_method(2, Method::Overlay);
        m.save(dir.path()).expect("save");
        let loaded = load(dir.path()).displays;
        assert_eq!(loaded.len(), 2, "untouched displays aren't written");
        assert_eq!(loaded["side"], m.list[1].saved);
        assert!(loaded["side"].adjusts() && !loaded["dock"].adjusts());

        m.reset(1);
        m.save(dir.path()).expect("save");
        assert!(!load(dir.path()).displays.contains_key("side"));

        // A damaged or hand-edited file can't black out a screen.
        let file = r#"{"displays":{"side":{"brightness":-4,"shade":7,"kelvin":1}}}"#;
        std::fs::write(dir.path().join(FILE), file).expect("write");
        let soft = load(dir.path()).displays["side"].soft();
        assert_eq!(soft.tone.brightness, MIN_BRIGHTNESS);
        assert!(soft.shade <= 1.0 - MIN_BRIGHTNESS);
        std::fs::write(dir.path().join(FILE), "nonsense").expect("write");
        assert_eq!(load(dir.path()), SavedFile::default());
    }

    #[test]
    fn showing_every_setting_is_remembered() {
        let dir = launch_core::test_support::TempDir::new("displays");
        let mut m = sample();
        for show_all in [true, false] {
            m.show_all = show_all;
            m.save(dir.path()).expect("save");
            assert_eq!(load(dir.path()).show_all, show_all);
        }
        // Files from before the choice existed start with brightness only.
        std::fs::write(dir.path().join(FILE), r#"{"displays":{}}"#).expect("write");
        assert!(!load(dir.path()).show_all);
    }
}
