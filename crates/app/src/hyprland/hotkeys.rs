//! Launch's hotkeys in the running Hyprland. Wayland has no global hotkeys for apps, and the
//! portal's never fire on Hyprland, so Launch adds each hotkey set in Settings as a key binding
//! (`eval hl.bind(…)`) that sends a `launch-hotkey` event on the event socket Launch already
//! listens to. Nothing is written to the user's config: the bindings live until the config is
//! reloaded (Launch then adds them again) or Launch quits. Keys the user's config already binds
//! are left alone.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rune::Shortcut;

use super::binds::{self, Bind};
use super::{lua_long_string, socket};

/// The event name in `custom>>launch-hotkey,<id>`.
pub const EVENT: &str = "launch-hotkey";

/// Starts the description of every binding Launch adds, so it can tell its own from the user's.
const PREFIX: &str = "Launch · ";

type Run = Arc<dyn Fn() + Send + Sync>;

struct Entry {
    id: u32,
    shortcut: Shortcut,
    label: String,
    run: Run,
}

#[derive(Default)]
struct Registry {
    entries: BTreeMap<String, Entry>,
    next_id: u32,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    entries: BTreeMap::new(),
    next_id: 0,
});
/// Set once the saved hotkeys are registered: from then on keys come from the user recording
/// them, who should hear that they are taken.
static STARTED: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(true);
static WORKER: OnceLock<Sender<()>> = OnceLock::new();

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

fn live() -> bool {
    !cfg!(test) && !rune::is_headless() && socket().is_some()
}

/// Whether Hyprland runs Launch's hotkeys, so the desktop portal isn't needed for them.
pub fn active() -> bool {
    live() && ENABLED.load(Ordering::Acquire)
}

pub fn started() {
    STARTED.store(true, Ordering::Release);
}

/// Turns the bindings on or off (Settings → General).
pub fn set_enabled(on: bool) {
    if ENABLED.swap(on, Ordering::AcqRel) != on {
        resync();
    }
}

/// Binds `shortcut` for `owner` (`app:Launcher`, `snippet:<id>` …), replacing its previous keys.
pub fn bind(owner: &str, shortcut: &Shortcut, label: &str, run: Run) {
    {
        let mut reg = registry();
        reg.next_id += 1;
        let id = reg.next_id;
        reg.entries.insert(
            owner.to_owned(),
            Entry {
                id,
                shortcut: shortcut.clone(),
                label: label.to_owned(),
                run,
            },
        );
    }
    resync();
}

pub fn unbind(owner: &str) {
    let removed = registry().entries.remove(owner).is_some();
    if removed {
        resync();
    }
}

/// Runs the hotkey whose event carried `id`.
pub fn fire(id: &str) {
    let run = id.trim().parse::<u32>().ok().and_then(|id| {
        registry()
            .entries
            .values()
            .find(|e| e.id == id)
            .map(|e| Arc::clone(&e.run))
    });
    if let Some(run) = run {
        run();
    }
}

/// Puts the bindings in Hyprland again, on a worker that merges bursts of changes (start-up
/// registers them one by one).
pub fn resync() {
    if !live() {
        return;
    }
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new()
            .name("launch-hypr-hotkeys".to_owned())
            .spawn(move || work(&rx));
        tx
    });
    let _ = worker.send(());
}

fn work(rx: &Receiver<()>) {
    while rx.recv().is_ok() {
        while rx.recv_timeout(Duration::from_millis(120)).is_ok() {}
        // Out of the way first, so what's left in `j/binds` is the user's.
        if let Err(err) = super::eval(REMOVE) {
            eprintln!("launch: hotkeys: {err}");
            continue;
        }
        if !ENABLED.load(Ordering::Acquire) {
            continue;
        }
        let script = add_script(&registry(), &binds::binds());
        if let Some(script) = script
            && let Err(err) = super::eval(&script)
        {
            eprintln!("launch: hotkeys: {err}");
        }
    }
}

const REMOVE: &str = "for _, b in ipairs(__launch_binds or {}) do pcall(function() b:remove() end) end \
                      __launch_binds = {}";

/// Takes Launch's bindings out of Hyprland (on quit).
pub fn remove_all() {
    if live() && WORKER.get().is_some() {
        let _ = super::eval(REMOVE);
    }
}

fn add_script(reg: &Registry, taken: &[Bind]) -> Option<String> {
    let mut out = String::new();
    for entry in reg.entries.values() {
        if owner_of(&entry.shortcut, taken).is_some() {
            continue;
        }
        out.push_str(&format!(
            "table.insert(__launch_binds, hl.bind({}, hl.dsp.event(\"{EVENT},{}\"), {{ description = {} }})) ",
            lua_long_string(&keys(&entry.shortcut)),
            entry.id,
            lua_long_string(&format!("{PREFIX}{}", entry.label)),
        ));
    }
    (!out.is_empty()).then_some(out)
}

/// The user's own binding on these keys, described, when there is one. Asks Hyprland.
pub fn conflict(shortcut: &Shortcut) -> Option<String> {
    if !active() || !STARTED.load(Ordering::Acquire) {
        return None;
    }
    owner_of(shortcut, &binds::binds())
}

fn owner_of(shortcut: &Shortcut, taken: &[Bind]) -> Option<String> {
    let (mods, key) = parts(shortcut);
    taken
        .iter()
        .filter(|b| b.submap.is_empty() && !b.description.starts_with(PREFIX))
        .find(|b| {
            b.key.eq_ignore_ascii_case(&key)
                && b.mods.len() == mods.len()
                && mods.iter().all(|m| b.mods.contains(m))
        })
        .map(Bind::title)
}

/// `ALT + SHIFT + V`, as `hl.bind` takes it.
fn keys(shortcut: &Shortcut) -> String {
    let (mods, key) = parts(shortcut);
    mods.into_iter()
        .chain(std::iter::once(key.as_str()))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Modifier names and the key's xkb name.
fn parts(shortcut: &Shortcut) -> (Vec<&'static str>, String) {
    let m = shortcut.modifiers();
    let mods = [
        (m.logo, "SUPER"),
        (m.ctrl, "CTRL"),
        (m.alt, "ALT"),
        (m.shift, "SHIFT"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    let text = shortcut.to_string();
    let name = text.rsplit('+').next().unwrap_or_default();
    let key = match name {
        "escape" => "Escape",
        "enter" => "Return",
        "tab" => "Tab",
        "space" => "SPACE",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Prior",
        "pagedown" => "Next",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "printscreen" => "Print",
        "quote" => "apostrophe",
        "backquote" => "grave",
        other => return (mods, plain_key(other)),
    };
    (mods, key.to_owned())
}

/// Letters and F-keys upper-case; punctuation keeps its xkb name (`comma`, `bracketleft`).
fn plain_key(name: &str) -> String {
    let f_key = name
        .strip_prefix('f')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if name.len() == 1 || f_key {
        name.to_uppercase()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc(s: &str) -> Shortcut {
        s.parse().expect(s)
    }

    #[test]
    fn keys_are_named_as_hyprland_expects() {
        assert_eq!(keys(&sc("alt+space")), "ALT + SPACE");
        assert_eq!(keys(&sc("ctrl+shift+v")), "CTRL + SHIFT + V");
        assert_eq!(keys(&sc("super+f5")), "SUPER + F5");
        assert_eq!(keys(&sc("super+comma")), "SUPER + comma");
        assert_eq!(keys(&sc("alt+pageup")), "ALT + Prior");
    }

    #[test]
    fn keys_the_user_already_binds_are_left_alone() {
        let mut reg = Registry::default();
        for (id, (owner, keys)) in [("app:Launcher", "alt+space"), ("notes", "alt+n")]
            .into_iter()
            .enumerate()
        {
            reg.entries.insert(
                owner.to_owned(),
                Entry {
                    id: id as u32,
                    shortcut: sc(keys),
                    label: owner.to_owned(),
                    run: Arc::new(|| {}),
                },
            );
        }
        let user = Bind {
            mods: vec!["ALT"],
            key: "space".to_owned(),
            description: "My menu".to_owned(),
            ..Bind::default()
        };
        assert_eq!(
            owner_of(&sc("alt+space"), std::slice::from_ref(&user)).as_deref(),
            Some("My menu")
        );
        assert_eq!(
            owner_of(&sc("alt+shift+space"), std::slice::from_ref(&user)),
            None
        );
        let script = add_script(&reg, &[user]).unwrap();
        assert!(!script.contains("SPACE"), "{script}");
        assert!(script.contains("hl.bind([[ALT + N]], hl.dsp.event(\"launch-hotkey,1\")"));

        let ours = Bind {
            mods: vec!["ALT"],
            key: "N".to_owned(),
            description: format!("{PREFIX}notes"),
            ..Bind::default()
        };
        assert_eq!(owner_of(&sc("alt+n"), &[ours]), None);
    }
}
