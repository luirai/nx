//! Explicit allow-list desktop bridge contract.
//!
//! The WebView2 host forwards only main-frame, same-origin messages of the
//! shape `{id, method, args: []}` for the current navigation generation. This
//! module validates the envelope, method name, positional argument count and
//! argument types, resolves omitted defaults without conflating them with
//! explicit `null`, then dispatches to the service. Business failures stay in
//! `result` as `{ok: false, ...}`; protocol failures use the top-level `error`.

use crate::service::Service;
use nx_vault::json::Json;
use std::fmt;

pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_METHOD_LENGTH: usize = 64;
pub const BRIDGE_ADAPTER_MARKER: &str = "nx-bridge-adapter-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    Bool,
    Int,
    Str,
    Object,
    NullableStr,
    NullableObject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamDefault {
    Required,
    Bool(bool),
    Int(i64),
    Str(&'static str),
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub ty: ParamType,
    pub default: ParamDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodSpec {
    pub name: &'static str,
    pub params: &'static [ParamSpec],
    pub implemented: bool,
    /// Default timeout and unknown-result semantics for the JS adapter.
    pub mutating: bool,
    /// Reject under the remote input pause gate, independently of timeout.
    pub remote_blocked: bool,
    dialog: bool,
    receipt_fields: Option<&'static [&'static str]>,
}

enum Access {
    Read,
    Write,
    Guarded,
}
use Access::*;

const fn method(name: &'static str, access: Access, params: &'static [ParamSpec]) -> MethodSpec {
    MethodSpec {
        name,
        params,
        implemented: true,
        mutating: !matches!(access, Read),
        remote_blocked: matches!(access, Guarded),
        dialog: false,
        receipt_fields: None,
    }
}

impl MethodSpec {
    const fn dialog(mut self) -> Self {
        self.dialog = true;
        self
    }
    const fn tracked(mut self, extras: &'static [&'static str]) -> Self {
        self.receipt_fields = Some(extras);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgumentError {
    TooMany { maximum: usize, got: usize },
    Missing { index: usize, name: &'static str },
    WrongType { index: usize, name: &'static str },
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { maximum, got } => {
                write!(formatter, "expected at most {maximum} arguments, got {got}")
            }
            Self::Missing { index, name } => {
                write!(formatter, "missing argument {index} ({name})")
            }
            Self::WrongType { index, name } => {
                write!(formatter, "argument {index} ({name}) has the wrong type")
            }
        }
    }
}

const fn param(name: &'static str, ty: ParamType, default: ParamDefault) -> ParamSpec {
    ParamSpec { name, ty, default }
}

const fn req_bool(name: &'static str) -> ParamSpec {
    param(name, ParamType::Bool, ParamDefault::Required)
}

const fn req_int(name: &'static str) -> ParamSpec {
    param(name, ParamType::Int, ParamDefault::Required)
}

const fn req_str(name: &'static str) -> ParamSpec {
    param(name, ParamType::Str, ParamDefault::Required)
}

const fn req_obj(name: &'static str) -> ParamSpec {
    param(name, ParamType::Object, ParamDefault::Required)
}

const fn opt_bool(name: &'static str, value: bool) -> ParamSpec {
    param(name, ParamType::Bool, ParamDefault::Bool(value))
}

const fn opt_int(name: &'static str, value: i64) -> ParamSpec {
    param(name, ParamType::Int, ParamDefault::Int(value))
}

const fn opt_str(name: &'static str, value: &'static str) -> ParamSpec {
    param(name, ParamType::Str, ParamDefault::Str(value))
}

const fn opt_null_str(name: &'static str) -> ParamSpec {
    param(name, ParamType::NullableStr, ParamDefault::Null)
}

const fn opt_null_obj(name: &'static str) -> ParamSpec {
    param(name, ParamType::NullableObject, ParamDefault::Null)
}

/// The complete desktop bridge allow-list in specification order.
pub const METHODS: &[MethodSpec] = &[
    // State, diagnostics, resume records
    method("get_data", Read, &[opt_bool("initial", false)]),
    method("export_diagnostics", Write, &[opt_bool("poll", false)]),
    method("retry_query", Write, &[req_str("email")]),
    method("dismiss_error", Write, &[req_str("error_id")]),
    method("get_resume_details", Read, &[]),
    method("clear_resume_history", Guarded, &[]),
    method("mark_resume_seen", Guarded, &[req_str("session_id")]),
    method(
        "retry_resume_task",
        Guarded,
        &[
            // app.js passes `b.dataset.revision`, a string revision from the
            // continuation row (not a JSON number).
            req_str("revision"),
            req_str("thread_id"),
            opt_bool("confirm", false),
        ],
    ),
    method("open_resume_task", Guarded, &[req_str("thread_id")]),
    // Accounts, quota refresh, login, install location
    method("refresh", Guarded, &[]),
    method(
        "refresh_one",
        Guarded,
        &[req_str("email"), opt_bool("visible", false)],
    ),
    method(
        "switch",
        Guarded,
        &[req_str("email"), opt_null_str("confirm_interrupt")],
    )
    .tracked(&[]),
    method("recover_switch", Write, &[]),
    method(
        "relay",
        Guarded,
        &[opt_null_str("email"), opt_null_str("confirm_interrupt")],
    )
    .tracked(&[]),
    method("remove", Guarded, &[req_str("email")]),
    method(
        "add_start",
        Guarded,
        &[
            opt_null_str("email"),
            opt_bool("use_existing", false),
            opt_bool("download", false),
            opt_bool("desktop_fallback", false),
        ],
    ),
    method("adopt_current", Guarded, &[]),
    method("choose_program_folder", Guarded, &[]).dialog(),
    method("keep_current_location", Guarded, &[]),
    method("install_location", Guarded, &[req_str("target")]).dialog(),
    method("add_cancel", Guarded, &[opt_bool("download_only", false)]),
    method("add_finish", Guarded, &[]),
    method(
        "reauth_start",
        Guarded,
        &[
            req_str("email"),
            opt_bool("use_existing", false),
            opt_bool("download", false),
            opt_bool("desktop_fallback", false),
        ],
    ),
    method(
        "reauth_cancel",
        Guarded,
        &[opt_bool("download_only", false)],
    ),
    method("reauth_finish", Guarded, &[]),
    // Vault, authenticator, MFA, clipboard
    method("vault_secret", Write, &[req_obj("payload")]),
    method("vault_import", Guarded, &[req_obj("payload")]),
    method("vault_save", Guarded, &[req_obj("payload")]),
    method("vault_fill_preview", Write, &[req_obj("payload")]),
    method("vault_fill_apply", Guarded, &[req_obj("payload")]),
    method("authenticator_preview", Guarded, &[req_obj("payload")]),
    method("authenticator_commit", Guarded, &[req_obj("payload")]),
    method("authenticator_cancel", Guarded, &[opt_null_str("token")]),
    method("authenticator_choose", Guarded, &[]).dialog(),
    method("mfa_preview", Guarded, &[req_obj("payload")]),
    method("mfa_choose", Guarded, &[req_obj("payload")]).dialog(),
    method("mfa_clipboard", Guarded, &[req_obj("payload")]),
    method("mfa_commit", Guarded, &[req_obj("payload")]),
    method("mfa_cancel", Guarded, &[req_obj("payload")]),
    method("read_account_clipboard", Read, &[]),
    method("copy_text", Guarded, &[req_str("text")]),
    // Updates, backup, migration, uninstall
    method("check_update", Guarded, &[]),
    method("open_github", Write, &[]),
    method("open_x", Write, &[]),
    method("download_update", Guarded, &[]),
    method("cancel_update_download", Guarded, &[]),
    method("install_update", Guarded, &[]),
    method("backup_info", Read, &[]),
    method("codex_capability", Read, &[]),
    method("observe_update", Read, &[]),
    method("get_request_status", Read, &[req_str("request_id")]),
    method("backup_choose", Write, &[]).dialog(),
    method("backup_unlock", Guarded, &[req_str("password")]),
    method("backup_clear", Guarded, &[]),
    method("backup_import", Guarded, &[req_obj("options")]).tracked(&[
        "added",
        "merged",
        "needs_login",
        "usage_count",
        "preferences_applied",
    ]),
    method("credential_import_choose", Guarded, &[]).dialog(),
    method("credential_import_save", Guarded, &[]).tracked(&[]),
    method("credential_import_clear", Guarded, &[]),
    method("account_export_credential", Guarded, &[req_obj("payload")]).dialog(),
    method("account_copy_login", Guarded, &[req_obj("payload")]),
    method("account_save_login", Guarded, &[req_obj("payload")]).dialog(),
    method("account_import_login", Guarded, &[req_obj("payload")]),
    method("account_import_credential", Guarded, &[req_obj("payload")]).dialog(),
    method(
        "backup_export",
        Guarded,
        &[req_obj("options"), req_str("password")],
    )
    .dialog()
    .tracked(&["cancelled", "filename", "count"]),
    method("uninstall_app", Guarded, &[opt_bool("keep", true)]),
    // Settings, remote connection, account metadata, usage
    method(
        "set_account_hotkey",
        Guarded,
        &[req_str("email"), opt_null_str("shortcut")],
    ),
    method("set_relay_pick", Guarded, &[opt_null_str("email")]),
    method("cancel_relay_pick", Guarded, &[req_str("email")]),
    method(
        "consume_reset",
        Guarded,
        &[
            req_str("email"),
            req_str("credit_id"),
            req_str("request_id"),
        ],
    ),
    method(
        "set_auto_relay_account",
        Guarded,
        &[req_str("email"), req_bool("enabled")],
    ),
    method(
        "set_early_anchor_account",
        Guarded,
        &[req_str("email"), req_bool("enabled")],
    ),
    method("set_preferences", Guarded, &[req_obj("changes")]),
    method(
        "remote_connection",
        Guarded,
        &[opt_str("action", "status"), opt_null_obj("payload")],
    )
    .tracked(&[]),
    method(
        "redeem_relay_invite",
        Guarded,
        &[req_str("relay_url"), req_str("invite_code")],
    ),
    method("launch_chatgpt", Guarded, &[]),
    method(
        "update_account_meta",
        Guarded,
        &[req_str("email"), req_obj("changes")],
    ),
    method(
        "set_account_meta",
        Guarded,
        &[
            req_str("email"),
            opt_str("alias", ""),
            opt_null_str("subscription_date"),
        ],
    ),
    method("read_usage", Read, &[req_str("email")]),
    method("get_archives", Read, &[]),
    method("restore", Guarded, &[req_str("key")]),
    method(
        "read_usage_all",
        Read,
        &[opt_int("days", 30), opt_bool("warm_active", false)],
    ),
    method(
        "read_agent_usage",
        Read,
        &[
            opt_int("days", 30),
            opt_str("platform", "all"),
            opt_null_str("account"),
            opt_bool("force", false),
            opt_bool("include_activity", true),
        ],
    ),
    method("refresh_usage_scope", Guarded, &[opt_null_str("email")]),
    method("provider_bind", Write, &[req_obj("binding")]),
    method("provider_unbind", Write, &[req_str("id")]),
    method("provider_refresh", Write, &[opt_null_str("id")]),
    method("provider_savings", Write, &[req_obj("statement")]),
    // Window
    method("resize_panel", Write, &[opt_str("view", "home")]),
    method(
        "native_appearance",
        Write,
        &[req_str("appearance"), opt_str("material", "glass")],
    ),
    method(
        "set_panel_focus_guard",
        Write,
        &[
            req_bool("add_account_open"),
            req_bool("credentials_expanded"),
            req_int("revision"),
            opt_bool("remote_open", false),
            opt_bool("modal_open", false),
            opt_bool("browser_dialog", false),
        ],
    ),
    method("hide", Write, &[opt_str("reason", "user")]),
    method("quit", Write, &[]),
];

pub fn method_spec(name: &str) -> Option<&'static MethodSpec> {
    METHODS.iter().find(|method| method.name == name)
}

fn default_value(default: ParamDefault) -> Option<Json> {
    match default {
        ParamDefault::Required => None,
        ParamDefault::Bool(value) => Some(Json::Bool(value)),
        ParamDefault::Int(value) => Some(Json::Int(value)),
        ParamDefault::Str(value) => Some(Json::from(value)),
        ParamDefault::Null => Some(Json::Null),
    }
}

fn matches_type(ty: ParamType, value: &Json) -> bool {
    match ty {
        ParamType::Bool => matches!(value, Json::Bool(_)),
        ParamType::Int => matches!(value, Json::Int(_)),
        ParamType::Str => matches!(value, Json::Str(_)),
        ParamType::Object => matches!(value, Json::Object(_)),
        ParamType::NullableStr => matches!(value, Json::Str(_) | Json::Null),
        ParamType::NullableObject => matches!(value, Json::Object(_) | Json::Null),
    }
}

/// Validate positional arguments and fill omitted defaults. Explicit `null`
/// is accepted only for nullable parameters and is never treated as "omitted"
/// for a parameter whose default is non-null.
pub fn resolve_arguments(spec: &MethodSpec, provided: &[Json]) -> Result<Vec<Json>, ArgumentError> {
    if provided.len() > spec.params.len() {
        return Err(ArgumentError::TooMany {
            maximum: spec.params.len(),
            got: provided.len(),
        });
    }
    let mut resolved = Vec::with_capacity(spec.params.len());
    for (index, param) in spec.params.iter().enumerate() {
        let value = if let Some(value) = provided.get(index) {
            if !(matches_type(param.ty, value)
                || param.name == "days" && value.as_str() == Some("all"))
            {
                return Err(ArgumentError::WrongType {
                    index,
                    name: param.name,
                });
            }
            value.clone()
        } else {
            default_value(param.default).ok_or(ArgumentError::Missing {
                index,
                name: param.name,
            })?
        };
        if param.name == "revision"
            && param.ty == ParamType::Str
            && value.as_str().is_some_and(|text| text.trim().is_empty())
        {
            return Err(ArgumentError::WrongType {
                index,
                name: param.name,
            });
        }
        resolved.push(value);
    }
    Ok(resolved)
}

fn sample_string(name: &str) -> &'static str {
    match name {
        "appearance" => "light",
        "view" => "home",
        "material" => "glass",
        "reason" => "user",
        "action" => "status",
        _ => "sample",
    }
}

/// Build valid full-arity sample arguments for contract smoke checks.
pub fn sample_arguments(spec: &MethodSpec) -> Vec<Json> {
    spec.params
        .iter()
        .map(|param| {
            if let Some(value) = default_value(param.default) {
                return value;
            }
            match param.ty {
                ParamType::Bool => Json::Bool(false),
                ParamType::Int => Json::Int(0),
                ParamType::Str => Json::from(sample_string(param.name)),
                ParamType::Object => Json::Object(Vec::new()),
                ParamType::NullableStr | ParamType::NullableObject => Json::Null,
            }
        })
        .collect()
}

fn error_envelope(id: Json, code: &str, message: &str) -> Json {
    Json::object([
        ("id", id),
        (
            "error",
            Json::object([("code", Json::from(code)), ("message", Json::from(message))]),
        ),
    ])
}

fn safe_scalar_id(value: &Json) -> Json {
    match value {
        Json::Str(text) if !text.is_empty() && text.len() <= 128 => Json::Str(text.clone()),
        Json::Int(number) => Json::Int(*number),
        _ => Json::Null,
    }
}

fn argument_error_code(error: &ArgumentError) -> &'static str {
    match error {
        ArgumentError::TooMany { .. } | ArgumentError::Missing { .. } => "invalid_argument_count",
        ArgumentError::WrongType { .. } => "invalid_argument_type",
    }
}

pub struct Bridge {
    service: Service,
    navigation_generation: u64,
    receipts: std::collections::VecDeque<(Json, Json)>,
}

impl Bridge {
    pub fn new(service: Service) -> Self {
        Self {
            service,
            navigation_generation: 1,
            receipts: Default::default(),
        }
    }

    pub fn service(&self) -> &Service {
        &self.service
    }

    pub fn service_mut(&mut self) -> &mut Service {
        &mut self.service
    }

    pub fn into_service(self) -> Service {
        self.service
    }

    pub fn navigation_generation(&self) -> u64 {
        self.navigation_generation
    }

    /// Advance the navigation generation; all older in-flight documents are
    /// rejected from this point on.
    pub fn begin_navigation(&mut self) -> u64 {
        self.service.reset_panel_focus();
        self.receipts.clear();
        self.navigation_generation = self.navigation_generation.wrapping_add(1);
        self.navigation_generation
    }

    /// Dispatch a raw main-frame WebMessage payload with the navigation
    /// generation reported by the host.
    pub fn dispatch_bytes(&mut self, navigation_generation: u64, request: &[u8]) -> Vec<u8> {
        self.dispatch_raw(navigation_generation, request)
            .into_bytes()
    }

    pub fn dispatch(&mut self, navigation_generation: u64, request: &str) -> String {
        self.dispatch_raw(navigation_generation, request.as_bytes())
    }

    fn dispatch_raw(&mut self, generation: u64, request: &[u8]) -> String {
        self.parse_and_dispatch(generation, request)
            .to_compact()
            .unwrap_or_else(|_| {
                "{\"id\":null,\"error\":{\"code\":\"serialization_failed\"}}".to_owned()
            })
    }

    pub fn dispatch_str(&mut self, navigation_generation: u64, request: &str) -> Json {
        self.parse_and_dispatch(navigation_generation, request.as_bytes())
    }

    fn parse_and_dispatch(&mut self, navigation_generation: u64, request: &[u8]) -> Json {
        if request.len() > MAX_REQUEST_BYTES {
            return error_envelope(
                Json::Null,
                "request_too_large",
                "bridge request exceeds the maximum size",
            );
        }
        let Ok(request) = std::str::from_utf8(request) else {
            return error_envelope(
                Json::Null,
                "invalid_utf8",
                "bridge request is not valid UTF-8",
            );
        };
        let message = match Json::parse(request) {
            Ok(message) => message,
            Err(_) => {
                return error_envelope(
                    Json::Null,
                    "invalid_json",
                    "bridge request is not valid JSON",
                )
            }
        };
        self.dispatch_value(navigation_generation, &message)
    }

    pub fn dispatch_value(&mut self, navigation_generation: u64, message: &Json) -> Json {
        let Some(entries) = message.as_object() else {
            return error_envelope(
                Json::Null,
                "invalid_envelope",
                "bridge request must be a JSON object",
            );
        };
        if entries.len() != 3
            || !entries
                .iter()
                .all(|(key, _)| matches!(key.as_str(), "id" | "method" | "args"))
        {
            let id = message.get("id").map(safe_scalar_id).unwrap_or(Json::Null);
            return error_envelope(
                id,
                "invalid_envelope",
                "bridge request must contain exactly id, method, and args",
            );
        }
        let id = match message.get("id") {
            Some(value @ (Json::Str(_) | Json::Int(_))) => value.clone(),
            _ => {
                return error_envelope(
                    Json::Null,
                    "invalid_envelope",
                    "bridge id must be a string or integer",
                )
            }
        };
        let method = match message.get("method") {
            Some(Json::Str(value)) if !value.is_empty() && value.len() <= MAX_METHOD_LENGTH => {
                value.clone()
            }
            _ => {
                return error_envelope(
                    id,
                    "invalid_envelope",
                    "bridge method must be a non-empty string",
                )
            }
        };
        let args = match message.get("args") {
            Some(Json::Array(values)) => values,
            _ => {
                return error_envelope(id, "invalid_envelope", "bridge args must be an array");
            }
        };
        if navigation_generation != self.navigation_generation {
            return error_envelope(
                id,
                "stale_navigation",
                "bridge request belongs to a stale navigation generation",
            );
        }
        let Some(spec) = method_spec(&method) else {
            return error_envelope(id, "unknown_method", "bridge method is not allow-listed");
        };
        let resolved = match resolve_arguments(spec, args) {
            Ok(values) => values,
            Err(error) => {
                return error_envelope(id, argument_error_code(&error), &error.to_string())
            }
        };
        if method == "get_request_status" {
            let receipt = self
                .receipts
                .iter()
                .rev()
                .find(|(key, _)| key == &resolved[0])
                .map(|(_, value)| value.clone())
                .unwrap_or(Json::Null);
            return Json::object([("id", id), ("result", receipt)]);
        }
        let result = self.service.dispatch(&method, &resolved);
        if let Ok(value) = &result {
            if let (Some(ok), Some(extras)) = (value.bool_at("ok"), spec.receipt_fields) {
                let mut receipt = Json::object([("ok", ok.into())]);
                for key in ["operation_id", "committed", "already_current"] {
                    receipt.set(key, value.get(key).cloned().unwrap_or(Json::Null));
                }
                for &key in extras {
                    if let Some(field) = value.get(key) {
                        receipt.set(key, field.clone());
                    }
                }
                self.receipts.push_back((id.clone(), receipt));
                if self.receipts.len() > 64 {
                    self.receipts.pop_front();
                }
            }
        }
        match result {
            Ok(value) => Json::object([("id", id), ("result", value)]),
            Err(error) => error_envelope(id, error.code, &error.message),
        }
    }
}

/// Small document-creation adapter for the desktop panel only. It is never
/// injected into the mobile HTML served by the remote routes.
pub fn bridge_adapter_js() -> String {
    let names = |include: fn(&MethodSpec) -> bool| {
        METHODS
            .iter()
            .filter(|spec| include(spec))
            .map(|method| format!("{:?}", method.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        r#"/* {marker} */
(() => {{
  'use strict';
  const methods = [{names}];
  const maxRequestBytes = {max_request_bytes};
  const pending = new Map();
  window.addEventListener('nx-panel-rendered', () => {{
    window.chrome?.webview?.postMessage('nx-panel-ready');
  }}, {{once:true}});
  let sequence = 0;
  let destroyed = false;
  const utf8ByteLength = value => {{
    let bytes = 0;
    for (let index = 0; index < value.length; index++) {{
      const code = value.charCodeAt(index);
      if (code < 0x80) {{
        bytes += 1;
      }} else if (code < 0x800) {{
        bytes += 2;
      }} else if (code >= 0xd800 && code <= 0xdbff && index + 1 < value.length
          && value.charCodeAt(index + 1) >= 0xdc00 && value.charCodeAt(index + 1) <= 0xdfff) {{
        bytes += 4;
        index++;
      }} else {{
        bytes += 3;
      }}
    }}
    return bytes;
  }};
  const host = window.chrome && window.chrome.webview;
  const api = {{}};
  for (const method of methods) {{
    api[method] = (...args) => new Promise((resolve, reject) => {{
      if (destroyed) {{
        reject(new Error('bridge_destroyed'));
        return;
      }}
      if (!host || typeof host.postMessage !== 'function') {{
        reject(new Error('bridge_unavailable'));
        return;
      }}
      const id = 'nx-' + (++sequence);
      let payload;
      try {{
        payload = JSON.stringify({{id, method, args}});
      }} catch (error) {{
        reject(error);
        return;
      }}
      if (utf8ByteLength(payload) > maxRequestBytes) {{
        reject(new Error('request_too_large'));
        return;
      }}
      if (pending.size >= 64) {{
        reject(new Error('bridge_busy'));
        return;
      }}
      const read = [{reads}].includes(method)
        || method === 'remote_connection' && args[0] === 'status';
      const dialog = [{dialogs}].includes(method)
        || method === 'export_diagnostics' && !args[0];
      const timeout = dialog ? 300000 : read ? 12000 : 90000;
      const timer = setTimeout(() => {{
        if (!pending.delete(id)) return;
        const code = read ? 'bridge_timeout' : 'bridge_result_unknown';
        reject(Object.assign(new Error(code), {{code, requestId:id}}));
      }}, timeout);
      pending.set(id, {{resolve, reject, timer}});
      try {{
        host.postMessage(payload);
      }} catch (error) {{
        pending.delete(id);
        clearTimeout(timer);
        reject(error);
      }}
    }});
  }}
  {qr_input}
  Object.freeze(api);
  const bridge = Object.freeze({{api}});
  try {{
    Object.defineProperty(window, 'pywebview', {{
      value: bridge,
      configurable: false,
      writable: false
    }});
  }} catch (_) {{
    window.pywebview = bridge;
  }}
  if (host && typeof host.addEventListener === 'function') {{
    host.addEventListener('message', event => {{
      let data = event && event.data;
      if (typeof data === 'string') {{
        try {{ data = JSON.parse(data); }} catch (_) {{ return; }}
      }}
      if (!data || typeof data !== 'object' || data.id === undefined) return;
      const entry = pending.get(data.id);
      if (!entry) return;
      pending.delete(data.id);
      clearTimeout(entry.timer);
      if (Object.prototype.hasOwnProperty.call(data, 'error')) {{
        const error = data.error;
        entry.reject(Object.assign(
          new Error(String((error && error.message) || error || 'bridge_error')),
          {{code: error?.code}}
        ));
      }} else {{
        entry.resolve(data.result);
      }}
    }});
  }}
  const destroy = () => {{
    destroyed = true;
    for (const entry of pending.values()) {{
      clearTimeout(entry.timer);
      entry.reject(new Error('bridge_destroyed'));
    }}
    pending.clear();
  }};
  try {{
    Object.defineProperty(window, '__nxBridgeDestroy', {{
      value: destroy,
      configurable: false,
      writable: false
    }});
  }} catch (_) {{
    window.__nxBridgeDestroy = destroy;
  }}
  // A cancelled navigation fires beforeunload while the panel stays alive.
  window.addEventListener('pagehide', destroy);
  const ready = () => {{
    try {{ window.dispatchEvent(new Event('pywebviewready')); }} catch (_) {{}}
  }};
  if (document.readyState === 'loading') {{
    window.addEventListener('DOMContentLoaded', () => queueMicrotask(ready), {{once: true}});
  }} else {{
    queueMicrotask(ready);
  }}
}})();
"#,
        qr_input = include_str!("qr_input.js"),
        marker = BRIDGE_ADAPTER_MARKER,
        names = names(|_| true),
        reads = names(|spec| !spec.mutating),
        dialogs = names(|spec| spec.dialog),
        max_request_bytes = MAX_REQUEST_BYTES
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeCheck {
    pub methods: usize,
    pub implemented: usize,
    pub unavailable: usize,
}

/// Non-interactive contract smoke test used by `--bridge-check` and tests.
pub fn self_check(bridge: &mut Bridge) -> Result<BridgeCheck, String> {
    let generation = bridge.navigation_generation();
    let mut implemented = 0usize;
    let mut unavailable = 0usize;
    for spec in METHODS {
        let request = Json::object([
            ("id", Json::from(format!("self-{}", spec.name))),
            ("method", Json::from(spec.name)),
            ("args", Json::Array(sample_arguments(spec))),
        ]);
        let response = bridge.dispatch_value(generation, &request);
        if response.get("id").is_none()
            || response.get("result").is_none()
            || response.get("error").is_some()
        {
            return Err(format!("{}: invalid response envelope", spec.name));
        }
        let result = response
            .get("result")
            .ok_or_else(|| format!("{}: missing result", spec.name))?;
        if spec.implemented {
            if result.get("error").and_then(Json::as_str) == Some("unavailable_in_stage") {
                return Err(format!(
                    "{}: implemented method reported unavailable",
                    spec.name
                ));
            }
            if spec.name == "get_resume_details" && result.as_array().is_none() {
                return Err("get_resume_details: expected an array".to_owned());
            }
            implemented += 1;
        } else {
            if result.get("ok").and_then(Json::as_bool) != Some(false)
                || result.get("error").and_then(Json::as_str) != Some("unavailable_in_stage")
                || result.get("method").and_then(Json::as_str) != Some(spec.name)
            {
                return Err(format!(
                    "{}: expected explicit unavailable_in_stage",
                    spec.name
                ));
            }
            unavailable += 1;
        }
    }
    let unknown = bridge.dispatch_value(
        generation,
        &Json::object([
            ("id", Json::from("unknown")),
            ("method", Json::from("definitely_not_a_method")),
            ("args", Json::Array(Vec::new())),
        ]),
    );
    if unknown
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Json::as_str)
        != Some("unknown_method")
    {
        return Err("unknown method was not rejected".to_owned());
    }
    Ok(BridgeCheck {
        methods: METHODS.len(),
        implemented,
        unavailable,
    })
}

#[test]
fn unified_native_dialog_timeout() {
    let js = bridge_adapter_js();
    let list = js
        .split("const dialog = [")
        .nth(1)
        .unwrap()
        .split("].includes(method)")
        .next()
        .unwrap();
    for method in [
        "account_save_login",
        "account_import_credential",
        "authenticator_choose",
        "mfa_choose",
    ] {
        assert!(list.contains(method));
    }
    assert!(js.contains("dialog ? 300000"));
}
