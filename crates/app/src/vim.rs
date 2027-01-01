//! Vim keys for a text field: modes, motions, operators and text objects over a [`TextEdit`].
//!
//! Insert mode leaves typing to the field itself, so lists, input methods and paste work as they
//! do without Vim keys. In the other modes every key comes here. Keys collect in a buffer that
//! is parsed again on each press until it is a whole command (`2d3w`), which also makes `.` a
//! replay of that buffer.

use std::ops::Range;

use launch_notes::{ListContinuation, continue_list};
use rune::{Key, KeyEvent, TextEdit};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::{is_cmd_char, is_cmd_shift_char, is_ctrl_char};

/// What one indent step adds.
const INDENT: &str = "  ";
/// Lines Ctrl+D and Ctrl+U move; Ctrl+F and Ctrl+B move twice that.
const HALF_PAGE: usize = 10;
/// Keeps a mistyped count from hanging the window.
const MAX_COUNT: usize = 9_999;

const CTRL_B: char = '\u{2}';
const CTRL_D: char = '\u{4}';
const CTRL_F: char = '\u{6}';
const CTRL_R: char = '\u{12}';
const CTRL_U: char = '\u{15}';

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

impl Mode {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
        }
    }
}

/// What the field's owner has to do after a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// The key isn't a Vim key here: handle it as usual.
    Ignored,
    Handled,
    /// Put this on the system clipboard.
    Copy(String),
    /// Read the system clipboard and hand it to [`Vim::paste`].
    Paste,
    /// `:w`
    Save,
    /// `:q`, `:wq`, `ZZ`
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    Lower,
    Upper,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Find {
    ch: char,
    back: bool,
    /// `t` / `T`: stop one short.
    till: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    Down(usize),
    Up(usize),
    Word {
        big: bool,
    },
    Back {
        big: bool,
    },
    End {
        big: bool,
    },
    EndBack {
        big: bool,
    },
    LineStart,
    FirstNonBlank,
    LineEnd,
    NextLine,
    PrevLine,
    /// `G`; without a count, the last line.
    LastLine,
    FirstLine,
    ParagraphNext,
    ParagraphPrev,
    Find(Find),
    FindAgain {
        reverse: bool,
    },
    Bracket,
    SearchAgain {
        reverse: bool,
    },
    SearchWord {
        back: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Object {
    /// `a` rather than `i`.
    around: bool,
    kind: ObjectKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectKind {
    Word { big: bool },
    Quote(char),
    Pair(char, char),
    Paragraph,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// `dd`, `cc`…
    Lines,
    Motion(Motion),
    Object(Object),
    Selection,
    /// The selection's whole lines.
    SelectionLines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InsertAt {
    Before,
    After,
    LineStart,
    LineEnd,
    NewBelow,
    NewAbove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Move(Motion),
    Operate(Op, Target),
    Insert(InsertAt),
    Put { before: bool },
    PutOver,
    Replace(char),
    ToggleCase,
    Join,
    Undo,
    Redo,
    Repeat,
    Visual(Mode),
    SwapEnds,
    Select(Object),
    Prompt(PromptKind),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Command {
    count: Option<usize>,
    action: Action,
}

/// Why the keys so far aren't a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    More,
    Bad,
}

/// How far a motion reaches when an operator uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Exclusive,
    Inclusive,
    Lines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptKind {
    Search { back: bool },
    Command,
}

#[derive(Clone, Debug)]
struct Prompt {
    kind: PromptKind,
    text: String,
}

#[derive(Clone, Debug)]
struct Search {
    text: String,
    back: bool,
    whole_word: bool,
}

#[derive(Clone, Debug, Default)]
struct Register {
    text: String,
    lines: bool,
}

/// The last change, for `.`.
#[derive(Clone, Debug)]
struct Change {
    command: Command,
    /// A change made on a selection repeats on as much text: its size and whether it was lines.
    extent: Option<(usize, bool)>,
    typed: String,
}

/// Where Insert mode started, to work out what was typed and undo it as one step.
#[derive(Clone, Debug)]
struct Session {
    before: String,
    at: usize,
    depth: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Vim {
    mode: Mode,
    keys: Vec<char>,
    cursor: usize,
    /// The fixed end of a selection.
    anchor: usize,
    /// The selection last put in the field; a different one there was made with the mouse.
    shown: (usize, usize),
    /// Column `j` and `k` try to keep.
    column: Option<usize>,
    register: Register,
    find: Option<Find>,
    search: Option<Search>,
    prompt: Option<Prompt>,
    message: Option<String>,
    change: Option<Change>,
    session: Option<Session>,
    replaying: bool,
    /// Undo depths before and after each Insert session that took more than one step.
    undo_spans: Vec<(usize, usize)>,
    redo_spans: Vec<(usize, usize)>,
}

impl Vim {
    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    /// Keys typed so far of an unfinished command.
    pub(crate) fn pending(&self) -> String {
        self.keys
            .iter()
            .filter(|c| !c.is_control())
            .collect::<String>()
    }

    /// The `/…` or `:…` line being typed, or what the last one had to say.
    pub(crate) fn status_line(&self) -> Option<String> {
        if let Some(prompt) = &self.prompt {
            let lead = match prompt.kind {
                PromptKind::Search { back: false } => '/',
                PromptKind::Search { back: true } => '?',
                PromptKind::Command => ':',
            };
            return Some(format!("{lead}{}", prompt.text));
        }
        self.message.clone()
    }

    pub(crate) fn prompting(&self) -> bool {
        self.prompt.is_some()
    }

    /// The character under the block cursor; `None` while inserting or on an empty line.
    pub(crate) fn block(&self, edit: &TextEdit) -> Option<Range<usize>> {
        let text = edit.text.as_str();
        let at = match self.mode {
            Mode::Insert => return None,
            Mode::Normal => on_char(text, edit.focus),
            Mode::Visual | Mode::VisualLine => on_char(text, self.cursor),
        };
        let end = next(text, at);
        (at < end && !text[at..].starts_with('\n')).then_some(at..end)
    }

    /// Starts over on other text: Insert mode on an empty note, Normal mode otherwise. What was
    /// yanked, searched for and last changed stays.
    pub(crate) fn reset(&mut self, edit: &mut TextEdit) {
        self.keys.clear();
        self.prompt = None;
        self.message = None;
        self.session = None;
        self.column = None;
        self.undo_spans.clear();
        self.redo_spans.clear();
        if edit.text.is_empty() {
            let depth = edit.history_len().0;
            self.begin_insert(edit, 0, depth);
        } else {
            self.mode = Mode::Normal;
            self.cursor = on_char(&edit.text, edit.focus);
            self.show(edit);
        }
    }

    pub(crate) fn key(&mut self, edit: &mut TextEdit, ev: &KeyEvent) -> Effect {
        if self.mode == Mode::Insert {
            if ev.key == Key::Escape {
                self.leave_insert(edit);
                return Effect::Handled;
            }
            return Effect::Ignored;
        }
        if self.prompt.is_some() {
            return self.prompt_key(edit, ev);
        }
        self.message = None;
        self.adopt_selection(edit);
        if ev.key == Key::Escape {
            self.keys.clear();
            self.mode = Mode::Normal;
            self.show(edit);
            return Effect::Handled;
        }
        // The desktop's own editing shortcuts keep working outside Insert mode.
        if is_cmd_char(ev, 'v') {
            self.keys.clear();
            return Effect::Paste;
        }
        if is_cmd_char(ev, 'z') {
            self.undo(edit);
            return Effect::Handled;
        }
        if is_cmd_shift_char(ev, 'z') || (cfg!(not(target_os = "macos")) && is_cmd_char(ev, 'y')) {
            self.redo(edit);
            return Effect::Handled;
        }
        let Some(typed) = typed_keys(ev) else {
            return Effect::Ignored;
        };
        let mut effect = Effect::Handled;
        for c in typed.chars() {
            if self.mode == Mode::Insert {
                // The rest of a burst that started with an insert command is text.
                let mut buf = [0; 4];
                edit.insert(c.encode_utf8(&mut buf));
                continue;
            }
            match self.command_key(edit, c) {
                Effect::Handled => {}
                other => effect = other,
            }
        }
        effect
    }

    /// Inserts system clipboard text at the cursor, or over the selection.
    pub(crate) fn paste(&mut self, edit: &mut TextEdit, text: &str) {
        if text.is_empty() || self.mode == Mode::Insert {
            return;
        }
        let kept = std::mem::replace(
            &mut self.register,
            Register {
                text: text.replace("\r\n", "\n"),
                lines: false,
            },
        );
        let action = if self.selecting() {
            Action::PutOver
        } else {
            Action::Put { before: false }
        };
        let replaying = std::mem::replace(&mut self.replaying, true);
        self.run(
            edit,
            Command {
                count: None,
                action,
            },
        );
        self.replaying = replaying;
        self.register = kept;
    }

    fn selecting(&self) -> bool {
        matches!(self.mode, Mode::Visual | Mode::VisualLine)
    }

    fn command_key(&mut self, edit: &mut TextEdit, c: char) -> Effect {
        self.keys.push(c);
        match parse(&self.keys, self.selecting()) {
            Err(Stop::More) => Effect::Handled,
            Err(Stop::Bad) => {
                self.keys.clear();
                Effect::Handled
            }
            Ok(command) => {
                self.keys.clear();
                self.run(edit, command)
            }
        }
    }

    /// Takes over a caret or selection the mouse (or Select All) put in the field.
    fn adopt_selection(&mut self, edit: &TextEdit) {
        let now = (edit.anchor, edit.focus);
        if now == self.shown {
            return;
        }
        let text = edit.text.as_str();
        if now.0 == now.1 {
            if self.selecting() {
                self.mode = Mode::Normal;
            }
            self.cursor = on_char(text, now.1);
        } else {
            self.mode = Mode::Visual;
            (self.anchor, self.cursor) = if now.0 < now.1 {
                (now.0, prev(text, now.1))
            } else {
                (prev(text, now.0), now.1)
            };
        }
        self.column = None;
        self.keys.clear();
    }

    /// Mirrors the cursor or selection into the field.
    fn show(&mut self, edit: &mut TextEdit) {
        let text = edit.text.as_str();
        let (cursor, anchor) = (self.cursor.min(text.len()), self.anchor.min(text.len()));
        let (a, f) = match self.mode {
            Mode::Insert => return,
            Mode::Normal => {
                self.cursor = on_char(text, cursor);
                (self.cursor, self.cursor)
            }
            Mode::Visual if anchor <= cursor => (anchor, next(text, cursor)),
            Mode::Visual => (next(text, anchor), cursor),
            Mode::VisualLine if anchor <= cursor => {
                (line_start(text, anchor), line_end(text, cursor))
            }
            Mode::VisualLine => (line_end(text, anchor), line_start(text, cursor)),
        };
        edit.set_selection(a, f);
        self.shown = (edit.anchor, edit.focus);
    }

    // ----- commands -------------------------------------------------------------------------

    fn run(&mut self, edit: &mut TextEdit, command: Command) -> Effect {
        let Command { count, action } = command;
        let times = count.unwrap_or(1);
        let depth = edit.history_len().0;
        let was = self.mode;
        let extent = self.selecting().then(|| {
            let range = self.selection(&edit.text, was == Mode::VisualLine);
            let held = &edit.text[range];
            if was == Mode::VisualLine {
                (held.split('\n').count(), true)
            } else {
                (held.graphemes(true).count(), false)
            }
        });
        if !matches!(
            action,
            Action::Move(Motion::Down(_) | Motion::Up(_) | Motion::LineEnd)
        ) {
            self.column = None;
        }
        let mut effect = Effect::Handled;
        let mut changes = false;
        match action {
            Action::Move(motion) => {
                if let Some((to, _)) = self.go(&edit.text, motion, count, None) {
                    self.cursor = on_char(&edit.text, to);
                }
            }
            Action::Operate(op, target) => {
                if let Some((range, lines)) = self.target(&edit.text, op, target, count) {
                    self.mode = Mode::Normal;
                    let steps = if extent.is_some() { times } else { 1 };
                    effect = self.operate(edit, op, range, lines, steps, depth);
                    changes = op != Op::Yank;
                }
            }
            Action::Insert(at) => {
                self.start_insert(edit, at, depth);
                changes = true;
            }
            Action::Put { before } => {
                if self.register.text.is_empty() {
                    return Effect::Paste;
                }
                self.put(edit, before, times);
                changes = true;
            }
            Action::PutOver => {
                if self.register.text.is_empty() {
                    return Effect::Paste;
                }
                self.put_over(edit, times);
                changes = true;
            }
            Action::Replace(ch) => changes = self.replace_chars(edit, ch, times),
            Action::ToggleCase => changes = self.toggle_chars(edit, times),
            Action::Join => {
                self.join(edit, count);
                changes = true;
            }
            Action::Undo => (0..times).for_each(|_| self.undo(edit)),
            Action::Redo => (0..times).for_each(|_| self.redo(edit)),
            Action::Repeat => self.repeat(edit, count),
            Action::Visual(mode) => {
                if self.mode == mode {
                    self.mode = Mode::Normal;
                } else {
                    if !self.selecting() {
                        self.anchor = self.cursor;
                    }
                    self.mode = mode;
                }
            }
            Action::SwapEnds => std::mem::swap(&mut self.anchor, &mut self.cursor),
            Action::Select(object) => {
                if let Some((range, lines)) = object_range(&edit.text, self.cursor, object)
                    && !range.is_empty()
                {
                    self.anchor = range.start;
                    self.cursor = prev(&edit.text, range.end);
                    if lines {
                        self.mode = Mode::VisualLine;
                        self.cursor = range.end;
                    }
                }
            }
            Action::Prompt(kind) => {
                self.prompt = Some(Prompt {
                    kind,
                    text: String::new(),
                });
            }
            Action::Close => effect = Effect::Close,
        }
        if changes && !self.replaying {
            self.change = Some(Change {
                command,
                extent,
                typed: String::new(),
            });
        }
        self.show(edit);
        effect
    }

    /// The text an operator works on, and whether it is whole lines.
    fn target(
        &mut self,
        text: &str,
        op: Op,
        target: Target,
        count: Option<usize>,
    ) -> Option<(Range<usize>, bool)> {
        let cur = self.cursor;
        match target {
            Target::Selection => {
                let lines = self.mode == Mode::VisualLine;
                Some((self.selection(text, lines), lines))
            }
            Target::SelectionLines => Some((self.selection(text, true), true)),
            Target::Lines => {
                let end = lines_down(text, cur, count.unwrap_or(1) - 1);
                Some((line_start(text, cur)..line_end(text, end), true))
            }
            Target::Object(object) => object_range(text, cur, object),
            Target::Motion(motion) => {
                let (to, reach) = self.go(text, motion, count, Some(op))?;
                let (a, b) = (cur.min(to), cur.max(to));
                match reach {
                    Reach::Lines => Some((line_start(text, a)..line_end(text, b), true)),
                    Reach::Inclusive => Some((a..next(text, b), false)),
                    Reach::Exclusive if a == b => None,
                    // `d}`: a charwise end in column 0 leaves that line's own break alone.
                    Reach::Exclusive
                        if b == line_start(text, b) && line_start(text, a) != b && b > 0 =>
                    {
                        let lines = a <= first_non_blank(text, a);
                        Some((a..b - 1, lines && op != Op::Change))
                    }
                    Reach::Exclusive => Some((a..b, false)),
                }
            }
        }
    }

    fn selection(&self, text: &str, lines: bool) -> Range<usize> {
        let a = self.anchor.min(self.cursor).min(text.len());
        let b = self.anchor.max(self.cursor).min(text.len());
        if lines {
            line_start(text, a)..line_end(text, b)
        } else {
            a..next(text, b)
        }
    }

    fn operate(
        &mut self,
        edit: &mut TextEdit,
        op: Op,
        range: Range<usize>,
        lines: bool,
        steps: usize,
        depth: usize,
    ) -> Effect {
        let held = edit.text[range.clone()].to_owned();
        match op {
            Op::Yank | Op::Delete | Op::Change => {
                let mut kept = held.clone();
                if lines {
                    kept.push('\n');
                }
                if !kept.is_empty() {
                    self.register = Register { text: kept, lines };
                }
            }
            _ => {}
        }
        match op {
            Op::Yank => {
                // `yy` and `yj` stay put; anything reaching back goes to where it starts.
                if !lines || line_start(&edit.text, self.cursor) != range.start {
                    self.cursor = range.start;
                }
                return Effect::Copy(self.register.text.clone());
            }
            Op::Delete if lines => {
                let len = edit.text.len();
                let cut = if range.end < len {
                    range.start..range.end + 1
                } else {
                    range.start.saturating_sub(1)..range.end
                };
                replace(edit, cut, "");
                let at = range.start.min(edit.text.len());
                self.cursor = first_non_blank(&edit.text, at);
            }
            Op::Delete => {
                self.cursor = range.start;
                replace(edit, range, "");
            }
            Op::Change => {
                let at = range.start;
                replace(edit, range, "");
                self.begin_insert(edit, at, depth);
            }
            Op::Indent | Op::Outdent => {
                let whole = line_start(&edit.text, range.start)..line_end(&edit.text, range.end);
                let shifted = edit.text[whole.clone()]
                    .split('\n')
                    .map(|line| shift_line(line, op == Op::Indent, steps))
                    .collect::<Vec<_>>()
                    .join("\n");
                let at = whole.start;
                replace(edit, whole, &shifted);
                self.cursor = first_non_blank(&edit.text, at);
            }
            Op::Lower | Op::Upper | Op::Toggle => {
                let recased = match op {
                    Op::Lower => held.to_lowercase(),
                    Op::Upper => held.to_uppercase(),
                    _ => toggle_case(&held),
                };
                self.cursor = range.start;
                replace(edit, range, &recased);
            }
        }
        Effect::Handled
    }

    fn start_insert(&mut self, edit: &mut TextEdit, at: InsertAt, depth: usize) {
        let text = edit.text.as_str();
        let (start, end) = (line_start(text, self.cursor), line_end(text, self.cursor));
        let at = match at {
            InsertAt::Before => self.cursor,
            InsertAt::After => next(text, self.cursor).min(end),
            InsertAt::LineStart => first_non_blank(text, self.cursor),
            InsertAt::LineEnd => end,
            InsertAt::NewBelow => {
                // As Return does: the next item of a list.
                let prefix = match continue_list(&text[start..end]) {
                    Some(ListContinuation::Continue(prefix)) => prefix,
                    _ => String::new(),
                };
                replace(edit, end..end, &format!("\n{prefix}"));
                end + 1 + prefix.len()
            }
            InsertAt::NewAbove => {
                replace(edit, start..start, "\n");
                start
            }
        };
        self.begin_insert(edit, at, depth);
    }

    fn begin_insert(&mut self, edit: &mut TextEdit, at: usize, depth: usize) {
        self.mode = Mode::Insert;
        self.cursor = at;
        edit.set_caret(at);
        edit.break_history_group();
        self.session = Some(Session {
            before: edit.text.clone(),
            at,
            depth,
        });
    }

    fn leave_insert(&mut self, edit: &mut TextEdit) {
        self.mode = Mode::Normal;
        self.keys.clear();
        edit.break_history_group();
        if let Some(session) = self.session.take()
            && !self.replaying
        {
            if let Some(change) = self.change.as_mut() {
                change.typed = typed_since(&session, &edit.text).to_owned();
            }
            let depth = edit.history_len().0;
            if depth > session.depth + 1 {
                self.undo_spans.push((session.depth, depth));
            } else if depth == session.depth && edit.text != session.before {
                // The history is full, so depths no longer say which step is which.
                self.undo_spans.clear();
            }
        }
        let caret = edit.focus.min(edit.text.len());
        self.cursor = if caret > line_start(&edit.text, caret) {
            prev(&edit.text, caret)
        } else {
            caret
        };
        self.show(edit);
    }

    fn put(&mut self, edit: &mut TextEdit, before: bool, times: usize) {
        let Register { text: held, lines } = self.register.clone();
        let text = edit.text.as_str();
        let (start, end) = (line_start(text, self.cursor), line_end(text, self.cursor));
        let held = repeat_text(&held, times);
        if lines {
            let at = if before {
                replace(edit, start..start, &held);
                start
            } else {
                let body = held.strip_suffix('\n').unwrap_or(&held);
                replace(edit, end..end, &format!("\n{body}"));
                end + 1
            };
            self.cursor = first_non_blank(&edit.text, at);
            return;
        }
        let at = if before {
            self.cursor
        } else {
            next(text, self.cursor).min(end)
        };
        replace(edit, at..at, &held);
        self.cursor = if held.contains('\n') {
            at
        } else {
            prev(&edit.text, at + held.len())
        };
    }

    fn put_over(&mut self, edit: &mut TextEdit, times: usize) {
        let over_lines = self.mode == Mode::VisualLine;
        let range = self.selection(&edit.text, over_lines);
        let Register { text: held, lines } = self.register.clone();
        let mut taken = edit.text[range.clone()].to_owned();
        if over_lines {
            taken.push('\n');
        }
        let held = repeat_text(&held, times);
        let body = held.strip_suffix('\n').filter(|_| lines).unwrap_or(&held);
        let new = match (over_lines, lines) {
            (false, true) => format!("\n{body}\n"),
            _ => body.to_owned(),
        };
        self.mode = Mode::Normal;
        let at = range.start;
        replace(edit, range, &new);
        self.cursor = if over_lines || new.contains('\n') {
            at + usize::from(new.starts_with('\n') && lines)
        } else {
            prev(&edit.text, at + new.len()).max(at)
        };
        self.register = Register {
            text: taken,
            lines: over_lines,
        };
    }

    fn replace_chars(&mut self, edit: &mut TextEdit, ch: char, times: usize) -> bool {
        let text = edit.text.as_str();
        if self.selecting() {
            let range = self.selection(text, self.mode == Mode::VisualLine);
            let new: String = text[range.clone()]
                .graphemes(true)
                .map(|g| if g == "\n" { '\n' } else { ch })
                .collect();
            self.mode = Mode::Normal;
            self.cursor = range.start;
            replace(edit, range, &new);
            return true;
        }
        let rest = &text[self.cursor..line_end(text, self.cursor)];
        let old: usize = rest.graphemes(true).take(times).map(str::len).sum();
        if rest.graphemes(true).take(times).count() < times {
            return false;
        }
        let at = self.cursor;
        let new = if ch == '\n' {
            "\n".to_owned()
        } else {
            ch.to_string().repeat(times)
        };
        replace(edit, at..at + old, &new);
        self.cursor = if ch == '\n' {
            at + 1
        } else {
            at + new.len() - ch.len_utf8()
        };
        true
    }

    fn toggle_chars(&mut self, edit: &mut TextEdit, times: usize) -> bool {
        let text = edit.text.as_str();
        let rest = &text[self.cursor..line_end(text, self.cursor)];
        let len: usize = rest.graphemes(true).take(times).map(str::len).sum();
        if len == 0 {
            return false;
        }
        let new = toggle_case(&rest[..len]);
        let at = self.cursor;
        replace(edit, at..at + len, &new);
        self.cursor = at + new.len();
        true
    }

    fn join(&mut self, edit: &mut TextEdit, count: Option<usize>) {
        let joins = if self.selecting() {
            let range = self.selection(&edit.text, true);
            self.cursor = range.start;
            edit.text[range].matches('\n').count().max(1)
        } else {
            count.unwrap_or(2).max(2) - 1
        };
        self.mode = Mode::Normal;
        edit.undo_group(|edit| {
            for _ in 0..joins {
                let text = edit.text.as_str();
                let end = line_end(text, self.cursor);
                if end == text.len() {
                    break;
                }
                let below = first_non_blank(text, end + 1);
                let glue = if below == line_end(text, below)
                    || text[below..].starts_with(')')
                    || end == line_start(text, end)
                    || text[..end].ends_with([' ', '\t'])
                {
                    ""
                } else {
                    " "
                };
                replace(edit, end..below, glue);
                self.cursor = end;
            }
        });
    }

    fn undo(&mut self, edit: &mut TextEdit) {
        let depth = edit.history_len().0;
        while self.undo_spans.last().is_some_and(|(_, end)| *end > depth) {
            self.undo_spans.pop();
        }
        let floor = match self.undo_spans.last() {
            Some(&(start, end)) if end == depth => {
                self.undo_spans.pop();
                self.redo_spans.push((start, end));
                start
            }
            _ => depth.saturating_sub(1),
        };
        self.travel(edit, |edit| {
            while edit.history_len().0 > floor {
                let left = edit.history_len().0;
                edit.undo();
                if edit.history_len().0 == left {
                    break;
                }
            }
        });
    }

    fn redo(&mut self, edit: &mut TextEdit) {
        let (depth, ahead) = edit.history_len();
        if ahead == 0 {
            self.redo_spans.clear();
            return;
        }
        let ceiling = match self.redo_spans.last() {
            Some(&(start, end)) if start == depth => {
                self.redo_spans.pop();
                self.undo_spans.push((start, end));
                end
            }
            _ => depth + 1,
        };
        self.travel(edit, |edit| {
            while edit.history_len().1 > 0 && edit.history_len().0 < ceiling {
                let left = edit.history_len().1;
                edit.redo();
                if edit.history_len().1 == left {
                    break;
                }
            }
        });
    }

    /// Runs an undo or redo and puts the cursor where the text changed.
    fn travel(&mut self, edit: &mut TextEdit, step: impl FnOnce(&mut TextEdit)) {
        let before = edit.text.clone();
        step(edit);
        self.mode = Mode::Normal;
        self.keys.clear();
        if edit.text != before {
            let same = before
                .bytes()
                .zip(edit.text.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            self.cursor = edit.text.floor_char_boundary(same);
        }
        self.show(edit);
    }

    fn repeat(&mut self, edit: &mut TextEdit, count: Option<usize>) {
        let Some(change) = self.change.clone() else {
            return;
        };
        let mut command = change.command;
        if count.is_some() {
            command.count = count;
        }
        if let Some((size, lines)) = change.extent {
            self.anchor = self.cursor;
            if lines {
                self.mode = Mode::VisualLine;
                self.cursor = lines_down(&edit.text, self.cursor, size - 1);
            } else {
                self.mode = Mode::Visual;
                for _ in 1..size {
                    self.cursor = next(&edit.text, self.cursor);
                }
            }
        }
        self.replaying = true;
        edit.undo_group(|edit| {
            self.run(edit, command);
            if self.mode == Mode::Insert {
                edit.insert(&change.typed);
                self.leave_insert(edit);
            }
        });
        self.replaying = false;
    }

    // ----- `/`, `?` and `:` -----------------------------------------------------------------

    fn prompt_key(&mut self, edit: &mut TextEdit, ev: &KeyEvent) -> Effect {
        let Some(prompt) = self.prompt.as_mut() else {
            return Effect::Ignored;
        };
        match &ev.key {
            Key::Escape => self.prompt = None,
            Key::Backspace => {
                if prompt.text.pop().is_none() {
                    self.prompt = None;
                }
            }
            Key::Text(t) if !ev.mods.cmd && !ev.mods.ctrl => {
                prompt.text.extend(t.chars().filter(|c| !c.is_control()));
            }
            Key::Enter => {
                let Prompt { kind, text } = prompt.clone();
                self.prompt = None;
                let effect = self.run_prompt(edit, kind, &text);
                self.show(edit);
                return effect;
            }
            _ if ev.mods.cmd => return Effect::Ignored,
            _ => {}
        }
        Effect::Handled
    }

    fn run_prompt(&mut self, edit: &TextEdit, kind: PromptKind, typed: &str) -> Effect {
        match kind {
            PromptKind::Search { back } => {
                if !typed.is_empty() {
                    self.search = Some(Search {
                        text: typed.to_owned(),
                        back,
                        whole_word: false,
                    });
                } else if let Some(search) = self.search.as_mut() {
                    search.back = back;
                }
                let again = Motion::SearchAgain { reverse: false };
                if let Some((to, _)) = self.go(&edit.text, again, None, None) {
                    self.cursor = to;
                }
                Effect::Handled
            }
            PromptKind::Command => match typed.trim() {
                "" => Effect::Handled,
                "w" | "write" => Effect::Save,
                "q" | "q!" | "quit" | "wq" | "x" => Effect::Close,
                "$" => {
                    self.cursor = first_non_blank(&edit.text, edit.text.len());
                    Effect::Handled
                }
                line => {
                    match line.parse::<usize>() {
                        Ok(n) => {
                            let at = nth_line(&edit.text, n);
                            self.cursor = first_non_blank(&edit.text, at);
                        }
                        Err(_) => self.message = Some(format!("Not a command: {line}")),
                    }
                    Effect::Handled
                }
            },
        }
    }

    // ----- motions --------------------------------------------------------------------------

    /// Where `motion` ends up from the cursor, or `None` when it can't move.
    fn go(
        &mut self,
        text: &str,
        motion: Motion,
        count: Option<usize>,
        op: Option<Op>,
    ) -> Option<(usize, Reach)> {
        use Reach::{Exclusive, Inclusive, Lines};
        let cur = self.cursor.min(text.len());
        let times = count.unwrap_or(1);
        let repeat = |step: &dyn Fn(usize) -> usize| {
            let mut at = cur;
            for _ in 0..times {
                let to = step(at);
                if to == at {
                    break;
                }
                at = to;
            }
            at
        };
        Some(match motion {
            Motion::Left => {
                let floor = line_start(text, cur);
                (repeat(&|at| prev(text, at).max(floor)), Exclusive)
            }
            Motion::Right => {
                let end = line_end(text, cur);
                (repeat(&|at| next(text, at).min(end)), Exclusive)
            }
            Motion::Down(by) | Motion::Up(by) => {
                let down = matches!(motion, Motion::Down(_));
                let col = self.column_at(text, cur);
                let lines = by.saturating_mul(times);
                let to = if down {
                    lines_down(text, cur, lines)
                } else {
                    lines_up(text, cur, lines)
                };
                if op.is_some() && line_start(text, to) == line_start(text, cur) {
                    return None;
                }
                (at_column(text, to, col), Lines)
            }
            Motion::Word { big } => {
                // `cw` on a word stops at its end, as `ce` does.
                if op == Some(Op::Change)
                    && text[cur..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_whitespace())
                {
                    let mut at = run_end(text, cur, big);
                    for _ in 1..times {
                        at = word_end(text, at, big);
                    }
                    return Some((at, Inclusive));
                }
                let mut to = repeat(&|at| next_word(text, at, big));
                // `dw` on a line's last word keeps the line break.
                let start = line_start(text, to);
                if op.is_some() && start > line_start(text, cur) && is_blank(&text[start..to]) {
                    to = (start - 1).max(cur);
                }
                (to, Exclusive)
            }
            Motion::Back { big } => (repeat(&|at| prev_word(text, at, big)), Exclusive),
            Motion::End { big } => (repeat(&|at| word_end(text, at, big)), Inclusive),
            Motion::EndBack { big } => (repeat(&|at| prev_word_end(text, at, big)), Inclusive),
            Motion::LineStart => (line_start(text, cur), Exclusive),
            Motion::FirstNonBlank => (first_non_blank(text, cur), Exclusive),
            Motion::LineEnd => {
                self.column = Some(usize::MAX);
                let end = line_end(text, lines_down(text, cur, times - 1));
                (end, Exclusive)
            }
            Motion::NextLine => (first_non_blank(text, lines_down(text, cur, times)), Lines),
            Motion::PrevLine => (first_non_blank(text, lines_up(text, cur, times)), Lines),
            Motion::LastLine => {
                let at = count.map_or(text.len(), |n| nth_line(text, n));
                (first_non_blank(text, at), Lines)
            }
            Motion::FirstLine => (first_non_blank(text, nth_line(text, times)), Lines),
            Motion::ParagraphNext => (repeat(&|at| next_blank_line(text, at)), Exclusive),
            Motion::ParagraphPrev => (repeat(&|at| prev_blank_line(text, at)), Exclusive),
            Motion::Find(find) => {
                self.find = Some(find);
                return find_on_line(text, cur, find, times, false);
            }
            Motion::FindAgain { reverse } => {
                let mut find = self.find?;
                find.back ^= reverse;
                return find_on_line(text, cur, find, times, true);
            }
            Motion::Bracket => (matching_bracket(text, cur)?, Inclusive),
            Motion::SearchAgain { reverse } => {
                let search = self.search.clone()?;
                let back = search.back ^ reverse;
                let mut at = cur;
                for _ in 0..times {
                    let Some(to) = find_text(text, &search, at, back) else {
                        self.message = Some(format!("Not found: {}", search.text));
                        return None;
                    };
                    at = to;
                }
                (at, Exclusive)
            }
            Motion::SearchWord { back } => {
                let end = line_end(text, cur);
                let at = cur + text[cur..end].find(|c| class(c, false) == Class::Word)?;
                let word = word_run(text, at, false);
                self.search = Some(Search {
                    text: text[word.clone()].to_owned(),
                    back,
                    whole_word: true,
                });
                self.cursor = word.start;
                let found = self.go(text, Motion::SearchAgain { reverse: false }, count, op);
                self.cursor = cur;
                return found;
            }
        })
    }

    fn column_at(&mut self, text: &str, cur: usize) -> usize {
        *self
            .column
            .get_or_insert_with(|| text[line_start(text, cur)..cur].graphemes(true).count())
    }
}

/// The Vim keys `ev` stands for; `None` when it is some other shortcut.
fn typed_keys(ev: &KeyEvent) -> Option<String> {
    for (ch, byte, key) in [
        ('b', "\u{2}", CTRL_B),
        ('d', "\u{4}", CTRL_D),
        ('f', "\u{6}", CTRL_F),
        ('r', "\u{12}", CTRL_R),
        ('u', "\u{15}", CTRL_U),
    ] {
        if is_ctrl_char(ev, ch, byte) {
            return Some(key.to_string());
        }
    }
    if let Key::Text(text) = &ev.key {
        // Alt and AltGr type characters on many layouts.
        return (!ev.mods.cmd && !ev.mods.ctrl && !ev.mods.logo || ev.mods.alt)
            .then(|| text.clone());
    }
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || ev.mods.logo {
        return None;
    }
    let key = match ev.key {
        Key::Left | Key::Backspace => 'h',
        Key::Right => 'l',
        Key::Up => 'k',
        Key::Down => 'j',
        Key::Home => '0',
        Key::End => '$',
        Key::Delete => 'x',
        Key::Enter => '\n',
        Key::PageDown => CTRL_F,
        Key::PageUp => CTRL_B,
        // Kept, so focus doesn't leave the note.
        Key::Tab => return Some(String::new()),
        _ => return None,
    };
    Some(key.to_string())
}

// ----- parsing ------------------------------------------------------------------------------

struct Keys<'a>(std::slice::Iter<'a, char>);

impl Keys<'_> {
    fn next(&mut self) -> Result<char, Stop> {
        self.0.next().copied().ok_or(Stop::More)
    }

    fn count(&mut self) -> Option<usize> {
        let mut count = None;
        while let Some(digit) = self
            .0
            .as_slice()
            .first()
            .and_then(|c| c.to_digit(10))
            .filter(|d| *d != 0 || count.is_some())
        {
            self.0.next();
            count = Some((count.unwrap_or(0) * 10 + digit as usize).min(MAX_COUNT));
        }
        count
    }
}

fn parse(keys: &[char], selecting: bool) -> Result<Command, Stop> {
    let mut keys = Keys(keys.iter());
    let count = keys.count();
    let first = keys.next()?;
    let done = |action| Ok(Command { count, action });
    let on = |op, target| done(Action::Operate(op, target));

    if selecting {
        let op = match first {
            'd' | 'x' => Some(Op::Delete),
            'c' | 's' => Some(Op::Change),
            'y' => Some(Op::Yank),
            '>' => Some(Op::Indent),
            '<' => Some(Op::Outdent),
            'u' => Some(Op::Lower),
            'U' => Some(Op::Upper),
            '~' => Some(Op::Toggle),
            _ => None,
        };
        if let Some(op) = op {
            return on(op, Target::Selection);
        }
        match first {
            'D' | 'X' => return on(Op::Delete, Target::SelectionLines),
            'C' | 'S' | 'R' => return on(Op::Change, Target::SelectionLines),
            'Y' => return on(Op::Yank, Target::SelectionLines),
            'p' | 'P' => return done(Action::PutOver),
            'o' | 'O' => return done(Action::SwapEnds),
            'i' | 'a' => return done(Action::Select(object(first == 'a', keys.next()?)?)),
            _ => {}
        }
    }

    let right = Target::Motion(Motion::Right);
    let to_end = Target::Motion(Motion::LineEnd);
    let insert = |at| done(Action::Insert(at));
    match first {
        'd' => operator(&mut keys, count, Op::Delete, 'd'),
        'c' => operator(&mut keys, count, Op::Change, 'c'),
        'y' => operator(&mut keys, count, Op::Yank, 'y'),
        '>' => operator(&mut keys, count, Op::Indent, '>'),
        '<' => operator(&mut keys, count, Op::Outdent, '<'),
        'x' => on(Op::Delete, right),
        'X' => on(Op::Delete, Target::Motion(Motion::Left)),
        's' => on(Op::Change, right),
        'D' => on(Op::Delete, to_end),
        'C' => on(Op::Change, to_end),
        'S' => on(Op::Change, Target::Lines),
        'Y' => on(Op::Yank, Target::Lines),
        'i' => insert(InsertAt::Before),
        'a' => insert(InsertAt::After),
        'I' => insert(InsertAt::LineStart),
        'A' => insert(InsertAt::LineEnd),
        'o' => insert(InsertAt::NewBelow),
        'O' => insert(InsertAt::NewAbove),
        'p' => done(Action::Put { before: false }),
        'P' => done(Action::Put { before: true }),
        'r' => done(Action::Replace(keys.next()?)),
        '~' => done(Action::ToggleCase),
        'J' => done(Action::Join),
        'u' => done(Action::Undo),
        CTRL_R => done(Action::Redo),
        '.' => done(Action::Repeat),
        'v' => done(Action::Visual(Mode::Visual)),
        'V' => done(Action::Visual(Mode::VisualLine)),
        '/' => done(Action::Prompt(PromptKind::Search { back: false })),
        '?' => done(Action::Prompt(PromptKind::Search { back: true })),
        ':' => done(Action::Prompt(PromptKind::Command)),
        'Z' => match keys.next()? {
            'Z' | 'Q' => done(Action::Close),
            _ => Err(Stop::Bad),
        },
        'g' => match keys.next()? {
            'u' if selecting => on(Op::Lower, Target::Selection),
            'U' if selecting => on(Op::Upper, Target::Selection),
            '~' if selecting => on(Op::Toggle, Target::Selection),
            'u' => operator(&mut keys, count, Op::Lower, 'u'),
            'U' => operator(&mut keys, count, Op::Upper, 'U'),
            '~' => operator(&mut keys, count, Op::Toggle, '~'),
            after => done(Action::Move(g_motion(after)?)),
        },
        _ => done(Action::Move(motion(first, &mut keys)?)),
    }
}

/// What follows an operator: itself again for lines, a text object or a motion.
fn operator(keys: &mut Keys, before: Option<usize>, op: Op, again: char) -> Result<Command, Stop> {
    let after = keys.count();
    let count = match (before, after) {
        (Some(a), Some(b)) => Some((a * b).min(MAX_COUNT)),
        (a, b) => a.or(b),
    };
    let first = keys.next()?;
    let target = match first {
        c if c == again => Target::Lines,
        'i' | 'a' => Target::Object(object(first == 'a', keys.next()?)?),
        'g' => match keys.next()? {
            c if c == again => Target::Lines,
            c => Target::Motion(g_motion(c)?),
        },
        _ => Target::Motion(motion(first, keys)?),
    };
    Ok(Command {
        count,
        action: Action::Operate(op, target),
    })
}

fn g_motion(after: char) -> Result<Motion, Stop> {
    Ok(match after {
        'g' => Motion::FirstLine,
        'e' => Motion::EndBack { big: false },
        'E' => Motion::EndBack { big: true },
        'j' => Motion::Down(1),
        'k' => Motion::Up(1),
        _ => return Err(Stop::Bad),
    })
}

fn motion(first: char, keys: &mut Keys) -> Result<Motion, Stop> {
    let find = |ch, back, till| Motion::Find(Find { ch, back, till });
    Ok(match first {
        'h' => Motion::Left,
        'l' | ' ' => Motion::Right,
        'j' => Motion::Down(1),
        'k' => Motion::Up(1),
        'w' => Motion::Word { big: false },
        'W' => Motion::Word { big: true },
        'b' => Motion::Back { big: false },
        'B' => Motion::Back { big: true },
        'e' => Motion::End { big: false },
        'E' => Motion::End { big: true },
        '0' => Motion::LineStart,
        '^' | '_' => Motion::FirstNonBlank,
        '$' => Motion::LineEnd,
        '\n' | '+' => Motion::NextLine,
        '-' => Motion::PrevLine,
        'G' => Motion::LastLine,
        '}' => Motion::ParagraphNext,
        '{' => Motion::ParagraphPrev,
        'f' => find(keys.next()?, false, false),
        'F' => find(keys.next()?, true, false),
        't' => find(keys.next()?, false, true),
        'T' => find(keys.next()?, true, true),
        ';' => Motion::FindAgain { reverse: false },
        ',' => Motion::FindAgain { reverse: true },
        '%' => Motion::Bracket,
        'n' => Motion::SearchAgain { reverse: false },
        'N' => Motion::SearchAgain { reverse: true },
        '*' => Motion::SearchWord { back: false },
        '#' => Motion::SearchWord { back: true },
        CTRL_D => Motion::Down(HALF_PAGE),
        CTRL_U => Motion::Up(HALF_PAGE),
        CTRL_F => Motion::Down(2 * HALF_PAGE),
        CTRL_B => Motion::Up(2 * HALF_PAGE),
        _ => return Err(Stop::Bad),
    })
}

fn object(around: bool, name: char) -> Result<Object, Stop> {
    let kind = match name {
        'w' => ObjectKind::Word { big: false },
        'W' => ObjectKind::Word { big: true },
        'p' => ObjectKind::Paragraph,
        '"' | '\'' | '`' => ObjectKind::Quote(name),
        '(' | ')' | 'b' => ObjectKind::Pair('(', ')'),
        '[' | ']' => ObjectKind::Pair('[', ']'),
        '{' | '}' | 'B' => ObjectKind::Pair('{', '}'),
        '<' | '>' => ObjectKind::Pair('<', '>'),
        _ => return Err(Stop::Bad),
    };
    Ok(Object { around, kind })
}

// ----- text ---------------------------------------------------------------------------------

/// Replaces a byte range as one undo step.
fn replace(edit: &mut TextEdit, range: Range<usize>, new: &str) {
    if edit.text[range.clone()] == *new {
        return;
    }
    edit.undo_group(|edit| {
        edit.set_selection(range.start, range.end);
        edit.insert(new);
    });
}

fn repeat_text(text: &str, times: usize) -> String {
    // A large count on a large register would fill memory.
    const MAX_BYTES: usize = 1 << 20;
    let most = (MAX_BYTES / text.len().max(1)).max(1);
    text.repeat(times.min(most))
}

/// What Insert mode added, as long as the text around it is unchanged.
fn typed_since<'a>(session: &Session, now: &'a str) -> &'a str {
    let (head, tail) = session.before.split_at(session.at);
    now.strip_prefix(head)
        .and_then(|rest| rest.strip_suffix(tail))
        .unwrap_or("")
}

fn shift_line(line: &str, right: bool, steps: usize) -> String {
    if is_blank(line) {
        return line.to_owned();
    }
    if right {
        return format!("{}{line}", INDENT.repeat(steps));
    }
    let mut line = line;
    for _ in 0..steps {
        line = line
            .strip_prefix('\t')
            .or_else(|| line.strip_prefix(INDENT))
            .or_else(|| line.strip_prefix(' '))
            .unwrap_or(line);
    }
    line.to_owned()
}

fn toggle_case(text: &str) -> String {
    text.chars()
        .flat_map(|c| -> Box<dyn Iterator<Item = char>> {
            if c.is_lowercase() {
                Box::new(c.to_uppercase())
            } else {
                Box::new(c.to_lowercase())
            }
        })
        .collect()
}

fn is_blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Start of the character after `at`.
fn next(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true)
        .next_boundary(text, 0)
        .ok()
        .flatten()
        .unwrap_or(text.len())
}

fn prev(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true)
        .prev_boundary(text, 0)
        .ok()
        .flatten()
        .unwrap_or(0)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// The line's end, before its `\n`.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

fn first_non_blank(text: &str, at: usize) -> usize {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let line = &text[start..end];
    start + line.find(|c: char| !c.is_whitespace()).unwrap_or(0)
}

/// Normal mode's cursor sits on a character, never past a line's last one.
fn on_char(text: &str, at: usize) -> usize {
    let at = text.floor_char_boundary(at.min(text.len()));
    if at == line_end(text, at) && at > line_start(text, at) {
        prev(text, at)
    } else {
        at
    }
}

/// Start of the line `n` lines further down, or of the last one.
fn lines_down(text: &str, at: usize, n: usize) -> usize {
    let mut at = at;
    for _ in 0..n {
        let end = line_end(text, at);
        if end == text.len() {
            break;
        }
        at = end + 1;
    }
    at
}

fn lines_up(text: &str, at: usize, n: usize) -> usize {
    let mut at = at;
    for _ in 0..n {
        let start = line_start(text, at);
        if start == 0 {
            break;
        }
        at = line_start(text, start - 1);
    }
    at
}

/// Start of 1-based line `n`.
fn nth_line(text: &str, n: usize) -> usize {
    lines_down(text, 0, n.saturating_sub(1))
}

fn at_column(text: &str, at: usize, column: usize) -> usize {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let len: usize = text[start..end]
        .graphemes(true)
        .take(column)
        .map(str::len)
        .sum();
    on_char(text, start + len)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Punctuation,
    Word,
}

fn class(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punctuation
    }
}

fn class_at(text: &str, at: usize, big: bool) -> Option<Class> {
    text[at..].chars().next().map(|c| class(c, big))
}

/// The run of one character class around `at`, within its line.
fn word_run(text: &str, at: usize, big: bool) -> Range<usize> {
    let (floor, ceiling) = (line_start(text, at), line_end(text, at));
    let Some(kind) = class_at(text, at, big).filter(|_| at < ceiling) else {
        return at..at;
    };
    let mut run = at..next(text, at);
    while run.start > floor && class_at(text, prev(text, run.start), big) == Some(kind) {
        run.start = prev(text, run.start);
    }
    while run.end < ceiling && class_at(text, run.end, big) == Some(kind) {
        run.end = next(text, run.end);
    }
    run
}

/// Last character of the run at `at`.
fn run_end(text: &str, at: usize, big: bool) -> usize {
    prev(text, word_run(text, at, big).end).max(at)
}

fn empty_line_at(text: &str, at: usize) -> bool {
    line_start(text, at) == at && line_end(text, at) == at
}

fn next_word(text: &str, at: usize, big: bool) -> usize {
    let mut at = at;
    if class_at(text, at, big).is_some_and(|k| k != Class::Space) {
        at = word_run(text, at, big).end;
    } else {
        at = next(text, at);
    }
    while class_at(text, at, big) == Some(Class::Space) && !empty_line_at(text, at) {
        at = next(text, at);
    }
    at
}

fn prev_word(text: &str, at: usize, big: bool) -> usize {
    let mut at = prev(text, at);
    while at > 0 && class_at(text, at, big) == Some(Class::Space) && !empty_line_at(text, at) {
        at = prev(text, at);
    }
    word_run(text, at, big).start
}

fn word_end(text: &str, at: usize, big: bool) -> usize {
    let mut to = next(text, at);
    while class_at(text, to, big) == Some(Class::Space) {
        to = next(text, to);
    }
    if to >= text.len() {
        return on_char(text, text.len()).max(at);
    }
    run_end(text, to, big)
}

fn prev_word_end(text: &str, at: usize, big: bool) -> usize {
    let mut at = match class_at(text, at, big) {
        Some(Class::Space) | None => at,
        Some(_) => word_run(text, at, big).start,
    };
    loop {
        if at == 0 {
            return 0;
        }
        at = prev(text, at);
        if class_at(text, at, big) != Some(Class::Space) || empty_line_at(text, at) {
            return at;
        }
    }
}

fn line_blank(text: &str, at: usize) -> bool {
    line_start(text, at) == line_end(text, at)
}

fn next_blank_line(text: &str, at: usize) -> usize {
    let mut at = line_start(text, at);
    let mut seen_text = false;
    loop {
        if line_blank(text, at) {
            if seen_text {
                return at;
            }
        } else {
            seen_text = true;
        }
        let end = line_end(text, at);
        if end == text.len() {
            return end;
        }
        at = end + 1;
    }
}

fn prev_blank_line(text: &str, at: usize) -> usize {
    let mut at = line_start(text, at);
    let mut seen_text = false;
    loop {
        if line_blank(text, at) {
            if seen_text {
                return at;
            }
        } else {
            seen_text = true;
        }
        if at == 0 {
            return 0;
        }
        at = line_start(text, at - 1);
    }
}

fn find_on_line(
    text: &str,
    cur: usize,
    find: Find,
    times: usize,
    again: bool,
) -> Option<(usize, Reach)> {
    let Find { ch, back, till } = find;
    let (start, end) = (line_start(text, cur), line_end(text, cur));
    let mut at = cur;
    // `;` after `t` looks past the character the cursor already stands next to.
    if again && till && times == 1 {
        let beside = if back { prev(text, at) } else { next(text, at) };
        if (start..end).contains(&beside) && text[beside..].starts_with(ch) {
            at = beside;
        }
    }
    for _ in 0..times {
        at = if back {
            start + text[start..at].rfind(ch)?
        } else {
            let from = next(text, at).min(end);
            from + text[from..end].find(ch)?
        };
    }
    Some(match (back, till) {
        (false, false) => (at, Reach::Inclusive),
        (false, true) => (prev(text, at), Reach::Inclusive),
        (true, false) => (at, Reach::Exclusive),
        (true, true) => (next(text, at), Reach::Exclusive),
    })
}

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

fn matching_bracket(text: &str, cur: usize) -> Option<usize> {
    let end = line_end(text, cur);
    let is_bracket = |c: char| PAIRS.iter().any(|(o, c2)| c == *o || c == *c2);
    let at = cur + text[cur..end].find(is_bracket)?;
    let bracket = text[at..].chars().next()?;
    let (open, close) = *PAIRS.iter().find(|(o, c)| bracket == *o || bracket == *c)?;
    if bracket == open {
        close_of(text, at + open.len_utf8(), open, close)
    } else {
        open_of(text, at, open, close)
    }
}

/// The `close` that ends the pair `from` is inside.
fn close_of(text: &str, from: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text[from..].char_indices() {
        if c == close {
            if depth == 0 {
                return Some(from + i);
            }
            depth -= 1;
        } else if c == open {
            depth += 1;
        }
    }
    None
}

fn open_of(text: &str, before: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text[..before].char_indices().rev() {
        if c == open {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        } else if c == close {
            depth += 1;
        }
    }
    None
}

/// Case matters only when the search has a capital in it. Wraps around the text.
fn find_text(text: &str, search: &Search, cur: usize, back: bool) -> Option<usize> {
    let exact = search.whole_word || search.text.chars().any(char::is_uppercase);
    let word_char = |c: char| class(c, false) == Class::Word;
    let hit = |at: usize| {
        let mut rest = text[at..].chars();
        let same = search.text.chars().all(|want| {
            rest.next().is_some_and(|got| {
                got == want || (!exact && got.to_lowercase().eq(want.to_lowercase()))
            })
        });
        same && (!search.whole_word
            || (!text[..at].ends_with(word_char) && !rest.as_str().starts_with(word_char)))
    };
    let starts = |range: Range<usize>| {
        text[range.clone()]
            .char_indices()
            .map(move |(i, _)| range.start + i)
    };
    if back {
        let before = starts(0..cur).rev().find(|at| hit(*at));
        before.or_else(|| starts(cur..text.len()).rev().find(|at| hit(*at)))
    } else {
        let after = text[cur..]
            .chars()
            .next()
            .map_or(cur, |c| cur + c.len_utf8());
        let ahead = starts(after..text.len()).find(|at| hit(*at));
        ahead.or_else(|| starts(0..after).find(|at| hit(*at)))
    }
}

/// The range of a text object around the cursor, and whether it is whole lines.
fn object_range(text: &str, cur: usize, object: Object) -> Option<(Range<usize>, bool)> {
    let Object { around, kind } = object;
    let (start, end) = (line_start(text, cur), line_end(text, cur));
    match kind {
        ObjectKind::Word { big } => {
            let mut run = word_run(text, cur, big);
            if around {
                let blank = class_at(text, run.start, big) == Some(Class::Space);
                let after = word_run(text, run.end, big);
                let after_blank = class_at(text, run.end, big) == Some(Class::Space);
                if !after.is_empty() && (blank || after_blank) {
                    run.end = after.end;
                } else if run.start > start {
                    let before = word_run(text, prev(text, run.start), big);
                    if class_at(text, before.start, big) == Some(Class::Space) {
                        run.start = before.start;
                    }
                }
            }
            (!run.is_empty()).then_some((run, false))
        }
        ObjectKind::Quote(quote) => {
            let marks: Vec<usize> = text[start..end]
                .match_indices(quote)
                .map(|(i, _)| start + i)
                .collect();
            let pair = marks
                .as_chunks::<2>()
                .0
                .iter()
                .find(|pair| pair[1] >= cur)
                .map(|pair| (pair[0], pair[1]))?;
            Some(if around {
                let mut to = pair.1 + 1;
                while to < end && text[to..].starts_with(' ') {
                    to += 1;
                }
                (pair.0..to, false)
            } else {
                (pair.0 + 1..pair.1, false)
            })
        }
        ObjectKind::Pair(open, close) => {
            let from = if text[cur..].starts_with(open) {
                cur
            } else {
                open_of(text, cur, open, close)?
            };
            let to = close_of(text, from + 1, open, close)?;
            Some(if around {
                (from..to + 1, false)
            } else {
                (from + 1..to, false)
            })
        }
        ObjectKind::Paragraph => {
            let blank = line_blank(text, cur);
            let (mut from, mut to) = (start, end);
            while from > 0 && line_blank(text, from - 1) == blank {
                from = line_start(text, from - 1);
            }
            let grow = |to: &mut usize, blank: bool| {
                while *to < text.len() && line_blank(text, *to + 1) == blank {
                    *to = line_end(text, *to + 1);
                }
            };
            grow(&mut to, blank);
            if around {
                grow(&mut to, !blank);
            }
            Some((from..to, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    /// Presses `keys` in a field holding `text`, where `|` marks the cursor. `⎋`, `⏎` and `⌫`
    /// are Escape, Return and Backspace; `^r` and the like are not needed: see `ctrl`.
    struct Field {
        edit: TextEdit,
        vim: Vim,
        last: Effect,
    }

    impl Field {
        fn new(text: &str) -> Self {
            let at = text.find('|').expect("a cursor");
            let mut edit = TextEdit::new(text.replacen('|', "", 1));
            edit.set_caret(at);
            let mut vim = Vim::default();
            if edit.text.is_empty() {
                vim.show(&mut edit);
            } else {
                vim.reset(&mut edit);
            }
            Self {
                edit,
                vim,
                last: Effect::Handled,
            }
        }

        fn press(&mut self, key: Key, mods: Mods) {
            let ev = KeyEvent { key, mods };
            self.last = self.vim.key(&mut self.edit, &ev);
            if self.last == Effect::Ignored {
                self.edit.key(&ev, None);
            }
        }

        fn keys(mut self, keys: &str) -> Self {
            for c in keys.chars() {
                let key = match c {
                    '⎋' => Key::Escape,
                    '⏎' => Key::Enter,
                    '⌫' => Key::Backspace,
                    c => Key::Text(c.to_string()),
                };
                self.press(key, Mods::default());
            }
            self
        }

        fn ctrl(mut self, c: char) -> Self {
            let mac = cfg!(target_os = "macos");
            let key = if mac {
                Key::Text(c.to_string())
            } else {
                Key::Command(c)
            };
            let mods = Mods {
                ctrl: true,
                cmd: !mac,
                ..Mods::default()
            };
            self.press(key, mods);
            self
        }

        fn shown(&self) -> String {
            let mut text = self.edit.text.clone();
            let at = if self.vim.mode == Mode::Insert {
                self.edit.focus
            } else {
                self.vim.cursor
            };
            text.insert(at, '|');
            text
        }
    }

    #[track_caller]
    fn check(from: &str, keys: &str, to: &str) {
        let field = Field::new(from).keys(keys);
        assert_eq!(field.shown(), to, "{from:?} after {keys}");
    }

    #[test]
    fn motions() {
        check("one |two, three", "w", "one two|, three");
        check("one |two, three", "W", "one two, |three");
        check("one two, |three", "bb", "one |two, three");
        check("one two, |three", "B", "one |two, three");
        check("|one two", "e", "on|e two");
        check("|one two", "ee", "one tw|o");
        check("one two| three", "ge", "one tw|o three");
        check("|a\n\nb", "w", "a\n|\nb");
        check("  on|e two", "0", "|  one two");
        check("  on|e two", "^", "  |one two");
        check("  on|e two", "$", "  one tw|o");
        check("|one two", "3l", "one| two");
        check("one|", "llll", "on|e");
        check("|a\nb", "h", "|a\nb");
        check(
            "long l|ine\nab\nlong line",
            "jj",
            "long line\nab\nlong l|ine",
        );
        check("|abc\nab\nabcd", "$jj", "abc\nab\nabc|d");
        check("a\nb|\nc", "gg", "|a\nb\nc");
        check("|a\nb\n  c", "G", "a\nb\n  |c");
        check("|a\nb\nc", "2G", "a\n|b\nc");
        check("|a\nb\n\nc\n\nd", "}", "a\nb\n|\nc\n\nd");
        check("a\nb\n\nc\n\n|d", "{{", "a\nb\n|\nc\n\nd");
        check("|a(b[c]d)e", "%", "a(b[c]d|)e");
        check("a(b[c]d|)e", "%", "a|(b[c]d)e");
        check("|a\n  b", "⏎", "a\n  |b");
    }

    #[test]
    fn finding_on_the_line() {
        check("|a,b,c,d", "f,", "a|,b,c,d");
        check("|a,b,c,d", "3f,", "a,b,c|,d");
        check("|a,b,c,d", "f,;;,", "a,b|,c,d");
        check("|a,bb,c", "t,;", "a,b|b,c");
        check("a,b,|c", "F,", "a,b|,c");
        check("a,b,c|d", "T,", "a,b,|cd");
        check("|a,b", "fx", "|a,b");
        check("|a,b\n,", "2f,", "|a,b\n,");
    }

    #[test]
    fn operators() {
        check("one |two three", "dw", "one |three");
        check("one |two\nthree", "dw", "one| \nthree");
        check("one |two three", "de", "one | three");
        check("one two |three", "db", "one |three");
        check("|one two three", "d2w", "|three");
        check("|one two three four", "2dw", "|three four");
        check("one |two three", "D", "one| ");
        check("one |two three", "d0", "|two three");
        check("|a,b,c", "dt,", "|,b,c");
        check("|a,b,c", "df,", "|b,c");
        check("a\n|b\nc", "dd", "a\n|c");
        check("a\n|b", "dd", "|a");
        check("|a", "dd", "|");
        check("|a\nb\nc", "dj", "|c");
        check("a\nb\n|c", "dk", "|a");
        check("a\nb\n|c", "dj", "a\nb\n|c");
        check("a\n|b\nc\nd", "dG", "|a");
        check("a\n|b\nc\nd", "dgg", "|c\nd");
        check("|abc", "x", "|bc");
        check("ab|c", "x", "a|b");
        check("|abc", "2x", "|c");
        check("ab|c", "X", "a|c");
        check("|a\nb\n\nc", "d}", "|\nc");
        check("one |two", "gUiw", "one |TWO");
        check("|One", "g~~", "|oNE");
        check("|one", "~~", "ON|e");
        check("|a\nb", ">>", "  |a\nb");
        check("|a\nb", ">j", "  |a\n  b");
        check("    |a", "<<", "  |a");
        check("|a b", "dx", "|a b");
    }

    #[test]
    fn changes_go_to_insert_mode() {
        check("one |two three", "cwsix⎋", "one si|x three");
        check("one tw|o three", "cwx⎋", "one tw|x three");
        check("one |two three", "Cx⎋", "one |x");
        check("a\n|b b\nc", "ccx⎋", "a\n|x\nc");
        check("|abc", "sx⎋", "|xbc");
        check("a|bc", "ix⎋", "a|xbc");
        check("a|bc", "ax⎋", "ab|xc");
        check("  a|b", "Ix⎋", "  |xab");
        check("|ab", "Ax⎋", "ab|x");
        check("|a\nb", "ox⎋", "a\n|x\nb");
        check("a\n|b", "Ox⎋", "a\n|x\nb");
        check("|- [x] a", "ob⎋", "- [x] a\n- [ ] |b");
        check("|1. a", "ob⎋", "1. a\n2. |b");
        check("a |\"b c\" d", "ci\"x⎋", "a \"|x\" d");
        check("f(|)", "ci(x⎋", "f(|x)");
    }

    #[test]
    fn text_objects() {
        check("one tw|o three", "diw", "one | three");
        check("one tw|o three", "daw", "one |three");
        check("one tw|o", "daw", "on|e");
        check("a (b |c) d", "di(", "a (|) d");
        check("a (b |c) d", "da(", "a | d");
        check("a (b (c) |d)", "dib", "a (|)");
        check("say \"o|ne\" now", "da\"", "say |now");
        check("a\nb|\n\nc", "dip", "|\nc");
        check("a\nb|\n\nc", "dap", "|c");
        check("a\n\nb|", "yipP", "a\n\n|b\nb");
    }

    #[test]
    fn registers() {
        check("|one two", "yiwP", "on|eone two");
        check("|a\nb", "yyp", "a\n|a\nb");
        check("|a\nb", "yyjp", "a\nb\n|a");
        check("|a\nb", "ddp", "b\n|a");
        check("a\n|b", "yyP", "a\n|b\nb");
        check("|ab", "xp", "b|a");
        check("|a", "yy3p", "a\n|a\na\na");
        check("one |two", "viwyP", "one tw|otwo");
        check("|a b", "yiwwviwp", "a |a");
        let field = Field::new("|a\nb").keys("yy");
        assert_eq!(field.last, Effect::Copy("a\n".into()));
        let field = Field::new("|a").keys("p");
        assert_eq!(field.last, Effect::Paste, "nothing yanked: the clipboard");
    }

    #[test]
    fn clipboard_paste_keeps_the_register() {
        let mut field = Field::new("|a\nb").keys("yy");
        field.vim.paste(&mut field.edit, "xy");
        assert_eq!(field.shown(), "ax|y\nb");
        let field = field.keys("p");
        assert_eq!(field.shown(), "axy\n|a\nb");
        let mut field = Field::new("|one two").keys("viw");
        field.vim.paste(&mut field.edit, "x");
        assert_eq!(field.shown(), "|x two");
    }

    #[test]
    fn visual_mode() {
        check("|one two", "ved", "| two");
        check("|a\nb\nc", "Vjd", "|c");
        check("o|ne", "vlohd", "|");
        check("|a\nb", "VjJ", "a| b");
        check("|ab", "vlU", "|AB");
        check("|ab c", "vlrx", "|xx c");
        check("|a\nb", "Vj>", "  |a\n  b");
        check("one t|wo", "viwcx⎋", "one |x");
        check("|a\nb\nc", "Vjcx⎋", "|x\nc");
        check("|one", "vl⎋x", "o|e");
        let field = Field::new("|one two").keys("ve");
        assert_eq!(field.edit.selected(), "one");
        assert_eq!(field.vim.mode(), Mode::Visual);
        let field = Field::new("a\n|b\nc").keys("Vk");
        assert_eq!(field.edit.selected(), "a\nb");
    }

    #[test]
    fn mouse_selection_becomes_visual() {
        let mut field = Field::new("|one two");
        field.edit.set_selection(4, 7);
        let field = field.keys("d");
        assert_eq!(field.shown(), "one| ");
        let mut field = Field::new("|one two").keys("v");
        field.edit.set_caret(4);
        let field = field.keys("x");
        assert_eq!(field.shown(), "one |wo", "a click ends the selection");
    }

    #[test]
    fn undo_and_redo() {
        check("|one two three", "dwdwuu", "|one two three");
        check("one |two", "cwa b c⎋u", "one |two");
        let field = Field::new("one |two").keys("cwa b⌫⌫c d⎋");
        assert_eq!(field.edit.text, "one ac d");
        let field = field.keys("u");
        assert_eq!(field.edit.text, "one two", "one change, one undo");
        let field = field.ctrl('r');
        assert_eq!(field.edit.text, "one ac d");
        let field = field.keys("u").keys("x").ctrl('r');
        assert_eq!(field.edit.text, "one wo", "nothing to redo after an edit");
        check("|a", "u", "|a");
    }

    #[test]
    fn repeat() {
        check("|a b c d", "dw..", "|d");
        check("|one two one", "cwx⎋w.", "x |x one");
        check("|a\nb\nc", "A;⎋j.j.", "a;\nb;\nc|;");
        check("|abcdef", "x3.", "|ef");
        check("|a\nb\nc\nd\ne", "Vjd.", "|e");
        check("|abcdef", "vld.", "|ef");
        let field = Field::new("|a\nb").keys("ox⎋.u");
        assert_eq!(field.edit.text, "a\nx\nb", "a repeat is one undo step");
    }

    #[test]
    fn search() {
        check("|one two One", "/one⏎", "one two |One");
        check("|one two One", "/One⏎", "one two |One");
        check("|a b a b a", "/a⏎n", "a b a b |a");
        check("|a b a b a", "/a⏎nn", "|a b a b a");
        check("|a b a b a", "/b⏎N", "a b a |b a");
        check("a b |a b", "?b⏎", "a |b a b");
        check("|an ant an", "*", "an ant |an");
        check("|a b", "/b⎋", "|a b");
        let field = Field::new("|a").keys("/zz⏎");
        assert_eq!(field.vim.status_line().as_deref(), Some("Not found: zz"));
        assert_eq!(field.keys("l").vim.status_line(), None);
    }

    #[test]
    fn command_line() {
        assert_eq!(Field::new("|a").keys(":w⏎").last, Effect::Save);
        assert_eq!(Field::new("|a").keys(":wq⏎").last, Effect::Close);
        assert_eq!(Field::new("|a").keys("ZZ").last, Effect::Close);
        check("|a\nb\nc", ":3⏎", "a\nb\n|c");
        check("|a", ":⌫⌫x", "|");
        let field = Field::new("|a").keys(":nope⏎");
        assert_eq!(
            field.vim.status_line().as_deref(),
            Some("Not a command: nope")
        );
    }

    #[test]
    fn letters_never_reach_the_text_outside_insert_mode() {
        for c in ('!'..='~').filter(|c| !"iaIAoOcCsS".contains(*c)) {
            let mut field = Field::new("|ab cd\nef");
            field.press(Key::Text(c.to_string()), Mods::default());
            assert_ne!(field.last, Effect::Ignored, "{c}");
            assert!(field.edit.text.len() <= "ab cd\nef".len(), "{c}");
        }
        let mut field = Field::new("|a");
        field.press(Key::Tab, Mods::default());
        assert_eq!(field.last, Effect::Handled);
        let field = Field::new("|a").ctrl('k');
        assert_eq!(field.last, Effect::Ignored, "app shortcuts pass through");
    }

    /// Every short key sequence on awkward text: no panics, and the cursor stays on a character.
    #[test]
    fn no_sequence_breaks_the_cursor() {
        let keys: Vec<char> = "dcyvVwbeWBE$0^hjklGg{}%ftiapPxXrJ~u.nN*;,<>\"(2⎋⏎"
            .chars()
            .collect();
        let texts = ["|", "|\n", "é|👩‍👩‍👧 (ñ \"x\")\n\n  - b\n", "a\n|\n\tb", "|  "];
        for text in texts {
            for a in &keys {
                for b in &keys {
                    for c in &keys {
                        let pressed: String = [*a, *b, *c].iter().collect();
                        let field = Field::new(text).keys(&pressed);
                        let (text, vim) = (&field.edit.text, &field.vim);
                        assert!(text.is_char_boundary(field.edit.focus), "{pressed}");
                        if vim.mode == Mode::Normal {
                            assert_eq!(vim.cursor, on_char(text, vim.cursor), "{pressed}");
                        }
                        field.keys("⎋uu");
                    }
                }
            }
        }
    }

    #[test]
    fn opens_empty_text_in_insert_mode() {
        let mut vim = Vim::default();
        let mut edit = TextEdit::default();
        vim.reset(&mut edit);
        assert_eq!(vim.mode(), Mode::Insert);
        let mut edit = TextEdit::new("a");
        vim.reset(&mut edit);
        assert_eq!(vim.mode(), Mode::Normal);
        assert_eq!(vim.block(&edit), Some(0..1));
    }
}
