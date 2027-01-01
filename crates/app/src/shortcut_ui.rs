use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;

use rune::{
    AppHandle, El, Mods, PhysicalInput, PhysicalKeyCode, Shortcut, ShortcutError, ShortcutId,
    TextStyle, Tx, col, el, modifier_keycaps, row, spacer, text,
};

use crate::Launcher;
use crate::theme::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppShortcutSlot {
    Launcher,
    Clipboard,
    Snippets,
    Caffeinate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecorderStep {
    Pass,
    Consumed,
    Propose(Option<Shortcut>),
}

/// Interactive physical-key shortcut recorder model (idle vs recording vs error refusal).
#[derive(Clone, Debug, Default)]
pub struct ShortcutRecorderModel {
    pub shortcut: Option<Shortcut>,
    pub recording: bool,
    pub held: Mods,
    finishing: Option<PhysicalKeyCode>,
    pub error: Option<String>,
    pub refused: Option<Shortcut>,
    pub unregistered: bool,
}

impl ShortcutRecorderModel {
    pub fn new(shortcut: Option<Shortcut>) -> Self {
        Self {
            shortcut,
            ..Self::default()
        }
    }

    pub fn from_accel(raw: &str) -> Self {
        let trimmed = raw.trim();
        let parsed = if trimmed.is_empty() {
            None
        } else {
            trimmed.parse::<Shortcut>().ok()
        };
        Self::new(parsed)
    }

    pub fn canonical(&self) -> String {
        self.shortcut
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    pub fn begin(&mut self) {
        self.recording = true;
        self.held = Mods::default();
        self.finishing = None;
        self.error = None;
        self.refused = None;
    }

    pub fn cancel(&mut self) {
        self.recording = false;
        self.held = Mods::default();
        self.error = None;
        self.refused = None;
    }

    pub fn keycaps(&self) -> Vec<String> {
        if let Some(refused) = &self.refused {
            refused.keycaps()
        } else if self.recording {
            modifier_keycaps(self.held)
        } else {
            self.shortcut
                .as_ref()
                .map(Shortcut::keycaps)
                .unwrap_or_default()
        }
    }

    pub fn handle_physical(&mut self, event: &PhysicalInput) -> RecorderStep {
        match *event {
            PhysicalInput::FocusLost => {
                let was_active = self.recording || self.finishing.is_some();
                self.cancel();
                self.finishing = None;
                if was_active {
                    RecorderStep::Consumed
                } else {
                    RecorderStep::Pass
                }
            }
            PhysicalInput::Modifiers(mods) => {
                self.update_held(mods);
                if self.recording {
                    RecorderStep::Consumed
                } else {
                    RecorderStep::Pass
                }
            }
            PhysicalInput::Key {
                key,
                mods,
                pressed,
                repeat,
                ..
            } => {
                self.update_held(mods);
                if self.finishing == Some(key) {
                    if !pressed {
                        self.finishing = None;
                    }
                    return RecorderStep::Consumed;
                }
                if !self.recording {
                    return RecorderStep::Pass;
                }
                if !pressed || repeat || is_modifier_key(key) {
                    return RecorderStep::Consumed;
                }

                self.finishing = Some(key);
                if key == PhysicalKeyCode::Escape {
                    self.cancel();
                    return RecorderStep::Consumed;
                }
                if key == PhysicalKeyCode::Backspace {
                    if self.shortcut.is_none() && !self.unregistered {
                        self.cancel();
                        return RecorderStep::Consumed;
                    }
                    return RecorderStep::Propose(None);
                }

                let Ok(shortcut) = Shortcut::from_physical_key(key, mods) else {
                    self.error = Some("That key cannot be part of a shortcut.".to_owned());
                    self.refused = None;
                    return RecorderStep::Consumed;
                };

                if let Err(err) = shortcut.require_modifier() {
                    self.error = Some(friendly_shortcut_error(&err, Some(&shortcut)));
                    self.refused = Some(shortcut);
                    return RecorderStep::Consumed;
                }

                RecorderStep::Propose(Some(shortcut))
            }
        }
    }

    pub fn finish(&mut self, next: Option<Shortcut>, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.shortcut = next;
                self.unregistered = false;
                self.recording = false;
                self.held = Mods::default();
                self.error = None;
                self.refused = None;
            }
            Err(message) => {
                self.error = Some(message);
                self.refused = next;
            }
        }
    }

    fn update_held(&mut self, mods: Mods) {
        let prev = self.held;
        let new_mod = (mods.ctrl && !prev.ctrl)
            || (mods.alt && !prev.alt)
            || (mods.shift && !prev.shift)
            || (mods.cmd && !prev.cmd)
            || (mods.logo && !prev.logo);
        if new_mod {
            self.error = None;
            self.refused = None;
        }
        self.held = mods;
    }
}

fn is_modifier_key(key: PhysicalKeyCode) -> bool {
    use PhysicalKeyCode::*;
    matches!(
        key,
        ShiftLeft
            | ShiftRight
            | ControlLeft
            | ControlRight
            | AltLeft
            | AltRight
            | SuperLeft
            | SuperRight
            | Fn
            | FnLock
    )
}

/// Binds `next` in Hyprland as well: Wayland gives apps no hotkeys of their own there (the
/// portal's never fire). A no-op elsewhere.
#[allow(unused_variables)]
fn sync_hyprland<S: 'static>(
    owner: &str,
    label: &str,
    handle: &AppHandle<S>,
    next: Option<&Shortcut>,
    run: impl Fn(&mut S, &mut Tx) + Send + Sync + 'static,
) {
    #[cfg(target_os = "linux")]
    match next {
        Some(shortcut) => {
            let handle = handle.clone();
            let run = std::sync::Arc::new(run);
            crate::hyprland::hotkeys::bind(
                owner,
                shortcut,
                label,
                std::sync::Arc::new(move || {
                    let run = std::sync::Arc::clone(&run);
                    handle.update(move |s, tx| run(s, tx));
                }),
            );
        }
        None => crate::hyprland::hotkeys::unbind(owner),
    }
}

/// Refuses keys the user's Hyprland config already binds: Launch would never get them.
#[allow(unused_variables)]
fn check_hyprland(next: Option<&Shortcut>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if let Some(shortcut) = next
        && let Some(owner) = crate::hyprland::hotkeys::conflict(shortcut)
    {
        return Err(format!(
            "{} is already bound in Hyprland ({owner}).",
            join_keycaps(&shortcut.keycaps())
        ));
    }
    Ok(())
}

/// Errors from Rune's own registration that don't matter: in tests, and on Hyprland, which binds
/// the keys itself (`sync_hyprland`) with or without a desktop portal.
fn tolerated(err: &ShortcutError) -> bool {
    #[cfg(target_os = "linux")]
    if crate::hyprland::hotkeys::active() {
        return true;
    }
    matches!(err, ShortcutError::NotRunning) && (cfg!(test) || rune::is_headless())
}

type ShortcutAccessFn<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut ShortcutRecorderModel>;
type ShortcutChangeFn<S> = Rc<dyn Fn(&mut S, Option<&Shortcut>, &mut Tx) -> Result<(), String>>;

/// Smallest recorder width; also the width every Settings recorder starts from.
pub const RECORDER_MIN_WIDTH: f32 = 140.0;

/// A shortcut recorder at a fixed `width` (at least [`RECORDER_MIN_WIDTH`]), for forms whose
/// fields share one column width.
pub fn render_shortcut_recorder<S: 'static>(
    key: impl Into<String>,
    a11y_label: impl Into<String>,
    state: &ShortcutRecorderModel,
    width: f32,
    p: &Palette,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ShortcutRecorderModel + 'static,
    on_change: impl Fn(&mut S, Option<&Shortcut>, &mut Tx) -> Result<(), String> + 'static,
) -> El {
    recorder_impl(
        key.into(),
        a11y_label.into(),
        state,
        Some(width.max(RECORDER_MIN_WIDTH)),
        p,
        access,
        on_change,
    )
}

/// A shortcut recorder sized to its keycaps plus padding, never narrower than
/// [`RECORDER_MIN_WIDTH`]. Settings rows use this so short chords don't leave an empty box.
pub fn render_shortcut_recorder_hug<S: 'static>(
    key: impl Into<String>,
    a11y_label: impl Into<String>,
    state: &ShortcutRecorderModel,
    p: &Palette,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ShortcutRecorderModel + 'static,
    on_change: impl Fn(&mut S, Option<&Shortcut>, &mut Tx) -> Result<(), String> + 'static,
) -> El {
    recorder_impl(
        key.into(),
        a11y_label.into(),
        state,
        None,
        p,
        access,
        on_change,
    )
}

fn recorder_impl<S: 'static>(
    key: String,
    a11y_label: String,
    state: &ShortcutRecorderModel,
    fixed_width: Option<f32>,
    p: &Palette,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ShortcutRecorderModel + 'static,
    on_change: impl Fn(&mut S, Option<&Shortcut>, &mut Tx) -> Result<(), String> + 'static,
) -> El {
    let keycap_font = TextStyle::new(11.0, 500.0);
    let placeholder_font = TextStyle::new(12.0, 400.0);
    let rec_font = TextStyle::new(10.0, 600.0);
    let err_font = TextStyle::new(11.0, 400.0);

    let access_rc: ShortcutAccessFn<S> = Rc::new(access);
    let change_rc: ShortcutChangeFn<S> = Rc::new(on_change);

    let keycaps = state.keycaps();
    let display = if !keycaps.is_empty() {
        keycaps.join(" ")
    } else if state.recording {
        "Press shortcut…".to_owned()
    } else {
        "Record shortcut".to_owned()
    };

    let border_color = if state.error.is_some() {
        p.danger
    } else if state.recording {
        p.accent
    } else {
        p.border
    };
    let fill_color = if state.recording { p.hover } else { p.bg };

    let access_press = Rc::clone(&access_rc);
    let access_input = Rc::clone(&access_rc);
    let change_input = Rc::clone(&change_rc);

    let mut btn = row()
        .key(key.clone())
        .role("button")
        .label(format!("{a11y_label}: {display}"))
        .focusable(true)
        .min_w(RECORDER_MIN_WIDTH)
        // Settings rows use 28pt controls; fixed-width form recorders keep their 30pt field.
        .h(if fixed_width.is_some() { 30.0 } else { 28.0 })
        .px(if fixed_width.is_some() { 8.0 } else { 6.0 })
        .gap(4.0)
        .radius(7.0)
        .fill(fill_color)
        .hover(p.hover)
        .border(if state.recording { 1.5 } else { 1.0 }, border_color)
        .on_press(move |s: &mut S| {
            let model = access_press(s);
            if model.recording {
                model.cancel();
            } else {
                model.begin();
            }
        })
        .on_physical_input(move |s: &mut S, event, tx| {
            let step = access_input(s).handle_physical(event);
            match step {
                RecorderStep::Pass => false,
                RecorderStep::Consumed => true,
                RecorderStep::Propose(next) => {
                    let result = change_input(s, next.as_ref(), tx);
                    access_input(s).finish(next, result);
                    true
                }
            }
        });
    btn = match fixed_width {
        Some(w) => btn.w(w).center_y(),
        // Hugging recorders centre their keycaps so the minimum width never reads as a gap.
        None => btn.center(),
    };

    if keycaps.is_empty() {
        btn = btn.child(
            text(display)
                .font(placeholder_font)
                .color(if state.recording {
                    p.accent
                } else {
                    p.text_faint
                }),
        );
    } else {
        for cap in &keycaps {
            btn = btn.child(
                el().min_w(20.0)
                    .h(20.0)
                    .px(5.0)
                    .radius(5.0)
                    .fill(p.badge_bg)
                    .center()
                    .child(
                        text(cap.clone())
                            .font(keycap_font)
                            .color(if state.recording { p.accent } else { p.text }),
                    ),
            );
        }
    }

    if state.recording {
        if fixed_width.is_some() {
            btn = btn.child(spacer());
        }
        btn = btn.child(text("REC").font(rec_font).color(p.accent).ml(4.0));
    }

    let mut container = col()
        .key(format!("{key}-wrap"))
        .min_w(RECORDER_MIN_WIDTH)
        .gap(4.0)
        .child(btn);
    if let Some(w) = fixed_width {
        container = container.w(w);
    } else {
        container = container.items_end();
    }
    if let Some(err) = &state.error {
        let mut err_text = text(err.clone()).font(err_font).color(p.danger).wrap();
        err_text = match fixed_width {
            Some(_) => err_text.w_full(),
            None => err_text.max_w(220.0),
        };
        container = container.child(err_text);
    }
    container
}

#[derive(Default)]
pub struct ShortcutRegistry {
    app_ids: HashMap<AppShortcutSlot, (Shortcut, ShortcutId)>,
    snippet_ids: HashMap<String, (Shortcut, ShortcutId)>,
    command_ids: HashMap<String, (Shortcut, ShortcutId)>,
}

fn rebind_map_entry<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, (Shortcut, ShortcutId)>,
    handle: &AppHandle<Launcher>,
    key: K,
    next: Option<&Shortcut>,
    register: impl FnOnce(Shortcut) -> Result<ShortcutId, ShortcutError>,
) -> Result<(), String> {
    if let Some(shortcut) = next
        && map.get(&key).is_some_and(|(bound, _)| bound == shortcut)
    {
        return Ok(());
    }
    check_hyprland(next)?;

    let new_binding = if let Some(shortcut) = next {
        match register(shortcut.clone()) {
            Ok(id) => Some((shortcut.clone(), id)),
            Err(err) if tolerated(&err) => None,
            Err(err) => return Err(format_register_error(handle, &err, Some(shortcut))),
        }
    } else {
        None
    };

    if let Some((old_sc, old_id)) = map.remove(&key)
        && let Err(err) = handle.unregister_shortcut(old_id)
    {
        if let Some((_, new_id)) = new_binding {
            let _ = handle.unregister_shortcut(new_id);
        }
        if !tolerated(&err) {
            map.insert(key, (old_sc, old_id));
            return Err(format_register_error(handle, &err, next));
        }
    }

    if let Some(binding) = new_binding {
        map.insert(key, binding);
    }
    Ok(())
}

/// Rebinds a mutex-held `(Shortcut, ShortcutId)` slot without holding the mutex across Rune IPC.
pub(crate) fn rebind_shortcut_slot<S: 'static>(
    name: &str,
    handle: &AppHandle<S>,
    slot: &Mutex<Option<(Shortcut, ShortcutId)>>,
    next: Option<&Shortcut>,
    handler: impl Fn(&mut S, &mut Tx) + Clone + Send + Sync + 'static,
    unregister_err_msg: &str,
) -> Result<(), String> {
    if let Some(sc) = next {
        let already_bound = slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|(bound, _)| bound == sc);
        if already_bound {
            return Ok(());
        }
    }
    check_hyprland(next)?;
    let new_binding = match next {
        Some(sc) => match handle.register_shortcut(sc.clone(), handler.clone()) {
            Ok(id) => Some((sc.clone(), id)),
            Err(err) if tolerated(&err) => None,
            Err(err) => return Err(format_register_error(handle, &err, Some(sc))),
        },
        None => None,
    };
    let old = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((old_sc, old_id)) = old
        && let Err(err) = handle.unregister_shortcut(old_id)
        && !tolerated(&err)
    {
        if let Some((_, new_id)) = new_binding {
            let _ = handle.unregister_shortcut(new_id);
        }
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((old_sc, old_id));
        return Err(unregister_err_msg.to_owned());
    }
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = new_binding;
    sync_hyprland(name, name, handle, next, handler);
    Ok(())
}

impl ShortcutRegistry {
    pub fn rebind_app_slot(
        &mut self,
        handle: &AppHandle<Launcher>,
        slot: AppShortcutSlot,
        next: Option<&Shortcut>,
    ) -> Result<(), String> {
        rebind_map_entry(&mut self.app_ids, handle, slot, next, |sc| match slot {
            // Stable portal id, so Wayland compositors bind `dev.launch.app:toggle` whatever the chord.
            AppShortcutSlot::Launcher => handle.register_shortcut_named(
                sc,
                "toggle",
                "Toggle Launch",
                crate::toggle_launcher,
            ),
            AppShortcutSlot::Clipboard => {
                handle.register_shortcut(sc, crate::open_clipboard_launcher)
            }
            AppShortcutSlot::Snippets => {
                handle.register_shortcut(sc, crate::open_snippets_launcher)
            }
            AppShortcutSlot::Caffeinate => {
                handle.register_shortcut(sc, crate::toggle_caffeinate_launcher)
            }
        })?;
        let (label, run): (_, fn(&mut Launcher, &mut Tx)) = match slot {
            AppShortcutSlot::Launcher => ("Launcher", crate::toggle_launcher),
            AppShortcutSlot::Clipboard => ("Clipboard history", crate::open_clipboard_launcher),
            AppShortcutSlot::Snippets => ("Snippets", crate::open_snippets_launcher),
            AppShortcutSlot::Caffeinate => ("Caffeinate", crate::toggle_caffeinate_launcher),
        };
        sync_hyprland(label, label, handle, next, run);
        Ok(())
    }

    pub fn rebind_snippet(
        &mut self,
        handle: &AppHandle<Launcher>,
        snippet_id: &str,
        next: Option<&Shortcut>,
    ) -> Result<(), String> {
        let target_id = snippet_id.to_owned();
        rebind_map_entry(
            &mut self.snippet_ids,
            handle,
            snippet_id.to_owned(),
            next,
            |sc| {
                handle.register_shortcut(sc, move |launcher, tx| {
                    launcher.trigger_snippet_by_shortcut(&target_id, tx);
                })
            },
        )?;
        let target_id = snippet_id.to_owned();
        sync_hyprland(
            &format!("snippet:{snippet_id}"),
            "Snippet",
            handle,
            next,
            move |launcher, tx| launcher.trigger_snippet_by_shortcut(&target_id, tx),
        );
        Ok(())
    }

    pub fn unregister_snippet(&mut self, handle: &AppHandle<Launcher>, snippet_id: &str) {
        sync_hyprland::<Launcher>(
            &format!("snippet:{snippet_id}"),
            "",
            handle,
            None,
            |_, _| {},
        );
        if let Some((_, old_id)) = self.snippet_ids.remove(snippet_id) {
            let _ = handle.unregister_shortcut(old_id);
        }
    }

    pub fn rebind_command(
        &mut self,
        handle: &AppHandle<Launcher>,
        command_id: &str,
        next: Option<&Shortcut>,
    ) -> Result<(), String> {
        let target_id = command_id.to_owned();
        rebind_map_entry(
            &mut self.command_ids,
            handle,
            command_id.to_owned(),
            next,
            |sc| {
                handle.register_shortcut(sc, move |launcher, tx| {
                    launcher.trigger_command_by_shortcut(&target_id, tx);
                })
            },
        )?;
        let target_id = command_id.to_owned();
        sync_hyprland(
            &format!("command:{command_id}"),
            command_id.rsplit(':').next().unwrap_or(command_id),
            handle,
            next,
            move |launcher, tx| launcher.trigger_command_by_shortcut(&target_id, tx),
        );
        Ok(())
    }

    pub fn unregister_command(&mut self, handle: &AppHandle<Launcher>, command_id: &str) {
        sync_hyprland::<Launcher>(
            &format!("command:{command_id}"),
            "",
            handle,
            None,
            |_, _| {},
        );
        if let Some((_, old_id)) = self.command_ids.remove(command_id) {
            let _ = handle.unregister_shortcut(old_id);
        }
    }
}

pub fn format_shortcut_hint(accel: &str) -> String {
    let trimmed = accel.trim();
    if trimmed.is_empty() {
        return "Unset".to_owned();
    }
    trimmed
        .parse::<Shortcut>()
        .map(|s| join_keycaps(&s.keycaps()))
        .unwrap_or_else(|_| trimmed.to_owned())
}

/// macOS glyphs read as one chord ("⌥Space"); word labels elsewhere need a separator
/// ("Ctrl+Space", not "CtrlSpace").
pub(crate) fn join_keycaps(caps: &[String]) -> String {
    caps.join(if cfg!(target_os = "macos") { "" } else { "+" })
}

/// Text that names keys by their Mac symbols, in this system's words: `⌘⇧C` stays on macOS and
/// reads `Ctrl+Shift+C` elsewhere (Launch's ⌘ shortcuts are Ctrl ones there).
pub(crate) fn key_text(text: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(target_os = "macos") {
        text.into()
    } else {
        key_words(text)
    }
}

fn key_words(text: &str) -> std::borrow::Cow<'_, str> {
    let modifier = |c| match c {
        '⌘' | '⌃' => Some("Ctrl"),
        '⌥' => Some("Alt"),
        '⇧' => Some("Shift"),
        _ => None,
    };
    if !text.contains(|c| c == '⌫' || modifier(c).is_some()) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(word) = modifier(c) {
            out.push_str(word);
            if chars.peek().is_some_and(|next| !next.is_whitespace()) {
                out.push('+');
            }
        } else if c == '⌫' {
            out.push_str("Del");
        } else {
            out.push(c);
        }
    }
    out.into()
}

/// The keycaps of a joined hint (`⌥⇧V`, `Alt+Shift+V`, `Ctrl++`).
pub(crate) fn split_hint(hint: &str) -> Vec<String> {
    if cfg!(target_os = "macos") {
        return hint
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(String::from)
            .collect();
    }
    let hint = key_words(hint);
    let (mods, plus_key) = match hint.strip_suffix("++") {
        Some(mods) => (mods, true),
        None => (hint.as_ref(), false),
    };
    mods.split('+')
        .map(str::trim)
        .filter(|cap| !cap.is_empty())
        .map(str::to_owned)
        .chain(plus_key.then(|| "+".to_owned()))
        .collect()
}

fn friendly_shortcut_error(error: &ShortcutError, shortcut: Option<&Shortcut>) -> String {
    let chord = shortcut
        .map(|s| join_keycaps(&s.keycaps()))
        .unwrap_or_else(|| "Shortcut".to_owned());
    match error {
        ShortcutError::InvalidAccelerator(_)
            if shortcut.is_some_and(|s| s.require_modifier().is_err()) =>
        {
            if cfg!(target_os = "macos") {
                "Add ⌘, ⌃, or ⌥ modifier.".to_owned()
            } else {
                format!(
                    "Add a Ctrl, Alt, or {} modifier.",
                    if cfg!(target_os = "windows") {
                        "Win"
                    } else {
                        "Super"
                    }
                )
            }
        }
        ShortcutError::Conflict => format!("{chord} is already in use."),
        ShortcutError::Unsupported => "Global shortcuts are unsupported here.".to_owned(),
        ShortcutError::PermissionDenied => format!("Permission denied for {chord}."),
        ShortcutError::NotRunning => "Shortcut service is starting up.".to_owned(),
        _ => format!("{chord} could not be registered."),
    }
}

pub(crate) fn format_register_error<S: 'static>(
    handle: &AppHandle<S>,
    error: &ShortcutError,
    shortcut: Option<&Shortcut>,
) -> String {
    if matches!(error, ShortcutError::Conflict)
        && let Some(sc) = shortcut
        && let Some(owner) = handle.shortcut_owner(sc)
    {
        return format!(
            "{} is used by {owner}.",
            crate::shortcut_ui::join_keycaps(&sc.keycaps())
        );
    }
    friendly_shortcut_error(error, shortcut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_symbols_become_words_off_the_mac() {
        assert_eq!(key_words("⌘"), "Ctrl");
        assert_eq!(key_words("⌘K"), "Ctrl+K");
        assert_eq!(
            key_words("Press ⌘⇧C, or ⌥↵."),
            "Press Ctrl+Shift+C, or Alt+↵."
        );
        assert_eq!(key_words("⌘⌫"), "Ctrl+Del");
        assert_eq!(key_words("Super+K"), "Super+K");
        if cfg!(not(target_os = "macos")) {
            assert_eq!(split_hint("Alt+Shift+Space"), ["Alt", "Shift", "Space"]);
            assert_eq!(split_hint("Ctrl++"), ["Ctrl", "+"]);
            assert_eq!(split_hint("⌥⇧V"), ["Alt", "Shift", "V"]);
        }
    }
}
