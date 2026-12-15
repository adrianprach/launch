//! Quick AI preferences, stored under `UserPrefs::ai` (API key lives outside `settings.json`).

use serde::{Deserialize, Serialize};

pub const DEFAULT_AI_SYSTEM_PROMPT: &str = if cfg!(target_os = "macos") {
    "You are a concise, helpful assistant inside a macOS launcher. Answer directly and clearly using brief Markdown when useful."
} else if cfg!(target_os = "windows") {
    "You are a concise, helpful assistant inside a Windows desktop launcher. Answer directly and clearly using brief Markdown when useful."
} else {
    "You are a concise, helpful assistant inside a Linux desktop launcher. Answer directly and clearly using brief Markdown when useful."
};
pub const DEFAULT_AI_RETENTION_DAYS: u32 = 30;

/// Built-in OpenAI-compatible provider presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderPreset {
    #[default]
    OpenAi,
    OpenRouter,
    Gemini,
    Ollama,
    LmStudio,
    Custom,
}

impl AiProviderPreset {
    pub const ALL: [Self; 6] = [
        Self::OpenAi,
        Self::OpenRouter,
        Self::Gemini,
        Self::Ollama,
        Self::LmStudio,
        Self::Custom,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::OpenAi => "open_ai",
            Self::OpenRouter => "open_router",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
            Self::LmStudio => "lm_studio",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Gemini",
            Self::Ollama => "Ollama (Local)",
            Self::LmStudio => "LM Studio (Local)",
            Self::Custom => "Custom",
        }
    }

    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::Ollama => "http://localhost:11434/v1",
            Self::LmStudio => "http://localhost:1234/v1",
            Self::Custom => "",
        }
    }

    pub const fn default_model(self) -> &'static str {
        match self {
            Self::OpenAi => "gpt-4o-mini",
            Self::OpenRouter => "google/gemini-2.5-flash",
            Self::Gemini => "gemini-2.5-flash",
            Self::Ollama => "llama3.2",
            Self::LmStudio => "local-model",
            Self::Custom => "",
        }
    }

    pub const fn requires_api_key(self) -> bool {
        matches!(self, Self::OpenAi | Self::OpenRouter | Self::Gemini)
    }
}

/// A ready-made Quick AI request about a piece of text (Clipboard History → ⌘K): its `name` in
/// the action list and the `prompt` sent with the text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiPreset {
    pub name: String,
    pub prompt: String,
}

impl AiPreset {
    pub fn new(name: &str, prompt: &str) -> Self {
        Self {
            name: name.to_owned(),
            prompt: prompt.to_owned(),
        }
    }
}

/// At most this many presets are kept.
pub const MAX_AI_PRESETS: usize = 20;

/// The presets a new install starts with; the user can edit, remove or add to them.
pub fn default_ai_presets() -> Vec<AiPreset> {
    vec![
        AiPreset::new(
            "Summarize",
            "Summarize this text in a few short bullet points.",
        ),
        AiPreset::new("Explain", "Explain this clearly and briefly."),
        AiPreset::new(
            "Fix Spelling & Grammar",
            "Fix the spelling and grammar of this text. Keep its meaning, tone and formatting. \
             Reply with the corrected text only.",
        ),
        AiPreset::new(
            "Translate to English",
            "Translate this text to English. Reply with the translation only.",
        ),
    ]
}

fn default_true() -> bool {
    true
}

fn default_base_url() -> String {
    AiProviderPreset::OpenAi.default_base_url().to_owned()
}

fn default_model() -> String {
    AiProviderPreset::OpenAi.default_model().to_owned()
}

fn default_system_prompt() -> String {
    DEFAULT_AI_SYSTEM_PROMPT.to_owned()
}

fn default_retention_days() -> u32 {
    DEFAULT_AI_RETENTION_DAYS
}

/// Non-secret Quick AI settings persisted in `<data_dir>/settings.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub provider: AiProviderPreset,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
    #[serde(default = "default_true")]
    pub save_history: bool,
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    /// Ready-made requests offered on Clipboard History entries.
    #[serde(default = "default_ai_presets")]
    pub presets: Vec<AiPreset>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: AiProviderPreset::OpenAi,
            base_url: default_base_url(),
            model: default_model(),
            system_prompt: default_system_prompt(),
            save_history: true,
            retention_days: default_retention_days(),
            presets: default_ai_presets(),
        }
    }
}

impl AiSettings {
    /// Trimmed base URL without trailing slashes, falling back to the preset default when empty
    /// for non-custom providers.
    pub fn effective_base_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() && self.provider != AiProviderPreset::Custom {
            self.provider.default_base_url().to_owned()
        } else {
            trimmed.to_owned()
        }
    }

    /// Normalizes whitespace and clamps retention days.
    pub fn sanitized(mut self) -> Self {
        self.base_url = self.base_url.trim().trim_end_matches('/').to_owned();
        self.model = self.model.trim().to_owned();
        self.retention_days = self.retention_days.min(3_650);
        for preset in &mut self.presets {
            preset.name = preset.name.trim().to_owned();
            preset.prompt = preset.prompt.trim().to_owned();
        }
        self.presets
            .retain(|p| !p.name.is_empty() && !p.prompt.is_empty());
        self.presets.truncate(MAX_AI_PRESETS);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_presets_are_consistent() {
        let def = AiSettings::default();
        assert!(!def.enabled);
        assert_eq!(def.provider, AiProviderPreset::OpenAi);
        assert_eq!(def.effective_base_url(), "https://api.openai.com/v1");
        assert_eq!(def.model, "gpt-4o-mini");
        assert!(def.save_history);
        assert_eq!(def.retention_days, 30);

        for preset in AiProviderPreset::ALL {
            assert!(!preset.id().is_empty());
            assert!(!preset.label().is_empty());
        }
        assert!(!AiProviderPreset::Ollama.requires_api_key());
        assert!(!AiProviderPreset::LmStudio.requires_api_key());
        assert!(!AiProviderPreset::Custom.requires_api_key());
        assert!(AiProviderPreset::OpenRouter.requires_api_key());
        assert!(AiProviderPreset::Gemini.requires_api_key());
    }

    #[test]
    fn presets_default_and_clean_up() {
        let def = AiSettings::default();
        assert_eq!(def.presets, default_ai_presets());
        // Older settings without presets get the defaults; a saved empty list stays empty.
        let old: AiSettings = serde_json::from_str(r#"{"enabled": true}"#).unwrap();
        assert_eq!(old.presets, default_ai_presets());
        let none: AiSettings = serde_json::from_str(r#"{"presets": []}"#).unwrap();
        assert!(none.presets.is_empty());
        let messy: AiSettings = serde_json::from_str(
            r#"{"presets": [{"name": " Shorten ", "prompt": " Make it shorter. "},
                            {"name": "", "prompt": "x"}, {"name": "y", "prompt": " "}]}"#,
        )
        .unwrap();
        assert_eq!(
            messy.sanitized().presets,
            vec![AiPreset::new("Shorten", "Make it shorter.")]
        );
    }

    #[test]
    fn partial_json_and_sanitized_clamp_cleanly() {
        let parsed: AiSettings = serde_json::from_str(
            r#"{"enabled": true, "provider": "ollama", "retention_days": 99999}"#,
        )
        .expect("partial json parses");
        let clean = parsed.sanitized();
        assert!(clean.enabled);
        assert_eq!(clean.provider, AiProviderPreset::Ollama);
        assert_eq!(clean.retention_days, 3_650);
        assert!(clean.save_history);
        assert_eq!(clean.system_prompt, DEFAULT_AI_SYSTEM_PROMPT);

        let trailing = AiSettings {
            base_url: "  https://openrouter.ai/api/v1/// ".to_owned(),
            model: "  anthropic/claude-sonnet-4  ".to_owned(),
            ..AiSettings::default()
        }
        .sanitized();
        assert_eq!(
            trailing.effective_base_url(),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(trailing.model, "anthropic/claude-sonnet-4");
    }
}
