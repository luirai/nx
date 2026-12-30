use super::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

// V1 rejects a broken envelope but tolerates bad optional fields and skips
// individual corrupt accounts. Never turn one bad field into a policy reset.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    d: D,
) -> Result<T, D::Error> {
    // Serde can decode a struct positionally. V1 never accepted arrays here.
    match Value::deserialize(d)? {
        Value::Array(_) => Ok(T::default()),
        v => Ok(serde_json::from_value(v).unwrap_or_default()),
    }
}

fn seconds(value: &Value) -> f64 {
    value
        .as_f64()
        .filter(|n| (0.0..=253_402_300_799.0).contains(n))
        .unwrap_or_default()
}
fn timestamp<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(seconds(&Value::deserialize(d)?))
}
fn attempts<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(timestamp(d)?.min(20.0) as i64)
}
fn wire_time(n: f64) -> Value {
    match number_json(n) {
        Json::Int(i) => i.into(),
        _ => n.into(),
    }
}
fn serialize_time<S: Serializer>(n: &f64, s: S) -> Result<S::Ok, S::Error> {
    wire_time(*n).serialize(s)
}

fn code<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Json>, D::Error> {
    let value = Value::deserialize(d)?;
    Ok(Some(valid_safe_code(
        value
            .as_i64()
            .map(Json::Int)
            .or_else(|| value.as_str().map(Json::from))
            .as_ref(),
    )))
}
fn serialize_code<S: Serializer>(code: &Option<Json>, s: S) -> Result<S::Ok, S::Error> {
    match code {
        Some(Json::Int(i)) => s.serialize_i64(*i),
        Some(Json::Str(text)) => s.serialize_str(text),
        _ => s.serialize_str("unexpected"),
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PolicyEntry {
    credential: String,
    #[serde(deserialize_with = "code", serialize_with = "serialize_code")]
    error_code: Option<Json>,
    #[serde(deserialize_with = "lenient")]
    paused: bool,
    #[serde(deserialize_with = "attempts")]
    attempts: i64,
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_time")]
    retry_at: f64,
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_time")]
    updated_at: f64,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    phase: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    server_error_code: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    transport_error: Option<String>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    http_status: Option<i64>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<i64>,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<i64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct NetworkPolicy {
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_time")]
    retry_at: f64,
    #[serde(deserialize_with = "attempts")]
    attempts: i64,
    #[serde(deserialize_with = "recent", serialize_with = "serialize_recent")]
    recent: BTreeMap<String, f64>,
}

fn recent<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, f64>, D::Error> {
    let rows: BTreeMap<String, Value> = lenient(d)?;
    Ok(rows
        .into_iter()
        .filter(|(k, _)| is_hex64(k))
        .map(|(k, v)| (k, seconds(&v)))
        .collect())
}
fn serialize_recent<S: Serializer>(rows: &BTreeMap<String, f64>, s: S) -> Result<S::Ok, S::Error> {
    s.collect_map(rows.iter().map(|(k, n)| (k, wire_time(*n))))
}
fn accounts<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, PolicyEntry>, D::Error> {
    let rows = BTreeMap::<String, Value>::deserialize(d)?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, v)| {
            if !is_hex64(&k) || !v.is_object() {
                return None;
            }
            let mut entry: PolicyEntry = serde_json::from_value(v).ok()?;
            if !is_hex64(&entry.credential) {
                return None;
            }
            entry.error_code.get_or_insert_with(|| "unexpected".into());
            if matches!(
                entry.error_code.as_ref().and_then(Json::as_str),
                Some("network" | "timeout")
            ) {
                entry.retry_at = entry.retry_at.min(entry.updated_at + NETWORK_RETRY_SECONDS);
            }
            Some((k, entry.sanitized()))
        })
        .collect())
}
fn serialize_accounts<S: Serializer>(
    rows: &BTreeMap<String, PolicyEntry>,
    s: S,
) -> Result<S::Ok, S::Error> {
    if rows.len() <= 512 {
        return rows.serialize(s);
    }
    let mut newest: Vec<_> = rows.iter().collect();
    newest.sort_by(|a, b| b.1.updated_at.total_cmp(&a.1.updated_at));
    s.collect_map(newest.into_iter().take(512))
}

#[derive(Serialize, Deserialize)]
struct PolicyData {
    version: u8,
    #[serde(
        default,
        deserialize_with = "timestamp",
        serialize_with = "serialize_time"
    )]
    service_retry_at: f64,
    #[serde(deserialize_with = "accounts", serialize_with = "serialize_accounts")]
    accounts: BTreeMap<String, PolicyEntry>,
    #[serde(default, deserialize_with = "lenient")]
    network: NetworkPolicy,
}

impl Default for PolicyData {
    fn default() -> Self {
        Self {
            version: 1,
            accounts: BTreeMap::new(),
            network: NetworkPolicy::default(),
            service_retry_at: 0.0,
        }
    }
}

pub(super) struct PolicyStatus {
    pub(super) ready: bool,
    pub(super) paused: bool,
    pub(super) retry_at: Option<f64>,
    pub(super) error_code: Option<Json>,
    details: PolicyEntry,
}

impl PolicyEntry {
    fn diagnostics(record: &Json) -> Self {
        Self {
            phase: record.str_at("phase").map(str::to_owned),
            http_status: record.int_at("http_status"),
            request_id: record.str_at("request_id").map(str::to_owned),
            server_error_code: record.str_at("server_error_code").map(str::to_owned),
            transport_error: record.str_at("transport_error").map(str::to_owned),
            timeout_ms: record.int_at("timeout_ms"),
            elapsed_ms: record.int_at("elapsed_ms"),
            ..Default::default()
        }
        .sanitized()
    }
    fn sanitized(mut self) -> Self {
        self.phase = self.phase.filter(|v| allowed_phase(Some(v)).is_some());
        self.http_status = self.http_status.filter(|n| (100..=599).contains(n));
        self.request_id = self.request_id.filter(|v| valid_request_id(v));
        self.server_error_code = self
            .server_error_code
            .filter(|v| SERVER_CODES.contains(&v.as_str()));
        self.transport_error = self.transport_error.filter(|v| valid_transport_error(v));
        self.timeout_ms = self.timeout_ms.filter(|n| (0..=600_000).contains(n));
        self.elapsed_ms = self.elapsed_ms.filter(|n| (0..=600_000).contains(n));
        self
    }
    fn append_details(&self, out: &mut Json) {
        for (key, text) in [
            ("phase", &self.phase),
            ("request_id", &self.request_id),
            ("server_error_code", &self.server_error_code),
            ("transport_error", &self.transport_error),
        ] {
            if let Some(value) = text {
                out.set(key, value.into());
            }
        }
        for (key, value) in [
            ("http_status", self.http_status),
            ("timeout_ms", self.timeout_ms),
            ("elapsed_ms", self.elapsed_ms),
        ] {
            if let Some(value) = value {
                out.set(key, value.into());
            }
        }
    }
}
impl PolicyStatus {
    pub(super) fn failure(self) -> Failure {
        let mut failure = Failure::new(self.error_code.unwrap_or_else(|| "unexpected".into()));
        self.details.append_details(&mut failure.details);
        failure.paused = self.paused;
        failure.retry_at = self.retry_at;
        failure.recorded = true;
        failure
    }
}

static POLICY_LOCK: Mutex<()> = Mutex::new(());

fn policy_lock() -> std::sync::MutexGuard<'static, ()> {
    POLICY_LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn account_key(email: &str, scope: &str) -> String {
    let prefix = match scope {
        "reset_credits" => "query:reset_credits:",
        "quota_high" | "quota_probe" => "query:quota_high:",
        "quota_low" => "query:quota_low:",
        "quota_manual" => "query:quota_manual:",
        _ => "query:",
    };
    nx_vault::sha256::digest_hex(format!("{prefix}{}", email.to_lowercase()).as_bytes())
}

fn policy_path(store: &Store) -> PathBuf {
    store.data_dir().join("query-policy.json")
}

fn valid_safe_code(value: Option<&Json>) -> Json {
    match value {
        Some(Json::Int(number)) if (100..=599).contains(number) => Json::Int(*number),
        Some(Json::Str(text))
            if LOCAL_CODES.contains(&text.as_str()) || text == "reset_uncertain" =>
        {
            Json::from(text)
        }
        _ => Json::from("unexpected"),
    }
}

fn read_policy(store: &Store) -> Result<PolicyData, String> {
    let path = policy_path(store);
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PolicyData::default())
        }
        Err(_) => return Err("query policy unavailable".to_owned()),
    };
    if raw.len() > MAX_POLICY_BYTES {
        return Err("query policy too large".to_owned());
    }
    let raw = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw);
    parse_policy(raw)
}

// Keep V1's depth limit, float rounding and last-key-wins semantics.
fn policy_value(value: Json) -> Value {
    match value {
        Json::Null => Value::Null,
        Json::Bool(v) => v.into(),
        Json::Int(v) => v.into(),
        Json::Float(v) => v.into(),
        Json::Str(v) => v.into(),
        Json::Array(items) => Value::Array(items.into_iter().map(policy_value).collect()),
        Json::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(k, v)| (k, policy_value(v)))
                .collect(),
        ),
    }
}

fn parse_policy(raw: &[u8]) -> Result<PolicyData, String> {
    let doc = policy_value(Json::parse_bytes(raw).map_err(|_| "invalid query policy")?);
    if !doc.is_object() {
        return Err("invalid query policy".into());
    }
    let mut data: PolicyData = serde_json::from_value(doc).map_err(|_| "invalid query policy")?;
    if data.version != 1 {
        return Err("invalid query policy".into());
    }
    let latest = data.network.recent.values().copied().fold(0.0, f64::max);
    data.network.retry_at = data
        .network
        .retry_at
        .min((latest + NETWORK_RETRY_SECONDS).ceil());
    Ok(data)
}

pub(super) fn service_retry_at(store: &Store) -> Result<f64, Failure> {
    let _guard = policy_lock();
    read_policy(store)
        .map(|data| data.service_retry_at)
        .map_err(|_| Failure::policy_unavailable(true))
}

fn allowed_phase(value: Option<&str>) -> Option<&str> {
    match value {
        Some(
            "credentials" | "quota" | "usage" | "reset_credits" | "subscription" | "policy"
            | RENEWAL_PHASE,
        ) => value,
        _ => None,
    }
}

pub(super) fn valid_transport_error(value: &str) -> bool {
    matches!(
        value,
        "timeout"
            | "dns"
            | "tls_certificate"
            | "tls"
            | "connection_refused"
            | "connection_reset"
            | "connection_closed"
            | "incomplete_response"
            | "http_protocol"
            | "connection_error"
    )
}

pub(super) fn valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn write_policy(store: &Store, data: &PolicyData) -> Result<(), String> {
    let bytes = serde_json::to_vec(data).map_err(|_| "query policy unavailable")?;
    fs::create_dir_all(store.data_dir()).map_err(|_| "query policy unavailable".to_owned())?;
    atomic::atomic_replace(&policy_path(store), &bytes, false)
        .map_err(|_| "query policy unavailable".to_owned())
}

fn policy_status_from_data(
    state: &QuotaState,
    data: &PolicyData,
    now: f64,
    email: &str,
    credential: &str,
    consume: bool,
    scope: &str,
) -> PolicyStatus {
    let key = account_key(email, scope);
    let quota_scope = matches!(
        scope,
        "quota_high" | "quota_low" | "quota_probe" | "quota_manual"
    );
    let applies = |entry: &PolicyEntry| {
        entry.credential == credential
            && !(quota_scope
                && entry.error_code == Some(Json::Int(403))
                && (scope == "quota_manual"
                    || now >= entry.updated_at + QUOTA_FORBIDDEN_RETRY_SECONDS))
    };
    let universal = data
        .accounts
        .get(&account_key(email, "account"))
        .filter(|entry| {
            applies(entry)
                && (entry.paused
                    || entry.error_code == Some(Json::Int(429)) && entry.retry_at > now)
        });
    let entry = universal
        .filter(|_| quota_scope)
        .or_else(|| data.accounts.get(&key).filter(|entry| applies(entry)))
        .cloned()
        .unwrap_or_default();
    let probe = scope == "quota_probe"
        && entry.error_code.as_ref().is_some_and(|code| {
            matches!(code.as_str(), Some("network" | "timeout"))
                || code
                    .as_i64()
                    .is_some_and(|status| (502..=504).contains(&status))
        });
    let mut ready = !entry.paused && (entry.retry_at <= now || probe);
    let mut error_code = entry.error_code.clone();
    let mut retry_at = if entry.retry_at > 0.0 {
        Some(entry.retry_at)
    } else if quota_scope && entry.paused && entry.error_code == Some(Json::Int(403)) {
        Some(entry.updated_at + QUOTA_FORBIDDEN_RETRY_SECONDS)
    } else {
        None
    };
    let mut paused = entry.paused;
    let mut details = entry;
    if data.service_retry_at > now && !paused {
        details.phase = Some("policy".to_owned());
        return PolicyStatus {
            ready: false,
            paused: false,
            retry_at: Some(data.service_retry_at),
            error_code: Some(429.into()),
            details,
        };
    }
    let global_retry = if scope == "account" {
        data.network.retry_at
    } else {
        0.0
    };
    if global_retry > now && ready {
        let mut probes = state
            .shared
            .probes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if probes.contains(&key) {
            if consume {
                probes.remove(&key);
            }
        } else {
            error_code = Some(Json::from("network"));
            ready = false;
            retry_at = Some(global_retry);
            details.phase = Some("policy".to_owned());
            paused = false;
        }
    } else if global_retry > now && !paused {
        retry_at = Some(retry_at.unwrap_or(0.0).max(global_retry));
    }
    PolicyStatus {
        ready,
        paused,
        retry_at,
        error_code,
        details,
    }
}

pub(super) fn policy_status(
    state: &QuotaState,
    now: f64,
    email: &str,
    credential: &str,
    consume: bool,
    scope: &str,
) -> Result<PolicyStatus, String> {
    let _guard = policy_lock();
    let data = read_policy(&state.store)?;
    Ok(policy_status_from_data(
        state, &data, now, email, credential, consume, scope,
    ))
}

pub(crate) fn diagnostic_policy(
    state: &QuotaState,
    now: i64,
    accounts: &[(String, Option<String>)],
) -> (Json, Vec<Json>) {
    let _guard = policy_lock();
    let present = policy_path(&state.store).is_file();
    let Ok(data) = read_policy(&state.store) else {
        return (
            Json::object([("present", present.into()), ("readable", false.into())]),
            vec![Json::Null; accounts.len()],
        );
    };
    let remaining = |retry: f64| (retry - now as f64).ceil().max(0.0) as i64;

    let summary = view! {
        present: present, readable: true, entry_count: data.accounts.len(),
        service_retry_in_seconds: remaining(data.service_retry_at),
        network_retry_in_seconds: remaining(data.network.retry_at)
    };
    let rows = accounts
        .iter()
        .map(|(email, fp)| {
            let Some(fp) = fp else {
                return Json::Null;
            };
            let channel = |scope| {
                let status =
                    policy_status_from_data(state, &data, now as f64, email, fp, false, scope);
                let reason = status
                    .error_code
                    .as_ref()
                    .map_or(Json::Null, |c| valid_safe_code(Some(c)));
                let retry = status
                    .retry_at
                    .map_or(Json::Null, |time| remaining(time).into());
                view! {
                    paused: status.paused, policy_short_circuit: !status.ready,
                    reason: reason, retry_in_seconds: retry
                }
            };
            view! {
                high: channel("quota_high"), low: channel("quota_low"),
                manual: channel("quota_manual")
            }
        })
        .collect();
    (summary, rows)
}

fn is_transient_code(code: &Json) -> bool {
    match code {
        Json::Str(value) => matches!(
            value.as_str(),
            "network"
                | "timeout"
                | "429"
                | "schema"
                | "response_too_large"
                | "500"
                | "502"
                | "503"
                | "504"
        ),
        Json::Int(value) => *value == 429 || (500..=599).contains(value),
        Json::Float(value) => *value == 429.0 || (500.0..=599.0).contains(value),
        _ => false,
    }
}

pub(super) fn policy_failed(
    state: &QuotaState,
    now: f64,
    email: &str,
    credential: &str,
    code: &Json,
    details: &Json,
    scope: &str,
) -> Result<PolicyStatus, String> {
    let _guard = policy_lock();
    let mut data = read_policy(&state.store)?;
    let key = account_key(email, scope);
    let old = data.accounts.get(&key).cloned().unwrap_or_default();
    let same = old.credential == credential && old.error_code.as_ref() == Some(code);
    let attempts = if same { (old.attempts + 1).min(20) } else { 1 };
    let paused = code.as_str() == Some("reauth_required") || code == &Json::Int(403);
    let transient = is_transient_code(code);
    if !paused && !transient {
        return Ok(PolicyStatus {
            ready: true,
            paused: false,
            retry_at: None,
            error_code: Some(code.clone()),
            details: PolicyEntry {
                credential: credential.to_owned(),
                attempts,
                updated_at: now,
                error_code: Some(code.clone()),
                phase: allowed_phase(details.str_at("phase")).map(str::to_owned),
                ..Default::default()
            },
        });
    }
    let mut retry_at = 0.0f64;
    if transient {
        if matches!(code.as_str(), Some("network" | "timeout")) {
            retry_at = (now + NETWORK_RETRY_SECONDS).ceil();
        } else {
            let cap = if code == &Json::Int(429) {
                1800.0
            } else {
                900.0
            };
            let exponent = (attempts - 1).clamp(0, 10) as i32;
            let delay = (60.0 * 2f64.powi(exponent)).min(cap);
            let retry_after = details
                .get("retry_after_at")
                .and_then(Json::as_number)
                .unwrap_or(0.0);
            retry_at = (now + delay).max(retry_after).ceil();
        }
    }
    let entry = PolicyEntry {
        credential: credential.to_owned(),
        error_code: Some(valid_safe_code(Some(code))),
        paused,
        attempts,
        retry_at,
        updated_at: now,
        ..PolicyEntry::diagnostics(details)
    };
    data.accounts.insert(key.clone(), entry);
    if code == &Json::Int(429) {
        data.service_retry_at = data.service_retry_at.max(retry_at);
    }
    if scope == "account" && matches!(code.as_str(), Some("network" | "timeout")) {
        data.network
            .recent
            .retain(|_, value| *value >= now - 60.0 && *value <= now);
        data.network.recent.insert(key, now);
        if data.network.recent.len() >= 2 || data.network.retry_at > now {
            data.network.attempts = (data.network.attempts + 1).min(20);
            data.network.retry_at = (now + NETWORK_RETRY_SECONDS).ceil();
        }
    }
    write_policy(&state.store, &data)?;
    Ok(policy_status_from_data(
        state, &data, now, email, credential, false, scope,
    ))
}

pub(super) fn policy_primary_succeeded(
    state: &QuotaState,
    email: &str,
    credential: &str,
    scope: &str,
) -> Result<(), String> {
    if scope == "account" {
        return policy_succeeded(state, email, credential);
    }
    let _guard = policy_lock();
    let mut data = read_policy(&state.store)?;
    let key = account_key(email, scope);
    let before = data.accounts.len();
    let quota_keys = ["account", "quota_high", "quota_low", "quota_manual"]
        .map(|scope| account_key(email, scope));
    data.accounts.retain(|candidate, entry| {
        entry.credential != credential
            || (candidate != &key
                && !(entry.error_code == Some(Json::Int(403)) && quota_keys.contains(candidate)))
    });
    if data.accounts.len() != before {
        write_policy(&state.store, &data)?;
    }
    Ok(())
}

pub(super) fn policy_succeeded(
    state: &QuotaState,
    email: &str,
    _credential: &str,
) -> Result<(), String> {
    let _guard = policy_lock();
    let mut data = read_policy(&state.store)?;
    let key = account_key(email, "account");
    let before_accounts = data.accounts.len();

    data.accounts.retain(|candidate, entry| {
        candidate != &key
            && (entry.error_code.as_ref().is_some_and(|code| {
                code.as_str() != Some("network") && code.as_str() != Some("timeout")
            }) || entry.phase.as_deref() == Some("reset_credits"))
    });
    if data.accounts.len() != before_accounts
        || data.network.retry_at > 0.0
        || !data.network.recent.is_empty()
    {
        data.network = NetworkPolicy::default();
        state
            .shared
            .probes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        write_policy(&state.store, &data)?;
    }
    Ok(())
}

pub fn resume_policy(state: &QuotaState, email: &str) -> Result<bool, String> {
    let now = crate::ports::SystemClock.now_unix() as f64;
    resume_policy_at(state, email, now)
}

pub fn resume_policy_at(state: &QuotaState, email: &str, now: f64) -> Result<bool, String> {
    let _guard = policy_lock();
    let mut data = read_policy(&state.store)?;
    let key = account_key(email, "account");
    if let Some(entry) = data.accounts.get(&key) {
        if entry.error_code.as_ref().and_then(Json::as_str) == Some("reauth_required")
            || (entry.error_code == Some(Json::Int(429)) && entry.retry_at > now)
        {
            return Ok(false);
        }
    }
    data.accounts.remove(&key);
    data.accounts.remove(&account_key(email, "reset_credits"));
    data.accounts.remove(&account_key(email, "quota_high"));
    data.accounts.remove(&account_key(email, "quota_low"));
    data.accounts.remove(&account_key(email, "quota_manual"));
    if data.network.retry_at > now {
        state
            .shared
            .probes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key);
    }
    write_policy(&state.store, &data)?;
    Ok(true)
}

pub(super) fn legacy_reauth(status: &PolicyStatus, credential: &[u8]) -> bool {
    status.error_code.as_ref().and_then(Json::as_str) == Some("reauth_required")
        && status.details.phase.as_deref() != Some(RENEWAL_PHASE)
        && credential_document(credential).is_ok_and(|doc| refresh_token(&doc.document).is_some())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::ports::{FakeClock, FakeHttp};

    #[test]
    fn v1_policy_keeps_legacy_depth_limit() {
        let document = |n| {
            let (open, close) = ("[".repeat(n), "]".repeat(n));
            format!(r#"{{"version":1,"accounts":{{}},"unknown":{open}0{close}}}"#)
        };
        let raw = document(127);
        assert_eq!(raw.len(), 293);
        assert!(parse_policy(raw.as_bytes()).unwrap().accounts.is_empty());
        assert!(parse_policy(document(255).as_bytes()).is_ok());
        assert!(parse_policy(document(256).as_bytes()).is_err());
    }

    #[test]
    fn v1_policy_round_trips_fractional_timestamp() {
        let raw = br#"{"version":1,"accounts":{},"service_retry_at":1700000000.0000021}"#;
        let data = parse_policy(raw).unwrap();
        assert_eq!(data.service_retry_at, 1700000000.0000021);
        let wire = serde_json::to_vec(&data).unwrap();
        assert_eq!(
            parse_policy(&wire).unwrap().service_retry_at,
            data.service_retry_at
        );
    }

    #[test]
    fn v1_policy_preserves_good_entries_and_sanitizes_optional_fields() {
        let root = std::env::temp_dir().join(format!("nx-policy-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let path = policy_path(&store);
        for bad in [
            r#"{"version":2,"accounts":{}}"#,
            r#"{"version":1,"accounts":[]}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert!(read_policy(&store).is_err());
        }
        let key = "a".repeat(64);
        let bad = "b".repeat(64);
        let raw = format!(
            r#"{{"version":0,"version":1,"accounts":{{
            "{key}":{{"credential":"{key}","error_code":"timeout","attempts":77,
            "paused":"yes","updated_at":2.5,"retry_at":999,"request_id":"bad id",
            "phase":"quota","http_status":504,"timeout_ms":-1}},
            "{bad}":{{"credential":42}}}},"network":[55,1,{{}}]}}"#
        );
        fs::write(&path, format!("\u{feff}{raw}")).unwrap();
        let data = read_policy(&store).unwrap();
        write_policy(&store, &data).unwrap();
        let wire = Json::parse_bytes(&fs::read(path).unwrap()).unwrap();
        let rows = wire.get("accounts").unwrap();
        assert_eq!(rows.as_object().unwrap().len(), 1);
        assert_eq!(wire.get("network").unwrap().int_at("retry_at"), Some(0));
        assert_eq!(
            rows.get(&key),
            Some(&view! {
                credential: key.clone(), error_code: "timeout", attempts: 20, paused: false,
                updated_at: 2.5, retry_at: 62.5, phase: "quota", http_status: 504,
            })
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hot_candidate_obeys_latest_429_and_network_backoff() {
        let root = std::env::temp_dir().join(format!("nx-hot-policy-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let email = "fixture@example.invalid";
        let claims = format!(r#"{{"email":"{email}"}}"#);
        let claims = nx_vault::base64::encode_url_nopad(claims.as_bytes());
        let raw = format!(
            r#"{{"tokens":{{"account_id":"fixture","access_token":"fixture","id_token":"e30.{claims}.fixture"}}}}"#
        );
        store.write_snapshot(email, raw.as_bytes()).unwrap();
        let path = store.snapshot_path(email).unwrap();
        let state = QuotaState::new(store.clone());
        let clock = FakeClock::new(1_700_000_000);
        let http = FakeHttp::new();
        let net = QuotaNet::new(&http, &clock, &state);
        assert!(net.candidate_policy_allows(email, &path));

        let mut data = PolicyData::default();
        let credential = credential_fingerprint(raw.as_bytes()).unwrap();
        data.accounts.insert(
            account_key(email, "account"),
            PolicyEntry {
                credential,
                error_code: Some(429.into()),
                retry_at: clock.now_unix() as f64 + 30.0,
                updated_at: clock.now_unix() as f64,
                ..PolicyEntry::default()
            },
        );
        write_policy(&store, &data).unwrap();
        assert!(!net.candidate_policy_allows(email, &path));
        clock.advance(30);
        assert!(net.candidate_policy_allows(email, &path));

        data.network
            .recent
            .insert(account_key(email, "account"), clock.now_unix() as f64);
        data.network.retry_at = clock.now_unix() as f64 + 30.0;
        write_policy(&store, &data).unwrap();
        assert!(!net.candidate_policy_allows(email, &path));
        assert!(http.requests().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
