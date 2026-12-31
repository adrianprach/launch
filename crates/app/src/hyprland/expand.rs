//! Snippet keywords on Hyprland. Wayland never shows an app what is typed in another one, but
//! Hyprland's Lua config can watch key presses, so the matching runs inside the compositor:
//! Launch gives it the list of keywords and it answers with "keyword number 3 was typed in
//! window X" on the event socket. What the user types never leaves Hyprland: it keeps the
//! current word (64 characters at most) and drops it at each space, Return or window change.
//!
//! Off until the user turns it on (`hyprland_key_watch`), like macOS' Input Monitoring.
//! Launch then deletes the keyword and pastes the snippet, unless the session is locked or a
//! menu or lock screen has taken the keyboard.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use launch_core::SnippetExpandTrigger;
use launch_snippets::{ExpansionStatus, Snippet, TemplateContext, render_template};
use xkbcommon::xkb;

use super::devices::Layouts;
use super::{lua_long_string, socket};

/// The event name in `custom>>launch-snippet,<generation>,<index>,<typed>,<window>`.
pub const EVENT: &str = "launch-snippet";

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Whether the user turned key watching on.
pub fn set_allowed(on: bool) {
    ALLOWED.store(on, Ordering::Release);
}

pub fn allowed() -> bool {
    ALLOWED.load(Ordering::Acquire)
}

type OnExpand = Arc<dyn Fn(&str) + Send + Sync>;

/// What is installed in Hyprland right now, to answer its matches and to put it back after a
/// config reload.
struct Installed {
    generation: u32,
    /// `(snippet id, content)` by the index Hyprland sends.
    snippets: Vec<(String, String)>,
    keywords: Vec<String>,
    trigger: SnippetExpandTrigger,
    restore: bool,
    on_expand: OnExpand,
}

static INSTALLED: Mutex<Option<Installed>> = Mutex::new(None);
static GENERATION: AtomicU32 = AtomicU32::new(0);

fn installed() -> std::sync::MutexGuard<'static, Option<Installed>> {
    INSTALLED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The Linux counterpart of `launch_snippets::KeywordExpander`.
#[derive(Default)]
pub struct KeywordExpander {
    status: ExpansionStatus,
}

impl KeywordExpander {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn status(&self) -> ExpansionStatus {
        self.status
    }

    /// Launch's own windows are skipped inside Hyprland, so there is nothing to pause.
    pub fn set_suppressed(&self, _suppressed: bool) {}

    pub fn is_running(&self) -> bool {
        self.status == ExpansionStatus::Active
    }

    pub fn sync(
        &mut self,
        snippets: &[Snippet],
        enabled: bool,
        trigger: SnippetExpandTrigger,
        restore: bool,
        on_expand: OnExpand,
    ) {
        let with_keyword: Vec<&Snippet> = snippets
            .iter()
            .filter(|s| !s.keyword.trim().is_empty())
            .collect();
        self.status = if !enabled {
            ExpansionStatus::Paused
        } else if with_keyword.is_empty() {
            ExpansionStatus::IdleNoKeywords
        } else if socket().is_none() || !allowed() {
            ExpansionStatus::NeedsInputMonitoring
        } else {
            ExpansionStatus::Active
        };
        if self.status != ExpansionStatus::Active {
            self.stop();
            return;
        }
        let keywords: Vec<String> = with_keyword
            .iter()
            .map(|s| s.keyword.trim().to_lowercase())
            .collect();
        let contents = with_keyword
            .iter()
            .map(|s| (s.id.clone(), s.content.clone()))
            .collect();
        {
            let mut slot = installed();
            // Same keywords (a use count changed, say): Hyprland already has the right list.
            if let Some(now) = slot
                .as_mut()
                .filter(|i| i.keywords == keywords && i.trigger == trigger)
            {
                now.snippets = contents;
                now.restore = restore;
                now.on_expand = on_expand;
                return;
            }
            *slot = Some(Installed {
                generation: GENERATION.fetch_add(1, Ordering::AcqRel) + 1,
                snippets: contents,
                keywords,
                trigger,
                restore,
                on_expand,
            });
        }
        resync();
    }

    pub fn stop(&mut self) {
        if installed().take().is_some() {
            let _ = super::eval(REMOVE);
        }
    }
}

/// Installs the watcher again: after a config reload or a keyboard layout change.
pub fn resync() {
    let _ = std::thread::Builder::new()
        .name("launch-hypr-snippets".to_owned())
        .spawn(|| {
            // Held while installing, so an older list never lands after a newer one.
            let slot = installed();
            let Some(now) = slot.as_ref() else {
                return;
            };
            let layouts = super::devices::layouts().unwrap_or_default();
            let Some(keys) = key_table(&layouts) else {
                eprintln!("launch: snippets: the keyboard layout couldn't be read");
                return;
            };
            let script = watch_script(now.generation, &now.keywords, now.trigger, &keys);
            if let Err(err) = super::eval(&script) {
                eprintln!("launch: snippets: {err}");
            }
        });
}

/// Takes the watcher out of Hyprland (on quit).
pub fn remove() {
    if installed().is_some() {
        let _ = super::eval(REMOVE);
    }
}

const REMOVE: &str = "for _, s in ipairs(__launch_keys or {}) do pcall(function() s:remove() end) end \
                      __launch_keys = nil";

/// What a key does for the matcher.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyKind {
    /// The lower-case characters it types plain, with Shift, with AltGr and with both.
    Text([Option<char>; 4]),
    Shift,
    AltGr,
    /// Ctrl, Alt, Super: a shortcut, not typing.
    Shortcut,
    Backspace,
    Delimiter,
    /// Locks and the like: neither typing nor a break in the word.
    Ignore,
}

/// Every key of the active layout that matters, by xkb keycode. Keys left out (arrows, Escape,
/// F-keys) end the word.
fn key_table(layouts: &Layouts) -> Option<BTreeMap<u32, KeyKind>> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let clean = |s: &str| s.replace('\0', "");
    let codes: Vec<&str> = layouts.layouts.iter().map(|l| l.0.as_str()).collect();
    let variants: Vec<&str> = layouts.layouts.iter().map(|l| l.1.as_str()).collect();
    let keymap = xkb::Keymap::new_from_names(
        &context,
        &clean(&layouts.rules),
        &clean(&layouts.model),
        &clean(&codes.join(",")),
        &clean(&variants.join(",")),
        (!layouts.options.is_empty()).then(|| clean(&layouts.options)),
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    let group = u32::try_from(layouts.active.unwrap_or(0)).unwrap_or(0);
    let mut out = BTreeMap::new();
    keymap.key_for_each(|map, code| {
        let sym = |level| {
            map.key_get_syms_by_level(code, group, level)
                .first()
                .copied()
        };
        if let Some(kind) = sym(0).and_then(|first| key_kind(first, &sym)) {
            out.insert(code.raw(), kind);
        }
    });
    Some(out)
}

fn key_kind(first: xkb::Keysym, sym: &dyn Fn(u32) -> Option<xkb::Keysym>) -> Option<KeyKind> {
    use xkb::Keysym as K;
    Some(match first {
        K::Shift_L | K::Shift_R => KeyKind::Shift,
        K::ISO_Level3_Shift | K::Mode_switch => KeyKind::AltGr,
        K::Control_L
        | K::Control_R
        | K::Alt_L
        | K::Alt_R
        | K::Meta_L
        | K::Meta_R
        | K::Super_L
        | K::Super_R
        | K::Hyper_L
        | K::Hyper_R => KeyKind::Shortcut,
        K::Caps_Lock | K::Num_Lock | K::Scroll_Lock => KeyKind::Ignore,
        K::BackSpace => KeyKind::Backspace,
        K::space | K::Tab | K::Return | K::KP_Enter => KeyKind::Delimiter,
        _ => {
            let typed = |level| {
                sym(level)
                    .and_then(|s| char::from_u32(xkb::keysym_to_utf32(s)))
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .map(|c| c.to_lowercase().next().unwrap_or(c))
            };
            // The keypad types digits on its second level (Num Lock).
            let plain = typed(0).or_else(|| typed(1))?;
            KeyKind::Text([Some(plain), typed(1), typed(2), typed(3)])
        }
    })
}

/// The Lua that watches keys and sends [`EVENT`] when a keyword was typed. Mirrors
/// `launch_snippets::matcher`: the word before a delimiter, or as soon as it is typed; a
/// keyword that starts with a symbol also matches right after an opening bracket or quote.
fn watch_script(
    generation: u32,
    keywords: &[String],
    trigger: SnippetExpandTrigger,
    keys: &BTreeMap<u32, KeyKind>,
) -> String {
    let words: Vec<String> = keywords
        .iter()
        .enumerate()
        .map(|(i, k)| format!("[{}]={}", lua_quote(k), i + 1))
        .collect();
    let table: Vec<String> = keys
        .iter()
        .map(|(code, kind)| {
            let value = match kind {
                KeyKind::Text(levels) => {
                    let levels: Vec<String> = levels
                        .iter()
                        .map(|c| {
                            c.map_or_else(|| "false".to_owned(), |c| lua_quote(&c.to_string()))
                        })
                        .collect();
                    format!("{{{}}}", levels.join(","))
                }
                KeyKind::Shift => "\"S\"".to_owned(),
                KeyKind::AltGr => "\"G\"".to_owned(),
                KeyKind::Shortcut => "\"M\"".to_owned(),
                KeyKind::Backspace => "\"B\"".to_owned(),
                KeyKind::Delimiter => "\"D\"".to_owned(),
                KeyKind::Ignore => "\"I\"".to_owned(),
            };
            format!("[{code}]={value}")
        })
        .collect();
    format!(
        "{REMOVE} __launch_keys = {{}} \
         local words, keys = {{{words}}}, {{{table}}} \
         local as_typed, buf, held = {as_typed}, {{}}, {{}} \
         local function down(kind) for _, k in pairs(held) do if k == kind then return true end end return false end \
         local function find() \
           local w = table.concat(buf) \
           if words[w] then return words[w] end \
           local s = w:gsub(\"^[%(%[{{<\\\"']+\", \"\") \
           if s ~= w and s:find(\"^[;!:/@#$\\\\]\") then return words[s] end \
         end \
         local function hit(typed) \
           local n = find() buf = {{}} \
           if not n then return end \
           local w = hl.get_active_window() \
           if not w or w.class == \"{app}\" then return end \
           for _, l in ipairs(hl.get_layers()) do if l.mapped and l.keyboard_interactivity == 1 then return end end \
           hl.dispatch(hl.dsp.event(\"{EVENT},{generation},\" .. n .. \",\" .. typed .. \",\" .. w.address)) \
         end \
         local function key(code, _, state) \
           local k = keys[code] \
           if type(k) == \"string\" and k ~= \"B\" and k ~= \"D\" then \
             if state == 1 then held[code] = k else held[code] = nil end return end \
           if state ~= 1 then return end \
           if k == nil or down(\"M\") then buf = {{}} return end \
           if k == \"B\" then buf[#buf] = nil return end \
           if k == \"D\" then if as_typed then buf = {{}} else hit(1) end return end \
           local level = (down(\"S\") and 2 or 1) + (down(\"G\") and 2 or 0) \
           local c = k[level] \
           if not c then buf = {{}} return end \
           buf[#buf + 1] = c \
           if #buf > 64 then table.remove(buf, 1) end \
           if as_typed and find() then hit(0) end \
         end \
         table.insert(__launch_keys, hl.on(\"input.keyboard.key\", function(...) pcall(key, ...) end)) \
         table.insert(__launch_keys, hl.on(\"window.active\", function() buf = {{}} end))",
        words = words.join(","),
        table = table.join(","),
        as_typed = trigger == SnippetExpandTrigger::AsTyped,
        app = crate::LINUX_APP_ID,
    )
}

/// `s` as a one-line Lua string: anything but plain ASCII as decimal byte escapes.
fn lua_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b" !#$%&'()*+,-./:;<=>?@[]^_`{|}~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\{b:03}"));
        }
    }
    out.push('"');
    out
}

/// A match Hyprland reported.
#[derive(Debug, PartialEq, Eq)]
struct Match {
    generation: u32,
    index: usize,
    /// Characters typed after the keyword (the delimiter).
    after: usize,
    window: String,
}

fn parse_match(data: &str) -> Option<Match> {
    let mut parts = data.split(',').map(str::trim);
    Some(Match {
        generation: parts.next()?.parse().ok()?,
        index: parts.next()?.parse::<usize>().ok()?.checked_sub(1)?,
        after: parts.next()?.parse().ok()?,
        window: super::hex_address(parts.next()?)?,
    })
}

/// Answers a match: deletes the keyword and pastes the rendered snippet in its place.
pub fn matched(data: &str) {
    let Some(hit) = parse_match(data) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("launch-snippet-expand".to_owned())
        .spawn(move || {
            let (id, content, typed, restore, on_expand) = {
                let slot = installed();
                let Some(now) = slot.as_ref().filter(|i| i.generation == hit.generation) else {
                    return;
                };
                let (Some((id, content)), Some(keyword)) =
                    (now.snippets.get(hit.index), now.keywords.get(hit.index))
                else {
                    return;
                };
                (
                    id.clone(),
                    content.clone(),
                    keyword.chars().count() + hit.after,
                    now.restore,
                    Arc::clone(&now.on_expand),
                )
            };
            if super::session_locked() {
                return;
            }
            let class = super::clients()
                .into_iter()
                .find(|c| c.address == hit.window)
                .map(|c| c.class)
                .unwrap_or_default();
            let clipboard = launch_snippets::uses_placeholder(&content, "clipboard")
                .then(launch_clipboard::read_text)
                .flatten();
            let rendered = render_template(
                &content,
                &TemplateContext {
                    now: &jiff::ZonedDateTime::now(),
                    clipboard: clipboard.as_deref(),
                    arguments: &HashMap::new(),
                },
            );
            on_expand(&id);
            if let Err(err) = super::insert_text(&hit.window, &class, &rendered, typed, restore) {
                eprintln!("launch: snippets: {err}");
            }
        });
}

/// How long a pasted snippet stays on the clipboard before the old contents come back: the app
/// reads it when it handles the paste shortcut.
pub(super) const RESTORE_AFTER: Duration = Duration::from_millis(500);

/// The Lua that presses `key` `times` times in `window`.
pub(super) fn press_script(window: &str, mods: &str, key: &str, times: usize) -> String {
    format!(
        "for _ = 1, {times} do hl.dispatch(hl.dsp.send_shortcut({{ mods = \"{mods}\", key = \"{key}\", window = {} }})) end",
        lua_long_string(&format!("address:{window}"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(code: &str, variant: &str) -> Layouts {
        Layouts {
            layouts: vec![(code.to_owned(), variant.to_owned())],
            active: Some(0),
            ..Layouts::default()
        }
    }

    #[test]
    fn keys_type_what_the_layout_says() {
        // Needs the system's xkb data, which a bare build container may lack.
        let Some(us) = key_table(&layout("us", "")) else {
            return;
        };
        assert_eq!(us[&38], KeyKind::Text([Some('a'), Some('a'), None, None]));
        assert_eq!(us[&47], KeyKind::Text([Some(';'), Some(':'), None, None]));
        assert_eq!(us[&50], KeyKind::Shift);
        assert_eq!(us[&37], KeyKind::Shortcut);
        assert_eq!(us[&22], KeyKind::Backspace);
        assert_eq!(us[&65], KeyKind::Delimiter);
        assert!(!us.contains_key(&9), "Escape ends the word");

        let de = key_table(&layout("de", "")).unwrap();
        assert_eq!(de[&108], KeyKind::AltGr);
        let KeyKind::Text(q) = &de[&24] else {
            panic!("q types text");
        };
        assert_eq!((q[0], q[2]), (Some('q'), Some('@')));
    }

    #[test]
    fn lua_strings_are_escaped() {
        assert_eq!(lua_quote(";date"), "\";date\"");
        assert_eq!(lua_quote("a\"\\\n"), "\"a\\034\\092\\010\"");
        assert_eq!(lua_quote("é"), "\"\\195\\169\"");
    }

    #[test]
    fn matches_parse_and_reject_junk() {
        assert_eq!(
            parse_match("4,2,1,0x55d0"),
            Some(Match {
                generation: 4,
                index: 1,
                after: 1,
                window: "0x55d0".to_owned(),
            })
        );
        assert_eq!(parse_match("4,0,1,0x55d0"), None);
        assert_eq!(parse_match("4,2,1,]] evil"), None);
        assert_eq!(parse_match("nope"), None);
    }
}
