use super::*;

#[derive(Clone, Copy)]
pub(super) enum RefreshFailure {
    MissingSnapshot,
    UnreadableSnapshot,
    Reauth,
    Network,
    Certificate,
    Forbidden,
    RateLimited,
    Policy,
    Service,
    Other,
}

impl RefreshFailure {
    pub(super) fn from_result(result: &Json) -> Self {
        if result.str_at("transport_error") == Some("tls_certificate") {
            return Self::Certificate;
        }
        match result.str_at("error_code") {
            Some("missing_snapshot") => Self::MissingSnapshot,
            Some("credential_unreadable" | "identity_mismatch") => Self::UnreadableSnapshot,
            Some("reauth_required") => Self::Reauth,
            Some("network" | "timeout" | "deferred") => Self::Network,
            Some("tls_certificate") => Self::Certificate,
            Some("query_policy_unavailable") => Self::Policy,
            _ => match result.int_at("error_code") {
                Some(401) => Self::Reauth,
                Some(403) => Self::Forbidden,
                Some(407) => Self::Network,
                Some(429) => Self::RateLimited,
                Some(500..=599) => Self::Service,
                _ => Self::Other,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct RefreshFailures([usize; 10]);

impl RefreshFailures {
    pub(super) fn add(&mut self, failure: RefreshFailure) {
        self.0[failure as usize] += 1;
    }

    pub(super) fn reason(&self) -> Json {
        const REASONS: [&str; 10] = [
            "missing_snapshot",
            "credential_unreadable",
            "reauth_required",
            "network",
            "tls_certificate",
            "forbidden",
            "rate_limited",
            "query_policy_unavailable",
            "service_unavailable",
            "unexpected",
        ];
        self.0
            .iter()
            .enumerate()
            .max_by_key(|&(index, count)| (*count, std::cmp::Reverse(index)))
            .filter(|&(_, count)| *count > 0)
            .map_or(Json::Null, |(index, _)| REASONS[index].into())
    }
}

// A failed delivery check provides no quota observation, even if the
// credential is readable again when the service drains the worker queue.
// Leave initial credential validation and renewal errors on their own paths.
pub(super) fn deferred_quota(value: &Json) -> bool {
    match value.str_at("error_code") {
        Some("deferred") => true,
        Some("credential_unreadable") => {
            matches!(value.str_at("phase"), Some("quota" | "reset_credits"))
        }
        _ => false,
    }
}

pub(super) fn transient(value: &Json) -> bool {
    matches!(value.str_at("error_code"), Some("network" | "timeout"))
        && value.str_at("transport_error") != Some("tls_certificate")
        || value
            .int_at("error_code")
            .is_some_and(|code| (502..=504).contains(&code))
}

fn credential_plan(raw: &[u8]) -> Option<Json> {
    let doc = Json::parse_bytes(raw).ok()?;
    let claims = crate::vault_store::token_claims(&doc);
    claims
        .get_path(&["https://api.openai.com/auth", "chatgpt_plan_type"])
        .and_then(Json::as_str)
        .map(Json::from)
}

// Python stored quota without an identity key. Reuse it for display only
// when the original workspace or credential can be verified.
pub(in crate::service) fn cached_quota(
    store: &Store,
    rows: &[Json],
    live: Option<&Json>,
    email: &str,
    is_current: bool,
) -> Option<Json> {
    let path = if is_current {
        store.auth_path().to_owned()
    } else {
        store.snapshot_path(email).ok()?
    };
    let (raw, fingerprint) = match store.try_read_credential_file_with_fingerprint(&path) {
        Ok(snapshot) => snapshot,
        // A live login can precede creation of its first roster snapshot.
        // Only show its plan, never infer the current workspace or reuse quota.
        Err(nx_vault::Error::Io(e)) if !is_current && e.kind() == std::io::ErrorKind::NotFound => {
            let (raw, _) = store
                .read_credential_file_with_fingerprint(store.auth_path())
                .ok()?;
            crate::vault_store::verified_quota_identity(&raw, email)?;
            return Some(Json::object([("plan", credential_plan(&raw)?)]));
        }
        Err(_) => return None,
    };
    let (workspace, identity) = crate::vault_store::verified_quota_identity(&raw, email)?;
    let matching = || {
        rows.iter().filter(|row| {
            row.str_at("email")
                .is_some_and(|name| name.eq_ignore_ascii_case(email))
        })
    };
    let bound = |row: &&Json| row.str_at("identity_key") == Some(identity.as_str());
    let mut current = live
        .filter(bound)
        .or_else(|| matching().find(bound))
        .cloned()
        .map(project_quota);
    // The credential above has already been matched to this roster entry.
    // Its plan can inform the UI before the first successful quota refresh,
    // but it supplies neither verified usage nor permission to switch.
    if current
        .as_ref()
        .and_then(|row| row.str_at("plan"))
        .is_none_or(|plan| plan == "unknown")
    {
        if let Some(plan) = credential_plan(&raw) {
            current
                .get_or_insert_with(|| Json::Object(vec![]))
                .set("plan", plan);
        }
    }
    let has_windows = |row: &Json| {
        row.get("windows")
            .and_then(Json::as_array)
            .is_some_and(|windows| {
                !windows.is_empty()
                    && windows.iter().all(|w| {
                        w.number_at("used")
                            .is_some_and(|n| (0.0..=100.0).contains(&n))
                            && w.number_at("resets_at")
                                .is_some_and(|n| n > 0.0 && n < 253_402_300_800.0)
                    })
            })
    };
    if current.as_ref().is_some_and(has_windows)
        || matching().any(|row| row.str_at("identity_key").is_some_and(|id| id != identity))
        || current.as_ref().is_some_and(|row| {
            row.str_at("error_code") == Some("reauth_required")
                || matches!(row.int_at("error_code"), Some(401 | 403))
        })
    {
        return current;
    }
    let mut legacy_rows = matching()
        .filter(|row| row.get("identity_key").is_none_or(Json::is_null) && has_windows(row))
        .filter_map(|row| {
            row.number_at("fetched_at")
                .filter(|&stamp| stamp > 0.0)
                .map(|stamp| (stamp, row))
        })
        .peekable();
    if legacy_rows.peek().is_none() {
        return current;
    }
    let legacy = legacy_rows
        .filter(|(_, row)| {
            let context = [
                (row.get("workspace_id"), workspace.as_str()),
                (row.get("account_id"), workspace.as_str()),
                (row.get("quota_credential"), fingerprint.as_str()),
            ];
            let supplied = |value: Option<&Json>| value.is_some_and(|v| !v.is_null());
            context.iter().any(|(value, _)| supplied(*value))
                && context.into_iter().all(|(value, expected)| {
                    value.is_none_or(|value| value.is_null() || value.as_str() == Some(expected))
                })
        })
        .max_by(|(a, _), (b, _)| a.total_cmp(b));
    if let Some((_, legacy)) = legacy {
        let row = current.get_or_insert_with(|| Json::Object(vec![]));
        for field in ["plan", "fetched_at", "windows"] {
            if let Some(value) = legacy.get(field) {
                row.set(field, value.clone());
            }
        }
        row.set("ok", false.into());
        row.set("identity_verified", false.into());
        row.set("quota_retained", true.into());
        row.set("quota_legacy", true.into());
        row.remove("quota_credential");
    }
    current
}

// A quota response and its cache commit have separate lifetimes. Never
// replay the observation, or write a pending row under changed credentials.
struct QuotaBinding {
    identity: String,
    fingerprint: String,
    live: bool,
}

fn quota_binding(s: &Store, email: &str, require_live: bool) -> Result<Option<QuotaBinding>> {
    use nx_vault::{accounts, credential, Error};
    let roster = std::fs::read(s.order_path()).map_err(|_| "quota_binding_unreadable")?;
    let roster = accounts::parse_accounts(&roster).map_err(|_| "quota_binding_unreadable")?;
    if !roster.iter().any(|name| name.eq_ignore_ascii_case(email)) {
        return Ok(None);
    }
    let snapshot = || {
        let path = s
            .snapshot_path(email)
            .map_err(|_| "quota_binding_unreadable")?;
        s.read_credential_file(&path)
            .map_err(|_| "quota_binding_unreadable")
    };
    let (raw, live) = match credential::read_credential_bytes(s.auth_path()) {
        Ok(raw) => {
            let facts = credential::parse_credential(&raw).ok_or("quota_binding_unreadable")?;
            let owner = facts.email.ok_or("quota_binding_unreadable")?;
            if !owner.eq_ignore_ascii_case(email) {
                (snapshot()?, false)
            } else {
                // Resolve the current workspace the same way for new replies
                // and pending writes, even when the live file is readable.
                let saved = snapshot()?;
                let saved_facts =
                    credential::parse_credential(&saved).ok_or("quota_binding_unreadable")?;
                let another_workspace = facts
                    .workspace
                    .as_ref()
                    .zip(saved_facts.workspace.as_ref())
                    .is_some_and(|(live, saved)| live != saved);
                if saved_facts
                    .email
                    .is_some_and(|owner| !owner.eq_ignore_ascii_case(email))
                {
                    return Ok(None);
                }
                if another_workspace {
                    (saved, false)
                } else {
                    (raw, true)
                }
            }
        }
        // A missing live file cannot prove that a live observation now
        // belongs to the snapshot. Wait until its owner can be read again.
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound && !require_live => {
            (snapshot()?, false)
        }
        Err(_) => return Err("quota_binding_unreadable"),
    };
    let identity = crate::vault_store::credential_identity_key(&raw, email)
        .map_err(|_| "quota_binding_unreadable")?;
    Ok(Some(QuotaBinding {
        identity,
        // The switch saves the same credential into an encrypted snapshot.
        // A reply remains bound to its credential, regardless of storage form.
        fingerprint: nx_vault::sha256::digest_hex(&raw),
        live,
    }))
}

fn quota_binding_matches(s: &Store, email: &str, expected: &QuotaBinding) -> Result<bool> {
    Ok(
        quota_binding(s, email, expected.live)?.is_some_and(|current| {
            current.identity == expected.identity && current.fingerprint == expected.fingerprint
        }),
    )
}

#[cfg(windows)]
fn retryable_quota_write(error: &str) -> bool {
    matches!(
        error,
        "busy" | "state_read_failed" | "state_write_failed" | "quota_binding_unreadable"
    )
}

#[cfg(windows)]
pub(super) struct PendingQuota {
    binding: QuotaBinding,
    value: Json,
    retry_at: u64,
    deadline: u64,
}

fn persist_quota(
    s: &Store,
    email: &str,
    binding: &QuotaBinding,
    value: &Json,
) -> Result<Option<Json>> {
    let mut saved = None;
    let result = update_state(s, |state| {
        if !quota_binding_matches(s, email, binding)? {
            return Err("quota_binding_changed");
        }
        let mut cache = state
            .get("cache")
            .filter(|x| x.as_object().is_some())
            .cloned()
            .unwrap_or(Json::Object(vec![]));
        let mut rows = cache
            .get("accounts")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .to_vec();
        let same_email = |row: &Json| {
            row.str_at("email")
                .is_some_and(|name| name.eq_ignore_ascii_case(email))
        };
        let previous = rows
            .iter()
            .find(|row| same_email(row) && row.str_at("identity_key") == Some(&binding.identity));
        let replaced_identity = rows.iter().any(|row| {
            same_email(row)
                && row
                    .str_at("identity_key")
                    .is_some_and(|id| id != binding.identity)
        });
        let Some(row) = merge_quota(previous, email, &binding.identity, value) else {
            return Err("quota_observation_obsolete");
        };
        rows.retain(|row| {
            !same_email(row)
                || !replaced_identity
                    && value.bool_at("ok") != Some(true)
                    && row.get("identity_key").is_none_or(Json::is_null)
        });
        rows.insert(0, row.clone());
        cache.set("accounts", Json::Array(rows));
        if let Some(ts) = value.get("fetched_at") {
            cache.set("updated", ts.clone());
        }
        state.set("cache", cache);
        saved = Some(row);
        Ok(())
    });
    match result {
        Ok(()) | Err("quota_binding_changed" | "quota_observation_obsolete") => Ok(saved),
        Err(reason) => Err(reason),
    }
}

fn merge_quota(previous: Option<&Json>, email: &str, identity: &str, value: &Json) -> Option<Json> {
    let last = previous.map(|row| row.get("quota_attempt").unwrap_or(row));
    let stamp = value
        .int_at("attempted_at")
        .or_else(|| value.int_at("fetched_at"));
    if last.is_some_and(|last| {
        let previous_stamp = last
            .int_at("attempted_at")
            .or_else(|| last.int_at("fetched_at"));
        previous_stamp > stamp
            || value
                .int_at("quota_round")
                .zip(last.int_at("quota_round"))
                .is_some_and(|(round, previous)| {
                    round == previous || stamp == previous_stamp && round < previous
                })
    }) {
        return None;
    }
    let success = value.bool_at("ok") == Some(true);
    let temporary = transient(value);
    let failures = if temporary && value.bool_at("request_sent") == Some(true) {
        last.and_then(|last| last.int_at("consecutive_failures"))
            .unwrap_or(0)
            .clamp(0, 3)
            + 1
    } else {
        0
    };
    let mut attempt = Json::object([
        ("ok", success.into()),
        ("attempted_at", stamp.map_or(Json::Null, Json::Int)),
        ("transient", temporary.into()),
        ("consecutive_failures", failures.into()),
    ]);
    if let Some(stamp) = value
        .get("quota_sent_at")
        .or_else(|| last.and_then(|last| last.get("quota_sent_at")))
    {
        attempt.set("quota_sent_at", stamp.clone());
    }
    for field in [
        "error_code",
        "paused",
        "retry_at",
        "http_status",
        "transport_error",
        "phase",
        "quota_round",
    ] {
        if let Some(item) = value.get(field) {
            attempt.set(field, item.clone());
        }
    }
    // Keep the successful snapshot at the old schema's location for migration and reset updates.
    let mut row = if success {
        let mut row = value.clone();
        if row.int_at("reset_details_fetched_at").is_none() {
            if let Some(previous) =
                previous.filter(|row| row.int_at("reset_details_fetched_at").is_some())
            {
                for field in ["banked_resets", "reset_details_fetched_at"] {
                    if let Some(item) = previous.get(field) {
                        row.set(field, item.clone());
                    }
                }
            }
        }
        for field in [
            "quota_round",
            "request_sent",
            "policy_shortcut",
            "quota_sent_at",
        ] {
            row.remove(field);
        }
        row
    } else {
        previous
            .filter(|row| row.bool_at("ok") == Some(true))
            .cloned()
            .unwrap_or_else(|| Json::object([("ok", false.into())]))
    };
    row.set("email", email.into());
    row.set("identity_key", identity.into());
    row.set("quota_attempt", attempt);
    Some(row)
}

pub(in crate::service) fn project_quota(mut row: Json) -> Json {
    if let Some(attempt) = row.remove("quota_attempt") {
        if let Some(value) = attempt.get("attempted_at") {
            row.set("attempted_at", value.clone());
        }
        if let Some(value) = attempt.get("quota_sent_at") {
            row.set("quota_sent_at", value.clone());
        }
        if attempt.bool_at("ok") == Some(false) {
            let has_snapshot = row.bool_at("ok") == Some(true);
            row.set("ok", false.into());
            row.set("identity_verified", false.into());
            for field in ["error_code", "paused", "retry_at"] {
                row.set(field, attempt.get(field).cloned().unwrap_or(Json::Null));
            }
            if attempt.bool_at("transient") == Some(true) {
                row.set("quota_retained", has_snapshot.into());
                row.set(
                    "quota_failures",
                    attempt.int_at("consecutive_failures").unwrap_or(0).into(),
                );
            }
        }
    }
    row
}
use crate::quota_net::{resume_policy_at, QueryMode};
use crate::service::project_usage_report;
pub(crate) use nx_vault::account_date::day;
use std::collections::{BTreeMap, HashSet};
fn count(v: &Json) -> Option<u64> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_i64()?.try_into().ok())
}
pub(in crate::service) fn key(s: &Store, email: &str) -> Option<String> {
    let raw = if s.current_account().as_deref() == Some(email) {
        s.read_live_raw()
    } else {
        s.read_snapshot(email)
    }
    .ok()?;
    crate::vault_store::credential_identity_key(&raw, email).ok()
}
fn cached(v: &Json) -> Json {
    let mut clean = Json::Object(vec![]);
    for k in [
        "ok",
        "source",
        "scope",
        "fetched_at",
        "attempted_at",
        "identity_key",
    ] {
        if let Some(x @ (Json::Int(_) | Json::Bool(_) | Json::Str(_) | Json::Float(_))) = v.get(k) {
            clean.set(k, x.clone())
        }
    }
    let mut summary = Json::Object(vec![]);
    for k in [
        "lifetimeTokens",
        "peakDailyTokens",
        "longestRunningTurnSec",
        "currentStreakDays",
        "longestStreakDays",
    ] {
        if let Some(n) = v.get("summary").and_then(|s| s.get(k)).and_then(count) {
            summary.set(k, n.to_string().into())
        }
    }
    clean.set("summary", summary);
    clean.set(
        "dailyUsageBuckets",
        Json::Array(
            v.get("dailyUsageBuckets")
                .and_then(Json::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(|b| {
                    let date = b.str_at("startDate")?;
                    if date.len() != 10 || !date.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
                        return None;
                    }
                    Some(Json::object([
                        ("startDate", date.into()),
                        ("tokens", count(b.get("tokens")?)?.to_string().into()),
                    ]))
                })
                .collect(),
        ),
    );
    clean
}
impl Service {
    pub(crate) fn poll_agents(&mut self) {
        if self.quitting {
            return;
        }
        let now = self.ports.clock.now_unix();
        if self
            .extra
            .last_discovery
            .is_some_and(|t| (0..15).contains(&(now - t)))
        {
            return;
        }
        self.extra.last_discovery = Some(now);
        self.poll_provider_billing();
        let (Some(store), Some(home)) = (self.store.as_ref(), self.ports.process.usage_home())
        else {
            return;
        };
        let data = store.data_dir();
        self.extra
            .agent_quota
            .refresh(&home, data, now, false, None);
        self.extra.logs.prefetch(store, now, home.clone());
        let dir = data.to_owned();
        let profile = home.clone();
        if self
            .extra
            .discovery
            .as_ref()
            .is_none_or(|h| h.is_finished())
        {
            self.extra.discovery = Some(std::thread::spawn(move || {
                logs::adapters::discover(&profile, &dir)
            }));
        }
        #[cfg(windows)]
        self.extra.dsh_wallet.refresh(&home, data, now, false, None);
        #[cfg(windows)]
        self.extra.zcode.refresh(&home, data, now, false, None);
    }

    fn activity(&self, s: &Store, days: i64, scope: Option<&str>) -> Result<Json> {
        let now = self.ports.clock.now_unix();
        let all = days == i64::MAX;
        let days = if all {
            now.div_euclid(86400) + 1
        } else {
            days.clamp(1, 3650)
        };
        let start = day(now - (days - 1) * 86400);
        let end = day(now);
        let state = raw_state(s)?;
        let saved = state.get("usage");
        let mut by_identity = HashMap::<&str, &Json>::new();
        for value in saved
            .and_then(Json::as_object)
            .unwrap_or_default()
            .iter()
            .map(|(_, value)| value)
            .chain(self.usage_results.values())
        {
            let Some(id) = value.str_at("identity_key") else {
                continue;
            };
            if value.bool_at("ok") == Some(true)
                && value.str_at("source") == Some("account/usage/read")
                && by_identity
                    .get(id)
                    .is_none_or(|old| old.int_at("fetched_at") <= value.int_at("fetched_at"))
            {
                by_identity.insert(id, value);
            }
        }
        let mut rows = vec![];
        let mut seen = HashSet::new();
        let mut sum = 0u128;
        let mut included = 0usize;
        let mut dates = BTreeMap::<String, (u128, usize)>::new();
        for account in self.public_accounts().as_array().unwrap_or_default() {
            let email = account.str_at("email").ok_or("invalid_account")?;
            if scope.is_some_and(|v| v != email) {
                continue;
            }
            let id = key(s, email).unwrap_or_else(|| format!("email:{email}"));
            let mut value = by_identity
                .get(id.as_str())
                .copied()
                .or_else(|| self.usage_results.get(email))
                .or_else(|| saved?.get(email))
                .map(cached)
                .unwrap_or(Json::Null);
            let duplicate = !seen.insert(id.clone());
            let status = if duplicate {
                "duplicate"
            } else if value == Json::Null {
                "pending"
            } else if value.str_at("identity_key") != Some(&id) {
                value = Json::Null;
                "identity_changed"
            } else if value.bool_at("ok") != Some(true)
                || value.str_at("source") != Some("account/usage/read")
            {
                "unavailable"
            } else if value
                .get_path(&["summary", "lifetimeTokens"])
                .and_then(count)
                .is_none()
            {
                "missing_total"
            } else {
                "ready"
            };
            let mut subtotal = 0u128;
            let mut n = 0usize;
            let tokens = value
                .get_path(&["summary", "lifetimeTokens"])
                .and_then(count);
            if status == "ready" {
                sum += tokens.unwrap_or_default() as u128;
                included += 1
            }
            if matches!(status, "ready" | "missing_total") {
                let mut unique = HashSet::new();
                for b in value
                    .get("dailyUsageBuckets")
                    .and_then(Json::as_array)
                    .unwrap_or_default()
                {
                    let date = b.str_at("startDate").unwrap_or("");
                    if date < start.as_str() || date > end.as_str() || !unique.insert(date) {
                        continue;
                    }
                    let amount = b.get("tokens").and_then(count).unwrap_or_default() as u128;
                    let e = dates.entry(date.to_owned()).or_default();
                    e.0 += amount;
                    e.1 += 1;
                    subtotal += amount;
                    n += 1;
                }
            }
            rows.push(Json::object([
                ("email", email.into()),
                ("alias", account.str_at("alias").unwrap_or("").into()),
                ("plan", account.str_at("plan").unwrap_or("unknown").into()),
                ("status", status.into()),
                ("identity_key", id.into()),
                ("included", (status == "ready").into()),
                ("tokens", tokens.map(|n| n.to_string()).into()),
                ("period_days", n.into()),
                (
                    "period_tokens",
                    (n > 0).then(|| subtotal.to_string()).into(),
                ),
                (
                    "fetched_at",
                    value.get("fetched_at").cloned().unwrap_or(Json::Null),
                ),
                ("usage", value),
            ]))
        }
        let total = dates.values().map(|e| e.0).sum::<u128>();
        let complete =
            !all && dates.len() == days as usize && dates.values().all(|e| e.1 == seen.len());
        // For all-time reports the first observed day, not the scan lower
        // bound, determines the length of the chart.
        let span = if all {
            dates.keys().next().map_or(0, |first| {
                let (mut lo, mut hi) = (0, days - 1);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    if day(now - mid * 86400).as_str() > first.as_str() {
                        lo = mid + 1
                    } else {
                        hi = mid
                    }
                }
                lo + 1
            })
        } else {
            days
        };
        let period = Json::object([
            ("days", if all { "all".into() } else { days.into() }),
            (
                "start",
                if all {
                    dates.keys().next().cloned().into()
                } else {
                    start.into()
                },
            ),
            ("end", end.into()),
            ("span_days", span.into()),
            ("complete", complete.into()),
            (
                "recorded_tokens",
                (!dates.is_empty()).then(|| total.to_string()).into(),
            ),
        ]);
        let daily = dates
            .into_iter()
            .map(|(date, (tokens, n))| {
                Json::object([
                    ("date", date.into()),
                    ("tokens", tokens.to_string().into()),
                    ("accounts", n.into()),
                    ("complete", (n == seen.len()).into()),
                ])
            })
            .collect();
        Ok(Json::object([
            ("ok", true.into()),
            ("source", "account/usage/read".into()),
            ("scope", "chatgpt_account_activity".into()),
            ("rows", Json::Array(rows)),
            ("daily", Json::Array(daily)),
            ("period", period),
            (
                "total_tokens",
                (included > 0).then(|| sum.to_string()).into(),
            ),
            ("unique_accounts", seen.len().into()),
            ("included_accounts", included.into()),
            (
                "total_complete",
                (included > 0 && seen.len() == included).into(),
            ),
            ("generated_at", now.into()),
        ]))
    }
    pub(super) fn usage_operation(
        &mut self,
        s: &Store,
        m: &str,
        args: &[Json],
        email: &str,
    ) -> Result<Json> {
        let mut out = ok();
        let now = self.ports.clock.now_unix();
        if m == "dismiss_error" {
            if self.extra.error.as_ref().and_then(|e| e.str_at("id")) == Some(email) {
                self.extra.error = None
            }
            return Ok(out);
        }
        let days = if args.first().and_then(Json::as_str) == Some("all") {
            i64::MAX
        } else {
            args.first().and_then(Json::as_i64).unwrap_or(30)
        };
        if m == "read_usage_all" {
            let result = self.activity(s, days, None);
            #[cfg(windows)]
            if args.get(1) == Some(&Json::Bool(true)) && result.is_ok() {
                self.warm_active_usage(s);
            }
            return result;
        }
        if m == "read_agent_usage" {
            let mut report = self.cached_agent_usage();
            if report
                .get("rows")
                .and_then(Json::as_array)
                .is_none_or(|a| a.is_empty())
            {
                let home = self.ports.process.usage_home();
                if let Some(root) = home.as_ref() {
                    #[cfg(windows)]
                    if matches!(
                        args.get(1).and_then(Json::as_str),
                        None | Some("all" | "zcode")
                    ) {
                        self.extra.zcode.refresh(
                            root,
                            s.data_dir(),
                            now,
                            args.get(3) == Some(&Json::Bool(true)),
                            args.get(2).and_then(Json::as_str),
                        );
                    }
                    #[cfg(windows)]
                    if matches!(
                        args.get(1).and_then(Json::as_str),
                        None | Some("all" | "dsh")
                    ) {
                        self.extra.dsh_wallet.refresh(
                            root,
                            s.data_dir(),
                            now,
                            args.get(3) == Some(&Json::Bool(true)),
                            args.get(2).and_then(Json::as_str),
                        );
                    }
                    if matches!(
                        args.get(1).and_then(Json::as_str),
                        None | Some("all" | "antigravity")
                    ) {
                        self.extra.agent_quota.refresh(
                            root,
                            s.data_dir(),
                            now,
                            args.get(3) == Some(&Json::Bool(true)),
                            args.get(2).and_then(Json::as_str),
                        );
                    }
                }
                report = self.extra.logs.read(
                    s,
                    if days == i64::MAX {
                        now.div_euclid(86400) + 1
                    } else {
                        days.clamp(1, 3650)
                    },
                    now,
                    args.get(3) == Some(&Json::Bool(true)),
                    home,
                );
                if report
                    .get("rows")
                    .and_then(Json::as_array)
                    .is_none_or(|rows| rows.is_empty())
                {
                    let period = if days == i64::MAX {
                        "all".to_owned()
                    } else {
                        days.to_string()
                    };
                    if let Some(saved) = crate::legacy_profile::cached_usage(s.data_dir(), &period)
                    {
                        report = project_usage_report(&saved);
                    }
                }
                logs::enrich(&mut report, s.data_dir());
            }
            let platform = args.get(1).and_then(Json::as_str).unwrap_or("all");
            let scope = args.get(2).and_then(Json::as_str);
            if let Some(rows) = report.get("rows").and_then(Json::as_array) {
                report.set(
                    "rows",
                    Json::Array(
                        rows.iter()
                            .filter(|r| {
                                (platform == "all" || r.str_at("platform") == Some(platform))
                                    && scope.is_none_or(|v| {
                                        r.str_at("id") == Some(v)
                                            || r.str_at("email") == Some(v)
                                            || r.str_at("account") == Some(v)
                                    })
                            })
                            .cloned()
                            .collect(),
                    ),
                )
            }
            if platform != "all" || scope.is_some() {
                let mut stats = Json::Object(vec![]);
                if scope.is_none() {
                    if let Some(value) = report.get("stats").and_then(|v| v.get(platform)) {
                        stats.set(platform, value.clone())
                    }
                }
                if let Some(email) = scope {
                    if let Some(mut summary) = key(s, email)
                        .and_then(|k| report.get_path(&["stats", "codex_accounts", &k]))
                        .filter(|_| matches!(platform, "codex" | "all"))
                        .cloned()
                    {
                        stats.set("codex", summary.clone());
                        summary.set("platform", "codex".into());
                        summary.set("email", email.into());
                        summary.set("id", format!("agent:codex:{email}").into());
                        summary.set("included", true.into());
                        report.set("rows", Json::Array(vec![summary]));
                    }
                }
                report.set("stats", stats);
                report.set("costs", Json::Array(vec![]));
                report.remove("device_usage");
            }
            if args.get(4).and_then(Json::as_bool) != Some(false)
                && matches!(platform, "all" | "codex")
            {
                report.set("activity", self.activity(s, days, scope)?)
            }
            return Ok(report);
        }
        let mut accounts = s.read_accounts().map_err(|_| "accounts_unavailable")?;
        let current = s.current_account();
        if !email.is_empty() {
            accounts.retain(|e| e == email);
            if accounts.is_empty() {
                return Err("账号不存在");
            }
        } else if matches!(m, "retry_query" | "get_subscription" | "read_usage") {
            return Err("账号不存在");
        }
        accounts.sort_by_key(|e| Some(e) != current.as_ref());
        if m == "read_usage" {
            let data = self.activity(s, days, Some(email))?;
            return Ok(data
                .get("rows")
                .and_then(Json::as_array)
                .and_then(|r| r.first())
                .and_then(|r| r.get("usage"))
                .cloned()
                .unwrap_or(Json::Null));
        }
        if m == "retry_query" {
            resume_policy_at(
                self.quota_state.as_ref().ok_or("policy_unavailable")?,
                email,
                now as f64,
            )
            .map_err(|_| "policy_unavailable")?;
        }
        if m == "get_subscription" {
            let id = key(s, email).ok_or("invalid_login")?;
            let previous = self.extra.subscriptions.get(email).filter(|v| {
                v.str_at("identity_key") == Some(&id)
                    && v.int_at("checked_at")
                        .is_some_and(|t| (0..21600).contains(&now.saturating_sub(t)))
            });
            let mut value =
                if let Some(v) = previous.filter(|_| args.get(1) != Some(&Json::Bool(true))) {
                    v.clone()
                } else {
                    self.quota_net_result(|n| {
                        n.query(
                            email,
                            current.as_deref() == Some(email),
                            QueryMode::Subscription,
                            None,
                        )
                    })
                    .ok_or("network_unavailable")?
                };
            if value.bool_at("ok") != Some(true) {
                return Ok(value);
            }
            value.set("identity_key", id.into());
            self.extra
                .subscriptions
                .insert(email.to_owned(), value.clone());
            out.set("subscription", value);
            out.set("accepted", false.into());
            return Ok(out);
        }
        if m == "get_usage_all" && args.first() != Some(&Json::Bool(true)) {
            #[cfg(windows)]
            self.warm_active_usage(s);
            out.set("accepted", false.into());
            return Ok(out);
        }
        #[cfg(windows)]
        if self.extra.quota_jobs.is_some() {
            if m == "get_usage_all" || m == "refresh_usage_scope" {
                return self.start_usage_queries(s, accounts);
            }
            return self.enqueue_quota(accounts, email.is_empty(), true);
        }
        if m == "refresh" {
            let completed = accounts.len();
            let mut failures = RefreshFailures::default();
            let mut updated = 0usize;
            for name in accounts {
                let result = self.refresh_one(&[name.into()]);
                if result.bool_at("ok") == Some(true) {
                    updated += 1;
                } else {
                    failures.add(RefreshFailure::from_result(&result));
                }
            }
            out.set("accepted", false.into());
            out.set("ok", (updated > 0).into());
            out.set("failed", (completed - updated).into());
            out.set("completed", completed.into());
            out.set("updated", updated.into());
            out.set("failure_reason", failures.reason());
            return Ok(out);
        }
        let mut failed = 0usize;
        let count = accounts.len() * if m == "refresh_usage_scope" { 2 } else { 1 };
        for name in accounts {
            if matches!(m, "get_usage_all" | "refresh_usage_scope") {
                let force = m == "refresh_usage_scope" || args.first() == Some(&Json::Bool(true));
                let v = self.get_usage(&[Json::from(&name), force.into()]);
                if v.bool_at("ok") == Some(false) {
                    failed += 1
                }
            }
            if m != "get_usage_all" {
                let result = self.refresh_one(&[Json::from(&name)]);
                if result.bool_at("ok") == Some(false) && !transient(&result) {
                    failed += 1;
                    self.extra.error = Some(Json::object([
                        ("id", token()?.into()),
                        ("email", name.into()),
                        ("message", "额度查询失败".into()),
                    ]))
                }
            }
        }
        out.set("accepted", false.into());
        if failed > 0 && failed == count {
            return Err("查询失败");
        }
        out.set("failed", failed.into());
        Ok(out)
    }
    #[cfg(windows)]
    pub(super) fn retry_quota_cache(&mut self, s: &Store, now: u64) {
        // Bound work on the UI thread even during a full pool refresh.
        let Some(email) = self
            .extra
            .pending_quota
            .iter()
            .filter(|(_, p)| p.retry_at <= now)
            .min_by_key(|(_, p)| p.retry_at)
            .map(|(email, _)| email.clone())
        else {
            return;
        };
        let Some(mut p) = self.extra.pending_quota.remove(&email) else {
            return;
        };
        let result = persist_quota(s, &email, &p.binding, &p.value);
        if let Err(reason) = result {
            if now < p.deadline && retryable_quota_write(reason) {
                p.retry_at = now.saturating_add(500);
                self.extra.pending_quota.insert(email, p);
            } else {
                self.quota_cache_warning();
            }
        }
    }

    fn quota_cache_warning(&mut self) {
        self.extra.error = Some(Json::object([
            ("id", "quota-cache".into()),
            ("message", "本次额度未能保存，重启后请重新刷新".into()),
        ]));
    }

    pub(in crate::service) fn record_quota(&mut self, s: &Store, email: &str, value: Json) -> bool {
        if value.str_at("email") != Some(email)
            || deferred_quota(&value)
            || matches!(
                value.str_at("error_code"),
                Some("cancelled" | "identity_mismatch")
            )
            || value.bool_at("policy_shortcut") == Some(true)
                && value.str_at("error_code") != Some("reauth_required")
        {
            return false;
        }
        let Ok(Some(binding)) = quota_binding(s, email, false) else {
            return false;
        };
        let live = self
            .quota_results
            .get(email)
            .filter(|row| row.str_at("identity_key") == Some(&binding.identity));
        // A later in-memory result may not have reached disk yet.
        let Some(row) = merge_quota(live, email, &binding.identity, &value) else {
            return false;
        };
        let row = match persist_quota(s, email, &binding, &value) {
            Ok(Some(saved)) => {
                #[cfg(windows)]
                self.extra.pending_quota.remove(email);
                saved
            }
            Ok(None) => return false,
            Err(reason) => {
                if quota_binding_matches(s, email, &binding) == Ok(false) {
                    return false;
                }
                if value.bool_at("ok") != Some(true)
                    || value.bool_at("identity_verified") != Some(true)
                {
                    self.quota_cache_warning();
                    return false;
                }
                // When a continuation holds the settings lock, read the last
                // atomic snapshot without modifying it. Reject stale replies.
                if let Ok(state) = raw_state(s) {
                    let previous = state
                        .get_path(&["cache", "accounts"])
                        .and_then(Json::as_array)
                        .unwrap_or_default()
                        .iter()
                        .find(|r| {
                            r.str_at("email")
                                .is_some_and(|e| e.eq_ignore_ascii_case(email))
                                && r.str_at("identity_key") == Some(&binding.identity)
                        });
                    if merge_quota(previous, email, &binding.identity, &value).is_none() {
                        return false;
                    }
                }
                #[cfg(windows)]
                if retryable_quota_write(reason) {
                    let now = self.ports.clock.monotonic_ms();
                    self.extra.pending_quota.insert(
                        email.to_owned(),
                        PendingQuota {
                            binding,
                            value: value.clone(),
                            retry_at: now.saturating_add(250),
                            deadline: now.saturating_add(10_000),
                        },
                    );
                } else {
                    self.quota_cache_warning()
                }
                #[cfg(not(windows))]
                {
                    let _ = reason;
                    self.quota_cache_warning();
                }
                row
            }
        };
        #[cfg(windows)]
        self.observe_fresh_quota(s, email, &value);
        self.notices.record(
            &self.settings,
            email,
            s.current_account().as_deref() == Some(email),
            &value,
            self.ports.clock.now_unix(),
        );
        let retained = value.bool_at("ok") == Some(false) && row.bool_at("ok") == Some(true);
        self.quota_results.insert(email.to_owned(), row);
        retained
    }
    pub(in crate::service) fn record_usage(&mut self, s: &Store, email: &str, mut value: Json) {
        if value.bool_at("ok") != Some(true) {
            return;
        }
        let Some(id) = key(s, email) else { return };
        value.set("identity_key", id.into());
        let _ = update_state(s, |state| {
            let mut usage = state.get("usage").cloned().unwrap_or(Json::Object(vec![]));
            usage.set(email, value.clone());
            state.set("usage", usage);
            Ok(())
        });
        self.usage_results.insert(email.to_owned(), value);
        self.extra.usage_revision += 1;
    }

    #[cfg(windows)]
    pub(super) fn record_quota_details(&mut self, s: &Store, email: &str, value: &Json) -> bool {
        let Some(identity) = key(s, email) else {
            return false;
        };
        let mut saved = None;
        let result = update_state(s, |state| {
            let Some(Json::Array(rows)) = state
                .get_mut("cache")
                .and_then(|cache| cache.get_mut("accounts"))
            else {
                return Ok(());
            };
            let Some(row) = rows.iter_mut().find(|row| {
                row.str_at("email") == Some(email)
                    && row.str_at("identity_key") == Some(&identity)
                    && row.bool_at("ok") == Some(true)
            }) else {
                return Ok(());
            };
            if value.bool_at("ok") == Some(true) {
                for field in ["banked_resets", "reset_details_fetched_at"] {
                    if let Some(item) = value.get(field) {
                        row.set(field, item.clone());
                    }
                }
            } else if value.str_at("error_code") == Some("reauth_required") {
                if let Some(failed) = merge_quota(Some(row), email, &identity, value) {
                    *row = failed;
                }
            } else {
                return Ok(());
            }
            saved = Some(row.clone());
            Ok(())
        });
        if let (Ok(()), Some(row)) = (result, saved) {
            self.quota_results.insert(email.to_owned(), row);
            return true;
        }
        false
    }
}
