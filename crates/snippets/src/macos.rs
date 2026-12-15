pub const LAUNCH_EVENT_TAG: i64 = 0x4C41_554E_4348;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpansionStatus {
    #[default]
    IdleNoKeywords,
    Paused,
    Active,
    NeedsInputMonitoring,
    NeedsAccessibility,
}

impl ExpansionStatus {
    pub const fn badge(self) -> &'static str {
        match self {
            ExpansionStatus::IdleNoKeywords => "[EXP: IDLE]",
            ExpansionStatus::Paused => "[EXP: PAUSED]",
            ExpansionStatus::Active => "[EXP: ON]",
            ExpansionStatus::NeedsInputMonitoring | ExpansionStatus::NeedsAccessibility => {
                "[EXP: ACCESS]"
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, RwLock, mpsc};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use core_foundation::runloop::CFRunLoop;
    use core_graphics::event::{
        CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions,
        CGEventTapPlacement, CGEventType, CallbackResult, EventField, KeyCode,
    };
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    use jiff::ZonedDateTime;
    use launch_core::{ClipboardOpGuard, SnippetExpandTrigger};
    use objc2::MainThreadMarker;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSPanel, NSPasteboard, NSPasteboardItem,
        NSPasteboardWriting, NSRunningApplication, NSWorkspace,
    };
    use objc2_core_graphics::{
        CGPreflightListenEventAccess, CGPreflightPostEventAccess, CGRequestListenEventAccess,
        CGRequestPostEventAccess,
    };
    use objc2_foundation::{NSArray, NSData, NSProcessInfo, NSString};

    use super::{ExpansionStatus, LAUNCH_EVENT_TAG};
    use crate::Snippet;
    use crate::matcher::{DelimiterKind, KeyInput, KeywordEngine, KeywordTable};
    use crate::template::{RenderedSnippet, TemplateContext, render_template};

    pub type PasteboardSnapshot = Vec<Vec<(String, Vec<u8>)>>;

    pub fn has_input_monitoring_access() -> bool {
        CGPreflightListenEventAccess()
    }

    pub fn request_input_monitoring_access() -> bool {
        CGRequestListenEventAccess()
    }

    pub fn has_post_event_access() -> bool {
        CGPreflightPostEventAccess()
    }

    pub fn request_post_event_access() -> bool {
        CGRequestPostEventAccess()
    }

    pub fn frontmost_external_app_pid() -> Option<i32> {
        autoreleasepool(|_| {
            let own_pid = NSRunningApplication::currentApplication().processIdentifier();
            let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            if front.isTerminated() {
                return None;
            }
            let pid = front.processIdentifier();
            (pid != own_pid).then_some(pid)
        })
    }

    fn activate_options() -> NSApplicationActivationOptions {
        if NSProcessInfo::processInfo()
            .operatingSystemVersion()
            .majorVersion
            >= 14
        {
            NSApplicationActivationOptions::empty()
        } else {
            #[allow(deprecated)]
            NSApplicationActivationOptions::ActivateIgnoringOtherApps
        }
    }

    /// Relinquishes AppKit key-window focus from Launch's non-activating panels back to the
    /// previously active application.
    ///
    /// Must run on the main thread *after* the launcher panel orders out. When another
    /// non-activating panel (such as the virtual notch) is visible on screen, AppKit transfers
    /// key-window status to that panel on `orderOut:` and keeps `NSApp.isActive() == true` even
    /// while `NSRunningApplication.currentApplication().isActive()` is `false` and the target app
    /// is still `frontmostApplication`. `NSApp.deactivate()` drops key status from Launch's panels
    /// without hiding other windows (Notch, Notes, Settings) and restores key focus to the target
    /// application so both synthetic ⌘V and typing work immediately.
    pub fn release_app_focus(target_pid: Option<i32>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        autoreleasepool(|_| {
            let ns_app = NSApplication::sharedApplication(mtm);
            let self_running_active = NSRunningApplication::currentApplication().isActive();
            let cur_front = frontmost_external_app_pid();

            if let Some(pid) = target_pid
                && (self_running_active || cur_front != Some(pid))
                && let Some(app) =
                    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                && !app.isTerminated()
            {
                if self_running_active
                    && NSProcessInfo::processInfo()
                        .operatingSystemVersion()
                        .majorVersion
                        >= 14
                {
                    ns_app.yieldActivationToApplication(&app);
                }
                let _ = app.activateWithOptions(activate_options());
            }

            if ns_app.isActive() {
                ns_app.deactivate();
            }
        });
    }

    /// Deactivates `NSApp` if it is currently active with no key window or a non-activating
    /// `NSPanel` key window (such as the collapsed virtual notch), leaving ordinary windows
    /// (Settings, Floating Notes) undisturbed.
    pub fn deactivate_if_panel_key() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        autoreleasepool(|_| {
            let ns_app = NSApplication::sharedApplication(mtm);
            if !ns_app.isActive() {
                return;
            }
            let panel_or_none = match ns_app.keyWindow() {
                None => true,
                Some(win) => win.downcast_ref::<NSPanel>().is_some(),
            };
            if panel_or_none {
                ns_app.deactivate();
            }
        });
    }

    pub fn activate_app_and_wait(target_pid: Option<i32>) {
        // Give Rune's Host::close() and on_close focus release a moment to order out the
        // floating panel and deactivate Launch's panels first.
        std::thread::sleep(Duration::from_millis(40));

        let (self_active, cur_front) = autoreleasepool(|_| {
            (
                NSRunningApplication::currentApplication().isActive(),
                frontmost_external_app_pid(),
            )
        });

        if self_active || (target_pid.is_some() && cur_front != target_pid) {
            let wait_pid = autoreleasepool(|_| {
                let mut wait_pid = None;
                if let Some(pid) = target_pid
                    && let Some(app) =
                        NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                    && !app.isTerminated()
                    && app.activateWithOptions(activate_options())
                {
                    wait_pid = Some(pid);
                }
                wait_pid
            });

            for _ in 0..15 {
                let ready = autoreleasepool(|_| {
                    !NSRunningApplication::currentApplication().isActive()
                        && (wait_pid.is_none() || frontmost_external_app_pid() == wait_pid)
                });
                if ready {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            std::thread::sleep(Duration::from_millis(50));
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn read_clipboard_text() -> Option<String> {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.stringForType(&NSString::from_str("public.utf8-plain-text"))
                .map(|s| s.to_string())
        })
    }

    pub fn snapshot_pasteboard() -> PasteboardSnapshot {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let Some(items) = pb.pasteboardItems() else {
                return Vec::new();
            };
            let mut snapshot = Vec::with_capacity(items.count());
            for i in 0..items.count() {
                let item = items.objectAtIndex(i);
                let types = item.types();
                let mut pairs = Vec::with_capacity(types.count());
                for t in 0..types.count() {
                    let uti = types.objectAtIndex(t);
                    if let Some(data) = item.dataForType(&uti) {
                        pairs.push((uti.to_string(), data.to_vec()));
                    }
                }
                if !pairs.is_empty() {
                    snapshot.push(pairs);
                }
            }
            snapshot
        })
    }

    pub fn restore_pasteboard(snapshot: &PasteboardSnapshot) {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            if snapshot.is_empty() {
                return;
            }
            let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
                Vec::with_capacity(snapshot.len());
            for pairs in snapshot {
                let item = NSPasteboardItem::new();
                let mut wrote_any = false;
                for (uti, bytes) in pairs {
                    if item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(uti)) {
                        wrote_any = true;
                    }
                }
                if wrote_any {
                    objects.push(ProtocolObject::from_retained(item));
                }
            }
            if !objects.is_empty() {
                let array = NSArray::from_retained_slice(&objects);
                let _ = pb.writeObjects(&array);
            }
        });
    }

    pub fn write_expanded_to_pasteboard(plain: &str, html: Option<&str>, transient: bool) -> bool {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let item = NSPasteboardItem::new();
            let ok = item.setString_forType(
                &NSString::from_str(plain),
                &NSString::from_str("public.utf8-plain-text"),
            );
            if !ok {
                return false;
            }
            if let Some(html_body) = html {
                let _ = item.setString_forType(
                    &NSString::from_str(html_body),
                    &NSString::from_str("public.html"),
                );
            }
            if transient {
                let empty = NSData::new();
                let _ = item.setData_forType(
                    &empty,
                    &NSString::from_str("org.nspasteboard.TransientType"),
                );
                let _ = item.setData_forType(
                    &empty,
                    &NSString::from_str("org.nspasteboard.AutoGeneratedType"),
                );
            }
            pb.clearContents();
            let proto: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(item);
            let array = NSArray::from_retained_slice(&[proto]);
            pb.writeObjects(&array)
        })
    }

    fn post_tagged_key(source: &CGEventSource, keycode: u16, flags: CGEventFlags, hold_ms: u64) {
        if let Ok(down) = CGEvent::new_keyboard_event(source.clone(), keycode, true) {
            down.set_flags(flags);
            down.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, LAUNCH_EVENT_TAG);
            down.post(CGEventTapLocation::Session);
        }
        if hold_ms > 0 {
            std::thread::sleep(Duration::from_millis(hold_ms));
        }
        if let Ok(up) = CGEvent::new_keyboard_event(source.clone(), keycode, false) {
            up.set_flags(flags);
            up.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, LAUNCH_EVENT_TAG);
            up.post(CGEventTapLocation::Session);
        }
    }

    pub fn expand_and_inject(
        rendered: RenderedSnippet,
        backspaces: usize,
        restore_clipboard: bool,
    ) {
        let _guard = ClipboardOpGuard::acquire();
        let snapshot = restore_clipboard.then(snapshot_pasteboard);
        if !write_expanded_to_pasteboard(
            &rendered.plain,
            rendered.html.as_deref(),
            restore_clipboard,
        ) {
            if let Some(snapshot) = &snapshot {
                restore_pasteboard(snapshot);
            }
            return;
        }

        let mut rewind_wait_ms: u64 = 0;
        if let Ok(source) = CGEventSource::new(CGEventSourceStateID::Private) {
            if backspaces > 0 {
                std::thread::sleep(Duration::from_millis(30));
                for i in 0..backspaces {
                    post_tagged_key(&source, KeyCode::DELETE, CGEventFlags::CGEventFlagNull, 3);
                    if i + 1 < backspaces {
                        std::thread::sleep(Duration::from_millis(3));
                    }
                }
                std::thread::sleep(Duration::from_millis(35));
            }

            post_tagged_key(
                &source,
                KeyCode::ANSI_V,
                CGEventFlags::CGEventFlagCommand,
                10,
            );

            if rendered.cursor_rewind_chars > 0 {
                std::thread::sleep(Duration::from_millis(80));
                rewind_wait_ms += 80;
                for i in 0..rendered.cursor_rewind_chars {
                    post_tagged_key(
                        &source,
                        KeyCode::LEFT_ARROW,
                        CGEventFlags::CGEventFlagNull,
                        3,
                    );
                    rewind_wait_ms += 3;
                    if i + 1 < rendered.cursor_rewind_chars {
                        std::thread::sleep(Duration::from_millis(2));
                        rewind_wait_ms += 2;
                    }
                }
            }
        }

        let pre_restore_ms = 350_u64.saturating_sub(rewind_wait_ms).max(200);
        std::thread::sleep(Duration::from_millis(pre_restore_ms));
        if let Some(snapshot) = &snapshot {
            restore_pasteboard(snapshot);
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn paste_rendered_delayed(
        rendered: RenderedSnippet,
        restore_clipboard: bool,
        target_pid: Option<i32>,
    ) {
        let _ = std::thread::Builder::new()
            .name("launch-snippet-paste".to_owned())
            .spawn(move || {
                activate_app_and_wait(target_pid);
                expand_and_inject(rendered, 0, restore_clipboard);
            });
    }

    pub fn keycode_to_input(keycode: u16, flags: CGEventFlags) -> KeyInput {
        if flags.intersects(
            CGEventFlags::CGEventFlagCommand
                | CGEventFlags::CGEventFlagControl
                | CGEventFlags::CGEventFlagAlternate,
        ) {
            return KeyInput::Reset;
        }

        match keycode {
            KeyCode::RETURN | KeyCode::ANSI_KEYPAD_ENTER => {
                return KeyInput::Delimiter(DelimiterKind::Return);
            }
            KeyCode::TAB => return KeyInput::Delimiter(DelimiterKind::Tab),
            KeyCode::SPACE => return KeyInput::Delimiter(DelimiterKind::Space),
            KeyCode::DELETE => return KeyInput::Backspace,
            _ => {}
        }

        let shift = flags.contains(CGEventFlags::CGEventFlagShift);
        let caps = flags.contains(CGEventFlags::CGEventFlagAlphaShift);
        let upper = shift ^ caps;

        let letter = match keycode {
            KeyCode::ANSI_A => Some(('a', 'A')),
            KeyCode::ANSI_B => Some(('b', 'B')),
            KeyCode::ANSI_C => Some(('c', 'C')),
            KeyCode::ANSI_D => Some(('d', 'D')),
            KeyCode::ANSI_E => Some(('e', 'E')),
            KeyCode::ANSI_F => Some(('f', 'F')),
            KeyCode::ANSI_G => Some(('g', 'G')),
            KeyCode::ANSI_H => Some(('h', 'H')),
            KeyCode::ANSI_I => Some(('i', 'I')),
            KeyCode::ANSI_J => Some(('j', 'J')),
            KeyCode::ANSI_K => Some(('k', 'K')),
            KeyCode::ANSI_L => Some(('l', 'L')),
            KeyCode::ANSI_M => Some(('m', 'M')),
            KeyCode::ANSI_N => Some(('n', 'N')),
            KeyCode::ANSI_O => Some(('o', 'O')),
            KeyCode::ANSI_P => Some(('p', 'P')),
            KeyCode::ANSI_Q => Some(('q', 'Q')),
            KeyCode::ANSI_R => Some(('r', 'R')),
            KeyCode::ANSI_S => Some(('s', 'S')),
            KeyCode::ANSI_T => Some(('t', 'T')),
            KeyCode::ANSI_U => Some(('u', 'U')),
            KeyCode::ANSI_V => Some(('v', 'V')),
            KeyCode::ANSI_W => Some(('w', 'W')),
            KeyCode::ANSI_X => Some(('x', 'X')),
            KeyCode::ANSI_Y => Some(('y', 'Y')),
            KeyCode::ANSI_Z => Some(('z', 'Z')),
            _ => None,
        };
        if let Some((lo, hi)) = letter {
            return KeyInput::Char(if upper { hi } else { lo });
        }

        let shifted_or_plain = match keycode {
            KeyCode::ANSI_0 => Some(('0', ')')),
            KeyCode::ANSI_1 => Some(('1', '!')),
            KeyCode::ANSI_2 => Some(('2', '@')),
            KeyCode::ANSI_3 => Some(('3', '#')),
            KeyCode::ANSI_4 => Some(('4', '$')),
            KeyCode::ANSI_5 => Some(('5', '%')),
            KeyCode::ANSI_6 => Some(('6', '^')),
            KeyCode::ANSI_7 => Some(('7', '&')),
            KeyCode::ANSI_8 => Some(('8', '*')),
            KeyCode::ANSI_9 => Some(('9', '(')),
            KeyCode::ANSI_MINUS => Some(('-', '_')),
            KeyCode::ANSI_EQUAL => Some(('=', '+')),
            KeyCode::ANSI_LEFT_BRACKET => Some(('[', '{')),
            KeyCode::ANSI_RIGHT_BRACKET => Some((']', '}')),
            KeyCode::ANSI_BACKSLASH => Some(('\\', '|')),
            KeyCode::ANSI_SEMICOLON => Some((';', ':')),
            KeyCode::ANSI_QUOTE => Some(('\'', '"')),
            KeyCode::ANSI_COMMA => Some((',', '<')),
            KeyCode::ANSI_PERIOD => Some(('.', '>')),
            KeyCode::ANSI_SLASH => Some(('/', '?')),
            KeyCode::ANSI_GRAVE => Some(('`', '~')),
            KeyCode::ANSI_KEYPAD_0 => Some(('0', '0')),
            KeyCode::ANSI_KEYPAD_1 => Some(('1', '1')),
            KeyCode::ANSI_KEYPAD_2 => Some(('2', '2')),
            KeyCode::ANSI_KEYPAD_3 => Some(('3', '3')),
            KeyCode::ANSI_KEYPAD_4 => Some(('4', '4')),
            KeyCode::ANSI_KEYPAD_5 => Some(('5', '5')),
            KeyCode::ANSI_KEYPAD_6 => Some(('6', '6')),
            KeyCode::ANSI_KEYPAD_7 => Some(('7', '7')),
            KeyCode::ANSI_KEYPAD_8 => Some(('8', '8')),
            KeyCode::ANSI_KEYPAD_9 => Some(('9', '9')),
            KeyCode::ANSI_KEYPAD_DECIMAL => Some(('.', '.')),
            KeyCode::ANSI_KEYPAD_MULTIPLY => Some(('*', '*')),
            KeyCode::ANSI_KEYPAD_PLUS => Some(('+', '+')),
            KeyCode::ANSI_KEYPAD_DIVIDE => Some(('/', '/')),
            KeyCode::ANSI_KEYPAD_MINUS => Some(('-', '-')),
            KeyCode::ANSI_KEYPAD_EQUAL => Some(('=', '=')),
            _ => None,
        };
        if let Some((plain, shifted)) = shifted_or_plain {
            return KeyInput::Char(if shift { shifted } else { plain });
        }

        KeyInput::Reset
    }

    pub struct KeywordExpander {
        table: Arc<RwLock<KeywordTable>>,
        options: Arc<RwLock<(SnippetExpandTrigger, bool)>>,
        suppressed: Arc<AtomicBool>,
        status: ExpansionStatus,
        stop_flag: Option<Arc<AtomicBool>>,
        runloop: Option<Arc<Mutex<Option<CFRunLoop>>>>,
        input_tx: Option<mpsc::Sender<KeyInput>>,
        tap_thread: Option<JoinHandle<()>>,
        worker_thread: Option<JoinHandle<()>>,
    }

    impl Default for KeywordExpander {
        fn default() -> Self {
            Self::new()
        }
    }

    impl KeywordExpander {
        pub fn new() -> Self {
            Self {
                table: Arc::new(RwLock::new(KeywordTable::default())),
                options: Arc::new(RwLock::new((SnippetExpandTrigger::AfterDelimiter, true))),
                suppressed: Arc::new(AtomicBool::new(false)),
                status: ExpansionStatus::IdleNoKeywords,
                stop_flag: None,
                runloop: None,
                input_tx: None,
                tap_thread: None,
                worker_thread: None,
            }
        }

        pub fn status(&self) -> ExpansionStatus {
            self.status
        }

        pub fn set_suppressed(&self, suppressed: bool) {
            let was = self.suppressed.swap(suppressed, Ordering::AcqRel);
            if suppressed
                && !was
                && let Some(tx) = &self.input_tx
            {
                let _ = tx.send(KeyInput::Reset);
            }
        }

        pub fn is_running(&self) -> bool {
            self.tap_thread.as_ref().is_some_and(|h| !h.is_finished())
                && self
                    .worker_thread
                    .as_ref()
                    .is_some_and(|h| !h.is_finished())
        }

        pub fn sync(
            &mut self,
            snippets: &[Snippet],
            enabled: bool,
            expand_trigger: SnippetExpandTrigger,
            restore_clipboard: bool,
            on_expand: Arc<dyn Fn(&str) + Send + Sync>,
        ) {
            let next_table = KeywordTable::build_from_snippets(snippets);
            if let Ok(mut guard) = self.table.write() {
                *guard = next_table;
            }
            if let Ok(mut guard) = self.options.write() {
                *guard = (expand_trigger, restore_clipboard);
            }

            if !enabled {
                self.stop();
                self.status = ExpansionStatus::Paused;
                return;
            }

            let is_empty = self.table.read().map_or(true, |t| t.is_empty());
            if is_empty {
                self.stop();
                self.status = ExpansionStatus::IdleNoKeywords;
                return;
            }

            if !has_input_monitoring_access() {
                self.stop();
                self.status = ExpansionStatus::NeedsInputMonitoring;
                return;
            }

            if !has_post_event_access() {
                self.stop();
                self.status = ExpansionStatus::NeedsAccessibility;
                return;
            }

            if self.is_running() {
                self.status = ExpansionStatus::Active;
                return;
            }

            if self.tap_thread.is_some() || self.worker_thread.is_some() {
                self.stop();
            }

            let stop_flag = Arc::new(AtomicBool::new(false));
            let runloop_slot: Arc<Mutex<Option<CFRunLoop>>> = Arc::new(Mutex::new(None));
            let (tx, rx) = mpsc::channel::<KeyInput>();
            let tx_for_store = tx.clone();
            let table_for_worker = Arc::clone(&self.table);
            let options_for_worker = Arc::clone(&self.options);

            let worker = std::thread::Builder::new()
                .name("launch-snippet-worker".to_owned())
                .spawn(move || {
                    let mut engine = KeywordEngine::new();
                    let empty_args = HashMap::new();
                    while let Ok(input) = rx.recv() {
                        let (trigger, restore) = options_for_worker
                            .read()
                            .map_or((SnippetExpandTrigger::AfterDelimiter, true), |o| *o);
                        let matched = {
                            let Ok(table) = table_for_worker.read() else {
                                continue;
                            };
                            engine.feed_with_trigger(input, &table, trigger, Instant::now())
                        };
                        let Some(hit) = matched else {
                            continue;
                        };
                        if !has_post_event_access() {
                            continue;
                        }
                        let now = ZonedDateTime::now();
                        let clipboard = read_clipboard_text();
                        let ctx = TemplateContext {
                            now: &now,
                            clipboard: clipboard.as_deref(),
                            arguments: &empty_args,
                        };
                        let rendered = render_template(&hit.content, &ctx);
                        on_expand(&hit.snippet_id);
                        expand_and_inject(rendered, hit.backspaces, restore);
                    }
                });
            let Ok(worker_handle) = worker else {
                self.status = ExpansionStatus::NeedsInputMonitoring;
                return;
            };

            let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
            let stop_tap = Arc::clone(&stop_flag);
            let rl_tap = Arc::clone(&runloop_slot);
            let suppressed_for_tap = Arc::clone(&self.suppressed);

            let tap = std::thread::Builder::new()
                .name("launch-snippet-tap".to_owned())
                .spawn(move || {
                    let mut ready_once = Some(ready_tx);
                    let mut consecutive_errs = 0u32;
                    while !stop_tap.load(Ordering::Acquire) {
                        let tx_cb = tx.clone();
                        let stop_cb = Arc::clone(&stop_tap);
                        let suppressed_cb = Arc::clone(&suppressed_for_tap);
                        let rl_inner = Arc::clone(&rl_tap);
                        let stop_inner = Arc::clone(&stop_tap);
                        let mut notified = false;
                        let res = CGEventTap::with_enabled(
                            CGEventTapLocation::Session,
                            CGEventTapPlacement::HeadInsertEventTap,
                            CGEventTapOptions::ListenOnly,
                            vec![
                                CGEventType::KeyDown,
                                CGEventType::LeftMouseDown,
                                CGEventType::RightMouseDown,
                            ],
                            move |_proxy, etype, ev| {
                                match etype {
                                    CGEventType::TapDisabledByTimeout
                                    | CGEventType::TapDisabledByUserInput => {
                                        if !stop_cb.load(Ordering::Acquire) {
                                            CFRunLoop::get_current().stop();
                                        }
                                        return CallbackResult::Keep;
                                    }
                                    CGEventType::LeftMouseDown | CGEventType::RightMouseDown => {
                                        let _ = tx_cb.send(KeyInput::Reset);
                                        return CallbackResult::Keep;
                                    }
                                    CGEventType::KeyDown => {}
                                    _ => return CallbackResult::Keep,
                                }
                                if ev.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA)
                                    == LAUNCH_EVENT_TAG
                                {
                                    return CallbackResult::Keep;
                                }
                                if ev.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT)
                                    != 0
                                {
                                    return CallbackResult::Keep;
                                }
                                if suppressed_cb.load(Ordering::Acquire)
                                    || autoreleasepool(|_| {
                                        NSRunningApplication::currentApplication().isActive()
                                    })
                                {
                                    return CallbackResult::Keep;
                                }
                                let keycode = ev
                                    .get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE)
                                    as u16;
                                let flags = ev.get_flags();
                                let _ = tx_cb.send(keycode_to_input(keycode, flags));
                                CallbackResult::Keep
                            },
                            || {
                                let rl = CFRunLoop::get_current();
                                if let Ok(mut guard) = rl_inner.lock() {
                                    *guard = Some(rl);
                                }
                                if let Some(ch) = ready_once.take() {
                                    notified = true;
                                    let _ = ch.send(true);
                                }
                                if !stop_inner.load(Ordering::Acquire) {
                                    CFRunLoop::run_current();
                                }
                                if let Ok(mut guard) = rl_inner.lock() {
                                    *guard = None;
                                }
                            },
                        );

                        if res.is_err() {
                            if !notified && let Some(ch) = ready_once.take() {
                                let _ = ch.send(false);
                                break;
                            }
                            consecutive_errs += 1;
                            if consecutive_errs > 5 {
                                break;
                            }
                            const BACKOFF_MS: [u64; 5] = [100, 250, 500, 1_000, 2_000];
                            let delay = BACKOFF_MS[(consecutive_errs as usize - 1).min(4)];
                            let mut elapsed = 0;
                            while elapsed < delay && !stop_tap.load(Ordering::Acquire) {
                                std::thread::sleep(Duration::from_millis(50));
                                elapsed += 50;
                            }
                            continue;
                        }
                        consecutive_errs = 0;
                        if !stop_tap.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                });

            let Ok(tap_handle) = tap else {
                drop(tx_for_store);
                let _ = worker_handle.join();
                self.status = ExpansionStatus::NeedsInputMonitoring;
                return;
            };

            let started = ready_rx
                .recv_timeout(Duration::from_secs(1))
                .unwrap_or(false);
            if !started {
                stop_flag.store(true, Ordering::Release);
                drop(tx_for_store);
                let _ = tap_handle.join();
                let _ = worker_handle.join();
                self.status = ExpansionStatus::NeedsInputMonitoring;
                return;
            }

            self.stop_flag = Some(stop_flag);
            self.runloop = Some(runloop_slot);
            self.input_tx = Some(tx_for_store);
            self.tap_thread = Some(tap_handle);
            self.worker_thread = Some(worker_handle);
            self.status = ExpansionStatus::Active;
        }

        pub fn stop(&mut self) {
            self.input_tx = None;
            if let Some(flag) = self.stop_flag.take() {
                flag.store(true, Ordering::Release);
            }
            if let Some(rl_slot) = self.runloop.take()
                && let Ok(guard) = rl_slot.lock()
                && let Some(rl) = guard.as_ref()
            {
                rl.stop();
            }
            if let Some(tap) = self.tap_thread.take() {
                let _ = tap.join();
            }
            if let Some(worker) = self.worker_thread.take() {
                let _ = worker.join();
            }
            if matches!(self.status, ExpansionStatus::Active) {
                self.status = ExpansionStatus::IdleNoKeywords;
            }
        }
    }

    impl Drop for KeywordExpander {
        fn drop(&mut self) {
            self.stop();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::sync::Arc;

    use launch_core::SnippetExpandTrigger;

    use super::ExpansionStatus;
    use crate::Snippet;
    use crate::template::RenderedSnippet;

    pub fn has_input_monitoring_access() -> bool {
        false
    }

    pub fn request_input_monitoring_access() -> bool {
        false
    }

    /// Windows has no Accessibility permission: any app may send keys to normal windows (an
    /// elevated target is checked per paste).
    pub fn has_post_event_access() -> bool {
        cfg!(target_os = "windows")
    }

    pub fn request_post_event_access() -> bool {
        cfg!(target_os = "windows")
    }

    /// Windows: the foreground window (as an `i32`, see `launch_macos_ffi::foreground`) when
    /// it isn't Launch's own.
    pub fn frontmost_external_app_pid() -> Option<i32> {
        #[cfg(target_os = "windows")]
        {
            launch_macos_ffi::foreground::foreground_window()
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Windows: gives the window the user was in the focus back.
    #[allow(unused_variables)]
    pub fn release_app_focus(target_pid: Option<i32>) {
        #[cfg(target_os = "windows")]
        if let Some(window) = target_pid {
            let _ = launch_macos_ffi::foreground::focus_window(window);
        }
    }

    pub fn deactivate_if_panel_key() {}

    pub fn activate_app_and_wait(_target_pid: Option<i32>) {}

    /// Windows: the clipboard's text (`CF_UNICODETEXT`), for `{clipboard}` placeholders.
    pub fn read_clipboard_text() -> Option<String> {
        #[cfg(target_os = "windows")]
        {
            const CF_UNICODETEXT: u32 = 13;
            let bytes = launch_macos_ffi::clipboard::read(|formats, read| {
                formats
                    .iter()
                    .any(|f| f.id == CF_UNICODETEXT)
                    .then(|| read(CF_UNICODETEXT, 4 * 1024 * 1024))
                    .flatten()
            })??;
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .take_while(|u| *u != 0)
                .collect();
            Some(String::from_utf16_lossy(&units)).filter(|s| !s.is_empty())
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    pub fn write_expanded_to_pasteboard(
        _plain: &str,
        _html: Option<&str>,
        _transient: bool,
    ) -> bool {
        false
    }

    pub fn paste_rendered_delayed(
        _rendered: RenderedSnippet,
        _restore_clipboard: bool,
        _target_pid: Option<i32>,
    ) {
    }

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

        pub fn set_suppressed(&self, _suppressed: bool) {}

        pub fn is_running(&self) -> bool {
            false
        }

        pub fn sync(
            &mut self,
            snippets: &[Snippet],
            enabled: bool,
            _expand_trigger: SnippetExpandTrigger,
            _restore_clipboard: bool,
            _on_expand: Arc<dyn Fn(&str) + Send + Sync>,
        ) {
            let has_kw = snippets.iter().any(|s| !s.keyword.trim().is_empty());
            self.status = if !enabled {
                ExpansionStatus::Paused
            } else if has_kw {
                ExpansionStatus::NeedsInputMonitoring
            } else {
                ExpansionStatus::IdleNoKeywords
            };
        }

        pub fn stop(&mut self) {}
    }
}

pub use imp::{
    KeywordExpander, activate_app_and_wait, deactivate_if_panel_key, frontmost_external_app_pid,
    has_input_monitoring_access, has_post_event_access, paste_rendered_delayed,
    read_clipboard_text, release_app_focus, request_input_monitoring_access,
    request_post_event_access, write_expanded_to_pasteboard,
};
