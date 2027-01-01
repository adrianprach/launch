//! Settings → Quick AI: OpenAI-compatible provider, model, 0600 API key, and conversation
//! retention & history controls.

use std::path::Path;
use std::sync::atomic::Ordering;

use super::text_input;
use launch_core::{AiPreset, AiProviderPreset, AiSettings, MAX_AI_PRESETS, default_ai_presets};
use rune::{El, Latest, TextEdit, TextStyle, Waker, col, edit_access, row, text};

use super::{
    RETENTION_OPTIONS, SettingsDropdown, SettingsState, abbreviate_home, compact_input_box,
    dropdown_popover, dropdown_trigger, format_retention_label, group, group_with,
    open_launcher_at_pref_position, secondary_button, setting_row, setting_row_styled_hint,
    settings_card, small_button, sync_prefs_and_launcher, toggle_switch,
};
use crate::theme::{MONO_FAMILY, Palette};

pub(super) const KEYWORDS: &[&str] = &[
    "ai",
    "quick ai",
    "ask ai",
    "llm",
    "chat",
    "openai",
    "openrouter",
    "gemini",
    "ollama",
    "lm studio",
    "local",
    "model",
    "api key",
    "endpoint",
    "base url",
    "system prompt",
    "history",
    "conversations",
    "pin",
    "retention",
    "preset",
    "presets",
    "clipboard",
    "summarize",
    "translate",
];

pub(super) const ROW_LABELS: &[&str] = &[
    "Enable Quick AI",
    "Provider",
    "Base URL",
    "API Key",
    "Model",
    "Available models",
    "System prompt",
    "Clipboard presets",
    "Save conversation history",
    "Keep conversations for",
    "Saved conversations",
    "Location",
];

pub struct AiSettingsUi {
    pub base_url: TextEdit,
    pub model: TextEdit,
    pub api_key: TextEdit,
    pub system_prompt: TextEdit,
    /// Name and prompt fields of each clipboard preset, in order.
    pub presets: Vec<(TextEdit, TextEdit)>,
    pub loaded: bool,
    pub key_present: bool,
    pub fetched_models: Vec<String>,
    pub models_status: Option<(String, bool)>,
    pub fetching: bool,
    models_fetch: Latest<Result<Vec<String>, String>>,
}

impl Default for AiSettingsUi {
    fn default() -> Self {
        Self {
            base_url: TextEdit::default(),
            model: TextEdit::default(),
            api_key: TextEdit::new("").secure(),
            system_prompt: TextEdit::default(),
            presets: Vec::new(),
            loaded: false,
            key_present: false,
            fetched_models: Vec::new(),
            models_status: None,
            fetching: false,
            models_fetch: Latest::default(),
        }
    }
}

impl AiSettingsUi {
    pub fn from_disk(prefs: &AiSettings, data_dir: &Path) -> Self {
        let key = if data_dir.as_os_str().is_empty() {
            String::new()
        } else {
            launch_ai::load_api_key(data_dir)
        };
        let key_present = !key.is_empty();
        Self {
            base_url: TextEdit::new(&prefs.base_url),
            model: TextEdit::new(&prefs.model),
            api_key: TextEdit::new(key).secure(),
            system_prompt: TextEdit::new(&prefs.system_prompt),
            presets: preset_edits(&prefs.presets),
            loaded: true,
            key_present,
            fetched_models: Vec::new(),
            models_status: None,
            fetching: false,
            models_fetch: Latest::default(),
        }
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.models_fetch.set_waker(waker);
    }

    pub(crate) fn poll_models_fetch(&mut self) -> bool {
        let Some(result) = self.models_fetch.take() else {
            return false;
        };
        self.fetching = false;
        match result {
            Ok(list) => {
                self.models_status = Some((
                    format!(
                        "{} model{} loaded",
                        list.len(),
                        if list.len() == 1 { "" } else { "s" }
                    ),
                    false,
                ));
                self.fetched_models = list;
            }
            Err(err) => {
                self.models_status = Some((err, true));
            }
        }
        true
    }

    pub(super) fn ensure_loaded(&mut self, prefs: &AiSettings, data_dir: &Path, persist: bool) {
        if self.loaded {
            return;
        }
        let key = if persist && !data_dir.as_os_str().is_empty() && !rune::is_headless() {
            launch_ai::load_api_key(data_dir)
        } else {
            String::new()
        };
        self.base_url = TextEdit::new(&prefs.base_url);
        self.model = TextEdit::new(&prefs.model);
        self.api_key = TextEdit::new(key).secure();
        self.system_prompt = TextEdit::new(&prefs.system_prompt);
        self.presets = preset_edits(&prefs.presets);
        self.key_present = !self.api_key.text.trim().is_empty();
        self.loaded = true;
    }
}

fn preset_edits(presets: &[AiPreset]) -> Vec<(TextEdit, TextEdit)> {
    presets
        .iter()
        .map(|p| (TextEdit::new(&p.name), TextEdit::new(&p.prompt)))
        .collect()
}

/// Saves the preset fields to prefs (rows still missing a name or prompt are left out until
/// they have both) and updates the launcher's ⌘K actions.
fn save_presets(st: &mut SettingsState, tx: &mut rune::Tx) {
    st.prefs.ai.presets = st
        .ai_ui
        .presets
        .iter()
        .map(|(name, prompt)| AiPreset::new(name.text.trim(), prompt.text.trim()))
        .filter(|p| !p.name.is_empty() && !p.prompt.is_empty())
        .collect();
    sync_prefs_and_launcher(st, tx);
}

/// Settings → Quick AI → Clipboard Presets: the ready-made requests on Clipboard History
/// entries (⌘K → "AI: …").
fn render_presets_group(s: &SettingsState, p: &Palette) -> El {
    let fallback = preset_edits(&s.prefs.ai.presets);
    let edits = if s.ai_ui.loaded {
        &s.ai_ui.presets
    } else {
        &fallback
    };
    let mut rows = Vec::with_capacity(edits.len() + 1);
    for (i, (name, prompt)) in edits.iter().enumerate() {
        let name_input = text_input(name, TextStyle::new(12.0, 500.0))
            .key(format!("input-ai-preset-name-{i}"))
            .label("Preset name")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("Name", p.text_faint)
            .on_edit(edit_access(move |st: &mut SettingsState| {
                st.ai_ui
                    .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                &mut st.ai_ui.presets[i].0
            }))
            .on_input_change(save_presets);
        let prompt_input = text_input(prompt, TextStyle::new(12.0, 400.0))
            .key(format!("input-ai-preset-prompt-{i}"))
            .label("Preset prompt")
            .single_line()
            .w_full()
            .color(p.text)
            .placeholder("What to ask about the text", p.text_faint)
            .on_edit(edit_access(move |st: &mut SettingsState| {
                st.ai_ui
                    .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                &mut st.ai_ui.presets[i].1
            }))
            .on_input_change(save_presets);
        rows.push(
            row()
                .key(format!("ai-preset-row-{i}"))
                .w_full()
                .px(14.0)
                .py(9.0)
                .gap(8.0)
                .center_y()
                .child(compact_input_box(170.0, p, name_input))
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .h(28.0)
                        .px(8.0)
                        .center_y()
                        .radius(6.0)
                        .fill(p.bg)
                        .border(1.0, p.border)
                        .child(prompt_input),
                )
                .child(secondary_button(
                    format!("ai-preset-remove-{i}"),
                    "Remove",
                    true,
                    true,
                    p,
                    move |st, tx| {
                        st.ai_ui
                            .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                        if i < st.ai_ui.presets.len() {
                            st.ai_ui.presets.remove(i);
                        }
                        save_presets(st, tx);
                    },
                )),
        );
    }
    let can_add = edits.len() < MAX_AI_PRESETS;
    rows.push(
        row()
            .w_full()
            .px(14.0)
            .py(9.0)
            .gap(8.0)
            .center_y()
            .child(
                text(crate::shortcut_ui::key_text(if edits.is_empty() {
                    "No presets: Clipboard History still offers Ask AI…"
                } else {
                    "Shown on text entries in Clipboard History under ⌘K as “AI: name”."
                }))
                .font(TextStyle::new(11.5, 400.0))
                .color(p.text_faint)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
            )
            .child(secondary_button(
                "ai-preset-reset",
                "Reset to Defaults",
                false,
                true,
                p,
                |st, tx| {
                    st.ai_ui
                        .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                    st.ai_ui.presets = preset_edits(&default_ai_presets());
                    save_presets(st, tx);
                },
            ))
            .child(secondary_button(
                "ai-preset-add",
                "Add Preset",
                false,
                can_add,
                p,
                |st, _| {
                    st.ai_ui
                        .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                    if st.ai_ui.presets.len() < MAX_AI_PRESETS {
                        st.ai_ui
                            .presets
                            .push((TextEdit::new("New Preset"), TextEdit::default()));
                    }
                },
            )),
    );
    group_with(
        "Clipboard Presets",
        Some("One-step requests about a copied text".to_owned()),
        None,
        settings_card("ai-presets-card", rows, p),
        p,
    )
}

pub(super) fn render_ai_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let ai = &s.prefs.ai;
    let on = ai.enabled;

    let fallback_url = TextEdit::new(&ai.base_url);
    let url_edit = if s.ai_ui.loaded {
        &s.ai_ui.base_url
    } else {
        &fallback_url
    };
    let url_placeholder = if ai.provider == AiProviderPreset::Custom {
        "https://api.example.com/v1"
    } else {
        ai.provider.default_base_url()
    };
    let url_input = text_input(url_edit, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key("input-ai-base-url")
        .label("API Base URL")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder(url_placeholder, p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            st.ai_ui
                .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
            &mut st.ai_ui.base_url
        }))
        .on_input_change(|st: &mut SettingsState, tx| {
            st.prefs.ai.base_url = st
                .ai_ui
                .base_url
                .text
                .trim()
                .trim_end_matches('/')
                .to_owned();
            sync_prefs_and_launcher(st, tx);
        });

    let fallback_key = TextEdit::new("").secure();
    let key_edit = if s.ai_ui.loaded {
        &s.ai_ui.api_key
    } else {
        &fallback_key
    };
    let key_placeholder = if ai.provider.requires_api_key() {
        "sk-…"
    } else {
        "Optional for local servers"
    };
    let key_input = text_input(key_edit, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key("input-ai-api-key")
        .label("API Key")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder(key_placeholder, p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            st.ai_ui
                .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
            &mut st.ai_ui.api_key
        }))
        .on_input_change(|st: &mut SettingsState, _| {
            st.ai_ui.key_present = !st.ai_ui.api_key.text.trim().is_empty();
            if st.persist_prefs && !rune::is_headless() {
                let _ = launch_ai::save_api_key(&st.data_dir, &st.ai_ui.api_key.text);
            }
        });
    let has_key =
        s.ai_ui.key_present || (s.ai_ui.loaded && !s.ai_ui.api_key.text.trim().is_empty());
    let key_controls = row()
        .gap(8.0)
        .center_y()
        .child(compact_input_box(228.0, p, key_input))
        .child(secondary_button(
            "ai-clear-key",
            "Clear",
            false,
            on && has_key,
            p,
            |st, _| {
                st.ai_ui
                    .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
                st.ai_ui.api_key = TextEdit::new("").secure();
                st.ai_ui.key_present = false;
                if st.persist_prefs && !rune::is_headless() {
                    let _ = launch_ai::save_api_key(&st.data_dir, "");
                }
            },
        ));

    let fallback_model = TextEdit::new(&ai.model);
    let model_edit = if s.ai_ui.loaded {
        &s.ai_ui.model
    } else {
        &fallback_model
    };
    let model_placeholder = if ai.provider.default_model().is_empty() {
        "model-id"
    } else {
        ai.provider.default_model()
    };
    let model_input = text_input(model_edit, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key("input-ai-model")
        .label("Model")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder(model_placeholder, p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            st.ai_ui
                .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
            &mut st.ai_ui.model
        }))
        .on_input_change(|st: &mut SettingsState, tx| {
            st.prefs.ai.model = st.ai_ui.model.text.trim().to_owned();
            sync_prefs_and_launcher(st, tx);
        });
    let can_fetch = on && !s.ai_ui.fetching && !ai.effective_base_url().is_empty();
    let fetch_label = if s.ai_ui.fetching {
        "Fetching…"
    } else {
        "Fetch"
    };
    let model_controls = row()
        .gap(8.0)
        .center_y()
        .child(compact_input_box(222.0, p, model_input))
        .child(secondary_button(
            "ai-fetch-models",
            fetch_label,
            false,
            can_fetch,
            p,
            |st, _| start_fetch_models(st),
        ));

    let fallback_sys = TextEdit::new(&ai.system_prompt);
    let sys_edit = if s.ai_ui.loaded {
        &s.ai_ui.system_prompt
    } else {
        &fallback_sys
    };
    let sys_input = text_input(sys_edit, TextStyle::new(12.0, 400.0))
        .key("input-ai-system-prompt")
        .label("System prompt")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("Optional instructions prepended to each chat", p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            st.ai_ui
                .ensure_loaded(&st.prefs.ai, &st.data_dir, st.persist_prefs);
            &mut st.ai_ui.system_prompt
        }))
        .on_input_change(|st: &mut SettingsState, tx| {
            st.prefs.ai.system_prompt = st.ai_ui.system_prompt.text.clone();
            sync_prefs_and_launcher(st, tx);
        });

    let mut provider_rows = vec![
        setting_row(
            "Enable Quick AI",
            Some("Press Tab on any root search to ask AI; sends nothing when off".to_owned()),
            toggle_switch(
                "toggle-ai-enabled",
                "Enable Quick AI",
                on,
                true,
                p,
                |st, tx| {
                    st.prefs.ai.enabled = !st.prefs.ai.enabled;
                    sync_prefs_and_launcher(st, tx);
                },
            ),
            true,
            p,
        ),
        setting_row(
            "Provider",
            Some("OpenAI-compatible endpoint preset".to_owned()),
            dropdown_trigger(
                "dropdown-ai-provider",
                "Provider",
                ai.provider.label().to_owned(),
                s.ui.open_dropdown == Some(SettingsDropdown::AiProvider),
                Some(SettingsDropdown::AiProvider),
                on,
                p,
            ),
            on,
            p,
        ),
        setting_row(
            "Base URL",
            Some("Chat completions root ending before /chat/completions".to_owned()),
            compact_input_box(280.0, p, url_input),
            on,
            p,
        ),
        setting_row(
            "API Key",
            Some(if has_key {
                "Stored separately with 0600 permissions (never in settings.json)".to_owned()
            } else {
                "Stored separately in ai_key (0600); optional for local servers".to_owned()
            }),
            key_controls,
            on,
            p,
        ),
        setting_row(
            "Model",
            Some(s.ai_ui.models_status.as_ref().map_or_else(
                || "Model identifier sent to /chat/completions".to_owned(),
                |(m, _)| m.clone(),
            )),
            model_controls,
            on,
            p,
        ),
    ];

    if !s.ai_ui.fetched_models.is_empty() {
        let picked_label = if s.ai_ui.fetched_models.contains(&ai.model) {
            ai.model.clone()
        } else {
            format!("Choose from {} models…", s.ai_ui.fetched_models.len())
        };
        provider_rows.push(setting_row(
            "Available models",
            Some("Models returned by the endpoint".to_owned()),
            dropdown_trigger(
                "dropdown-ai-models",
                "Available models",
                picked_label,
                s.ui.open_dropdown == Some(SettingsDropdown::AiFetchedModels),
                Some(SettingsDropdown::AiFetchedModels),
                on,
                p,
            ),
            on,
            p,
        ));
    }

    provider_rows.push(setting_row(
        "System prompt",
        Some("Instructions prepended to every Quick AI conversation".to_owned()),
        compact_input_box(280.0, p, sys_input),
        on,
        p,
    ));

    let provider_card = settings_card("ai-provider-card", provider_rows, p);

    let (total, pinned, store_path) = {
        let store = s.ai_store.lock().unwrap_or_else(|e| e.into_inner());
        (store.len(), store.pinned_count(), store.store_path())
    };
    let path_label = store_path
        .as_ref()
        .map_or_else(|| "In-memory (preview)".to_owned(), |p| abbreviate_home(p));
    let conv_word = if total == 1 {
        "conversation"
    } else {
        "conversations"
    };

    let history_controls = row()
        .gap(8.0)
        .center_y()
        .child(secondary_button(
            "ai-open-history-btn",
            "Browse Chats",
            false,
            true,
            p,
            |st, _| {
                st.launcher.update(|launcher, tx| {
                    launcher.enter_ai_history_mode(Some(tx));
                });
                open_launcher_at_pref_position(st);
            },
        ))
        .child(secondary_button(
            "ai-clear-unpinned",
            "Clear Unpinned",
            true,
            total > pinned,
            p,
            |st, _| {
                let removed = st
                    .ai_store
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear_unpinned();
                if removed > 0 {
                    st.ai_revision.fetch_add(1, Ordering::AcqRel);
                }
            },
        ));

    let history_card = settings_card(
        "ai-history-card",
        vec![
            setting_row(
                "Save conversation history",
                Some(format!(
                    "Keep Quick AI chats locally on this {} so you can resume them",
                    launch_core::DEVICE
                )),
                toggle_switch(
                    "toggle-ai-save-history",
                    "Save conversation history",
                    ai.save_history,
                    true,
                    p,
                    |st, tx| {
                        st.prefs.ai.save_history = !st.prefs.ai.save_history;
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Keep conversations for",
                Some("Pinned conversations are never expired automatically".to_owned()),
                dropdown_trigger(
                    "dropdown-ai-retention",
                    "Keep conversations for",
                    format_retention_label(ai.retention_days),
                    s.ui.open_dropdown == Some(SettingsDropdown::AiRetention),
                    Some(SettingsDropdown::AiRetention),
                    ai.save_history,
                    p,
                ),
                ai.save_history,
                p,
            ),
            setting_row(
                "Saved conversations",
                Some(format!("{total} {conv_word} · {pinned} pinned")),
                history_controls,
                true,
                p,
            ),
            setting_row_styled_hint(
                "Location",
                Some(path_label),
                true,
                secondary_button(
                    "ai-reveal-store",
                    "Reveal",
                    false,
                    store_path.is_some(),
                    p,
                    |st, tx| {
                        if let Some(path) = st
                            .ai_store
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .store_path()
                        {
                            let _ = tx.reveal_path(path);
                        }
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let status_note = s
        .ai_ui
        .models_status
        .as_ref()
        .filter(|(_, is_err)| *is_err)
        .map(|(msg, _)| {
            col().w_full().px(2.0).child(
                text(msg.clone())
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.danger)
                    .wrap(),
            )
        });

    let open_chat_btn = small_button("ai-open-chat-btn", "Open Quick AI", p, |st, _| {
        st.launcher.update(|launcher, tx| {
            launcher.enter_ai_mode(None, Some(tx));
        });
        open_launcher_at_pref_position(st);
    });

    let mut out = vec![group_with(
        "Provider & Model",
        None,
        Some(open_chat_btn),
        provider_card,
        p,
    )];
    if let Some(note) = status_note {
        out.push(note);
    }
    out.push(render_presets_group(s, p));
    out.push(group("History & Retention", history_card, p));
    out
}

pub(super) fn render_ai_dropdown(s: &SettingsState, p: &Palette) -> Option<El> {
    match s.ui.open_dropdown {
        Some(SettingsDropdown::AiProvider) => {
            let options = AiProviderPreset::ALL
                .iter()
                .map(|&preset| (preset.label().to_owned(), s.prefs.ai.provider == preset))
                .collect();
            Some(dropdown_popover(
                "menu-ai-provider",
                "dropdown-ai-provider",
                "Provider",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&preset) = AiProviderPreset::ALL.get(idx) {
                        st.prefs.ai.provider = preset;
                        st.prefs.ai.base_url = preset.default_base_url().to_owned();
                        st.prefs.ai.model = preset.default_model().to_owned();
                        if st.ai_ui.loaded {
                            st.ai_ui.base_url = TextEdit::new(&st.prefs.ai.base_url);
                            st.ai_ui.model = TextEdit::new(&st.prefs.ai.model);
                        }
                        st.ai_ui.fetched_models.clear();
                        st.ai_ui.models_status = None;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        Some(SettingsDropdown::AiRetention) => {
            let options = RETENTION_OPTIONS
                .iter()
                .map(|&(days, label)| (label.to_owned(), s.prefs.ai.retention_days == days))
                .collect();
            Some(dropdown_popover(
                "menu-ai-retention",
                "dropdown-ai-retention",
                "Keep conversations for",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(days, _)) = RETENTION_OPTIONS.get(idx) {
                        st.prefs.ai.retention_days = days;
                        let removed = st
                            .ai_store
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_retention_days(days, launch_ai::now_unix_secs());
                        if removed > 0 {
                            st.ai_revision.fetch_add(1, Ordering::AcqRel);
                        }
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        Some(SettingsDropdown::AiFetchedModels) => {
            let models = s.ai_ui.fetched_models.clone();
            if models.is_empty() {
                return None;
            }
            let options = models
                .iter()
                .map(|id| (id.clone(), *id == s.prefs.ai.model))
                .collect();
            Some(dropdown_popover(
                "menu-ai-models",
                "dropdown-ai-models",
                "Available models",
                options,
                p,
                move |st, idx, tx| {
                    if let Some(id) = models.get(idx) {
                        st.prefs.ai.model = id.clone();
                        if st.ai_ui.loaded {
                            st.ai_ui.model = TextEdit::new(id);
                        }
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        _ => None,
    }
}

fn start_fetch_models(st: &mut SettingsState) {
    let base_url = st.prefs.ai.effective_base_url();
    if let Err(err) = launch_ai::build_models_url(&base_url) {
        st.ai_ui.models_status = Some((err, true));
        return;
    }
    if cfg!(test) || rune::is_headless() {
        return;
    }
    let api_key = if !st.ai_ui.api_key.text.trim().is_empty() {
        st.ai_ui.api_key.text.trim().to_owned()
    } else if !st.data_dir.as_os_str().is_empty() {
        launch_ai::load_api_key(&st.data_dir)
    } else {
        String::new()
    };
    st.ai_ui.fetching = true;
    st.ai_ui.models_status = Some(("Fetching models…".to_owned(), false));
    st.ai_ui
        .models_fetch
        .request((base_url, api_key), |(url, key)| {
            launch_ai::fetch_models(&url, &key)
        });
}
