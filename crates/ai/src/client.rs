//! Synchronous, cancel-aware OpenAI-compatible `/chat/completions` (SSE) and `/models` client.
//!
//! Uses workspace `ureq` + `native-tls` with zero child processes and zero `unsafe`.

use std::io::BufRead as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const PER_READ_TIMEOUT: Duration = Duration::from_secs(60);
const MODELS_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ERROR_BODY: u64 = 8 * 1024;
const MAX_JSON_BODY: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SseLine {
    Ignore,
    Delta(String),
    Done,
    Error(String),
}

pub fn build_chat_url(base_url: &str) -> Result<String, String> {
    let clean = normalize_base_url(base_url)?;
    if clean.ends_with("/chat/completions") {
        Ok(clean)
    } else {
        Ok(format!("{clean}/chat/completions"))
    }
}

pub fn build_models_url(base_url: &str) -> Result<String, String> {
    let clean = normalize_base_url(base_url)?;
    let root = clean.strip_suffix("/chat/completions").unwrap_or(&clean);
    if root.ends_with("/models") {
        Ok(root.to_owned())
    } else {
        Ok(format!("{root}/models"))
    }
}

fn normalize_base_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Set an API base URL in Settings → Quick AI.".to_owned());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err("Base URL must start with https:// or http://.".to_owned());
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return Err("Base URL must start with https:// or http://.".to_owned());
    }
    if rest.is_empty() || rest.starts_with('/') {
        return Err("Base URL is missing a host name.".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub fn parse_sse_line(line: &str) -> SseLine {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() || line.starts_with(':') {
        return SseLine::Ignore;
    }
    let Some(rest) = line.strip_prefix("data:") else {
        return SseLine::Ignore;
    };
    let data = rest.trim();
    if data.is_empty() {
        return SseLine::Ignore;
    }
    if data == "[DONE]" {
        return SseLine::Done;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(data) else {
        return SseLine::Ignore;
    };
    if let Some(err) = extract_error_message(&val) {
        return SseLine::Error(err);
    }
    if let Some(content) = extract_choice_text(&val)
        && !content.is_empty()
    {
        return SseLine::Delta(content.to_owned());
    }
    SseLine::Ignore
}

fn extract_choice_text(val: &serde_json::Value) -> Option<&str> {
    let choice = val.get("choices")?.as_array()?.first()?;
    choice
        .get("delta")
        .and_then(|d| d.get("content"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            choice
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| choice.get("text").and_then(serde_json::Value::as_str))
}

fn extract_error_message(val: &serde_json::Value) -> Option<String> {
    // Gemini's OpenAI-compatible endpoint wraps errors in a list: `[{"error": {...}}]`.
    if let Some(items) = val.as_array() {
        return items.iter().find_map(extract_error_message);
    }
    let err = val.get("error")?;
    if let Some(msg) = err.get("message").and_then(serde_json::Value::as_str) {
        let trimmed = msg.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    err.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn format_http_error(status: u16, body: &str) -> String {
    let api_msg = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => extract_error_message(&v),
        // A short plain-text body (some proxies and local servers) is still worth showing.
        Err(_) => {
            let text = body.trim();
            (!text.is_empty() && text.len() <= 300 && !text.starts_with('<'))
                .then(|| text.to_owned())
        }
    };
    let prefix = match status {
        401 | 403 => "Authentication failed (check your API key in Settings → Quick AI)",
        402 => {
            "Payment required by provider (out of credits, or billing not enabled for this model)"
        }
        404 => "Endpoint or model not found (check Base URL and Model)",
        429 => "Rate limited by provider",
        500..=599 => "Provider server error",
        _ => "Request failed",
    };
    match api_msg {
        Some(msg) => format!("{prefix} ({status}): {msg}"),
        None => format!("{prefix} (HTTP {status})."),
    }
}

pub fn parse_models_json(body: &str) -> Result<Vec<String>, String> {
    let val: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid models response: {e}"))?;
    if let Some(msg) = extract_error_message(&val) {
        return Err(msg);
    }
    let mut ids = Vec::new();
    if let Some(data) = val.get("data").and_then(serde_json::Value::as_array) {
        for item in data {
            if let Some(id) = item.get("id").and_then(serde_json::Value::as_str) {
                let t = id.trim();
                if !t.is_empty() {
                    ids.push(t.to_owned());
                }
            }
        }
    }
    if ids.is_empty()
        && let Some(models) = val.get("models").and_then(serde_json::Value::as_array)
    {
        for item in models {
            if let Some(name) = item
                .get("name")
                .or_else(|| item.get("id"))
                .and_then(serde_json::Value::as_str)
            {
                let t = name.trim();
                if !t.is_empty() {
                    ids.push(t.to_owned());
                }
            }
        }
    }
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err("No models returned by endpoint.".to_owned());
    }
    Ok(ids)
}

fn tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

/// Streams a chat completion over SSE (`stream: true`), invoking `on_delta` per content chunk.
///
/// Blocking: always run off the UI thread. Never called in headless runs or tests.
pub fn stream_chat_completion(
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
    mut on_delta: impl FnMut(String),
) -> Result<(), String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("Set a model name in Settings → Quick AI.".to_owned());
    }
    let url = build_chat_url(base_url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        .timeout_per_read(Some(PER_READ_TIMEOUT))
        .http_status_as_error(false)
        .tls_config(tls_config())
        .user_agent("Launch")
        .build()
        .into();

    #[derive(Serialize)]
    struct Req<'a> {
        model: &'a str,
        stream: bool,
        messages: &'a [ChatMessage],
    }

    let mut req = agent
        .post(&url)
        .header("Accept", "text/event-stream")
        .header("Content-Type", "application/json");
    let key = api_key.trim();
    if !key.is_empty() {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }

    let payload = serde_json::to_vec(&Req {
        model,
        stream: true,
        messages,
    })
    .map_err(|e| format!("Failed encoding request: {e}"))?;

    let mut response = req
        .send(&payload[..])
        .map_err(|e| format!("Network error: {e}"))?;

    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_ERROR_BODY)
            .read_to_string()
            .unwrap_or_default();
        return Err(format_http_error(status, &body));
    }

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if content_type.contains("application/json") && !content_type.contains("text/event-stream") {
        let raw = response
            .body_mut()
            .with_config()
            .limit(MAX_JSON_BODY)
            .read_to_string()
            .map_err(|e| format!("Failed reading response: {e}"))?;
        let val: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid JSON response: {e}"))?;
        if let Some(err) = extract_error_message(&val) {
            return Err(err);
        }
        if let Some(text) = extract_choice_text(&val)
            && !text.is_empty()
        {
            on_delta(text.to_owned());
        }
        return Ok(());
    }

    let mut reader = std::io::BufReader::new(response.into_body().into_reader());
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                match parse_sse_line(&line) {
                    SseLine::Ignore => {}
                    SseLine::Delta(chunk) => on_delta(chunk),
                    SseLine::Done => break,
                    SseLine::Error(msg) => return Err(msg),
                }
            }
            Err(_) if cancel.load(Ordering::Acquire) => return Ok(()),
            Err(err) => return Err(format!("Stream interrupted: {err}")),
        }
    }
    Ok(())
}

/// Fetches available model IDs from `GET <base_url>/models`. Blocking; call off the UI thread.
pub fn fetch_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let url = build_models_url(base_url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(MODELS_TIMEOUT))
        .http_status_as_error(false)
        .tls_config(tls_config())
        .user_agent("Launch")
        .build()
        .into();

    let mut req = agent.get(&url).header("Accept", "application/json");
    let key = api_key.trim();
    if !key.is_empty() {
        req = req.header("Authorization", &format!("Bearer {key}"));
    }
    let mut response = req.call().map_err(|e| format!("Network error: {e}"))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_JSON_BODY)
        .read_to_string()
        .map_err(|e| format!("Failed reading models response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format_http_error(status, &body));
    }
    parse_models_json(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_chat_and_models_urls() {
        assert_eq!(
            build_chat_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            build_chat_url("http://localhost:11434/v1").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            build_chat_url("https://openrouter.ai/api/v1/chat/completions").unwrap(),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(
            build_models_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://api.openai.com/v1/chat/completions").unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert!(build_chat_url("").is_err());
        assert!(build_chat_url("ftp://example.com/v1").is_err());
        assert!(build_chat_url("https://").is_err());
    }

    #[test]
    fn parses_sse_lines_for_deltas_done_errors_and_noise() {
        assert_eq!(parse_sse_line(""), SseLine::Ignore);
        assert_eq!(parse_sse_line(": OPENROUTER PROCESSING"), SseLine::Ignore);
        assert_eq!(parse_sse_line("event: ping"), SseLine::Ignore);
        assert_eq!(parse_sse_line("data: [DONE]\r\n"), SseLine::Done);
        assert_eq!(
            parse_sse_line(
                r#"data: {"choices":[{"delta":{"role":"assistant","reasoning":"hm"}}]}"#
            ),
            SseLine::Ignore
        );
        assert_eq!(
            parse_sse_line(r#"data: {"choices":[{"delta":{"content":"Hello"}}]}"#),
            SseLine::Delta("Hello".to_owned())
        );
        assert_eq!(
            parse_sse_line(r#"data: {"choices":[{"message":{"content":"Full"}}]}"#),
            SseLine::Delta("Full".to_owned())
        );
        assert_eq!(
            parse_sse_line(r#"data: {"error":{"message":"Quota exceeded"}}"#),
            SseLine::Error("Quota exceeded".to_owned())
        );
    }

    #[test]
    fn parses_openai_and_ollama_model_lists_and_http_errors() {
        let openai = r#"{"data":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"},{"id":"gpt-4o"}]}"#;
        assert_eq!(
            parse_models_json(openai).unwrap(),
            vec!["gpt-4o".to_owned(), "gpt-4o-mini".to_owned()]
        );

        let ollama = r#"{"models":[{"name":"qwen2.5"},{"name":"llama3.2"}]}"#;
        assert_eq!(
            parse_models_json(ollama).unwrap(),
            vec!["llama3.2".to_owned(), "qwen2.5".to_owned()]
        );

        let msg = format_http_error(401, r#"{"error":{"message":"Incorrect API key"}}"#);
        assert!(msg.contains("Authentication failed") && msg.contains("Incorrect API key"));
        assert!(format_http_error(429, "<html>busy</html>").contains("HTTP 429"));
        assert!(format_http_error(429, "too many").contains("too many"));

        // Gemini wraps the error object in a list.
        let gemini = r#"[{"error":{"code":402,"message":"Billing required for this model","status":"FAILED_PRECONDITION"}}]"#;
        let msg = format_http_error(402, gemini);
        assert!(
            msg.contains("Payment required") && msg.contains("Billing required for this model"),
            "{msg}"
        );
        assert_eq!(
            parse_sse_line(&format!("data: {gemini}")),
            SseLine::Error("Billing required for this model".to_owned())
        );
    }
}
