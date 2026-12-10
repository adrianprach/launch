//! Quick AI backend: OpenAI-compatible SSE streaming client, `0600` local API key store,
//! and local conversation history store with pinning, fuzzy search, and retention pruning.

pub mod client;
pub mod key_store;
pub mod store;

use std::time::{SystemTime, UNIX_EPOCH};

pub use client::{
    ChatMessage, SseLine, build_chat_url, build_models_url, fetch_models, format_http_error,
    parse_models_json, parse_sse_line, stream_chat_completion,
};
pub use key_store::{KEY_FILE, has_api_key, load_api_key, save_api_key};
pub use store::{
    AiConversation, AiConversationStore, AiTurn, MAX_CONVERSATIONS, STORE_FILE, UNTITLED,
    derive_title, prompt_with_context, sample_conversations,
};

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Concise relative age label ("just now", "5m ago", "2h ago", "3d ago").
pub fn format_relative_age(now_secs: i64, then_secs: i64) -> String {
    let delta = now_secs.saturating_sub(then_secs);
    if delta < 60 {
        "just now".to_owned()
    } else if delta < 3_600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else {
        format!("{}d ago", delta / 86_400)
    }
}
