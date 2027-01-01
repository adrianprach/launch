//! Quick AI: OpenAI-compatible SSE streaming chat and local conversation browser.
//!
//! Layout mirrors Raycast Quick AI (Ask AI `Tab` in root search, prompt card + streamed
//! Markdown reply + follow-up input, plus a two-pane conversation history browser with pinning
//! and retention pruning).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use launch_ai::{
    AiConversation, AiConversationStore, AiTurn, ChatMessage, derive_title, format_relative_age,
    load_api_key, now_unix_secs, sample_conversations, stream_chat_completion,
};
use nucleo_matcher::{Config, Matcher};
use rune::{
    Align, Color, El, Family, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row,
    spacer, text, text_input,
};

use rune_kit::{Markdown, MarkdownStyle};

use crate::icons::{self, Glyph};
use crate::theme::Palette;
use crate::{
    Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, is_cmd_shift_char,
    is_nav_down, is_nav_up, render_keycap,
};

/// Icon tile colour slot for Quick AI (purple/indigo-adjacent slot in Launch's 6-slot palette).
pub(crate) const AI_TILE: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AiSubview {
    #[default]
    Chat,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AiHistoryFilter {
    #[default]
    All,
    Pinned,
}

impl AiHistoryFilter {
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::All => Self::Pinned,
            Self::Pinned => Self::All,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Pinned => "Pinned",
        }
    }
}

struct ActiveStream {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

/// Launcher-side state for `LauncherMode::QuickAi` (lives in `Launcher::ai`).
pub(crate) struct AiUi {
    pub(crate) subview: AiSubview,
    pub(crate) store: Arc<Mutex<AiConversationStore>>,
    pub(crate) input: TextEdit,
    pub(crate) active: Option<AiConversation>,
    streaming: Option<ActiveStream>,
    next_generation: u64,
    pub(crate) history_query: TextEdit,
    pub(crate) history_filtered: Vec<usize>,
    pub(crate) history_picked: usize,
    pub(crate) history_filter: AiHistoryFilter,
    pub(crate) flash: Option<String>,
    /// Text the next question is about (from Clipboard History), shown above the thread and
    /// sent with the next prompt.
    pub(crate) pending_context: Option<String>,
    matcher: RefCell<Matcher>,
    thread_scroll: crate::TextScroll,
}

impl Default for AiUi {
    fn default() -> Self {
        Self::new(Arc::new(Mutex::new(AiConversationStore::in_memory(
            Vec::new(),
        ))))
    }
}

impl AiUi {
    #[cfg(test)]
    pub(crate) fn scrolled(&self) -> f32 {
        self.thread_scroll.0.get()
    }

    pub(crate) fn new(store: Arc<Mutex<AiConversationStore>>) -> Self {
        let initial_filtered = {
            let guard = store.lock().unwrap_or_else(|e| e.into_inner());
            (0..guard.len()).collect()
        };
        Self {
            subview: AiSubview::Chat,
            store,
            input: TextEdit::default(),
            active: None,
            streaming: None,
            next_generation: 0,
            history_query: TextEdit::default(),
            history_filtered: initial_filtered,
            history_picked: 0,
            history_filter: AiHistoryFilter::All,
            flash: None,
            pending_context: None,
            matcher: RefCell::new(Matcher::new(Config::DEFAULT)),
            thread_scroll: crate::TextScroll::default(),
        }
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.streaming.is_some()
    }

    pub(crate) fn cancel_stream(&mut self) {
        if let Some(stream) = self.streaming.take() {
            stream.cancel.store(true, Ordering::Release);
        }
    }

    pub(crate) fn clear_focus(&mut self) {
        self.input.focused = false;
        self.history_query.focused = false;
    }

    pub(crate) fn reset_view(&mut self) {
        self.cancel_stream();
        self.subview = AiSubview::Chat;
        self.input.clear();
        self.input.focused = false;
        self.active = None;
        self.history_query.clear();
        self.history_query.focused = false;
        self.history_picked = 0;
        self.history_filter = AiHistoryFilter::All;
        self.flash = None;
    }
}

fn ai_now_secs(s: &Launcher) -> i64 {
    s.fixed_now
        .as_ref()
        .map_or_else(now_unix_secs, |dt| dt.timestamp().as_second())
}

fn active_model_name(s: &Launcher) -> String {
    let trimmed = s.prefs.ai.model.trim();
    if trimmed.is_empty() {
        let fallback = s.prefs.ai.provider.default_model();
        if fallback.is_empty() {
            "custom-model".to_owned()
        } else {
            fallback.to_owned()
        }
    } else {
        trimmed.to_owned()
    }
}

impl Launcher {
    pub(crate) fn enter_ai_mode(
        &mut self,
        initial_prompt: Option<String>,
        mut tx: Option<&mut Tx>,
    ) {
        self.mode = LauncherMode::QuickAi;
        self.ai.subview = AiSubview::Chat;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.ai.flash = None;
        if let Some(prompt) = initial_prompt {
            self.ai.cancel_stream();
            self.ai.active = None;
            self.ai.input.clear();
            self.submit_ai_prompt(prompt, tx.as_deref_mut());
        }
        self.ai.input.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ai-input", false);
        }
    }

    pub(crate) fn enter_ai_history_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::QuickAi;
        self.ai.subview = AiSubview::History;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.ai.flash = None;
        self.ai.history_query.focused = true;
        self.ai.history_picked = 0;
        self.recompute_ai_history_filter();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ai-history-query", false);
        }
    }

    pub(crate) fn exit_ai_mode(&mut self, tx: Option<&mut Tx>) {
        if self.ai.is_streaming() {
            self.ai.cancel_stream();
            self.persist_active_ai_conversation();
        }
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.ai.flash = None;
        self.ai.pending_context = None;
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Launches Quick AI directly from root search using the current query (`Tab` or Ask AI pill).
    pub(crate) fn ask_ai_from_root(&mut self, tx: &mut Tx) {
        let prompt = self.query.text.trim().to_owned();
        if prompt.is_empty() {
            return;
        }
        self.query.clear();
        self.recompute_filter_sync();
        self.enter_ai_mode(Some(prompt), Some(tx));
    }

    /// Opens Quick AI on a new chat about `text` (a Clipboard History entry): with a preset
    /// it sends right away, otherwise the text waits above the field for a question.
    pub(crate) fn ask_ai_about_text(&mut self, text: &str, preset: Option<usize>, tx: &mut Tx) {
        let context = clip_context(text);
        if context.trim().is_empty() {
            return;
        }
        self.enter_ai_mode(None, Some(&mut *tx));
        self.new_ai_chat(Some(&mut *tx));
        self.ai.pending_context = Some(context);
        if let Some(preset) = preset.and_then(|i| self.prefs.ai.presets.get(i)).cloned() {
            self.submit_ai_prompt(preset.prompt, Some(&mut *tx));
        }
        self.sync_window_size(tx);
    }

    pub(crate) fn new_ai_chat(&mut self, tx: Option<&mut Tx>) {
        self.ai.cancel_stream();
        self.ai.active = None;
        self.ai.input.clear();
        self.ai.flash = None;
        self.ai.pending_context = None;
        self.ai.subview = AiSubview::Chat;
        self.clear_all_field_focus();
        self.ai.input.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ai-input", false);
        }
    }

    pub(crate) fn submit_ai_prompt(&mut self, prompt: String, tx: Option<&mut Tx>) {
        let trimmed = prompt.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        self.ai.cancel_stream();
        self.ai.flash = None;
        let now = ai_now_secs(self);
        let model = active_model_name(self);

        let messages = {
            let mut conv = self.ai.active.take().unwrap_or_else(|| {
                let id = self
                    .ai
                    .store
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .fresh_id(now);
                AiConversation {
                    id,
                    title: derive_title(&trimmed),
                    model: model.clone(),
                    pinned: false,
                    turns: Vec::new(),
                    created_at_secs: now,
                    updated_at_secs: now,
                }
            });
            let mut msgs = Vec::new();
            let sys = self.prefs.ai.system_prompt.trim();
            if !sys.is_empty() {
                msgs.push(ChatMessage {
                    role: "system".to_owned(),
                    content: sys.to_owned(),
                });
            }
            for turn in &conv.turns {
                msgs.push(ChatMessage {
                    role: "user".to_owned(),
                    content: turn.request_content(),
                });
                if !turn.response.trim().is_empty() {
                    msgs.push(ChatMessage {
                        role: "assistant".to_owned(),
                        content: turn.response.clone(),
                    });
                }
            }
            let context = self.ai.pending_context.take();
            msgs.push(ChatMessage {
                role: "user".to_owned(),
                content: launch_ai::prompt_with_context(&trimmed, context.as_deref()),
            });

            conv.model = model.clone();
            conv.updated_at_secs = now;
            conv.turns.push(AiTurn {
                context,
                prompt: trimmed,
                response: String::new(),
                model: model.clone(),
                error: None,
                created_at_secs: now,
            });
            self.ai.active = Some(conv);
            msgs
        };

        self.ai.input.clear();
        self.ai.input.focused = true;
        if let Some(tx) = tx {
            tx.focus_when_shown("ai-input", false);
        }

        if !self.prefs.ai.enabled {
            self.set_last_turn_error(
                "Quick AI is off. Turn it on in Settings → Quick AI to send requests.",
            );
            return;
        }

        let base_url = self.prefs.ai.effective_base_url();
        if let Err(err) = launch_ai::build_chat_url(&base_url) {
            self.set_last_turn_error(&err);
            return;
        }
        if self.prefs.ai.model.trim().is_empty()
            && self.prefs.ai.provider.default_model().is_empty()
        {
            self.set_last_turn_error("Set a model name in Settings → Quick AI.");
            return;
        }
        let api_key = if !self.data_dir.as_os_str().is_empty() {
            load_api_key(&self.data_dir)
        } else {
            String::new()
        };
        if self.prefs.ai.provider.requires_api_key() && api_key.trim().is_empty() {
            self.set_last_turn_error(&format!(
                "Add your {} API key in Settings → Quick AI.",
                self.prefs.ai.provider.label()
            ));
            return;
        }

        self.ai.next_generation = self.ai.next_generation.wrapping_add(1);
        let generation = self.ai.next_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ai.streaming = Some(ActiveStream {
            generation,
            cancel: Arc::clone(&cancel),
        });

        if !self.use_latest || cfg!(test) || rune::is_headless() {
            return;
        }

        let handle = self.me.clone();
        let spawned = std::thread::Builder::new()
            .name("launch-ai-stream".to_owned())
            .spawn(move || {
                let delta_handle = handle.clone();
                let res = stream_chat_completion(
                    &base_url,
                    &api_key,
                    &model,
                    &messages,
                    &cancel,
                    move |chunk| {
                        delta_handle.update(move |s, _| s.on_ai_delta(generation, chunk));
                    },
                );
                handle.update(move |s, _| s.on_ai_finished(generation, res));
            });
        if let Err(err) = spawned {
            self.ai.streaming = None;
            self.set_last_turn_error(&format!("Could not start request thread: {err}"));
        }
    }

    fn set_last_turn_error(&mut self, msg: &str) {
        if let Some(conv) = &mut self.ai.active
            && let Some(last) = conv.turns.last_mut()
        {
            last.error = Some(msg.to_owned());
        }
    }

    pub(crate) fn on_ai_delta(&mut self, generation: u64, delta: String) {
        if !self
            .ai
            .streaming
            .as_ref()
            .is_some_and(|st| st.generation == generation)
        {
            return;
        }
        if let Some(conv) = &mut self.ai.active
            && let Some(last) = conv.turns.last_mut()
        {
            last.response.push_str(&delta);
        }
    }

    pub(crate) fn on_ai_finished(&mut self, generation: u64, result: Result<(), String>) {
        if !self
            .ai
            .streaming
            .as_ref()
            .is_some_and(|st| st.generation == generation)
        {
            return;
        }
        self.ai.streaming = None;
        let now = ai_now_secs(self);
        if let Some(conv) = &mut self.ai.active {
            conv.updated_at_secs = now;
            if let Err(err) = result
                && let Some(last) = conv.turns.last_mut()
            {
                last.error = Some(err);
            }
        }
        self.persist_active_ai_conversation();
    }

    pub(crate) fn stop_ai_stream(&mut self) {
        if !self.ai.is_streaming() {
            return;
        }
        self.ai.cancel_stream();
        self.persist_active_ai_conversation();
        self.ai.flash = Some("Stopped".to_owned());
    }

    pub(crate) fn retry_last_ai_turn(&mut self, tx: Option<&mut Tx>) {
        let Some(conv) = &mut self.ai.active else {
            return;
        };
        let Some(last) = conv.turns.pop() else {
            return;
        };
        if conv.turns.is_empty() && !conv.pinned {
            self.ai.active = None;
        }
        self.submit_ai_prompt(last.prompt, tx);
    }

    fn persist_active_ai_conversation(&mut self) {
        let Some(conv) = self.ai.active.clone() else {
            return;
        };
        if !self.prefs.ai.save_history && !conv.pinned {
            return;
        }
        let now = ai_now_secs(self);
        let should_store = {
            let store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
            conv.pinned
                || store.get(&conv.id).is_some()
                || conv.turns.iter().any(|t| !t.response.trim().is_empty())
        };
        if !should_store {
            return;
        }
        {
            let mut store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
            store.upsert(conv, now);
        }
        self.ai_revision.fetch_add(1, Ordering::AcqRel);
        self.seen_ai_revision = self.ai_revision.load(Ordering::Acquire);
        self.recompute_ai_history_filter();
    }

    pub(crate) fn recompute_ai_history_filter(&mut self) {
        let pinned_only = self.ai.history_filter == AiHistoryFilter::Pinned;
        let query = self.ai.history_query.text.clone();
        let filtered = {
            let store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
            let mut matcher = self.ai.matcher.borrow_mut();
            store.search(&mut matcher, &query, pinned_only)
        };
        self.ai.history_filtered = filtered;
        let max_idx = self.ai.history_filtered.len().saturating_sub(1);
        self.ai.history_picked = self.ai.history_picked.min(max_idx);
    }

    fn picked_history_conversation(&self) -> Option<AiConversation> {
        let idx = *self.ai.history_filtered.get(self.ai.history_picked)?;
        let store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
        store.conversations().get(idx).cloned()
    }

    pub(crate) fn select_history_conversation_by_id(&mut self, id: &str) -> bool {
        let store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
        let pos = self
            .ai
            .history_filtered
            .iter()
            .position(|&idx| store.conversations().get(idx).is_some_and(|c| c.id == id));
        if let Some(pos) = pos {
            self.ai.history_picked = pos;
            true
        } else {
            false
        }
    }

    pub(crate) fn open_picked_ai_conversation(&mut self, tx: Option<&mut Tx>) {
        let Some(conv) = self.picked_history_conversation() else {
            return;
        };
        self.ai.cancel_stream();
        self.ai.active = Some(conv);
        self.ai.input.clear();
        self.ai.flash = None;
        self.ai.subview = AiSubview::Chat;
        self.clear_all_field_focus();
        self.ai.input.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("ai-input", false);
        }
    }

    pub(crate) fn toggle_pin_ai_conversation(&mut self) {
        match self.ai.subview {
            AiSubview::Chat => {
                let Some(conv) = &mut self.ai.active else {
                    return;
                };
                conv.pinned = !conv.pinned;
                let pinned = conv.pinned;
                let conv_copy = conv.clone();
                let now = ai_now_secs(self);
                {
                    let mut store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
                    store.upsert(conv_copy, now);
                }
                self.ai_revision.fetch_add(1, Ordering::AcqRel);
                self.seen_ai_revision = self.ai_revision.load(Ordering::Acquire);
                self.recompute_ai_history_filter();
                self.ai.flash = Some(if pinned {
                    "Pinned conversation".to_owned()
                } else {
                    "Unpinned conversation".to_owned()
                });
            }
            AiSubview::History => {
                let Some(conv) = self.picked_history_conversation() else {
                    return;
                };
                let pinned = {
                    let mut store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
                    store.toggle_pin(&conv.id)
                };
                if let Some(pinned) = pinned {
                    if let Some(active) = &mut self.ai.active
                        && active.id == conv.id
                    {
                        active.pinned = pinned;
                    }
                    self.ai_revision.fetch_add(1, Ordering::AcqRel);
                    self.seen_ai_revision = self.ai_revision.load(Ordering::Acquire);
                    self.recompute_ai_history_filter();
                    let _ = self.select_history_conversation_by_id(&conv.id);
                    self.ai.flash = Some(if pinned {
                        "Pinned conversation".to_owned()
                    } else {
                        "Unpinned conversation".to_owned()
                    });
                }
            }
        }
    }

    pub(crate) fn delete_ai_conversation(&mut self, tx: Option<&mut Tx>) {
        let target_id = match self.ai.subview {
            AiSubview::Chat => {
                self.ai.cancel_stream();
                self.ai.active.take().map(|c| c.id)
            }
            AiSubview::History => self.picked_history_conversation().map(|c| c.id),
        };
        let Some(id) = target_id else {
            return;
        };
        if self.ai.active.as_ref().is_some_and(|c| c.id == id) {
            self.ai.cancel_stream();
            self.ai.active = None;
        }
        {
            let mut store = self.ai.store.lock().unwrap_or_else(|e| e.into_inner());
            store.delete(&id);
        }
        self.ai_revision.fetch_add(1, Ordering::AcqRel);
        self.seen_ai_revision = self.ai_revision.load(Ordering::Acquire);
        self.recompute_ai_history_filter();
        self.ai.flash = Some("Deleted conversation".to_owned());
        self.refocus_active_input(tx);
    }

    fn current_view_conversation(&self) -> Option<AiConversation> {
        match self.ai.subview {
            AiSubview::Chat => self.ai.active.clone(),
            AiSubview::History => self.picked_history_conversation(),
        }
    }

    pub(crate) fn copy_ai_answer(&mut self, tx: &mut Tx) {
        let Some(conv) = self.current_view_conversation() else {
            return;
        };
        let Some(answer) = conv.last_response() else {
            return;
        };
        tx.copy(answer);
        self.ai.flash = Some("Copied answer".to_owned());
    }

    pub(crate) fn copy_ai_conversation(&mut self, tx: &mut Tx) {
        let Some(conv) = self.current_view_conversation() else {
            return;
        };
        let md = conv.to_markdown();
        if md.is_empty() {
            return;
        }
        tx.copy(md);
        self.ai.flash = Some("Copied conversation".to_owned());
    }

    pub(crate) fn open_ai_settings(&mut self) {
        self.open_settings_at(crate::settings::SettingsSection::Ai);
    }

    /// Opens the Settings window on `section`.
    pub(crate) fn open_settings_at(&mut self, section: crate::settings::SettingsSection) {
        self.settings.update(move |st, _| {
            st.ui.section = section;
            st.ui.open_dropdown = None;
        });
        self.settings.open();
        self.settings.focus();
    }

    pub(crate) fn set_ai_history_filter(&mut self, filter: AiHistoryFilter) {
        self.ai.history_filter = filter;
        self.ai.history_picked = 0;
        self.recompute_ai_history_filter();
    }

    pub(crate) fn primary_ai_chat_action(&mut self, tx: &mut Tx) {
        let text = self.ai.input.text.trim().to_owned();
        if !text.is_empty() {
            self.submit_ai_prompt(text, Some(tx));
        } else if self.ai.is_streaming() {
            self.stop_ai_stream();
        } else if self
            .ai
            .active
            .as_ref()
            .and_then(|c| c.turns.last())
            .is_some_and(|t| t.error.is_some())
        {
            if !self.prefs.ai.enabled {
                self.open_ai_settings();
            } else {
                self.retry_last_ai_turn(Some(tx));
            }
        } else if self
            .ai
            .active
            .as_ref()
            .and_then(AiConversation::last_response)
            .is_some()
        {
            self.copy_ai_answer(tx);
        } else if !self.prefs.ai.enabled {
            self.open_ai_settings();
        }
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

pub(crate) fn ai_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    match s.ai.subview {
        AiSubview::Chat => {
            if s.ai.is_streaming() {
                actions.push(PanelActionItem {
                    id: PanelActionId::AiStop,
                    group: 0,
                    label: "Stop Response".to_owned(),
                    keycaps: &["Esc"],
                    destructive: false,
                });
            }
            if let Some(conv) = &s.ai.active {
                if conv.last_response().is_some() {
                    actions.push(PanelActionItem {
                        id: PanelActionId::AiCopyAnswer,
                        group: 0,
                        label: "Copy Last Answer".to_owned(),
                        keycaps: &["⌘", "C"],
                        destructive: false,
                    });
                }
                if !conv.turns.is_empty() {
                    actions.push(PanelActionItem {
                        id: PanelActionId::AiCopyConversation,
                        group: 0,
                        label: "Copy Conversation".to_owned(),
                        keycaps: &["⌘", "⇧", "C"],
                        destructive: false,
                    });
                    if !s.ai.is_streaming() {
                        actions.push(PanelActionItem {
                            id: PanelActionId::AiRetry,
                            group: 0,
                            label: "Retry Last Prompt".to_owned(),
                            keycaps: &["⌘", "R"],
                            destructive: false,
                        });
                    }
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::AiTogglePin,
                    group: 1,
                    label: if conv.pinned {
                        "Unpin Conversation".to_owned()
                    } else {
                        "Pin Conversation".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
            }
            actions.push(PanelActionItem {
                id: PanelActionId::AiBrowseHistory,
                group: 1,
                label: "Browse AI History".to_owned(),
                keycaps: &["⌘", "H"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::AiNewChat,
                group: 1,
                label: "New Conversation".to_owned(),
                keycaps: &["⌘", "N"],
                destructive: false,
            });
            if s.ai.active.is_some() {
                actions.push(PanelActionItem {
                    id: PanelActionId::AiDeleteConversation,
                    group: 2,
                    label: "Delete Conversation".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
            }
            actions.push(PanelActionItem {
                id: PanelActionId::AiOpenSettings,
                group: 2,
                label: "AI Settings…".to_owned(),
                keycaps: &["⌘", ","],
                destructive: false,
            });
            ("Quick AI".to_owned(), actions)
        }
        AiSubview::History => {
            if let Some(conv) = s.picked_history_conversation() {
                actions.push(PanelActionItem {
                    id: PanelActionId::AiOpenConversation,
                    group: 0,
                    label: "Open Conversation".to_owned(),
                    keycaps: &["↵"],
                    destructive: false,
                });
                if conv.last_response().is_some() {
                    actions.push(PanelActionItem {
                        id: PanelActionId::AiCopyAnswer,
                        group: 0,
                        label: "Copy Last Answer".to_owned(),
                        keycaps: &["⌘", "C"],
                        destructive: false,
                    });
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::AiCopyConversation,
                    group: 0,
                    label: "Copy Conversation".to_owned(),
                    keycaps: &["⌘", "⇧", "C"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::AiTogglePin,
                    group: 1,
                    label: if conv.pinned {
                        "Unpin Conversation".to_owned()
                    } else {
                        "Pin Conversation".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::AiDeleteConversation,
                    group: 2,
                    label: "Delete Conversation".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
            }
            actions.push(PanelActionItem {
                id: PanelActionId::AiNewChat,
                group: 1,
                label: "New Conversation".to_owned(),
                keycaps: &["⌘", "N"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::AiOpenSettings,
                group: 2,
                label: "AI Settings…".to_owned(),
                keycaps: &["⌘", ","],
                destructive: false,
            });
            ("AI History".to_owned(), actions)
        }
    }
}

pub(crate) fn execute_ai_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::AiStop => s.stop_ai_stream(),
        PanelActionId::AiCopyAnswer => s.copy_ai_answer(tx),
        PanelActionId::AiCopyConversation => s.copy_ai_conversation(tx),
        PanelActionId::AiRetry => {
            s.retry_last_ai_turn(Some(tx));
            return;
        }
        PanelActionId::AiTogglePin => s.toggle_pin_ai_conversation(),
        PanelActionId::AiBrowseHistory => {
            s.enter_ai_history_mode(Some(tx));
            return;
        }
        PanelActionId::AiNewChat => {
            s.new_ai_chat(Some(tx));
            return;
        }
        PanelActionId::AiOpenConversation => {
            s.open_picked_ai_conversation(Some(tx));
            return;
        }
        PanelActionId::AiDeleteConversation => {
            s.delete_ai_conversation(Some(tx));
            return;
        }
        PanelActionId::AiOpenSettings => {
            s.open_ai_settings();
            return;
        }
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_ai_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match s.ai.subview {
        AiSubview::Chat => handle_ai_chat_key(s, ev, tx),
        AiSubview::History => handle_ai_history_key(s, ev, tx),
    }
}

fn handle_ai_chat_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'h') {
        s.enter_ai_history_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.new_ai_chat(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_ai_conversation();
        return true;
    }
    if is_cmd_char(ev, 'r') && !s.ai.is_streaming() {
        s.retry_last_ai_turn(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_ai_conversation(tx);
        return true;
    }
    let no_selection = s.ai.input.anchor == s.ai.input.focus;
    if is_cmd_char(ev, 'c') && no_selection {
        s.copy_ai_answer(tx);
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_ai_conversation(Some(tx));
        return true;
    }
    if ev.is_command(',') {
        s.open_ai_settings();
        return true;
    }
    // With nothing typed, the arrows have no cursor to move: they scroll the conversation.
    if s.ai.input.text.is_empty()
        && s.ai.active.is_some()
        && s.ai
            .thread_scroll
            .handle_key("ai-thread-scroll", ev, s.prefs.nav_style, tx)
    {
        return true;
    }
    if ev.key == Key::Escape {
        if s.ai.is_streaming() {
            s.stop_ai_stream();
            s.refocus_active_input(Some(tx));
        } else if !s.ai.input.text.is_empty() {
            s.ai.input.clear();
            s.refocus_active_input(Some(tx));
        } else {
            s.exit_ai_mode(Some(tx));
        }
        return true;
    }
    false
}

fn move_ai_history_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.ai.history_filtered.len();
    if n == 0 {
        s.ai.history_picked = 0;
        return;
    }
    s.ai.history_picked = ((s.ai.history_picked as isize + delta).rem_euclid(n as isize)) as usize;
    s.reveal_selection(tx);
}

fn handle_ai_history_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_nav_down(ev, s.prefs.nav_style) {
        move_ai_history_selection(s, 1, tx);
        return true;
    }
    if is_nav_up(ev, s.prefs.nav_style) {
        move_ai_history_selection(s, -1, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        s.set_ai_history_filter(s.ai.history_filter.next());
        s.reveal_selection(tx);
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.new_ai_chat(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_ai_conversation();
        return true;
    }
    if is_cmd_shift_char(ev, 'c') {
        s.copy_ai_conversation(tx);
        return true;
    }
    if is_cmd_char(ev, 'c') {
        s.copy_ai_answer(tx);
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_ai_conversation(Some(tx));
        return true;
    }
    if ev.is_command(',') {
        s.open_ai_settings();
        return true;
    }
    if ev.key == Key::Escape {
        if !s.ai.history_query.text.is_empty() {
            s.ai.history_query.clear();
            s.ai.history_picked = 0;
            s.recompute_ai_history_filter();
            s.refocus_active_input(Some(tx));
        } else if s.ai.active.is_some() {
            s.ai.subview = AiSubview::Chat;
            s.refocus_active_input(Some(tx));
        } else {
            s.exit_ai_mode(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

pub(crate) fn render_ai_view(s: &Launcher, p: &Palette) -> El {
    match s.ai.subview {
        AiSubview::Chat => render_ai_chat_view(s, p),
        AiSubview::History => render_ai_history_view(s, p),
    }
}

fn header_pill(
    key: &'static str,
    label: String,
    active: bool,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .h((26.0 * scale).round())
        .px(9.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            p.accent.alpha(0.16)
        } else {
            p.surface
        })
        .border(
            1.0,
            if active {
                p.accent.alpha(0.55)
            } else {
                p.border
            },
        )
        .hover(p.hover)
        .on_press_tx(on_press)
        .child(
            text(label)
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(if active { p.accent } else { p.text_muted }),
        )
}

fn render_turn_block(
    turn: &AiTurn,
    index: usize,
    is_last: bool,
    is_streaming: bool,
    scale: f32,
    p: &Palette,
) -> El {
    let has_error = turn.error.is_some();
    let prompt_fill = if has_error {
        p.danger.alpha(0.12)
    } else {
        p.surface
    };
    let prompt_border = if has_error {
        p.danger.alpha(0.65)
    } else {
        p.border
    };

    let mut prompt_card = col()
        .w_full()
        .gap(8.0)
        .px(14.0)
        .py(10.0)
        .radius(10.0)
        .fill(prompt_fill)
        .border(1.0, prompt_border)
        .child(
            text(turn.prompt.clone())
                .font(TextStyle::new(14.0 * scale, 400.0).lh(20.0 * scale))
                .color(p.text)
                .wrap()
                .w_full()
                .selectable(true),
        );
    if let Some(context) = turn.context.as_deref().filter(|c| !c.trim().is_empty()) {
        prompt_card = prompt_card.child(render_context_card(context, false, scale, p));
    }

    let icon_color = if has_error {
        p.danger
    } else if is_last && is_streaming {
        p.accent
    } else {
        p.text_muted
    };

    let mut meta = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icons::render_glyph(
            Glyph::Sparkle,
            (13.0 * scale).round(),
            icon_color,
        ))
        .child(
            text(turn.model.clone())
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text_muted),
        );

    if let Some(err) = &turn.error {
        meta = meta.child(
            text(err.clone())
                .font(TextStyle::new(12.5 * scale, 400.0).lh(17.0 * scale))
                .color(p.danger)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
        let lower = err.to_ascii_lowercase();
        if lower.contains("settings") || lower.contains("api key") || lower.contains("auth") {
            meta = meta.child(header_pill(
                "ai-open-settings-inline",
                "Open Settings".to_owned(),
                false,
                scale,
                p,
                |s, _| s.open_ai_settings(),
            ));
        }
    } else if is_last && is_streaming {
        let label = if turn.response.is_empty() {
            "Thinking…"
        } else {
            "Streaming…"
        };
        meta = meta.child(spacer()).child(
            text(label)
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(p.accent),
        );
    }

    let mut block = col().w_full().gap(10.0).child(prompt_card).child(
        col()
            .w_full()
            .px(4.0)
            .gap(8.0)
            .child(meta)
            .into_response_body(
                &turn.response,
                index,
                is_last && is_streaming && turn.error.is_none(),
                scale,
                p,
            ),
    );
    if !is_last {
        block = block.pb(4.0);
    }
    block
}

trait ResponseBodyExt {
    fn into_response_body(
        self,
        body: &str,
        index: usize,
        streaming: bool,
        scale: f32,
        p: &Palette,
    ) -> El;
}

impl ResponseBodyExt for El {
    fn into_response_body(
        self,
        body: &str,
        index: usize,
        streaming: bool,
        scale: f32,
        p: &Palette,
    ) -> El {
        if body.is_empty() {
            return self;
        }
        self.child(render_markdown_answer(body, index, streaming, scale, p))
    }
}

/// A reply drawn as Markdown (headings, lists, quotes, tables, links, syntax-coloured code)
/// instead of its source. Partial text while streaming is fine: an unclosed fence is a code
/// block that keeps growing. Selecting and copying still copies the Markdown source.
fn render_markdown_answer(
    body: &str,
    index: usize,
    streaming: bool,
    scale: f32,
    p: &Palette,
) -> El {
    let (muted, faint, border, hover, surface) =
        (p.text_muted, p.text_faint, p.border, p.hover, p.surface);
    Markdown::new(body)
        .style(markdown_style(scale, p))
        .streaming(streaming)
        .selectable(true)
        .scroll_wide(true)
        // Rune's Open Link menu opens through `open_url`, which runs `xdg-open` as Launch's own
        // child on Linux; links open through `open_web_link` instead.
        .link_menu(!cfg!(target_os = "linux"))
        .on_link_tx(|_: &mut Launcher, url: &str, tx: &mut Tx| {
            if is_web_link(url) {
                crate::open_web_link(tx, url);
            }
        })
        .code_frame(move |card, code| {
            let source = code.source.to_owned();
            let language = code.language.unwrap_or("").to_owned();
            let copy = row()
                .key(format!("ai-code-copy-{index}-{}", code.index))
                .role("button")
                .label("Copy code")
                .h((22.0 * scale).round())
                .px(7.0)
                .gap(4.0)
                .center_y()
                .radius(5.0)
                .fill(surface)
                .border(1.0, border)
                .hover(hover)
                .on_press_tx(move |s: &mut Launcher, tx: &mut Tx| {
                    tx.copy(source.clone());
                    s.ai.flash = Some("Copied code".to_owned());
                })
                .child(icons::render_glyph(
                    Glyph::Clipboard,
                    (11.0 * scale).round(),
                    muted,
                ))
                .child(
                    text("Copy")
                        .font(TextStyle::new(11.0 * scale, 500.0))
                        .color(muted),
                );
            col()
                .key(format!("ai-code-{index}-{}", code.index))
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .px(2.0)
                        .child(
                            text(language)
                                .font(TextStyle::new(11.0 * scale, 500.0).family(Family::Mono))
                                .color(faint),
                        )
                        .child(spacer())
                        .child(copy),
                )
                .child(card)
        })
        .render(&markdown_style(scale, p))
        .key(format!("ai-md-{index}"))
}

/// Clipboard text sent to the model is capped so a huge entry can't make a huge request.
const MAX_CONTEXT_CHARS: usize = 24_000;

fn clip_context(text: &str) -> String {
    let text = text.trim_end();
    match text.char_indices().nth(MAX_CONTEXT_CHARS) {
        Some((cut, _)) => format!("{}\n…(truncated)", &text[..cut]),
        None => text.to_owned(),
    }
}

/// The first few lines of an attached text, for its card.
fn context_preview(context: &str) -> (String, usize) {
    let lines = context.lines().count().max(1);
    let shown: Vec<&str> = context.lines().take(3).collect();
    let mut preview = shown.join("\n");
    if preview.chars().count() > 280 {
        preview = preview.chars().take(280).collect::<String>() + "…";
    } else if lines > 3 {
        preview.push('…');
    }
    (preview, lines)
}

/// A "From clipboard" card: the label, how long the text is, and its first lines.
fn render_context_card(context: &str, removable: bool, scale: f32, p: &Palette) -> El {
    let (preview, lines) = context_preview(context);
    let size = if lines == 1 {
        format!("{} characters", context.chars().count())
    } else {
        format!("{lines} lines")
    };
    let mut head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icons::render_glyph(
            Glyph::Clipboard,
            (12.0 * scale).round(),
            p.text_muted,
        ))
        .child(
            text(format!("From clipboard · {size}"))
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(p.text_muted),
        );
    if removable {
        head = head.child(spacer()).child(header_pill(
            "ai-context-remove",
            "Remove".to_owned(),
            false,
            scale,
            p,
            |s, _| s.ai.pending_context = None,
        ));
    }
    col()
        .w_full()
        .gap(6.0)
        .px(12.0)
        .py(9.0)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(head)
        .child(
            text(preview)
                .font(
                    TextStyle::new(12.5 * scale, 400.0)
                        .lh((12.5 * scale * 1.45).round())
                        .family(Family::Mono),
                )
                .color(p.text_muted)
                .wrap()
                .w_full(),
        )
}

/// Only web and mail links open from an answer (never `file:` or app schemes).
fn is_web_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// The answer's look from the current theme: body text at the chat's size, code in the mono
/// face on the theme's surface, accent links.
fn markdown_style(scale: f32, p: &Palette) -> MarkdownStyle {
    let body = 13.5 * scale;
    let heading = |size: f32, weight: f32| {
        TextStyle::new(body * size, weight).lh((body * size * 1.35).round())
    };
    MarkdownStyle::neutral(p.dark)
        .text(p.text)
        .muted(p.text_muted)
        .link(p.accent)
        .link_underline(p.accent.alpha(0.45))
        .link_hover(p.accent)
        .inline_code_bg(p.surface)
        .inline_code_text(p.text)
        .code_block(p.surface, p.border)
        .code_block_text(p.text)
        .plain_code_text(p.text)
        .code_block_radius(8.0)
        .quote(p.border, 3.0, 12.0, p.text_muted)
        .rule(p.separator)
        .table(p.border, p.surface)
        .table_rules(p.separator)
        .table_header_text(p.text)
        .table_scroll_bar(p.border, p.text_faint)
        .selection(p.accent.alpha(0.28))
        .body_font(TextStyle::new(body, 400.0).lh((body * 1.5).round()))
        .heading_font(1, heading(1.4, 650.0))
        .heading_font(2, heading(1.22, 650.0))
        .heading_font(3, heading(1.08, 600.0))
        .code_block_font(
            TextStyle::new(12.5 * scale, 400.0)
                .lh((12.5 * scale * 1.55).round())
                .family(Family::Mono),
        )
}

fn render_ai_chat_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let has_turns = s.ai.active.as_ref().is_some_and(|c| !c.turns.is_empty());
    let is_streaming = s.ai.is_streaming();
    let placeholder = if s.ai.pending_context.is_some() {
        "Ask about this text…"
    } else if has_turns {
        "Ask follow-up…"
    } else {
        "Ask anything…"
    };

    let field = text_input(
        &s.ai.input,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("ai-input")
    .label("Ask AI")
    .color(p.text)
    .placeholder(placeholder, p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.ai.input)
    .on_input_key(handle_ai_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_ai_chat_action(tx));
    // Long prompts wrap (⇧↵ adds a line) instead of scrolling sideways.
    let field = crate::wrapping_query_field(field);

    let history_count = s.ai.store.lock().unwrap_or_else(|e| e.into_inner()).len();
    let mut header = row()
        .key("ai-header")
        .min_h(header_h)
        .py(crate::query_field_pad_y(header_h, 24.0 * scale))
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "ai-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_ai_mode(Some(tx)),
        ))
        .child(field);

    if let Some(conv) = &s.ai.active {
        header = header.child(header_pill(
            "ai-pin-btn",
            if conv.pinned { "Pinned" } else { "Pin" }.to_owned(),
            conv.pinned,
            scale,
            p,
            |s, _| s.toggle_pin_ai_conversation(),
        ));
    }
    let history_label = if history_count > 0 {
        format!("Chats ({history_count})")
    } else {
        "Chats".to_owned()
    };
    header = header.child(header_pill(
        "ai-history-btn",
        history_label,
        false,
        scale,
        p,
        |s, tx| s.enter_ai_history_mode(Some(tx)),
    ));

    let body = if let Some(conv) = s.ai.active.as_ref().filter(|c| !c.turns.is_empty()) {
        let last_idx = conv.turns.len().saturating_sub(1);
        let mut thread = col()
            .key("ai-thread-list")
            .w_full()
            .px(18.0)
            .py(14.0)
            .gap(14.0);
        for (idx, turn) in conv.turns.iter().enumerate() {
            thread = thread.child(render_turn_block(
                turn,
                idx,
                idx == last_idx,
                is_streaming,
                scale,
                p,
            ));
        }
        s.ai.thread_scroll.track(
            col()
                .key("ai-thread-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .child(thread),
        )
    } else {
        let model = active_model_name(s);
        let (title, hint) = if s.prefs.ai.enabled {
            (
                "Quick AI".to_owned(),
                format!(
                    "{} · {model} — Type a question above and press ↵, or browse saved chats.",
                    s.prefs.ai.provider.label()
                ),
            )
        } else {
            (
                "Quick AI is off".to_owned(),
                "Enable Quick AI and choose a provider (OpenAI, OpenRouter, Gemini, Ollama, LM Studio) in Settings → Quick AI.".to_owned(),
            )
        };
        let mut empty_col = col()
            .items_center()
            .gap(8.0)
            .child(icons::render_glyph(
                Glyph::Sparkle,
                (26.0 * scale).round(),
                if s.prefs.ai.enabled {
                    p.accent
                } else {
                    p.text_muted
                },
            ))
            .child(
                text(title)
                    .font(TextStyle::new(15.0 * scale, 600.0))
                    .color(p.text),
            )
            .child(
                text(hint)
                    .font(TextStyle::new(13.0 * scale, 400.0).lh(18.0 * scale))
                    .color(p.text_muted)
                    .wrap(),
            );
        if !s.prefs.ai.enabled {
            empty_col = empty_col.child(header_pill(
                "ai-empty-open-settings",
                "Open AI Settings".to_owned(),
                true,
                scale,
                p,
                |s, _| s.open_ai_settings(),
            ));
        }
        el().key("ai-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(36.0)
            .child(empty_col)
    };

    let last_has_error =
        s.ai.active
            .as_ref()
            .and_then(|c| c.turns.last())
            .is_some_and(|t| t.error.is_some());
    let has_answer =
        s.ai.active
            .as_ref()
            .and_then(AiConversation::last_response)
            .is_some();

    let primary_label = if !s.ai.input.text.trim().is_empty() {
        "Send"
    } else if is_streaming {
        "Stop"
    } else if last_has_error {
        if s.prefs.ai.enabled {
            "Retry"
        } else {
            "Open Settings"
        }
    } else if has_answer {
        "Copy Answer"
    } else if !s.prefs.ai.enabled {
        "Open Settings"
    } else {
        "Send"
    };

    let context = s.ai.flash.clone().unwrap_or_else(|| {
        if is_streaming {
            "Streaming…".to_owned()
        } else if s.ai.active.as_ref().is_some_and(|c| c.pinned) {
            "Quick AI · Pinned".to_owned()
        } else {
            "Quick AI".to_owned()
        }
    });

    let footer = crate::render_action_bar_with_icon(
        Some(icons::render_glyph(
            Glyph::Sparkle,
            (14.0 * scale).round(),
            if is_streaming { p.accent } else { p.text_muted },
        )),
        context,
        primary_label,
        |s, tx| s.primary_ai_chat_action(tx),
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
        .children(s.ai.pending_context.as_deref().map(|context| {
            el().key("ai-pending-context")
                .w_full()
                .px(18.0)
                .pt(12.0)
                .child(render_context_card(context, true, scale, p))
        }))
        .child(body)
        .child(footer)
}

fn render_ai_history_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (50.0 * scale).round();
    let now = ai_now_secs(s);

    let query = text_input(
        &s.ai.history_query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("ai-history-query")
    .label("Search AI conversations")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search AI conversations…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.ai.history_query)
    .on_input_change(|s: &mut Launcher, tx| {
        s.ai.history_picked = 0;
        s.recompute_ai_history_filter();
        s.reveal_selection(tx);
    })
    .on_input_key(handle_ai_key)
    .on_submit(|s: &mut Launcher, tx| s.open_picked_ai_conversation(Some(tx)));

    let filter_pill = row()
        .key("ai-history-filter")
        .role("button")
        .label(format!("Filter: {}", s.ai.history_filter.label()))
        .h((26.0 * scale).round())
        .px(9.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .fill(if s.ai.history_filter == AiHistoryFilter::Pinned {
            p.accent.alpha(0.16)
        } else {
            p.surface
        })
        .border(
            1.0,
            if s.ai.history_filter == AiHistoryFilter::Pinned {
                p.accent.alpha(0.55)
            } else {
                p.border
            },
        )
        .hover(p.hover)
        .on_press_tx(|s: &mut Launcher, _| {
            s.set_ai_history_filter(s.ai.history_filter.next());
        })
        .child(
            text(s.ai.history_filter.label())
                .font(TextStyle::new(11.5 * scale, 500.0))
                .color(if s.ai.history_filter == AiHistoryFilter::Pinned {
                    p.accent
                } else {
                    p.text_muted
                }),
        )
        .child(render_keycap("Tab", scale, p));

    let header = row()
        .key("ai-history-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "ai-history-back",
            "Back to Quick AI",
            scale,
            p,
            |s: &mut Launcher, tx| {
                if s.ai.active.is_some() {
                    s.enter_ai_mode(None, Some(tx));
                } else {
                    s.exit_ai_mode(Some(tx));
                }
            },
        ))
        .child(query)
        .child(filter_pill)
        .child(header_pill(
            "ai-history-new-chat",
            "New Chat".to_owned(),
            false,
            scale,
            p,
            |s, tx| s.new_ai_chat(Some(tx)),
        ));

    struct RowSnap {
        id: String,
        title: String,
        subtitle: String,
        pinned: bool,
    }
    let (rows, total) = {
        let store = s.ai.store.lock().unwrap_or_else(|e| e.into_inner());
        let rows: Vec<RowSnap> =
            s.ai.history_filtered
                .iter()
                .filter_map(|&idx| store.conversations().get(idx))
                .map(|c| {
                    let turns = c.turns.len();
                    let turn_word = if turns == 1 { "turn" } else { "turns" };
                    let age = format_relative_age(now, c.updated_at_secs);
                    RowSnap {
                        id: c.id.clone(),
                        title: c.title.clone(),
                        subtitle: format!("{} · {turns} {turn_word} · {age}", c.model),
                        pinned: c.pinned,
                    }
                })
                .collect();
        (rows, store.len())
    };

    let list_body = if rows.is_empty() {
        let msg = if total == 0 {
            "No saved conversations yet. Press ⌘N to start a chat."
        } else if s.ai.history_filter == AiHistoryFilter::Pinned {
            "No pinned conversations. Press ⌘P on any chat to pin it."
        } else {
            "No matching conversations"
        };
        el().key("ai-history-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(msg)
                    .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                    .color(p.text_muted)
                    .wrap()
                    .align(Align::Center)
                    .w_full()
                    .min_w(0.0),
            )
    } else {
        let mut list = col()
            .key("ai-history-results")
            .role("listbox")
            .label("AI Conversations")
            .w_full()
            .px(8.0);
        for (i, item) in rows.into_iter().enumerate() {
            let on = i == s.ai.history_picked;
            let press_id = item.id.clone();
            let double_id = item.id.clone();
            let secondary_id = item.id;
            let mut r = row()
                .key(format!("ai-history-row-{i}"))
                .role("option")
                .label(item.title.clone())
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if on { p.hover } else { Color::TRANSPARENT })
                .hover(p.row_hover(on))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.select_history_conversation_by_id(&press_id);
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    if s.select_history_conversation_by_id(&double_id) {
                        s.open_picked_ai_conversation(Some(tx));
                    }
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    if s.select_history_conversation_by_id(&secondary_id) {
                        s.open_action_panel_at(Some([press.x, press.y]), tx);
                    }
                })
                .child({
                    let (tile_bg, tile_fg) = p.tile_pair(AI_TILE);
                    icons::render_tile_glyph(
                        Glyph::Sparkle,
                        (22.0 * scale).round(),
                        6.0,
                        tile_bg,
                        tile_fg,
                    )
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(item.title)
                                .font(TextStyle::new(13.5 * scale, 500.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(item.subtitle)
                                .font(TextStyle::new(11.5 * scale, 400.0))
                                .color(p.text_faint)
                                .truncate(),
                        ),
                );
            if item.pinned {
                r = r.child(
                    text("●")
                        .font(TextStyle::new(9.0 * scale, 600.0))
                        .color(p.accent),
                );
            }
            list = list.child(r);
        }
        col()
            .key("ai-history-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pb(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let section = if !s.ai.history_query.text.trim().is_empty() {
        "Results"
    } else if s.ai.history_filter == AiHistoryFilter::Pinned {
        "Pinned"
    } else {
        "Conversations"
    };
    let list_pane = col()
        .w(290.0)
        .h_full()
        .min_h(0.0)
        .child(crate::render_section_header(section, scale, p))
        .child(list_body);

    let preview_pane = render_ai_history_preview(s, now, scale, p);

    let body = row()
        .key("ai-history-body")
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(preview_pane);

    let conv_word = if total == 1 {
        "conversation"
    } else {
        "conversations"
    };
    let context =
        s.ai.flash
            .clone()
            .unwrap_or_else(|| format!("AI History · {total} {conv_word}"));
    let primary_label = if s.picked_history_conversation().is_some() {
        "Open Chat"
    } else {
        "New Chat"
    };

    let footer = crate::render_action_bar_with_icon(
        Some(icons::render_glyph(
            Glyph::Sparkle,
            (14.0 * scale).round(),
            p.text_muted,
        )),
        context,
        primary_label,
        |s, tx| {
            if s.picked_history_conversation().is_some() {
                s.open_picked_ai_conversation(Some(tx));
            } else {
                s.new_ai_chat(Some(tx));
            }
        },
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

fn render_ai_history_preview(s: &Launcher, now: i64, scale: f32, p: &Palette) -> El {
    let container = col()
        .key("ai-history-preview")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);
    let Some(conv) = s.picked_history_conversation() else {
        return container.center().px(18.0).child(
            text("Select a conversation to preview")
                .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                .color(p.text_muted)
                .wrap()
                .align(Align::Center)
                .w_full()
                .min_w(0.0),
        );
    };

    let mut turns_col = col().w_full().padding(16.0).gap(12.0);
    let last_idx = conv.turns.len().saturating_sub(1);
    for (idx, turn) in conv.turns.iter().enumerate() {
        turns_col = turns_col.child(render_turn_block(
            turn,
            idx,
            idx == last_idx,
            false,
            scale,
            p,
        ));
    }

    let info_row = |label: &str, value: String| {
        row()
            .w_full()
            .h((24.0 * scale).round())
            .center_y()
            .child(
                text(label.to_owned())
                    .font(TextStyle::new(12.0 * scale, 400.0))
                    .color(p.text_muted),
            )
            .child(spacer())
            .child(
                text(value)
                    .font(TextStyle::new(12.0 * scale, 400.0))
                    .color(p.text),
            )
    };

    container
        .on_secondary_press(|s: &mut Launcher, press, tx| {
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(
            col()
                .key("ai-history-preview-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(turns_col),
        )
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            col()
                .w_full()
                .px(16.0)
                .py(8.0)
                .child(info_row("Model", conv.model.clone()))
                .child(info_row("Turns", conv.turns.len().to_string()))
                .child(info_row(
                    "Updated",
                    format_relative_age(now, conv.updated_at_secs),
                ))
                .child(info_row(
                    "Pinned",
                    if conv.pinned { "Yes" } else { "No" }.to_owned(),
                )),
        )
}

// ----- headless scenes -----------------------------------------------------------------------

fn scene_now_zoned() -> jiff::ZonedDateTime {
    let ts = jiff::Timestamp::from_second(crate::notes_view::SCENE_NOW_SECS)
        .expect("valid fixed scene timestamp");
    ts.to_zoned_datetime(jiff::tz::TimeZone::UTC)
}

/// Headless scene: Quick AI chat with streamed multi-turn Markdown response.
pub(crate) fn load_ai_chat_scene(s: &mut Launcher) {
    let fixed = scene_now_zoned();
    let now = fixed.timestamp().as_second();
    s.fixed_now = Some(fixed);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.prefs.ai.enabled = true;
    let samples = sample_conversations(now);
    *s.ai.store.lock().unwrap_or_else(|e| e.into_inner()) =
        AiConversationStore::in_memory(samples.clone());
    s.ai.active = samples.into_iter().next();
    s.enter_ai_mode(None, None);
}

/// A single-turn conversation for the Markdown scenes.
fn markdown_scene_conversation(now: i64, prompt: &str, response: &str) -> AiConversation {
    AiConversation {
        id: "ai-md-scene".to_owned(),
        title: prompt.to_owned(),
        model: "gpt-4o-mini".to_owned(),
        pinned: false,
        turns: vec![AiTurn {
            context: None,
            prompt: prompt.to_owned(),
            response: response.to_owned(),
            model: "gpt-4o-mini".to_owned(),
            error: None,
            created_at_secs: now - 30,
        }],
        created_at_secs: now - 30,
        updated_at_secs: now - 30,
    }
}

fn load_markdown_scene(s: &mut Launcher, conversation: AiConversation) {
    let fixed = scene_now_zoned();
    s.fixed_now = Some(fixed);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.prefs.ai.enabled = true;
    *s.ai.store.lock().unwrap_or_else(|e| e.into_inner()) =
        AiConversationStore::in_memory(vec![conversation.clone()]);
    s.ai.active = Some(conversation);
    s.enter_ai_mode(None, None);
}

/// Headless scene: a reply using most of Markdown (headings, numbered and nested lists, a
/// quote, a table, a link, a rule and code).
pub(crate) fn load_ai_markdown_scene(s: &mut Launcher) {
    let now = scene_now_zoned().timestamp().as_second();
    load_markdown_scene(
        s,
        markdown_scene_conversation(
            now,
            "Compare Vec and VecDeque",
            "## Vec vs VecDeque\n\n\
             Both are growable, but they suit different access patterns.\n\n\
             1. **`Vec<T>`**: one contiguous buffer.\n   \
             - Fast push/pop at the *end*\n   \
             - Cheapest iteration\n\
             2. **`VecDeque<T>`**: a ring buffer.\n   \
             - Fast push/pop at *both* ends\n\n\
             | Operation | `Vec` | `VecDeque` |\n\
             | --- | --- | --- |\n\
             | push back | O(1)* | O(1)* |\n\
             | push front | O(n) | O(1)* |\n\
             | index | O(1) | O(1) |\n\n\
             > *Amortized: an occasional push reallocates.\n\n\
             ---\n\n\
             ### When to switch\n\n\
             Reach for `VecDeque` for queues; see the [std docs](https://doc.rust-lang.org/std/collections/struct.VecDeque.html).\n\n\
             ```rust\nuse std::collections::VecDeque;\n\n\
             let mut q = VecDeque::from([1, 2, 3]);\nq.push_front(0);\nassert_eq!(q.pop_back(), Some(3));\n```\n",
        ),
    );
}

const CLIP_SCENE_TEXT: &str = "Thanks for the quick turnaround on the Q3 report. A few notes before we \
     send it out:\n\n- The revenue chart still shows the old forecast.\n- Page 4 repeats the \
     churn table.\n- Can we add a one-line summary up top?\n\nLet me know if Friday still works.";

/// Headless scene: Clipboard History → Ask AI…, with the copied text waiting above the prompt.
pub(crate) fn load_ai_clipboard_scene(s: &mut Launcher) {
    load_markdown_scene(s, markdown_scene_conversation(0, "", ""));
    s.ai.active = None;
    s.ai.pending_context = Some(CLIP_SCENE_TEXT.to_owned());
}

/// Headless scene: a clipboard preset ("Summarize") answered, the copied text shown with it.
pub(crate) fn load_ai_clipboard_turn_scene(s: &mut Launcher) {
    let now = scene_now_zoned().timestamp().as_second();
    let mut conversation = markdown_scene_conversation(
        now,
        "Summarize this text in a few short bullet points.",
        "- The Q3 report is nearly ready to send.\n\
         - **Fix first:** the revenue chart uses the old forecast, and page 4 repeats the churn table.\n\
         - Add a one-line summary at the top.\n\
         - Confirm Friday still works.",
    );
    conversation.turns[0].context = Some(CLIP_SCENE_TEXT.to_owned());
    load_markdown_scene(s, conversation);
}

/// Headless scene: a reply cut off mid-stream inside an unclosed code fence.
pub(crate) fn load_ai_streaming_scene(s: &mut Launcher) {
    let now = scene_now_zoned().timestamp().as_second();
    load_markdown_scene(
        s,
        markdown_scene_conversation(
            now,
            "Show a Python retry decorator",
            "Here's a small **retry** decorator:\n\n\
             ```python\nimport time\n\ndef retry(times=3, delay=0.5):\n    def wrap(fn):\n        \
             def inner(*args, **kwargs):\n            for attempt in range(times):\n                try:\n",
        ),
    );
    s.ai.streaming = Some(ActiveStream {
        generation: 0,
        cancel: Arc::new(AtomicBool::new(false)),
    });
}

/// Headless scene: Quick AI error state (mirrors Raycast's error-tinted prompt card + red error).
pub(crate) fn load_ai_error_scene(s: &mut Launcher) {
    let fixed = scene_now_zoned();
    let now = fixed.timestamp().as_second();
    s.fixed_now = Some(fixed);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.prefs.ai.enabled = false;
    *s.ai.store.lock().unwrap_or_else(|e| e.into_inner()) =
        AiConversationStore::in_memory(Vec::new());
    s.ai.active = Some(AiConversation {
        id: "ai-err-scene".to_owned(),
        title: "What is Launch Quick AI?".to_owned(),
        model: "gpt-4o-mini".to_owned(),
        pinned: false,
        turns: vec![AiTurn {
            context: None,
            prompt: "What is Launch Quick AI?".to_owned(),
            response: String::new(),
            model: "gpt-4o-mini".to_owned(),
            error: Some(
                "Quick AI is off. Turn it on in Settings → Quick AI to send requests.".to_owned(),
            ),
            created_at_secs: now - 5,
        }],
        created_at_secs: now - 5,
        updated_at_secs: now - 5,
    });
    s.enter_ai_mode(None, None);
}

/// Headless scene: two-pane AI conversation history browser with pinned + recent threads.
pub(crate) fn load_ai_history_scene(s: &mut Launcher) {
    let fixed = scene_now_zoned();
    let now = fixed.timestamp().as_second();
    s.fixed_now = Some(fixed);
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.prefs.ai.enabled = true;
    let samples = sample_conversations(now);
    *s.ai.store.lock().unwrap_or_else(|e| e.into_inner()) = AiConversationStore::in_memory(samples);
    s.enter_ai_history_mode(None);
}

/// The Pinned filter with nothing pinned: the empty-state message must wrap inside the list.
pub(crate) fn load_ai_history_pinned_empty_scene(s: &mut Launcher) {
    load_ai_history_scene(s);
    {
        let mut store = s.ai.store.lock().unwrap_or_else(|e| e.into_inner());
        let pinned: Vec<String> = store
            .conversations()
            .iter()
            .filter(|c| c.pinned)
            .map(|c| c.id.clone())
            .collect();
        for id in pinned {
            let _ = store.toggle_pin(&id);
        }
    }
    s.set_ai_history_filter(AiHistoryFilter::Pinned);
}

#[cfg(test)]
mod markdown_tests {
    use super::is_web_link;

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(is_web_link("https://example.com"));
        assert!(is_web_link("HTTP://example.com"));
        assert!(is_web_link("mailto:a@b.c"));
        assert!(!is_web_link("file:///etc/passwd"));
        assert!(!is_web_link("javascript:alert(1)"));
        assert!(!is_web_link("raycast://x"));
    }
}
