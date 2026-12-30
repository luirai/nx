//! Persisted settings schema compatible with `state.json` and `settings`.
//! Invalid data never enables automation.
use crate::atomic::atomic_replace;
use crate::error::Result;
use crate::json::Json;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

// Also embedded in NX_CONFIG by the native and offline panel builders.
// Only the preferences object is writable through set_preferences.
const PANEL_SCHEMA: &str = r#"{
  "preferences": {
    "appearance":"system", "window_material":"glass", "autostart":false,
    "auto_relay":false, "balance_quota":true, "early_anchor":false,
    "prefer_plus_over_pro":true, "pro_reserve_percent":80, "balance_gap_percent":5,
    "task_continuation":true, "resume_message":"继续", "notify_low":false,
    "notify_reset_expiry":true, "notify_credential":true, "query_timeout":45
  },
  "restricted":{"auto_relay_excluded":[], "early_anchor_accounts":[], "resume_source_thread_id":""},
  "choices":{"appearance":["system","light","dark"], "window_material":["glass","solid"]},
  "ranges":{"pro_reserve_percent":[0,95],"balance_gap_percent":[1,50]},
  "timeout_min":5, "timeout_max":180, "message_max":200
}"#;
pub fn panel_schema() -> &'static Json {
    static SCHEMA: std::sync::LazyLock<Json> =
        std::sync::LazyLock::new(|| Json::parse(PANEL_SCHEMA).unwrap());
    &SCHEMA
}
pub fn preference_keys() -> impl Iterator<Item = &'static str> {
    panel_schema()
        .get("preferences")
        .unwrap()
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_str())
}
const LIST_KEYS: [&str; 2] = ["auto_relay_excluded", "early_anchor_accounts"];
const STATE_KEYS: [&str; 16] = [
    "settings",
    "cache",
    "account_meta",
    "usage",
    "usage_revision",
    "usage_archive",
    "login",
    "adding",
    "reauth",
    "subscriptions",
    "hotkeys",
    "reset_expiry_notices",
    "relay_wait",
    "relay_pick",
    "relay_pick_clear_reason",
    "model_refusals",
];

pub fn default_settings() -> Json {
    let mut defaults = panel_schema().get("preferences").unwrap().clone();
    for (key, value) in panel_schema()
        .get("restricted")
        .unwrap()
        .as_object()
        .unwrap()
    {
        defaults.set(key, value.clone());
    }
    defaults
}

pub fn valid_setting(key: &str, value: &Json) -> bool {
    if key == "resume_message" {
        return match value {
            Json::Str(text) => {
                let length = text.chars().count() as i64;
                text.trim() == text
                    && (1..=panel_schema().int_at("message_max").unwrap()).contains(&length)
                    && !text.chars().any(char::is_control)
            }
            _ => false,
        };
    }
    if key == "resume_source_thread_id" {
        return match value {
            Json::Str(text) => text.is_empty() || is_uuid(text),
            _ => false,
        };
    }
    if LIST_KEYS.contains(&key) {
        return match value {
            Json::Array(items) => items.iter().all(|item| item.as_str().is_some()),
            _ => false,
        };
    }
    let schema = panel_schema();
    if let Some(Json::Array(allowed)) = schema.get_path(&["choices", key]) {
        return allowed.contains(value);
    }
    if let Some(Json::Array(bounds)) = schema.get_path(&["ranges", key]) {
        let range = bounds[0].as_i64().unwrap()..=bounds[1].as_i64().unwrap();
        return value.as_i64().is_some_and(|n| range.contains(&n));
    }
    if key == "query_timeout" {
        return value.as_i64().is_some_and(|n| {
            (schema.int_at("timeout_min").unwrap()..=schema.int_at("timeout_max").unwrap())
                .contains(&n)
        });
    }
    matches!(schema.get_path(&["preferences", key]), Some(Json::Bool(_)))
        && value.as_bool().is_some()
}

fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return false;
            }
        } else if !matches!(byte, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    true
}

fn dedupe_limited(items: &Json) -> Json {
    let mut seen = HashSet::new();
    let mut output = Vec::new();
    if let Some(values) = items.as_array() {
        for value in values {
            if let Some(text) = value.as_str() {
                if !text.is_empty() && seen.insert(text.to_owned()) {
                    output.push(Json::from(text));
                    if output.len() == 100 {
                        break;
                    }
                }
            }
        }
    }
    Json::Array(output)
}

pub fn normalize_settings(raw: &Json) -> Json {
    let mut settings = default_settings();
    if let Some(entries) = raw.as_object() {
        for (key, value) in entries {
            if valid_setting(key, value) {
                settings.set(key, value.clone());
            } else if matches!(
                key.as_str(),
                "auto_relay" | "task_continuation" | "early_anchor"
            ) {
                settings.set(key, Json::Bool(false));
            }
        }
    }
    for key in LIST_KEYS {
        if let Some(value) = settings.get(key) {
            let normalized = dedupe_limited(value);
            settings.set(key, normalized);
        }
    }
    settings
}

/// Normalize a persisted `state.json` document, dropping unknown keys and
/// applying the same settings schema as the main application.
pub fn normalize_state_document(raw: &Json) -> Json {
    let mut state = Json::object([] as [(&str, Json); 0]);
    if let Some(entries) = raw.as_object() {
        for (key, value) in entries {
            if STATE_KEYS.contains(&key.as_str()) && key != "settings" {
                state.set(key, value.clone());
            }
        }
    }
    let settings_source = raw.get("settings").cloned().unwrap_or(Json::Null);
    state.set("settings", normalize_settings(&settings_source));
    if !matches!(state.get("cache"), Some(Json::Object(_))) {
        state.set(
            "cache",
            Json::object([
                ("updated", Json::Null),
                ("current", Json::Null),
                ("accounts", Json::Array(Vec::new())),
            ]),
        );
    }
    for key in [
        "account_meta",
        "usage",
        "usage_archive",
        "subscriptions",
        "hotkeys",
    ] {
        if !matches!(state.get(key), Some(Json::Object(_))) {
            state.set(key, Json::object([] as [(&str, Json); 0]));
        }
    }
    for key in [
        "usage_revision",
        "login",
        "adding",
        "reauth",
        "relay_pick",
        "relay_wait",
        "reset_expiry_notices",
        "model_refusals",
    ] {
        if state.get(key).is_none() {
            let default = if key == "usage_revision" {
                Json::Int(0)
            } else {
                Json::Null
            };
            state.set(key, default);
        }
    }
    state
}

pub fn read_state(path: &Path) -> Result<Json> {
    let raw = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(normalize_state_document(&Json::object(
                [] as [(&str, Json); 0]
            )))
        }
        Err(error) => return Err(error.into()),
    };
    let document = match Json::parse_bytes(&raw) {
        Ok(value @ Json::Object(_)) => value,
        _ => {
            return Ok(normalize_state_document(&Json::object(
                [] as [(&str, Json); 0]
            )))
        }
    };
    Ok(normalize_state_document(&document))
}

pub fn write_state(path: &Path, state: &Json) -> Result<()> {
    let bytes = state.to_pretty()?.into_bytes();
    atomic_replace(path, &bytes, false)
}

pub fn settings_from_state(state: &Json) -> Json {
    normalize_settings(state.get("settings").unwrap_or(&Json::Null))
}

pub fn settings_to_state(state: &mut Json, settings: &Json) {
    state.set("settings", normalize_settings(settings));
}

#[derive(Clone, Copy, Debug)]
pub struct RelayPolicy {
    pub prefer_plus_over_pro: bool,
    pub balance_quota: bool,
    pub pro_reserve_percent: u8,
    pub balance_gap_percent: u8,
}

impl RelayPolicy {
    pub fn enabled(settings: &Json) -> Option<Self> {
        if settings.bool_at("auto_relay") != Some(true) {
            return None;
        }
        let s = normalize_settings(settings);
        let policy = Self {
            prefer_plus_over_pro: s.bool_at("prefer_plus_over_pro")?,
            balance_quota: s.bool_at("balance_quota")?,
            pro_reserve_percent: s.get("pro_reserve_percent")?.as_i64()? as u8,
            balance_gap_percent: s.get("balance_gap_percent")?.as_i64()? as u8,
        };
        (policy.prefer_plus_over_pro || policy.balance_quota).then_some(policy)
    }
}
