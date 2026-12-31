//! Dictionary: the full entry for a word from the macOS dictionary (Define Word, or ↵ on a
//! `define …` answer card). ↵ copies the first definition, ⌘⇧C the whole entry, ⌘C the word,
//! ⌘O opens it in Dictionary.app. Lookups run off the UI thread through `Latest`.

use rune::{
    El, Key, KeyEvent, Latest, ScrollSpec, TextEdit, TextStyle, Tx, Waker, col, el, row, text,
    text_input,
};

use launch_search::dictionary::{self, Entry, Part, Sense};

use crate::theme::Palette;
use crate::{
    Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_shift_char,
};

/// Tile colour slot for Define Word.
pub(crate) const DICTIONARY_TILE: usize = 2;

/// Launcher-side state for the Dictionary screen (lives in `Launcher::dict`).
/// A finished lookup: the term, its entry, and suggestions when there's no entry.
type LookupResult = (String, Option<Entry>, Vec<String>);

/// Looks `term` up; with no entry, finds close spellings that have one, and answers with the
/// entry of the only word it can be ("nextl" → "next").
fn look_up(term: String) -> LookupResult {
    let entry = dictionary::lookup(&term);
    let suggestions = if entry.is_none() {
        dictionary::suggestions(&term)
    } else {
        Vec::new()
    };
    let entry = entry.or_else(|| {
        dictionary::sure_correction(&term, &suggestions).and_then(|word| dictionary::lookup(&word))
    });
    (term, entry, suggestions)
}

#[derive(Default)]
pub(crate) struct DictionaryUi {
    pub(crate) query: TextEdit,
    /// The term the shown result is for, and the entry (`None`: the dictionary has none).
    pub(crate) result: Option<(String, Option<Entry>)>,
    /// With no entry: close spellings that have one ("receive" for "recieve").
    pub(crate) suggestions: Vec<String>,
    lookups: Latest<LookupResult>,
    /// Footer message after an action.
    pub(crate) flash: Option<String>,
}

impl DictionaryUi {
    pub(crate) fn reset(&mut self) {
        self.lookups.cancel();
        self.query = TextEdit::default();
        self.result = None;
        self.suggestions.clear();
        self.flash = None;
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.lookups.set_waker(waker);
    }

    pub(crate) fn term(&self) -> String {
        self.query.text.trim().to_owned()
    }

    /// The entry on screen, when it is for what's typed now.
    pub(crate) fn entry(&self) -> Option<&Entry> {
        match &self.result {
            Some((term, Some(entry))) if *term == self.term() => Some(entry),
            _ => None,
        }
    }

    /// Whether the dictionary answered "no entry" for what's typed now.
    fn not_found(&self) -> bool {
        matches!(&self.result, Some((term, None)) if *term == self.term())
    }
}

impl Launcher {
    /// Opens the Dictionary screen, looking up `term` when given.
    pub(crate) fn enter_dictionary_mode(&mut self, term: Option<&str>, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Dictionary;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.dict.reset();
        if let Some(term) = term {
            self.dict.query = TextEdit::new(term);
        }
        self.dict.query.focused = true;
        self.look_up_dictionary_query();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("dict-query", false);
        }
    }

    pub(crate) fn exit_dictionary_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.dict.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Looks up what's typed: in the background normally, inline in headless runs and tests.
    pub(crate) fn look_up_dictionary_query(&mut self) {
        self.dict.flash = None;
        let term = self.dict.term();
        if term.is_empty() {
            self.dict.lookups.cancel();
            self.dict.result = None;
            return;
        }
        if self.use_latest {
            self.dict.lookups.request(term, look_up);
        } else {
            let (term, entry, suggestions) = look_up(term);
            self.dict.result = Some((term, entry));
            self.dict.suggestions = suggestions;
        }
    }

    /// Poll hook: shows a finished lookup when it is still for what's typed.
    pub(crate) fn poll_dictionary(&mut self) -> bool {
        let Some((term, entry, suggestions)) = self.dict.lookups.take() else {
            return false;
        };
        if self.mode != LauncherMode::Dictionary || term != self.dict.term() {
            return false;
        }
        self.dict.result = Some((term, entry));
        self.dict.suggestions = suggestions;
        true
    }

    /// ↵ on a dictionary answer card: the full entry, or Dictionary.app when there is none.
    pub(crate) fn open_answer_definition(&mut self, tx: &mut Tx) {
        let Some(preview) = self.answer.as_ref().and_then(|c| c.definition.clone()) else {
            return;
        };
        if preview.definition.is_none() {
            if let Some(best) = preview.suggestions.first() {
                self.enter_dictionary_mode(Some(best), Some(tx));
                return;
            }
            if HAS_DICTIONARY_APP {
                open_in_dictionary_app(&preview.term);
            } else {
                tx.copy(preview.term.clone());
            }
            crate::reset_and_close_launching(self, tx);
            return;
        }
        self.enter_dictionary_mode(Some(&preview.term), Some(tx));
    }

    fn copy_dictionary(&mut self, what: CopyWhat, tx: &mut Tx) {
        let Some(entry) = self.dict.entry() else {
            return;
        };
        let (text, label) = match what {
            CopyWhat::Definition => (
                entry
                    .first_sense()
                    .map(|(_, s)| s.definition.clone())
                    .unwrap_or_default(),
                "Copied the definition".to_owned(),
            ),
            CopyWhat::Entry => (entry.to_plain_text(), "Copied the full entry".to_owned()),
            CopyWhat::Word => (
                entry.headword.clone(),
                format!("Copied “{}”", entry.headword),
            ),
        };
        if text.is_empty() {
            return;
        }
        tx.copy(text);
        self.dict.flash = Some(label);
    }

    fn open_dictionary_app(&mut self, tx: &mut Tx) {
        let term = self
            .dict
            .entry()
            .map_or_else(|| self.dict.term(), |e| e.headword.clone());
        if term.is_empty() {
            return;
        }
        open_in_dictionary_app(&term);
        crate::reset_and_close_launching(self, tx);
    }

    /// ↵: copy the first definition; with no entry, search Dictionary.app.
    pub(crate) fn primary_dictionary_action(&mut self, tx: &mut Tx) {
        if self.dict.entry().is_some() {
            self.copy_dictionary(CopyWhat::Definition, tx);
        } else if self.dict.not_found() {
            if let Some(best) = self.dict.suggestions.first().cloned() {
                self.look_up_suggestion(&best, tx);
            } else if HAS_DICTIONARY_APP {
                self.open_dictionary_app(tx);
            } else {
                let term = self.dict.term();
                if !term.is_empty() {
                    self.dict.flash = Some(format!("Copied “{term}”"));
                    tx.copy(term);
                }
            }
        }
    }
}

impl Launcher {
    /// Puts a suggested spelling in the field and looks it up.
    fn look_up_suggestion(&mut self, word: &str, tx: &mut Tx) {
        self.dict.query = TextEdit::new(word);
        self.dict.query.focused = true;
        self.look_up_dictionary_query();
        tx.focus_when_shown("dict-query", false);
    }
}

#[derive(Clone, Copy)]
enum CopyWhat {
    Definition,
    Entry,
    Word,
}

/// Opens `term` in Dictionary.app through its `dict://` URL (`NSWorkspace`, no child
/// process). Recorded instead in tests and headless runs.
/// macOS has Dictionary.app to fall back to; Linux reads StarDict files and has none.
pub(crate) const HAS_DICTIONARY_APP: bool = cfg!(target_os = "macos");

/// Where definitions come from, for the footer.
pub(crate) const DICTIONARY_SOURCE: &str = if HAS_DICTIONARY_APP {
    "macOS Dictionary"
} else {
    "StarDict"
};

/// The primary action's label when a term has no entry.
pub(crate) const MISSING_ENTRY_ACTION: &str = if HAS_DICTIONARY_APP {
    "Open in Dictionary"
} else {
    "Copy Word"
};

pub(crate) fn open_in_dictionary_app(term: &str) {
    if cfg!(test) || rune::is_headless() {
        OPENED.with(|o| o.borrow_mut().push(term.to_owned()));
        return;
    }
    platform::open(&dict_url(term));
}

thread_local! {
    static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Terms opened in Dictionary.app during a test.
#[cfg(test)]
pub(crate) fn take_opened() -> Vec<String> {
    OPENED.with(|o| std::mem::take(&mut *o.borrow_mut()))
}

/// `dict://` plus the percent-encoded term.
fn dict_url(term: &str) -> String {
    let mut url = String::from("dict://");
    for b in term.trim().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    pub(super) fn open(url: &str) {
        autoreleasepool(|_| {
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
                let _ = NSWorkspace::sharedWorkspace().openURL(&url);
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn open(_url: &str) {}
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// Action panel entries for `LauncherMode::Dictionary`.
pub(crate) fn dictionary_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let entry = s.dict.entry();
    if entry.is_some() {
        actions.push(PanelActionItem {
            id: PanelActionId::DictCopyDefinition,
            group: 0,
            label: "Copy Definition".to_owned(),
            keycaps: &["↵"],
            destructive: false,
        });
        actions.push(PanelActionItem {
            id: PanelActionId::DictCopyEntry,
            group: 0,
            label: "Copy Full Entry".to_owned(),
            keycaps: &["⌘", "⇧", "C"],
            destructive: false,
        });
        actions.push(PanelActionItem {
            id: PanelActionId::DictCopyWord,
            group: 0,
            label: "Copy Word".to_owned(),
            keycaps: &["⌘", "C"],
            destructive: false,
        });
    }
    if HAS_DICTIONARY_APP && !s.dict.term().is_empty() {
        actions.push(PanelActionItem {
            id: PanelActionId::DictOpenApp,
            group: 1,
            label: "Open in Dictionary".to_owned(),
            keycaps: if entry.is_some() {
                &["⌘", "O"]
            } else {
                &["↵"]
            },
            destructive: false,
        });
    }
    let title = entry.map_or_else(|| "Dictionary".to_owned(), |e| e.headword.clone());
    (title, actions)
}

/// Runs a Dictionary ⌘K panel action.
pub(crate) fn execute_dictionary_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::DictOpenApp => return s.open_dictionary_app(tx),
        PanelActionId::DictCopyDefinition => s.copy_dictionary(CopyWhat::Definition, tx),
        PanelActionId::DictCopyEntry => s.copy_dictionary(CopyWhat::Entry, tx),
        PanelActionId::DictCopyWord => s.copy_dictionary(CopyWhat::Word, tx),
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_dictionary_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'o') {
        s.open_dictionary_app(tx);
        return true;
    }
    let no_selection = s.dict.query.anchor == s.dict.query.focus;
    if is_cmd_shift_char(ev, 'c') {
        s.copy_dictionary(CopyWhat::Entry, tx);
        return true;
    }
    // ⌘C copies the word unless text is selected in the field.
    if is_cmd_char(ev, 'c') && no_selection {
        s.copy_dictionary(CopyWhat::Word, tx);
        return true;
    }
    if ev.key == Key::Escape {
        if s.dict.query.text.is_empty() {
            s.exit_dictionary_mode(Some(tx));
        } else {
            s.dict.reset();
            s.dict.query.focused = true;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

fn sense_view(number: Option<usize>, sense: &Sense, scale: f32, p: &Palette) -> El {
    let mut body = col().grow(1.0).min_w(0.0).gap(3.0);
    let mut definition = String::new();
    if !sense.labels.is_empty() {
        definition.push_str(&sense.labels);
        definition.push(' ');
    }
    definition.push_str(&sense.definition);
    body = body.child(
        text(definition)
            .font(TextStyle::new(14.0 * scale, 400.0).lh(20.0 * scale))
            .color(p.text)
            .wrap()
            .selectable(true),
    );
    if !sense.examples.is_empty() {
        body = body.child(
            text(sense.examples.join("  ·  "))
                .font(
                    TextStyle::new(13.0 * scale, 400.0)
                        .lh(18.0 * scale)
                        .italic(),
                )
                .color(p.text_muted)
                .wrap()
                .selectable(true),
        );
    }
    for sub in &sense.subsenses {
        body = body.child(
            row()
                .w_full()
                .gap(8.0)
                .pt(2.0)
                .child(
                    text("•")
                        .font(TextStyle::new(13.0 * scale, 400.0).lh(20.0 * scale))
                        .color(p.text_faint),
                )
                .child(sense_view(None, sub, scale, p)),
        );
    }
    let gutter = text(number.map_or_else(String::new, |n| n.to_string()))
        .font(TextStyle::new(13.0 * scale, 600.0).lh(20.0 * scale))
        .color(p.accent)
        .w(18.0 * scale);
    if number.is_some() {
        row().w_full().gap(6.0).child(gutter).child(body)
    } else {
        body
    }
}

fn part_view(part: &Part, scale: f32, p: &Palette) -> El {
    let mut col_ = col().w_full().gap(10.0);
    if !part.name.is_empty() || !part.note.is_empty() {
        let mut head = row().gap(8.0).center_y();
        if !part.name.is_empty() {
            head = head.child(
                text(part.name.clone())
                    .font(TextStyle::new(14.0 * scale, 600.0).italic())
                    .color(p.accent),
            );
        }
        if !part.note.is_empty() {
            head = head.child(
                text(part.note.clone())
                    .font(TextStyle::new(12.5 * scale, 400.0))
                    .color(p.text_faint)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
        }
        col_ = col_.child(head);
    }
    let numbered = part.senses.len() > 1;
    for (i, sense) in part.senses.iter().enumerate() {
        col_ = col_.child(sense_view(numbered.then_some(i + 1), sense, scale, p));
    }
    col_
}

fn entry_view(entry: &Entry, scale: f32, p: &Palette) -> El {
    let mut title = row().gap(10.0).items_end().child(
        text(entry.headword.clone())
            .font(TextStyle::new(26.0 * scale, 650.0).lh(32.0 * scale))
            .color(p.text)
            .selectable(true),
    );
    if let Some(n) = entry.homograph {
        title = title.child(
            text(n.to_string())
                .font(TextStyle::new(13.0 * scale, 500.0))
                .color(p.text_faint)
                .pb(16.0 * scale),
        );
    }
    let mut sub = Vec::new();
    if let Some(pron) = &entry.pronunciation {
        sub.push(format!("/{pron}/"));
    }
    if let Some(note) = &entry.note {
        sub.push(note.clone());
    }
    if !sub.is_empty() {
        title = title.child(
            text(sub.join("   "))
                .font(TextStyle::new(14.0 * scale, 400.0).lh(32.0 * scale))
                .color(p.text_muted)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }

    let mut page = col()
        .w_full()
        .px(22.0)
        .pt(16.0)
        .pb(20.0)
        .gap(18.0)
        .child(title);
    for part in &entry.parts {
        page = page.child(part_view(part, scale, p));
    }
    for note in &entry.notes {
        page = page.child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    text(note.kind.title().to_uppercase())
                        .font(TextStyle::new(11.0 * scale, 600.0))
                        .color(p.text_faint),
                )
                .child(
                    text(note.text.clone())
                        .font(TextStyle::new(13.5 * scale, 400.0).lh(19.0 * scale))
                        .color(p.text_muted)
                        .wrap()
                        .selectable(true),
                ),
        );
    }
    page
}

fn centered_message(key: &'static str, title: String, hint: &str, scale: f32, p: &Palette) -> El {
    el().key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .px(32.0)
        .child(
            col()
                .items_center()
                .gap(6.0)
                .child(
                    text(title)
                        .font(TextStyle::new(15.0 * scale, 600.0))
                        .color(p.text),
                )
                .child(
                    text(hint.to_owned())
                        .font(TextStyle::new(13.0 * scale, 400.0).lh(18.0 * scale))
                        .color(p.text_muted)
                        .wrap(),
                ),
        )
}

/// No entry, but close spellings that have one: each is a button; ↵ takes the first.
fn suggestions_view(term: &str, suggestions: &[String], scale: f32, p: &Palette) -> El {
    let mut words = row().gap(8.0).center_y();
    for (i, word) in suggestions.iter().enumerate() {
        let picked = word.clone();
        let mut pill = row()
            .key(format!("dict-suggestion-{i}"))
            .role("button")
            .label(format!("Look up {word}"))
            .px(14.0)
            .py(7.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .border(1.0, p.border)
            .fill(if i == 0 { p.hover } else { p.surface })
            .hover(p.row_hover(i == 0))
            .on_press_tx(move |s: &mut Launcher, tx| s.look_up_suggestion(&picked, tx))
            .child(
                text(word.clone())
                    .font(TextStyle::new(14.0 * scale, 500.0))
                    .color(p.text),
            );
        if i == 0 {
            pill = pill.child(
                text("↵")
                    .font(TextStyle::new(12.0 * scale, 500.0))
                    .color(p.text_muted),
            );
        }
        words = words.child(pill);
    }
    el().key("dict-suggestions")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .px(32.0)
        .child(
            col()
                .items_center()
                .gap(12.0)
                .child(
                    text(format!("No entry for “{term}”"))
                        .font(TextStyle::new(15.0 * scale, 600.0))
                        .color(p.text),
                )
                .child(
                    text("Did you mean")
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_muted),
                )
                .child(words),
        )
}

/// Renders the `LauncherMode::Dictionary` screen.
pub(crate) fn render_dictionary_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();

    let query = text_input(
        &s.dict.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("dict-query")
    .label("Look up a word")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Look up a word…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.dict.query)
    .on_input_change(|s: &mut Launcher, _| s.look_up_dictionary_query())
    .on_input_key(handle_dictionary_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_dictionary_action(tx));

    let header = row()
        .key("dict-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "dict-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_dictionary_mode(Some(tx)),
        ))
        .child(query);

    let term = s.dict.term();
    let body = if let Some(entry) = s.dict.entry() {
        col()
            .key("dict-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(entry_view(entry, scale, p))
    } else if !HAS_DICTIONARY_APP
        && s.use_latest
        && (term.is_empty() || s.dict.not_found())
        && !launch_search::stardict::any_installed()
    {
        centered_message(
            "dict-none-installed",
            "No dictionary installed".to_owned(),
            if cfg!(target_os = "windows") {
                "Put a StarDict dictionary (.ifo, .idx and .dict files) in \
                 %APPDATA%\\Launch\\stardict\\dic. It works right away, no restart needed."
            } else {
                "On Arch, install stardict-wordnet from the AUR (English). Or put any StarDict \
                 dictionary (.ifo, .idx and .dict files) in ~/.local/share/stardict/dic. It works \
                 right away, no restart needed."
            },
            scale,
            p,
        )
    } else if term.is_empty() {
        centered_message(
            "dict-empty",
            "Look up a word".to_owned(),
            if HAS_DICTIONARY_APP {
                "Meanings, examples, usage notes and origins from the macOS dictionary."
            } else {
                "Look up words from installed offline StarDict dictionaries."
            },
            scale,
            p,
        )
    } else if s.dict.not_found() && !s.dict.suggestions.is_empty() {
        suggestions_view(&term, &s.dict.suggestions, scale, p)
    } else if s.dict.not_found() {
        centered_message(
            "dict-missing",
            format!("No entry for “{term}”"),
            if HAS_DICTIONARY_APP {
                "↵ searches Dictionary.app. If every word is missing, open Dictionary.app once so \
                 macOS downloads its dictionaries."
            } else if cfg!(target_os = "windows") {
                "↵ copies the word. Launch reads StarDict dictionaries from \
                 %USERPROFILE%\\.stardict\\dic and %APPDATA%\\Launch\\stardict\\dic."
            } else {
                "↵ copies the word. Launch reads StarDict dictionaries from \
                 ~/.local/share/stardict/dic and /usr/share/stardict/dic."
            },
            scale,
            p,
        )
    } else {
        // Still looking it up: keep the screen calm rather than flashing a message.
        el().key("dict-pending").w_full().grow(1.0).min_h(0.0)
    };

    let context = s
        .dict
        .flash
        .clone()
        .unwrap_or_else(|| match s.dict.entry() {
            Some(entry) => {
                // Suggestions next to an entry: it is a corrected spelling's.
                if !s.dict.suggestions.is_empty() {
                    return format!("Showing “{}” for “{term}”", entry.headword);
                }
                let n = entry.sense_count();
                format!(
                    "{n} sense{} · {DICTIONARY_SOURCE}",
                    if n == 1 { "" } else { "s" }
                )
            }
            None => DICTIONARY_SOURCE.to_owned(),
        });
    let primary_label = if s.dict.entry().is_some() {
        "Copy Definition"
    } else if s.dict.not_found() && !s.dict.suggestions.is_empty() {
        "Look Up Suggestion"
    } else {
        MISSING_ENTRY_ACTION
    };
    let footer = crate::render_action_bar(
        context,
        primary_label,
        |s, tx| s.primary_dictionary_action(tx),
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
        .child(body)
        .child(footer)
}

// ----- headless scenes and tests -------------------------------------------------------------

/// A fixed entry for headless scenes and tests: the real dictionary is never read there.
pub(crate) fn sample_lookup(term: &str) -> Option<String> {
    match term.trim().to_lowercase().as_str() {
        "ephemeral" => Some(
            "ephemeral | ɪˈfɛm(ə)r(ə)l | adjective lasting for a very short time: fashions are \
             ephemeral: new ones regularly drive out the old | works of more than ephemeral \
             interest. • (chiefly of plants) having a very short life cycle: chickweed is an \
             ephemeral weed, producing several generations in one season. noun an ephemeral \
             plant: ephemerals avoid the periods of drought as seeds. DERIVATIVES ephemerality \
             | ɪfɛm(ə)ˈralɪti | noun ephemerally adverb ephemeralness noun ORIGIN late 16th \
             century: from Greek ephēmeros ‘lasting only a day’ (see ephemera) + -al."
                .to_owned(),
        ),
        "run" | "ran" => Some(
            "run | rʌn | verb (runs, running; past ran | ran |; past participle run) 1 [no \
             object] move at a speed faster than a walk, never having both or all the feet on \
             the ground at the same time: the dog ran across the road | she ran the last few \
             yards, breathing heavily. • run as a sport or for exercise: I run every morning. \
             • (of an athlete or a racehorse) compete in a race: she ran in the 200 metres. 2 \
             pass or cause to pass quickly in a particular direction: the rumour ran through \
             the pack of photographers. 3 (with reference to a liquid) flow or cause to flow: \
             she ran cold water into a basin. noun 1 an act or spell of running: I usually go \
             for a run in the morning. 2 a journey accomplished or route taken by a vehicle, \
             aircraft, or boat: the London–Liverpool run. PHRASES on the run trying to avoid \
             being captured: a criminal on the run from the FBI. ORIGIN Old English rinnan, \
             irnan (verb), of Germanic origin."
                .to_owned(),
        ),
        _ => None,
    }
}

/// A small word list for headless scenes: the real word lists are never read there.
pub(crate) fn sample_words() -> Vec<String> {
    ["ephemeral", "ephemera", "epimeral", "run", "ran"]
        .map(str::to_owned)
        .to_vec()
}

/// Headless scene: a misspelt word ("ephemral") with its suggestion.
pub(crate) fn load_dictionary_typo_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    dictionary::set_lookup(Some(sample_lookup));
    dictionary::set_words(Some(sample_words));
    s.enter_dictionary_mode(Some("ephemral"), None);
}

/// Headless scene: the full entry for "ephemeral".
pub(crate) fn load_dictionary_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    dictionary::set_lookup(Some(sample_lookup));
    s.enter_dictionary_mode(Some("ephemeral"), None);
}
