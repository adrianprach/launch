//! Raycast `.rayconfig` and standalone JSON export decryption + parsing.
//!
//! Runs completely offline in pure Rust (`#![forbid(unsafe_code)]`, zero child processes,
//! zero network requests). Secrets/passwords passed to [`decrypt_rayconfig_json`] are
//! never logged or stored.

use std::collections::HashSet;
use std::fmt;
use std::io::Read as _;

use flate2::read::GzDecoder;

use crate::NavStyle;
use crate::raycast_crypto::{aes256_cbc_decrypt, md5, sha256};

/// Maximum decompressed payload size allowed from a `.rayconfig` gzip stream (64 MiB).
const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RaycastImportError {
    PasswordRequired,
    WrongPasswordOrCorrupt,
    InvalidJson(String),
    Io(String),
}

impl fmt::Display for RaycastImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PasswordRequired => {
                write!(
                    f,
                    "This .rayconfig file is encrypted — enter its export password."
                )
            }
            Self::WrongPasswordOrCorrupt => write!(
                f,
                "Could not decrypt file — check the export password or confirm the file isn't corrupt."
            ),
            Self::InvalidJson(err) => write!(f, "Decrypted config is not valid JSON: {err}"),
            Self::Io(err) => write!(f, "Could not read config file: {err}"),
        }
    }
}

impl std::error::Error for RaycastImportError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedSnippet {
    pub title: String,
    pub keyword: String,
    pub content: String,
    pub shortcut: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedQuicklink {
    pub name: String,
    pub url_template: String,
    pub alias: String,
    pub open_with: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedNote {
    pub title: String,
    pub body: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedCommandPref {
    pub id: String,
    pub alias: Option<String>,
    pub hotkey: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedPrefs {
    pub launcher_shortcut: Option<String>,
    pub clipboard_shortcut: Option<String>,
    pub snippets_shortcut: Option<String>,
    pub notes_shortcut: Option<String>,
    pub nav_style: Option<NavStyle>,
    pub pop_to_root_secs: Option<u32>,
    pub show_menu_bar: Option<bool>,
    pub commands: Vec<ImportedCommandPref>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RaycastImportBundle {
    pub snippets: Vec<ImportedSnippet>,
    pub quicklinks: Vec<ImportedQuicklink>,
    pub notes: Vec<ImportedNote>,
    pub prefs: ImportedPrefs,
}

/// Returns `true` when `bytes` does not look like plain JSON or raw gzip and requires an
/// export password to decrypt.
pub fn needs_password(bytes: &[u8]) -> bool {
    !looks_like_json(bytes) && !is_gzip(bytes)
}

fn strip_bom_ws(mut bytes: &[u8]) -> &[u8] {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        bytes = rest;
    }
    while let Some((&b, rest)) = bytes.split_first() {
        if b.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn looks_like_json(bytes: &[u8]) -> bool {
    matches!(strip_bom_ws(bytes).first(), Some(b'{' | b'['))
}

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
}

fn gunzip_capped(bytes: &[u8]) -> Option<Vec<u8>> {
    if !is_gzip(bytes) {
        return None;
    }
    let decoder = GzDecoder::new(bytes);
    let mut limited = decoder.take((MAX_DECOMPRESSED_BYTES + 1) as u64);
    let mut out = Vec::new();
    limited.read_to_end(&mut out).ok()?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return None;
    }
    Some(out)
}

fn try_decode_payload(decrypted: &[u8]) -> Option<serde_json::Value> {
    if is_gzip(decrypted) {
        let json_bytes = gunzip_capped(decrypted)?;
        return serde_json::from_slice(&json_bytes).ok();
    }
    if decrypted.len() > 18 && is_gzip(&decrypted[16..]) {
        let json_bytes = gunzip_capped(&decrypted[16..])?;
        return serde_json::from_slice(&json_bytes).ok();
    }
    if looks_like_json(decrypted) {
        return serde_json::from_slice(strip_bom_ws(decrypted)).ok();
    }
    None
}

fn evp_bytes_to_key_sha256(password: &[u8], salt: Option<&[u8]>) -> ([u8; 32], [u8; 16]) {
    let mut input = Vec::with_capacity(password.len() + 8);
    input.extend_from_slice(password);
    if let Some(s) = salt {
        input.extend_from_slice(s);
    }
    let d1 = sha256(&input);

    let mut d2_in = Vec::with_capacity(32 + input.len());
    d2_in.extend_from_slice(&d1);
    d2_in.extend_from_slice(&input);
    let d2 = sha256(&d2_in);

    let mut iv = [0u8; 16];
    iv.copy_from_slice(&d2[..16]);
    (d1, iv)
}

fn evp_bytes_to_key_md5(password: &[u8], salt: Option<&[u8]>) -> ([u8; 32], [u8; 16]) {
    let mut tail = Vec::with_capacity(password.len() + 8);
    tail.extend_from_slice(password);
    if let Some(s) = salt {
        tail.extend_from_slice(s);
    }
    let d1 = md5(&tail);

    let mut d2_in = Vec::with_capacity(16 + tail.len());
    d2_in.extend_from_slice(&d1);
    d2_in.extend_from_slice(&tail);
    let d2 = md5(&d2_in);

    let mut d3_in = Vec::with_capacity(16 + tail.len());
    d3_in.extend_from_slice(&d2);
    d3_in.extend_from_slice(&tail);
    let d3 = md5(&d3_in);

    let mut key = [0u8; 32];
    key[..16].copy_from_slice(&d1);
    key[16..].copy_from_slice(&d2);
    (key, d3)
}

/// Decrypts (if needed) and parses a `.rayconfig` or Raycast JSON export into a JSON value.
pub fn decrypt_rayconfig_json(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<serde_json::Value, RaycastImportError> {
    if looks_like_json(bytes) {
        return serde_json::from_slice(strip_bom_ws(bytes))
            .map_err(|e| RaycastImportError::InvalidJson(e.to_string()));
    }
    if is_gzip(bytes) {
        let json_bytes = gunzip_capped(bytes).ok_or(RaycastImportError::WrongPasswordOrCorrupt)?;
        return serde_json::from_slice(&json_bytes)
            .map_err(|e| RaycastImportError::InvalidJson(e.to_string()));
    }

    let pw = password
        .filter(|p| !p.is_empty())
        .ok_or(RaycastImportError::PasswordRequired)?
        .as_bytes();

    if bytes.starts_with(b"Salted__") {
        if bytes.len() < 32 || !(bytes.len() - 16).is_multiple_of(16) {
            return Err(RaycastImportError::WrongPasswordOrCorrupt);
        }
        let salt = &bytes[8..16];
        let body = &bytes[16..];
        let (key_sha, iv_sha) = evp_bytes_to_key_sha256(pw, Some(salt));
        let (key_md5, iv_md5) = evp_bytes_to_key_md5(pw, Some(salt));
        for (key, iv) in [(key_sha, iv_sha), (key_md5, iv_md5)] {
            if let Some(plain) = aes256_cbc_decrypt(&key, &iv, body)
                && let Some(val) = try_decode_payload(&plain)
            {
                return Ok(val);
            }
        }
        return Err(RaycastImportError::WrongPasswordOrCorrupt);
    }

    if bytes.len() < 16 || !bytes.len().is_multiple_of(16) {
        return Err(RaycastImportError::WrongPasswordOrCorrupt);
    }

    let (hash1, hash2_iv) = evp_bytes_to_key_sha256(pw, None);
    let hash2_full = {
        let mut buf = Vec::with_capacity(32 + pw.len());
        buf.extend_from_slice(&hash1);
        buf.extend_from_slice(pw);
        sha256(&buf)
    };
    let (md5_key, md5_iv) = evp_bytes_to_key_md5(pw, None);

    let mut attempts: Vec<([u8; 32], [u8; 16], &[u8])> = Vec::with_capacity(6);
    if bytes.len() >= 32 {
        let mut head_iv = [0u8; 16];
        head_iv.copy_from_slice(&bytes[..16]);
        let rest = &bytes[16..];
        attempts.push((hash1, head_iv, rest));
        attempts.push((md5_key, head_iv, rest));
    }
    attempts.push((hash1, hash2_iv, bytes));
    attempts.push((hash2_full, hash2_iv, bytes));
    attempts.push((hash1, [0u8; 16], bytes));
    attempts.push((md5_key, md5_iv, bytes));

    for (key, iv, ct) in attempts {
        if let Some(plain) = aes256_cbc_decrypt(&key, &iv, ct)
            && let Some(val) = try_decode_payload(&plain)
        {
            return Ok(val);
        }
    }

    Err(RaycastImportError::WrongPasswordOrCorrupt)
}

/// Normalises a Raycast hotkey string (e.g. `"Command-Shift-V"`, `"⌥ Space"`, `"⌘⇧S"`)
/// into Launch's `+`-separated syntax (e.g. `"cmd+shift+v"`).
pub fn normalize_raycast_hotkey(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key_token: Option<String> = None;

    let symbol_only = !trimmed.contains(['-', '+', ' '])
        && trimmed.chars().any(|c| matches!(c, '⌘' | '⌥' | '⌃' | '⇧'));

    if symbol_only {
        let mut rest = String::new();
        for ch in trimmed.chars() {
            match ch {
                '⌃' => ctrl = true,
                '⌥' => alt = true,
                '⇧' => shift = true,
                '⌘' => cmd = true,
                other => rest.push(other),
            }
        }
        key_token = normalize_key_atom(&rest);
    } else {
        for raw_part in trimmed.split(['-', '+', ' ']) {
            let mut part = raw_part.trim().to_owned();
            if part.is_empty() {
                continue;
            }
            // Also peel leading Unicode modifier glyphs attached to the final key.
            while let Some(first) = part.chars().next() {
                match first {
                    '⌃' => ctrl = true,
                    '⌥' => alt = true,
                    '⇧' => shift = true,
                    '⌘' => cmd = true,
                    _ => break,
                }
                part = part[first.len_utf8()..].trim().to_owned();
            }
            if part.is_empty() {
                continue;
            }
            match part.to_ascii_lowercase().as_str() {
                "command" | "cmd" | "super" | "meta" => cmd = true,
                "option" | "opt" | "alt" => alt = true,
                "control" | "ctrl" => ctrl = true,
                "shift" => shift = true,
                "hyper" => return None,
                _ => key_token = normalize_key_atom(&part),
            }
        }
    }

    let key = key_token?;
    if !(ctrl || alt || shift || cmd) {
        return None;
    }
    let mut out = Vec::with_capacity(5);
    if ctrl {
        out.push("ctrl");
    }
    if alt {
        out.push("alt");
    }
    if shift {
        out.push("shift");
    }
    if cmd {
        out.push("cmd");
    }
    out.push(&key);
    Some(out.join("+"))
}

fn normalize_key_atom(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "space" | "spacebar" | "␣" => "space".to_owned(),
        "return" | "enter" | "↩" | "↵" => "enter".to_owned(),
        "tab" | "⇥" => "tab".to_owned(),
        "escape" | "esc" | "⎋" => "escape".to_owned(),
        "backspace" | "delete" | "⌫" => "backspace".to_owned(),
        "forwarddelete" | "del" | "⌦" => "delete".to_owned(),
        "up" | "uparrow" | "↑" => "up".to_owned(),
        "down" | "downarrow" | "↓" => "down".to_owned(),
        "left" | "leftarrow" | "←" => "left".to_owned(),
        "right" | "rightarrow" | "→" => "right".to_owned(),
        "home" => "home".to_owned(),
        "end" => "end".to_owned(),
        "pageup" => "pageup".to_owned(),
        "pagedown" => "pagedown".to_owned(),
        "comma" => ",".to_owned(),
        "period" => ".".to_owned(),
        "slash" => "/".to_owned(),
        "backslash" => "\\".to_owned(),
        "minus" => "-".to_owned(),
        "equal" | "equals" => "=".to_owned(),
        "leftbracket" => "[".to_owned(),
        "rightbracket" => "]".to_owned(),
        "semicolon" => ";".to_owned(),
        "quote" | "apostrophe" => "'".to_owned(),
        "grave" | "backquote" => "`".to_owned(),
        s if s.starts_with('f')
            && s.len() <= 3
            && s[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            s.to_owned()
        }
        s if s.chars().count() == 1 => s.to_owned(),
        _ => return None,
    };
    Some(mapped)
}

fn extract_hotkey_value(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return normalize_raycast_hotkey(s);
    }
    let obj = val.as_object()?;
    let key_str = obj
        .get("key")
        .or_else(|| obj.get("keyEquivalent"))
        .and_then(serde_json::Value::as_str)?;
    let key = normalize_key_atom(key_str)?;
    let mods = obj.get("modifiers")?.as_array()?;
    let mut parts = Vec::new();
    for m in mods {
        if let Some(ms) = m.as_str() {
            match ms.trim().to_ascii_lowercase().as_str() {
                "command" | "cmd" | "super" | "meta" => parts.push("cmd"),
                "option" | "opt" | "alt" => parts.push("alt"),
                "control" | "ctrl" => parts.push("ctrl"),
                "shift" => parts.push("shift"),
                _ => {}
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(&key);
    Some(parts.join("+"))
}

/// Normalises Raycast template placeholders into Launch template syntax (`{argument name="query"}`,
/// `{clipboard}`, `{date}`, `{time}`, `{datetime}`, `{uuid}`, `{cursor}`, `{selection}`).
pub fn normalize_raycast_placeholders(raw: &str, is_quicklink: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 1..];
        let Some(end) = after_open.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &after_open[..end];
        let trimmed = token.trim();
        let lower = trimmed.to_ascii_lowercase();
        let replaced = match lower.as_str() {
            "query" if is_quicklink => "{argument name=\"query\"}".to_owned(),
            "argument" | "arg" => {
                if is_quicklink {
                    "{argument name=\"query\"}".to_owned()
                } else {
                    "{argument name=\"argument\"}".to_owned()
                }
            }
            "clipboard" => "{clipboard}".to_owned(),
            "selection" => "{selection}".to_owned(),
            "date" => "{date}".to_owned(),
            "time" => "{time}".to_owned(),
            "datetime" => "{datetime}".to_owned(),
            "uuid" => "{uuid}".to_owned(),
            "cursor" | "cursor-position" => "{cursor}".to_owned(),
            _ => format!("{{{token}}}"),
        };
        out.push_str(&replaced);
        rest = &after_open[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parses either a standalone JSON export array (Snippets / Quicklinks) or a full `.rayconfig`
/// JSON object into a [`RaycastImportBundle`].
pub fn parse_raycast_value(val: &serde_json::Value) -> RaycastImportBundle {
    let mut bundle = RaycastImportBundle::default();
    let mut seen_snippets = HashSet::new();
    let mut seen_quicklinks = HashSet::new();
    let mut seen_notes = HashSet::new();

    match val {
        serde_json::Value::Array(items) => {
            for entry in items {
                if let Some(obj) = entry.as_object() {
                    if obj.contains_key("text") || obj.contains_key("content") {
                        collect_snippet_obj(obj, &mut bundle.snippets, &mut seen_snippets);
                    } else if obj.contains_key("link")
                        || obj.contains_key("url")
                        || obj.contains_key("url_template")
                    {
                        collect_quicklink_obj(obj, &mut bundle.quicklinks, &mut seen_quicklinks);
                    } else if obj.contains_key("document") || obj.contains_key("markdown") {
                        collect_note_obj(obj, &mut bundle.notes, &mut seen_notes);
                    }
                }
            }
        }
        serde_json::Value::Object(root) => {
            collect_from_object(
                root,
                &mut bundle,
                &mut seen_snippets,
                &mut seen_quicklinks,
                &mut seen_notes,
                0,
            );
        }
        _ => {}
    }

    bundle
}

fn collect_from_object(
    obj: &serde_json::Map<String, serde_json::Value>,
    bundle: &mut RaycastImportBundle,
    seen_snippets: &mut HashSet<String>,
    seen_quicklinks: &mut HashSet<String>,
    seen_notes: &mut HashSet<String>,
    depth: usize,
) {
    if depth > 6 {
        return;
    }

    extract_prefs_from_obj(obj, &mut bundle.prefs);

    for (key, value) in obj {
        let k_lower = key.to_ascii_lowercase();
        if k_lower == "snippets" || k_lower == "builtin_package_snippets" {
            extract_snippets_from_value(value, &mut bundle.snippets, seen_snippets, 0);
            extract_package_hotkey(value, &mut bundle.prefs.snippets_shortcut);
            continue;
        }
        if k_lower == "quicklinks" || k_lower == "builtin_package_quicklinks" {
            extract_quicklinks_from_value(value, &mut bundle.quicklinks, seen_quicklinks, 0);
            continue;
        }
        if matches!(
            k_lower.as_str(),
            "floatingnotes" | "notes" | "builtin_package_floatingnotes" | "builtin_package_notes"
        ) {
            extract_notes_from_value(value, &mut bundle.notes, seen_notes, 0);
            extract_package_hotkey(value, &mut bundle.prefs.notes_shortcut);
            continue;
        }
        if k_lower == "builtin_package_clipboardhistory" || k_lower == "clipboardhistory" {
            extract_package_hotkey(value, &mut bundle.prefs.clipboard_shortcut);
        }

        if matches!(
            k_lower.as_str(),
            "commands" | "builtinpackages" | "builtin_packages" | "preferences" | "settings"
        ) {
            collect_commands_and_prefs(value, bundle);
        }

        match value {
            serde_json::Value::Object(child) => {
                if let Some(cmd_id) = map_raycast_command_id(key) {
                    collect_single_command_pref(cmd_id, child, &mut bundle.prefs);
                }
                collect_from_object(
                    child,
                    bundle,
                    seen_snippets,
                    seen_quicklinks,
                    seen_notes,
                    depth + 1,
                );
            }
            serde_json::Value::Array(arr)
                if k_lower.contains("package") || k_lower.contains("extension") =>
            {
                for item in arr {
                    if let Some(child) = item.as_object() {
                        collect_from_object(
                            child,
                            bundle,
                            seen_snippets,
                            seen_quicklinks,
                            seen_notes,
                            depth + 1,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn extract_package_hotkey(val: &serde_json::Value, target: &mut Option<String>) {
    if target.is_some() {
        return;
    }
    let Some(obj) = val.as_object() else {
        return;
    };
    if let Some(hk) = obj.get("hotkey").and_then(extract_hotkey_value) {
        *target = Some(hk);
        return;
    }
    if let Some(cmds) = obj.get("commands").and_then(serde_json::Value::as_object) {
        for cmd_val in cmds.values() {
            if let Some(hk) = cmd_val.get("hotkey").and_then(extract_hotkey_value) {
                *target = Some(hk);
                return;
            }
        }
    }
}

fn collect_commands_and_prefs(val: &serde_json::Value, bundle: &mut RaycastImportBundle) {
    let Some(obj) = val.as_object() else {
        return;
    };
    extract_prefs_from_obj(obj, &mut bundle.prefs);
    for (k, v) in obj {
        if let Some(child) = v.as_object()
            && let Some(cmd_id) = map_raycast_command_id(k)
        {
            collect_single_command_pref(cmd_id, child, &mut bundle.prefs);
        }
    }
}

fn collect_single_command_pref(
    cmd_id: &str,
    obj: &serde_json::Map<String, serde_json::Value>,
    prefs: &mut ImportedPrefs,
) {
    let alias = obj
        .get("alias")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let hotkey = obj.get("hotkey").and_then(extract_hotkey_value);
    let enabled = obj.get("enabled").and_then(serde_json::Value::as_bool);

    match cmd_id {
        "__launcher_root__" => {
            if prefs.launcher_shortcut.is_none()
                && let Some(hk) = hotkey
            {
                prefs.launcher_shortcut = Some(hk);
            }
            return;
        }
        "__notes__" => {
            if prefs.notes_shortcut.is_none()
                && let Some(hk) = hotkey
            {
                prefs.notes_shortcut = Some(hk);
            }
            return;
        }
        "builtin:clipboard" if prefs.clipboard_shortcut.is_none() => {
            if let Some(hk) = &hotkey {
                prefs.clipboard_shortcut = Some(hk.clone());
            }
        }
        "builtin:snippets" if prefs.snippets_shortcut.is_none() => {
            if let Some(hk) = &hotkey {
                prefs.snippets_shortcut = Some(hk.clone());
            }
        }
        _ => {}
    }

    if alias.is_some() || hotkey.is_some() || enabled.is_some() {
        prefs.commands.push(ImportedCommandPref {
            id: cmd_id.to_owned(),
            alias,
            hotkey,
            enabled,
        });
    }
}

fn map_raycast_command_id(raw: &str) -> Option<&'static str> {
    let norm: String = raw
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match norm.as_str() {
        "rootsearch" | "raycast" | "openraycast" => Some("__launcher_root__"),
        "clipboardhistory" | "builtinpackageclipboardhistory" | "searchclipboardhistory" => {
            Some("builtin:clipboard")
        }
        "snippets" | "searchsnippets" | "builtinpackagesnippets" => Some("builtin:snippets"),
        "createsnippet" => Some("builtin:new-snippet"),
        "quicklinks" | "searchquicklinks" | "builtinpackagequicklinks" => {
            Some("builtin:search-quicklinks")
        }
        "createquicklink" => Some("builtin:create-quicklink"),
        "floatingnotes" | "builtinpackagefloatingnotes" | "notes" => Some("__notes__"),
        "createnote" | "createfloatingnote" => Some("builtin:new-note"),
        "searchnotes" | "searchfloatingnotes" => Some("builtin:search-notes"),
        "settings" | "preferences" | "raycastsettings" => Some("builtin:settings"),
        _ => None,
    }
}

fn extract_prefs_from_obj(
    obj: &serde_json::Map<String, serde_json::Value>,
    prefs: &mut ImportedPrefs,
) {
    if prefs.launcher_shortcut.is_none() {
        for key in [
            "raycastShouldOpenWithHotkey",
            "navigationCommandHotkey",
            "mainWindowHotkey",
            "openHotkey",
            "launcherHotkey",
        ] {
            if let Some(hk) = obj.get(key).and_then(extract_hotkey_value) {
                prefs.launcher_shortcut = Some(hk);
                break;
            }
        }
    }
    if prefs.nav_style.is_none() {
        if let Some(vim) = obj
            .get("useVimNavigation")
            .or_else(|| obj.get("vimMode"))
            .and_then(serde_json::Value::as_bool)
        {
            prefs.nav_style = Some(if vim { NavStyle::Vim } else { NavStyle::Arrows });
        } else if let Some(style) = obj
            .get("navigationStyle")
            .and_then(serde_json::Value::as_str)
        {
            let lower = style.trim().to_ascii_lowercase();
            if lower.contains("vim") {
                prefs.nav_style = Some(NavStyle::Vim);
            } else if lower.contains("arrow") || lower == "standard" {
                prefs.nav_style = Some(NavStyle::Arrows);
            }
        }
    }
    if prefs.pop_to_root_secs.is_none()
        && let Some(secs) = obj
            .get("popToRootTimeout")
            .or_else(|| obj.get("popToRootInterval"))
            .and_then(serde_json::Value::as_u64)
    {
        prefs.pop_to_root_secs = u32::try_from(secs).ok().map(|s| s.min(86_400));
    }
    if prefs.show_menu_bar.is_none()
        && let Some(show) = obj
            .get("showMenuBarIcon")
            .or_else(|| obj.get("menuBarIconEnabled"))
            .and_then(serde_json::Value::as_bool)
    {
        prefs.show_menu_bar = Some(show);
    }
}

fn extract_snippets_from_value(
    val: &serde_json::Value,
    out: &mut Vec<ImportedSnippet>,
    seen: &mut HashSet<String>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    collect_snippet_obj(obj, out, seen);
                }
            }
        }
        serde_json::Value::Object(obj) => {
            if obj.contains_key("text") && (obj.contains_key("name") || obj.contains_key("title")) {
                collect_snippet_obj(obj, out, seen);
                return;
            }
            for child in obj.values() {
                if matches!(
                    child,
                    serde_json::Value::Array(_) | serde_json::Value::Object(_)
                ) {
                    extract_snippets_from_value(child, out, seen, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn collect_snippet_obj(
    obj: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<ImportedSnippet>,
    seen: &mut HashSet<String>,
) {
    let raw_content = obj
        .get("text")
        .or_else(|| obj.get("content"))
        .and_then(serde_json::Value::as_str);
    let Some(content) = raw_content.filter(|s| !s.trim().is_empty()) else {
        return;
    };
    let normalized_content = normalize_raycast_placeholders(content, false);
    let keyword = obj
        .get("keyword")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let title = obj
        .get("name")
        .or_else(|| obj.get("title"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            normalized_content
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(|l| l.chars().take(60).collect())
        })
        .unwrap_or_else(|| "Imported Snippet".to_owned());
    let shortcut = obj.get("hotkey").and_then(extract_hotkey_value);
    let dedup_key = format!(
        "{}\0{}\0{}",
        title.to_ascii_lowercase(),
        keyword.to_ascii_lowercase(),
        normalized_content
    );
    if seen.insert(dedup_key) {
        out.push(ImportedSnippet {
            title,
            keyword,
            content: normalized_content,
            shortcut,
        });
    }
}

fn extract_quicklinks_from_value(
    val: &serde_json::Value,
    out: &mut Vec<ImportedQuicklink>,
    seen: &mut HashSet<String>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    collect_quicklink_obj(obj, out, seen);
                }
            }
        }
        serde_json::Value::Object(obj) => {
            if obj.contains_key("link")
                || obj.contains_key("url")
                || obj.contains_key("url_template")
            {
                collect_quicklink_obj(obj, out, seen);
                return;
            }
            for child in obj.values() {
                if matches!(
                    child,
                    serde_json::Value::Array(_) | serde_json::Value::Object(_)
                ) {
                    extract_quicklinks_from_value(child, out, seen, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn collect_quicklink_obj(
    obj: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<ImportedQuicklink>,
    seen: &mut HashSet<String>,
) {
    let raw_url = obj
        .get("link")
        .or_else(|| obj.get("url"))
        .or_else(|| obj.get("url_template"))
        .and_then(serde_json::Value::as_str);
    let Some(raw_url) = raw_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let url_template = normalize_raycast_placeholders(raw_url, true);
    let name = obj
        .get("name")
        .or_else(|| obj.get("title"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(url_template.as_str())
        .to_owned();
    let alias = obj
        .get("alias")
        .or_else(|| obj.get("keyword"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let open_with = obj
        .get("openWith")
        .or_else(|| obj.get("application"))
        .or_else(|| obj.get("open_with"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| {
                    v.get("bundleId")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .or_else(|| {
                    v.get("path")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
        })
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let dedup_key = format!("{}\0{}", name.to_ascii_lowercase(), url_template);
    if seen.insert(dedup_key) {
        out.push(ImportedQuicklink {
            name,
            url_template,
            alias,
            open_with,
        });
    }
}

fn extract_notes_from_value(
    val: &serde_json::Value,
    out: &mut Vec<ImportedNote>,
    seen: &mut HashSet<String>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    collect_note_obj(obj, out, seen);
                }
            }
        }
        serde_json::Value::Object(obj) => {
            if obj.contains_key("document")
                || obj.contains_key("markdown")
                || obj.contains_key("body")
            {
                collect_note_obj(obj, out, seen);
                return;
            }
            for child in obj.values() {
                if matches!(
                    child,
                    serde_json::Value::Array(_) | serde_json::Value::Object(_)
                ) {
                    extract_notes_from_value(child, out, seen, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn collect_note_obj(
    obj: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<ImportedNote>,
    seen: &mut HashSet<String>,
) {
    let raw_body = obj
        .get("markdown")
        .or_else(|| obj.get("body"))
        .or_else(|| obj.get("text"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .or_else(|| obj.get("document").and_then(ast_to_markdown))
        .or_else(|| {
            obj.get("content").and_then(|v| match v {
                serde_json::Value::String(s) => Some(s.clone()),
                _ => ast_to_markdown(v),
            })
        });

    let Some(mut body) = raw_body else {
        return;
    };
    body = body.trim().to_owned();
    if body.is_empty() {
        return;
    }

    let explicit_title = obj
        .get("title")
        .or_else(|| obj.get("name"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(title) = &explicit_title {
        let first_line = body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let stripped_first = first_line.trim_start_matches('#').trim();
        if !stripped_first.eq_ignore_ascii_case(title) {
            body = format!("# {title}\n\n{body}");
        }
    }

    let title = explicit_title.unwrap_or_else(|| {
        body.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Imported Note")
            .trim_start_matches('#')
            .trim()
            .to_owned()
    });
    let pinned = obj
        .get("pinned")
        .or_else(|| obj.get("isPinned"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    if seen.insert(body.clone()) {
        out.push(ImportedNote {
            title,
            body,
            pinned,
        });
    }
}

/// Converts a Raycast/ProseMirror rich-text AST JSON value into clean Markdown.
fn ast_to_markdown(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return Some(s.to_owned());
    }
    let obj = val.as_object()?;
    let mut blocks = Vec::new();
    render_ast_block(obj, &mut blocks, 0);
    let joined = blocks.join("\n\n");
    (!joined.trim().is_empty()).then_some(joined)
}

fn render_ast_block(
    node: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<String>,
    list_depth: usize,
) {
    let kind = node
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("doc");
    let children = node
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    match kind {
        "doc" => {
            for child in children {
                if let Some(c) = child.as_object() {
                    render_ast_block(c, out, list_depth);
                }
            }
        }
        "heading" => {
            let level = node
                .get("attrs")
                .and_then(|a| a.get("level"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            let inline = render_ast_inline_list(children);
            if !inline.trim().is_empty() {
                out.push(format!("{} {}", "#".repeat(level), inline.trim()));
            }
        }
        "paragraph" => {
            let inline = render_ast_inline_list(children);
            out.push(inline);
        }
        "codeBlock" | "code_block" => {
            let lang = node
                .get("attrs")
                .and_then(|a| a.get("language"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let code = render_ast_inline_list(children);
            out.push(format!("```{lang}\n{code}\n```"));
        }
        "blockquote" => {
            let mut inner = Vec::new();
            for child in children {
                if let Some(c) = child.as_object() {
                    render_ast_block(c, &mut inner, list_depth);
                }
            }
            let quoted: Vec<String> = inner.join("\n").lines().map(|l| format!("> {l}")).collect();
            if !quoted.is_empty() {
                out.push(quoted.join("\n"));
            }
        }
        "horizontalRule" | "horizontal_rule" => {
            out.push("---".to_owned());
        }
        "bulletList" | "bullet_list" | "orderedList" | "ordered_list" | "taskList"
        | "task_list" => {
            let ordered = matches!(kind, "orderedList" | "ordered_list");
            let mut lines = Vec::new();
            for (idx, item) in children.iter().enumerate() {
                let Some(item_obj) = item.as_object() else {
                    continue;
                };
                render_list_item(item_obj, ordered, idx + 1, list_depth, &mut lines);
            }
            if !lines.is_empty() {
                out.push(lines.join("\n"));
            }
        }
        _ => {
            let inline = render_ast_inline_list(children);
            if !inline.trim().is_empty() {
                out.push(inline);
            }
        }
    }
}

fn render_list_item(
    item: &serde_json::Map<String, serde_json::Value>,
    ordered: bool,
    number: usize,
    depth: usize,
    lines: &mut Vec<String>,
) {
    let indent = "  ".repeat(depth);
    let checked = item
        .get("attrs")
        .and_then(|a| a.get("checked"))
        .and_then(serde_json::Value::as_bool);
    let marker = match checked {
        Some(true) => "- [x] ".to_owned(),
        Some(false) => "- [ ] ".to_owned(),
        None if ordered => format!("{number}. "),
        None => "- ".to_owned(),
    };
    let children = item
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut nested = Vec::new();
    let mut first_line = String::new();
    for child in children {
        let Some(c) = child.as_object() else {
            continue;
        };
        let ctype = c
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if matches!(
            ctype,
            "bulletList"
                | "bullet_list"
                | "orderedList"
                | "ordered_list"
                | "taskList"
                | "task_list"
        ) {
            render_ast_block(c, &mut nested, depth + 1);
        } else {
            let txt = c
                .get("content")
                .and_then(serde_json::Value::as_array)
                .map(|arr| render_ast_inline_list(arr))
                .unwrap_or_default();
            if !first_line.is_empty() && !txt.is_empty() {
                first_line.push(' ');
            }
            first_line.push_str(&txt);
        }
    }
    lines.push(format!("{indent}{marker}{first_line}"));
    for block in nested {
        lines.push(block);
    }
}

fn render_ast_inline_list(nodes: &[serde_json::Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        let Some(obj) = node.as_object() else {
            continue;
        };
        let kind = obj
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        match kind {
            "text" => {
                let mut txt = obj
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if let Some(marks) = obj.get("marks").and_then(serde_json::Value::as_array) {
                    for mark in marks {
                        let mtype = mark
                            .get("type")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        match mtype {
                            "code" => txt = format!("`{txt}`"),
                            "bold" | "strong" => txt = format!("**{txt}**"),
                            "italic" | "em" => txt = format!("*{txt}*"),
                            "strike" | "strikethrough" => txt = format!("~~{txt}~~"),
                            "link" => {
                                if let Some(href) = mark
                                    .get("attrs")
                                    .and_then(|a| a.get("href"))
                                    .and_then(serde_json::Value::as_str)
                                {
                                    txt = format!("[{txt}]({href})");
                                }
                            }
                            _ => {}
                        }
                    }
                }
                out.push_str(&txt);
            }
            "hardBreak" | "hard_break" => out.push('\n'),
            _ => {
                if let Some(inner) = obj.get("content").and_then(serde_json::Value::as_array) {
                    out.push_str(&render_ast_inline_list(inner));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;
    use crate::raycast_crypto::aes256_cbc_encrypt;

    fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn needs_password_distinguishes_plain_gzip_json_and_encrypted() {
        assert!(!needs_password(br#"{"snippets":[]}"#));
        assert!(!needs_password(b"\xef\xbb\xbf  [{\"name\":\"a\"}]"));
        assert!(!needs_password(&gzip_bytes(b"{}")));
        assert!(needs_password(&[0xe8u8; 64]));
    }

    #[test]
    fn hotkey_normalization_parses_strings_and_symbols() {
        assert_eq!(
            normalize_raycast_hotkey("Command-Shift-V").as_deref(),
            Some("shift+cmd+v")
        );
        assert_eq!(
            normalize_raycast_hotkey("Option-Space").as_deref(),
            Some("alt+space")
        );
        assert_eq!(
            normalize_raycast_hotkey("⌘⇧S").as_deref(),
            Some("shift+cmd+s")
        );
        assert_eq!(
            normalize_raycast_hotkey("Control+Option+N").as_deref(),
            Some("ctrl+alt+n")
        );
        assert_eq!(normalize_raycast_hotkey("Space"), None);
    }

    #[test]
    fn encrypted_rayconfig_round_trip_wrong_password_and_full_parse() {
        let payload = serde_json::json!({
            "preferences": {
                "navigationCommandHotkey": "Option-Space",
                "useVimNavigation": true,
                "popToRootTimeout": 120,
                "showMenuBarIcon": false
            },
            "builtin_package_clipboardHistory": {
                "hotkey": "Command-Shift-V"
            },
            "builtin_package_snippets": {
                "hotkey": "Option-Shift-S",
                "snippets": [
                    {
                        "name": "Email Sig",
                        "text": "Best,\nAdrian ({Date})",
                        "keyword": ";sig"
                    },
                    {
                        "name": "Clipboard Wrapper",
                        "text": "```text\n{Clipboard}\n```",
                        "keyword": ";code"
                    }
                ]
            },
            "builtin_package_quicklinks": {
                "quicklinks": [
                    {
                        "name": "GitHub Repo",
                        "link": "https://github.com/search?q={Query}",
                        "alias": "gh",
                        "openWith": "com.apple.Safari"
                    }
                ]
            },
            "builtin_package_floatingNotes": {
                "hotkey": "Option-Shift-N",
                "notes": [
                    {
                        "title": "Project Ideas",
                        "pinned": true,
                        "document": {
                            "type": "doc",
                            "content": [
                                {
                                    "type": "paragraph",
                                    "content": [
                                        { "type": "text", "text": "Build ", "marks": [] },
                                        { "type": "text", "text": "fast", "marks": [{"type": "bold"}] }
                                    ]
                                },
                                {
                                    "type": "taskList",
                                    "content": [
                                        {
                                            "type": "taskItem",
                                            "attrs": { "checked": true },
                                            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Ship importer" }] }]
                                        }
                                    ]
                                }
                            ]
                        }
                    }
                ]
            }
        });

        let json_bytes = serde_json::to_vec(&payload).unwrap();
        let gz = gzip_bytes(&json_bytes);

        // Encrypt using SHA256(password) + prepended 16-byte IV.
        let pw = "test-export-passphrase";
        let key = sha256(pw.as_bytes());
        let iv = [0x17u8; 16];
        let mut encrypted = iv.to_vec();
        encrypted.extend_from_slice(&aes256_cbc_encrypt(&key, &iv, &gz));

        assert!(needs_password(&encrypted));
        assert_eq!(
            decrypt_rayconfig_json(&encrypted, None).unwrap_err(),
            RaycastImportError::PasswordRequired
        );
        assert_eq!(
            decrypt_rayconfig_json(&encrypted, Some("wrong-pw")).unwrap_err(),
            RaycastImportError::WrongPasswordOrCorrupt
        );

        let decoded = decrypt_rayconfig_json(&encrypted, Some(pw)).unwrap();
        let bundle = parse_raycast_value(&decoded);

        assert_eq!(bundle.prefs.launcher_shortcut.as_deref(), Some("alt+space"));
        assert_eq!(
            bundle.prefs.clipboard_shortcut.as_deref(),
            Some("shift+cmd+v")
        );
        assert_eq!(
            bundle.prefs.snippets_shortcut.as_deref(),
            Some("alt+shift+s")
        );
        assert_eq!(bundle.prefs.notes_shortcut.as_deref(), Some("alt+shift+n"));
        assert_eq!(bundle.prefs.nav_style, Some(NavStyle::Vim));
        assert_eq!(bundle.prefs.pop_to_root_secs, Some(120));
        assert_eq!(bundle.prefs.show_menu_bar, Some(false));

        assert_eq!(bundle.snippets.len(), 2);
        assert_eq!(bundle.snippets[0].keyword, ";sig");
        assert!(bundle.snippets[0].content.contains("{date}"));
        assert!(bundle.snippets[1].content.contains("{clipboard}"));

        assert_eq!(bundle.quicklinks.len(), 1);
        assert_eq!(
            bundle.quicklinks[0].url_template,
            "https://github.com/search?q={argument name=\"query\"}"
        );
        assert_eq!(bundle.quicklinks[0].alias, "gh");
        assert_eq!(
            bundle.quicklinks[0].open_with.as_deref(),
            Some("com.apple.Safari")
        );

        assert_eq!(bundle.notes.len(), 1);
        assert!(bundle.notes[0].pinned);
        assert!(bundle.notes[0].body.contains("# Project Ideas"));
        assert!(bundle.notes[0].body.contains("Build **fast**"));
        assert!(bundle.notes[0].body.contains("- [x] Ship importer"));
    }

    #[test]
    fn decrypts_hash1_hash2_iv_with_16_byte_plaintext_header() {
        let gz = gzip_bytes(br#"[{"name":"Hello","text":"world","keyword":";hi"}]"#);
        let mut plaintext = vec![0u8; 16];
        plaintext[..4].copy_from_slice(b"RAY1");
        plaintext.extend_from_slice(&gz);

        let pw = b"double-sha-test";
        let (key, iv) = evp_bytes_to_key_sha256(pw, None);
        let encrypted = aes256_cbc_encrypt(&key, &iv, &plaintext);

        let val = decrypt_rayconfig_json(&encrypted, Some("double-sha-test")).unwrap();
        let bundle = parse_raycast_value(&val);
        assert_eq!(bundle.snippets.len(), 1);
        assert_eq!(bundle.snippets[0].keyword, ";hi");
    }

    #[test]
    fn parses_plain_gzip_and_standalone_quicklinks_array() {
        let ql = br#"[{"name":"Crates","link":"https://crates.io/search?q={query}"}]"#;
        let gz = gzip_bytes(ql);
        assert!(!needs_password(&gz));
        let val = decrypt_rayconfig_json(&gz, None).unwrap();
        let bundle = parse_raycast_value(&val);
        assert_eq!(bundle.quicklinks.len(), 1);
        assert_eq!(
            bundle.quicklinks[0].url_template,
            "https://crates.io/search?q={argument name=\"query\"}"
        );
    }

    #[test]
    fn parses_raycast_standalone_quicklinks_and_snippets_arrays() {
        let ql_json = br#"[
            {"name":"Search Google","link":"https:\/\/google.com\/search?q={argument}"},
            {"name":"smolbird","link":"obsidian:\/\/vault\/smolbird","iconName":"bird-16"}
        ]"#;
        let ql_val = decrypt_rayconfig_json(ql_json, None).unwrap();
        let ql_bundle = parse_raycast_value(&ql_val);
        assert_eq!(ql_bundle.quicklinks.len(), 2);
        assert_eq!(
            ql_bundle.quicklinks[0].url_template,
            "https://google.com/search?q={argument name=\"query\"}"
        );
        assert_eq!(
            ql_bundle.quicklinks[1].url_template,
            "obsidian://vault/smolbird"
        );

        let snip_json = br#"[
            {"text":"hello@example.com","name":"Email","keyword":"!email"},
            {"text":"echo {clipboard}","name":"Echo Clip"}
        ]"#;
        let snip_val = decrypt_rayconfig_json(snip_json, None).unwrap();
        let snip_bundle = parse_raycast_value(&snip_val);
        assert_eq!(snip_bundle.snippets.len(), 2);
        assert_eq!(snip_bundle.snippets[0].keyword, "!email");
        assert_eq!(snip_bundle.snippets[1].title, "Echo Clip");
        assert_eq!(snip_bundle.snippets[1].content, "echo {clipboard}");
    }
}
