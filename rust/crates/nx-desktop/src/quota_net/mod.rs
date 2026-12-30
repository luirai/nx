//! Quota HTTP queries, credential renewal, reset-credit entitlement/consume, persistent
//! query policy, in-flight coalescing and the native WinHTTP port.

mod normalize;
mod policy;
mod reset;
mod rotation;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod winhttp_impl;

pub use normalize::quota_snapshot;
pub(crate) use normalize::USAGE_COUNTERS;
use normalize::{
    banked_resets, normalize_limits, normalize_usage, rate_limit, subscription_from_credential,
};
pub(crate) use policy::diagnostic_policy;
use policy::{
    legacy_reauth, policy_failed, policy_primary_succeeded, policy_status, policy_succeeded,
    valid_request_id, valid_transport_error, PolicyStatus,
};
pub use policy::{resume_policy, resume_policy_at};
pub use reset::release_owned_pending_reset;
use rotation::pending_exists;

pub(crate) mod update;
use crate::assets::PRODUCT_VERSION;
use crate::login::{CancelFlag, CandidateVerifier};
use crate::ports::{Clock, HttpPort, HttpRequest, HttpResponse, PortError};
use crate::service::views::view;
use crate::vault_store::{
    credential_document, credential_fingerprint, credential_identity_key, strict_login_identity,
    Store,
};
use nx_vault::atomic;
use nx_vault::json::Json;
use nx_vault::settings;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;
pub(crate) use update::update_get;

pub const BASE_URL: &str = "https://chatgpt.com/backend-api";
pub const PRIMARY_ENDPOINT: &str = "/wham/usage";
pub const PROFILE_ENDPOINT: &str = "/wham/profiles/me";
pub const RESET_DETAIL_ENDPOINT: &str = "/wham/rate-limit-reset-credits";
pub const RESET_CONSUME_ENDPOINT: &str = "/wham/rate-limit-reset-credits/consume";
#[cfg(windows)]
pub(crate) const EARLY_ANCHOR_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
const OAUTH_ISSUER: &str = "https://auth.openai.com";
const OAUTH_REFRESH_URL: &str = "https://auth.openai.com/oauth/token";
const OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const RENEWAL_PHASE: &str = "oauth_refresh";
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_QUERY_TIMEOUT_SECONDS: u64 = 45;
pub(crate) const QUOTA_BUDGET_MS: u64 = 15_000;
pub const MAX_POLICY_BYTES: usize = 1024 * 1024;
const NETWORK_RETRY_SECONDS: f64 = 60.0;
const QUOTA_FORBIDDEN_RETRY_SECONDS: f64 = 900.0;
const LOCAL_CODES: [&str; 12] = [
    "reauth_required",
    "network",
    "timeout",
    "schema",
    "cancelled",
    "response_too_large",
    "missing_snapshot",
    "identity_mismatch",
    "credential_unreadable",
    "query_policy_unavailable",
    "unexpected",
    "reset_uncertain",
];
const SERVER_CODES: [&str; 15] = [
    "account_deactivated",
    "account_suspended",
    "permission_denied",
    "access_denied",
    "forbidden",
    "rate_limit_exceeded",
    "too_many_requests",
    "insufficient_quota",
    "invalid_api_key",
    "invalid_token",
    "token_expired",
    "unauthorized",
    "server_error",
    "internal_error",
    "temporarily_unavailable",
];
const RESET_OUTCOMES: [&str; 4] = ["reset", "already_redeemed", "nothing_to_reset", "no_credit"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryMode {
    Quota,
    Preflight,
    Usage,
    UsageWithQuota,
    Subscription,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FlightKey {
    credential: String,
    path: PathBuf,
}

pub(crate) use nx_providers::refresh_schedule::Role as Tier;

#[derive(Clone, Copy)]
pub(crate) struct RefreshContext {
    pub tier: Tier,
    pub trigger: &'static str,
    pub recovering: bool,
}

type Answer = Result<Json, Failure>;
type SharedAnswer = Arc<OnceLock<Answer>>;

// One admission point for every caller, including relay probes and usage
// workers which do not run through the desktop refresh queue.
#[derive(Default)]
struct Schedule {
    lanes: [Option<(FlightKey, SharedAnswer)>; Tier::ALL.len()],
    low_sends: VecDeque<u64>,
    accounts: HashMap<String, usize>,
}
#[derive(Default)]
struct SharedQueries {
    schedule: Mutex<Schedule>,
    changed: Condvar,
    spent_grants: Mutex<HashSet<String>>,
    probes: Mutex<HashSet<String>>,
}
struct QueryLane<'a> {
    queue: &'a SharedQueries,
    index: usize,
    answer: SharedAnswer,
}

impl Drop for QueryLane<'_> {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        self.answer
            .get_or_init(|| Err(Failure::code_str("query_aborted").with_phase("policy")));
        state.lanes[self.index] = None;
        self.queue.changed.notify_all();
    }
}

impl SharedQueries {
    fn lock(&self) -> std::sync::MutexGuard<'_, Schedule> {
        self.schedule.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn query<C: Clock + ?Sized>(
        &self,
        key: FlightKey,
        preferred: usize,
        clock: &C,
        deadline: u64,
        cancel: Option<&CancelFlag>,
        work: impl FnOnce() -> Answer,
    ) -> Answer {
        let mut state = self.lock();
        let mut joined: Option<SharedAnswer> = None;
        loop {
            if cancel.is_some_and(CancelFlag::is_cancelled) {
                return Err(Failure::code_str("cancelled").with_phase("policy"));
            }
            let budget = deadline.saturating_sub(clock.monotonic_ms());
            if budget == 0 {
                return Err(Failure::code_str("deferred").with_phase("policy"));
            }

            if let Some(answer) = joined.as_ref().and_then(|a| a.get()) {
                match answer {
                    Err(e) if e.is_cancelled() || e.code.as_str() == Some("deferred") => {
                        joined = None
                    }
                    _ => return answer.clone(),
                }
            }
            if joined.is_none() {
                if let Some((_, answer)) = state.lanes.iter().flatten().find(|(k, _)| k == &key) {
                    joined = Some(answer.clone());
                } else if let Some(i) = (0..state.lanes.len())
                    .map(|n| (preferred + n) % state.lanes.len())
                    .find(|&i| state.lanes[i].is_none())
                {
                    let answer = SharedAnswer::default();
                    state.lanes[i] = Some((key, answer.clone()));
                    drop(state);
                    let lane = QueryLane {
                        queue: self,
                        index: i,
                        answer,
                    };
                    let result = work();
                    let _ = lane.answer.set(result.clone());
                    return result;
                }
            }
            // Completion wakes all waiters. Bound cancellation latency for ports
            // whose cancel flag is set independently of the store.
            (state, _) = self
                .changed
                .wait_timeout(
                    state,
                    Duration::from_millis(if cancel.is_some() {
                        budget.min(15)
                    } else {
                        budget
                    }),
                )
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn shared_queries(store: &Store) -> Arc<SharedQueries> {
    static STORES: OnceLock<Mutex<HashMap<PathBuf, Weak<SharedQueries>>>> = OnceLock::new();
    let mut stores = STORES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let path = store.data_dir().to_path_buf();
    if let Some(shared) = stores.get(&path).and_then(Weak::upgrade) {
        return shared;
    }
    stores.retain(|_, entry| entry.strong_count() > 0);
    let shared = Arc::new(SharedQueries::default());
    stores.insert(path, Arc::downgrade(&shared));
    shared
}

/// Shared, thread-safe quota query state. A fresh `QuotaNet` borrows the
/// injected HTTP/clock ports and this state, so in-flight coalescing and
/// policy cooldowns are shared across callers.
#[doc(hidden)]
pub type ResetSyncHook = Arc<dyn Fn(&str) + Send + Sync>;

pub struct QuotaState {
    store: Store,
    shared: Arc<SharedQueries>,
    reset_sync_hook: Mutex<Option<ResetSyncHook>>,
}

impl QuotaState {
    pub fn new(store: Store) -> Self {
        Self {
            shared: shared_queries(&store),
            store,
            reset_sync_hook: Mutex::new(None),
        }
    }

    pub(crate) fn low_ready_at(&self, now: u64) -> u64 {
        let table = self.shared.lock();
        if table.low_sends.len() < 5 {
            return now;
        }
        table
            .low_sends
            .front()
            .map_or(now, |stamp| now.max(stamp.saturating_add(600_000)))
    }

    fn reserve_low_send(&self, now: u64) -> bool {
        let mut table = self.shared.lock();
        table
            .low_sends
            .retain(|stamp| now.saturating_sub(*stamp) < 600_000);
        if table.low_sends.len() >= 5 {
            return false;
        }
        table.low_sends.push_back(now);
        true
    }

    pub(crate) fn diagnose(&self, email: &str, context: RefreshContext, mut row: Json) {
        let account = {
            let mut table = self.shared.lock();
            let next = table.accounts.len() + 1;
            *table.accounts.entry(email.to_owned()).or_insert(next)
        };
        row.set("account", account.into());
        row.set(
            "tier",
            match context.tier {
                Tier::Active => "active",
                Tier::NextUp => "next_up",
                Tier::Pool => "pool",
            }
            .into(),
        );
        row.set("trigger", context.trigger.into());
        row.set("recovering", context.recovering.into());
        crate::service::diagnostics::append(&self.store, &row);
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    #[doc(hidden)]
    pub fn set_reset_sync_hook(&self, hook: Option<ResetSyncHook>) {
        *self
            .reset_sync_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    fn notify_reset_sync(&self, event: &str) {
        let hook = self
            .reset_sync_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook(event);
        }
    }
}

fn next_round() -> i64 {
    use std::sync::atomic::{AtomicI64, Ordering};
    static FIRST: OnceLock<i64> = OnceLock::new();
    static SEQUENCE: AtomicI64 = AtomicI64::new(0);
    *FIRST.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_micros() as i64)
    }) + SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

fn retryable_primary(failure: &Failure) -> bool {
    (matches!(failure.code.as_str(), Some("network" | "timeout"))
        && !matches!(
            failure.details.str_at("transport_error"),
            Some("tls_certificate" | "http_protocol")
        ))
        || (failure
            .code
            .as_i64()
            .is_some_and(|code| (502..=504).contains(&code))
            && failure.details.bool_at("has_retry_after") != Some(true))
}

#[derive(Clone)]
struct Failure {
    code: Json,
    details: Json,
    paused: bool,
    retry_at: Option<f64>,
    recorded: bool,
    delivery_fingerprint: Option<String>,
    delivery_policy_fingerprint: Option<String>,
}

impl Failure {
    fn new(code: Json) -> Self {
        Self {
            code,
            details: Json::Object(Vec::new()),
            paused: false,
            retry_at: None,
            recorded: false,
            delivery_fingerprint: None,
            delivery_policy_fingerprint: None,
        }
    }

    fn code_str(code: &str) -> Self {
        Self::new(Json::from(code))
    }

    fn with_phase(mut self, phase: &str) -> Self {
        self.details.set("phase", Json::from(phase));
        self
    }

    fn with_details(mut self, details: Json) -> Self {
        self.details = details;
        self
    }

    fn with_policy(mut self, status: &PolicyStatus, recorded: bool) -> Self {
        self.paused = status.paused;
        self.retry_at = status.retry_at;
        self.recorded = recorded;
        if status.error_code.as_ref() == Some(&Json::from("query_policy_unavailable")) {
            self.code = Json::from("query_policy_unavailable");
            self.paused = true;
            self.retry_at = None;
        }
        self
    }

    fn policy_unavailable(recorded: bool) -> Self {
        Self {
            code: Json::from("query_policy_unavailable"),
            details: view! { phase: "policy" },
            paused: true,
            retry_at: None,
            recorded,
            delivery_fingerprint: None,
            delivery_policy_fingerprint: None,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.code.as_str() == Some("cancelled")
    }

    fn with_delivery_fingerprints(mut self, credential: &str, policy: &str) -> Self {
        self.delivery_fingerprint = Some(credential.to_owned());
        self.delivery_policy_fingerprint = Some(policy.to_owned());
        self
    }

    fn to_json(&self, email: &str, now: i64, identity_verified: bool) -> Json {
        let mut object = view! {
            email: email, ok: false, err: message_for(&self.code), error_code: self.code.clone(),
            unsupported: false, attempted_at: now, paused: self.paused,
            retry_at: optional_number(self.retry_at), identity_verified: identity_verified
        };
        for key in [
            "http_status",
            "request_id",
            "server_error_code",
            "phase",
            "transport_error",
            "timeout_ms",
            "elapsed_ms",
            "request_sent",
            "quota_sent_at",
            "quota_round",
            "policy_shortcut",
        ] {
            if let Some(value) = self.details.get(key) {
                if !value.is_null() {
                    object.set(key, value.clone());
                }
            }
        }
        if object.get("phase").is_none() {
            object.set("phase", Json::from("quota"));
        }
        object
    }
}

pub struct QuotaNet<'a, H: HttpPort + ?Sized, C: Clock + ?Sized> {
    http: &'a H,
    clock: &'a C,
    state: &'a QuotaState,
    context: Option<RefreshContext>,
    flight_slot: Option<usize>,
}

impl<'a, H: HttpPort + ?Sized, C: Clock + ?Sized> QuotaNet<'a, H, C> {
    pub fn new(http: &'a H, clock: &'a C, state: &'a QuotaState) -> Self {
        Self {
            http,
            clock,
            state,
            context: None,
            flight_slot: None,
        }
    }

    pub(crate) fn scheduled(mut self, context: RefreshContext) -> Self {
        self.context = Some(context);
        self
    }

    pub(crate) fn scheduled_slot(mut self, slot: usize) -> Self {
        self.flight_slot = Some(slot);
        self
    }

    fn manual(&self) -> bool {
        self.context
            .is_some_and(|c| matches!(c.trigger, "manual_one" | "manual_all"))
    }
    pub fn refresh(&self, email: &str, current: bool, cancel: Option<&CancelFlag>) -> Json {
        self.query(email, current, QueryMode::Quota, cancel)
    }

    pub fn query_usage(&self, email: &str, current: bool, cancel: Option<&CancelFlag>) -> Json {
        self.query(email, current, QueryMode::Usage, cancel)
    }

    #[cfg(windows)]
    pub(crate) fn candidate_policy_allows(&self, email: &str, path: &Path) -> bool {
        let Ok((bytes, _)) = self.state.store.read_credential_file_with_fingerprint(path) else {
            return false;
        };
        self.candidate_policy_for_bytes(email, &bytes)
    }

    #[cfg(windows)]
    pub(crate) fn candidate_policy_for_bytes(&self, email: &str, bytes: &[u8]) -> bool {
        let Ok(credential) = credential_fingerprint(bytes) else {
            return false;
        };
        policy_status(
            self.state,
            self.clock.now_unix() as f64,
            email,
            &credential,
            false,
            if self.context.is_some() {
                "quota_high"
            } else {
                "account"
            },
        )
        .is_ok_and(|status| {
            status.ready
                || legacy_reauth(&status, bytes)
                || status.paused
                    && status.error_code.as_ref().and_then(Json::as_str) == Some("reauth_required")
                    && pending_exists(&self.state.store, email)
        })
    }

    pub fn query(
        &self,
        email: &str,
        current: bool,
        mode: QueryMode,
        cancel: Option<&CancelFlag>,
    ) -> Json {
        self.query_with_delivery(email, current, mode, cancel, &mut None)
    }

    #[cfg(windows)]
    pub(crate) fn early_anchor_quota(
        &self,
        email: &str,
        path: &Path,
        before: &str,
        raw: &[u8],
        cancel: &CancelFlag,
    ) -> Option<Json> {
        let document = credential_document(raw).ok()?;
        let fingerprint = credential_fingerprint(raw).ok()?;
        if document.email != email
            || document.workspace != document.account_id
            || !policy_status(
                self.state,
                self.clock.now_unix() as f64,
                email,
                &fingerprint,
                true,
                "account",
            )
            .ok()?
            .ready
        {
            return None;
        }

        let deadline = self.clock.monotonic_ms().saturating_add(QUOTA_BUDGET_MS);
        let key = FlightKey {
            credential: fingerprint.clone(),
            path: path.to_owned(),
        };
        self.state
            .shared
            .query(
                key,
                Tier::Pool.index(),
                self.clock,
                deadline,
                Some(cancel),
                || {
                    let round = next_round();
                    let mut value = self
                        .primary_work(
                            email,
                            path,
                            before,
                            &document.access_token,
                            &document.account_id,
                            Some(cancel),
                            deadline,
                            round,
                        )
                        .map_err(|failure| {
                            self.record_failure(
                                email,
                                &fingerprint,
                                &failure,
                                "account",
                                self.clock.now_unix() as f64,
                            )
                        })?;
                    policy_succeeded(self.state, email, &fingerprint)
                        .map_err(|_| Failure::policy_unavailable(true))?;
                    value.set("delivery_fingerprint", before.into());
                    value.set("quota_round", round.into());
                    Ok(value)
                },
            )
            .ok()
    }

    pub(crate) fn query_with_delivery(
        &self,
        email: &str,
        current: bool,
        mode: QueryMode,
        cancel: Option<&CancelFlag>,
        delivered_credential: &mut Option<String>,
    ) -> Json {
        let now_i = self.clock.now_unix();
        let now = now_i as f64;
        let store = &self.state.store;

        let error = |code| {
            Failure::code_str(code)
                .with_phase("credentials")
                .to_json(email, now_i, false)
        };
        let unreadable = || error("credential_unreadable");
        let path = if current {
            store.auth_path().to_owned()
        } else {
            let Ok(path) = store.snapshot_path(email) else {
                return unreadable();
            };
            path
        };
        if !path.is_file() {
            return error("missing_snapshot");
        }
        let Ok((raw_bytes, before)) = store.read_credential_file_with_fingerprint(&path) else {
            return unreadable();
        };
        *delivered_credential = Some(before.clone());
        let Ok(credential_fp) = credential_fingerprint(&raw_bytes) else {
            return unreadable();
        };
        let Ok(document) = credential_document(&raw_bytes) else {
            return unreadable();
        };
        if !document.email.eq_ignore_ascii_case(email)
            || document.workspace != document.account_id
            || document.account_id.trim().is_empty()
        {
            return error("identity_mismatch");
        }
        let tier = self
            .context
            .map_or(if current { Tier::Active } else { Tier::NextUp }, |ctx| {
                ctx.tier
            });
        let scope = match self.context.map(|ctx| ctx.tier) {
            _ if self.manual() => "quota_manual",
            Some(Tier::Pool) => "quota_low",
            Some(_) => "quota_high",
            None => "account",
        };
        let timeout_ms = (query_timeout(store) * 1000.0) as u64;
        let timeout_ms = self
            .context
            .map_or(timeout_ms, |_| timeout_ms.min(QUOTA_BUDGET_MS));
        let timeout_ms = if self
            .context
            .is_some_and(|ctx| ctx.trigger == "relay_preflight" && ctx.tier == Tier::NextUp)
        {
            timeout_ms.min(5000)
        } else {
            timeout_ms
        };
        let deadline_ms = self.clock.monotonic_ms().saturating_add(timeout_ms);
        let mut identity_verified = false;
        let mut quota_round = None;
        let mut quota_sent_at = None;
        let mut delivered_policy_fp = credential_fp.clone();
        let outcome: Result<Json, Failure> = (|| {
            let flight_key = FlightKey {
                credential: credential_fp.clone(),
                path: path.clone(),
            };

            let raw = self.state.shared.query(
                flight_key,
                self.flight_slot.unwrap_or(tier.index()),
                self.clock,
                deadline_ms,
                cancel,
                || {
                    let round = next_round();
                    let protection_scope = if self
                        .context
                        .is_some_and(|context| context.recovering && context.tier == Tier::Active)
                        && scope != "quota_manual"
                    {
                        "quota_probe"
                    } else {
                        scope
                    };
                    let recovering = pending_exists(store, email);
                    let status = policy_status(
                        self.state,
                        self.clock.now_unix() as f64,
                        email,
                        &credential_fp,
                        true,
                        protection_scope,
                    )
                    .map_err(|_| Failure::policy_unavailable(true))?;
                    let has_refresh = refresh_token(&document.document).is_some();
                    let legacy_reauth = legacy_reauth(&status, &raw_bytes);
                    let retry_paused = recovering
                        && status.paused
                        && status.error_code.as_ref().and_then(Json::as_str)
                            == Some("reauth_required");
                    if !status.ready && !legacy_reauth && !retry_paused {
                        let mut failure = status.failure();
                        failure.details.set("policy_shortcut", true.into());
                        failure.details.set("request_sent", false.into());
                        failure.details.set("quota_round", round.into());
                        return Err(failure);
                    }
                    let query = |fingerprint: &str, token: &str| {
                        self.primary_work(
                            email,
                            &path,
                            fingerprint,
                            token,
                            &document.account_id,
                            cancel,
                            deadline_ms,
                            round,
                        )
                    };
                    let result = (|| {
                        if !legacy_reauth && !recovering {
                            match query(&before, &document.access_token) {
                                Err(failure)
                                    if has_refresh
                                        && failure.code.as_str() == Some("reauth_required") => {}
                                Err(failure)
                                    if failure.code.as_str() == Some("identity_mismatch")
                                        && refresh_token(&document.document).is_some_and(
                                            |token| {
                                                store.raw_fingerprint(&path).as_deref()
                                                    != Some(before.as_str())
                                                    && self
                                                        .state
                                                        .shared
                                                        .spent_grants
                                                        .lock()
                                                        .unwrap_or_else(|error| error.into_inner())
                                                        .contains(&nx_vault::sha256::digest_hex(
                                                            token.as_bytes(),
                                                        ))
                                            },
                                        ) => {}
                                other => return other.map(|value| (value, before.clone())),
                            }
                        }
                        self.renew_credential(
                            &path,
                            &before,
                            &raw_bytes,
                            cancel,
                            deadline_ms,
                            round,
                            recovering,
                        )
                    })();
                    match result {
                        Ok((mut value, delivery_fp)) => {
                            value.set("quota_round", round.into());
                            value.set("delivery_fingerprint", delivery_fp.into());
                            Ok(value)
                        }
                        Err(mut failure) => {
                            failure.details.set("quota_round", round.into());
                            let policy_fingerprint = failure
                                .delivery_policy_fingerprint
                                .as_deref()
                                .unwrap_or(&credential_fp);
                            let scope = if failure.code == Json::Int(429)
                                || failure.code.as_str() == Some("reauth_required")
                                || failure.details.str_at("phase") == Some(RENEWAL_PHASE)
                                    && (legacy_reauth
                                        || retry_paused
                                        || failure.code.as_str() == Some("identity_mismatch"))
                            {
                                "account"
                            } else {
                                scope
                            };
                            Err(self.record_failure(
                                email,
                                policy_fingerprint,
                                &failure,
                                scope,
                                self.clock.now_unix() as f64,
                            ))
                        }
                    }
                },
            )?;
            let delivery_fp = raw.str_at("delivery_fingerprint").unwrap_or(&before);
            let renewed;
            let renewal = delivery_fp != before;
            let (before, document, credential_fp) = if renewal {
                let (bytes, fingerprint) = store
                    .read_credential_file_with_fingerprint(&path)
                    .map_err(|_| {
                        Failure::code_str("credential_unreadable").with_phase(RENEWAL_PHASE)
                    })?;
                if fingerprint != delivery_fp {
                    return Err(Failure::code_str("identity_mismatch").with_phase(RENEWAL_PHASE));
                }
                *delivered_credential = Some(delivery_fp.to_owned());
                renewed = credential_document(&bytes).map_err(|_| {
                    Failure::code_str("credential_unreadable").with_phase(RENEWAL_PHASE)
                })?;
                let fingerprint = credential_fingerprint(&bytes).map_err(|_| {
                    Failure::code_str("credential_unreadable").with_phase(RENEWAL_PHASE)
                })?;
                delivered_policy_fp.clone_from(&fingerprint);
                policy_succeeded(self.state, email, &fingerprint)
                    .map_err(|_| Failure::policy_unavailable(false))?;
                (delivery_fp.to_owned(), &renewed, fingerprint)
            } else {
                (before.clone(), &document, credential_fp.clone())
            };
            quota_round = raw.int_at("quota_round");
            quota_sent_at = raw.int_at("quota_sent_at");
            let quota_read_at = self.clock.now_unix();
            identity_verified = true;
            match mode {
                QueryMode::Usage | QueryMode::UsageWithQuota => {
                    check_delivery(&path, &before, cancel)?;
                    check_deadline(self.clock, deadline_ms)?;
                    let service_retry_at = policy::service_retry_at(store)?;
                    if service_retry_at > self.clock.now_unix() as f64 {
                        let mut failure = Failure::new(429.into()).with_phase("policy");
                        failure.details.set("policy_shortcut", true.into());
                        failure.retry_at = Some(service_retry_at);
                        failure.recorded = true;
                        return Err(failure);
                    }
                    let usage_raw = self
                        .http_get_json(
                            PROFILE_ENDPOINT,
                            &document.access_token,
                            &document.account_id,
                            deadline_ms,
                        )
                        .map_err(|failure| {
                            if renewal && failure.code.as_str() == Some("reauth_required") {
                                failure.with_phase(RENEWAL_PHASE)
                            } else {
                                failure.with_phase("usage")
                            }
                        })?;
                    let mut result = normalize_usage(&usage_raw, now_i)?;
                    check_delivery(&path, &before, cancel)?;
                    if policy_succeeded(self.state, email, &credential_fp).is_err() {
                        return Err(Failure::policy_unavailable(false));
                    }
                    result.set("paused", Json::Bool(false));
                    result.set("retry_at", Json::Null);
                    result.set("identity_verified", Json::Bool(true));
                    if mode == QueryMode::UsageWithQuota {
                        if let Ok(mut quota) = normalize_limits(&raw, email, quota_read_at) {
                            quota.set("identity_verified", true.into());
                            quota.set("reset_details_skipped", true.into());
                            if let Some(round) = quota_round {
                                quota.set("quota_round", round.into());
                                quota.set("request_sent", quota_sent_at.is_some().into());
                            }
                            if let Some(sent) = quota_sent_at {
                                quota.set("quota_sent_at", sent.into());
                            }
                            result.set("rateLimits", quota);
                        }
                    }
                    Ok(result)
                }
                QueryMode::Subscription => {
                    let mut value = normalize_limits(&raw, email, quota_read_at)?;
                    let plan = value.str_at("plan").unwrap_or("unknown").to_owned();
                    let mut result = subscription_from_credential(&document.document, email);
                    result.set("ok", Json::Bool(true));
                    result.set("plan", Json::from(plan));
                    result.set("checked_at", Json::Int(now_i));
                    result.set("account_read_ok", Json::Bool(true));
                    check_delivery(&path, &before, cancel)?;
                    if policy_succeeded(self.state, email, &credential_fp).is_err() {
                        return Err(Failure::policy_unavailable(false));
                    }
                    result.set("identity_verified", Json::Bool(true));
                    value.set("identity_verified", Json::Bool(true));
                    result.set("rateLimits", value);
                    Ok(result)
                }
                QueryMode::Preflight | QueryMode::Quota => {
                    let mut result = normalize_limits(&raw, email, quota_read_at)?;
                    let preflight = mode == QueryMode::Preflight;
                    let mut warning: Option<Json> = None;
                    let mut details_at: Option<i64> = None;
                    if !preflight {
                        let optional = policy_status(
                            self.state,
                            now,
                            email,
                            &credential_fp,
                            false,
                            "reset_credits",
                        )
                        .map_err(|_| Failure::policy_unavailable(false))?;

                        let problem = if !optional.ready {
                            Some((optional.failure(), false))
                        } else {
                            check_delivery(&path, &before, cancel)
                                .and_then(|_| check_deadline(self.clock, deadline_ms))
                                .map_err(|e| e.with_phase("reset_credits"))?;
                            match self.http_get_json(
                                RESET_DETAIL_ENDPOINT,
                                &document.access_token,
                                &document.account_id,
                                deadline_ms,
                            ) {
                                Ok(detail) => {
                                    result.set("banked_resets", banked_resets(&detail));
                                    details_at = Some(self.clock.now_unix());
                                    None
                                }
                                Err(failure) => {
                                    let failure = failure.with_phase("reset_credits");
                                    if reset::fatal_reset_code(&failure.code) {
                                        return Err(failure);
                                    }
                                    let recorded = self.record_failure(
                                        email,
                                        &credential_fp,
                                        &failure,
                                        "reset_credits",
                                        now,
                                    );
                                    if recorded.code.as_str() == Some("query_policy_unavailable") {
                                        return Err(recorded);
                                    }
                                    Some((recorded, true))
                                }
                            }
                        };
                        if let Some((failure, attempted)) = problem {
                            let mut row = failure.to_json(email, now_i, identity_verified);
                            row.remove("email");
                            row.set("scope", "reset_credits".into());
                            if attempted && failure.code == Json::Int(403) {
                                row.set(
                                    "err",
                                    "额度重置详情不可用，已暂停该接口；主额度查询继续".into(),
                                );
                            }
                            warning = Some(row);
                        }
                    }
                    if let Some(details_at) = details_at {
                        result.set("reset_details_fetched_at", Json::Int(details_at));
                    } else {
                        result.set("reset_details_skipped", Json::Bool(true));
                    }

                    if let Some(warning) = warning {
                        result.set("query_warning", warning);
                    }
                    check_delivery(&path, &before, cancel)?;
                    policy_primary_succeeded(self.state, email, &credential_fp, scope)
                        .map_err(|_| Failure::policy_unavailable(false))?;
                    result.set("paused", false.into());
                    result.set("retry_at", Json::Null);
                    result.set("identity_verified", Json::Bool(true));
                    Ok(result)
                }
            }
        })();
        match outcome {
            Ok(mut result) => {
                if let Some(round) = quota_round {
                    result.set("quota_round", round.into());
                    result.set("request_sent", quota_sent_at.is_some().into());
                }
                if let Some(sent_at) = quota_sent_at {
                    result.set("quota_sent_at", sent_at.into());
                }
                result
            }
            Err(mut failure) => {
                if let (Some(credential), Some(policy)) = (
                    failure.delivery_fingerprint.take(),
                    failure.delivery_policy_fingerprint.take(),
                ) {
                    *delivered_credential = Some(credential);
                    delivered_policy_fp = policy;
                }
                let failure = if failure.recorded {
                    failure
                } else {
                    let scope = if failure.code == Json::Int(429)
                        || failure.code.as_str() == Some("reauth_required")
                    {
                        "account"
                    } else {
                        scope
                    };
                    self.record_failure(email, &delivered_policy_fp, &failure, scope, now)
                };
                let still_verified = identity_verified
                    && !matches!(
                        failure.code.as_str(),
                        Some(
                            "reauth_required"
                                | "identity_mismatch"
                                | "credential_unreadable"
                                | "cancelled"
                        )
                    )
                    && failure.code != Json::Int(401)
                    && failure.code != Json::Int(403)
                    && self.state.store.raw_fingerprint(&path).as_deref()
                        == Some(delivered_credential.as_deref().unwrap_or(&before));
                failure.to_json(email, now_i, still_verified)
            }
        }
    }

    fn record_failure(
        &self,
        email: &str,
        credential: &str,
        failure: &Failure,
        scope: &str,
        now: f64,
    ) -> Failure {
        let rejected_identity = failure.code.as_str() == Some("identity_mismatch")
            && failure.details.str_at("phase") == Some(RENEWAL_PHASE);
        if !rejected_identity
            && matches!(
                failure.code.as_str(),
                Some("cancelled" | "identity_mismatch" | "credential_unreadable" | "deferred")
            )
        {
            let mut failure = failure.clone();
            failure.recorded = true;
            return failure;
        }
        let denied = Json::from("reauth_required");
        let mut recorded = match policy_failed(
            self.state,
            now,
            email,
            credential,
            if rejected_identity {
                &denied
            } else {
                &failure.code
            },
            &failure.details,
            scope,
        ) {
            Ok(status) => failure.clone().with_policy(&status, true),
            Err(_) => Failure::policy_unavailable(true),
        };
        recorded.delivery_fingerprint = failure.delivery_fingerprint.clone();
        recorded.delivery_policy_fingerprint = failure.delivery_policy_fingerprint.clone();
        recorded
    }

    fn primary_work(
        &self,
        email: &str,
        path: &Path,
        before: &str,
        token: &str,
        account_id: &str,
        cancel: Option<&CancelFlag>,
        deadline_ms: u64,
        round: i64,
    ) -> Result<Json, Failure> {
        let request = HttpRequest {
            method: "GET".to_owned(),
            url: format!("{BASE_URL}{PRIMARY_ENDPOINT}"),
            headers: quota_headers(token, account_id),
            body: Vec::new(),
        };
        let mut first_failure = None;
        let mut last_sent_at = None;
        for attempt in 1..=if self.context.is_some() { 2 } else { 1 } {
            check_delivery(path, before, cancel)?;
            check_deadline(self.clock, deadline_ms)?;
            let start = self.clock.monotonic_ms();
            if !self.manual()
                && self.context.is_some_and(|ctx| ctx.tier == Tier::Pool)
                && !self.state.reserve_low_send(start)
            {
                return Err(first_failure.unwrap_or_else(|| Failure::code_str("deferred")));
            }
            let attempt_deadline = if self.context.is_some() {
                deadline_ms.min(start + if attempt == 1 { 6_000 } else { 7_000 })
            } else {
                deadline_ms
            };
            let mut sent_at = None;
            let response = if self.context.is_some() {
                self.send_with_cancel(
                    &request,
                    "quota",
                    attempt_deadline,
                    cancel,
                    Some(&mut || {
                        sent_at = Some(self.clock.now_unix());
                    }),
                )
            } else {
                let started_at = self.clock.now_unix();
                let response = self.send_request(&request, "quota", attempt_deadline);
                if response.is_ok() {
                    sent_at = Some(started_at);
                }
                response
            };
            last_sent_at = sent_at.or(last_sent_at);
            let response = response
                .and_then(|response| decode_json_response(response, "quota", self.clock.now_unix()))
                .and_then(|raw| {
                    let response_email = raw.str_at("email").filter(|v| !v.trim().is_empty());
                    let response_id = raw.str_at("account_id").filter(|v| !v.trim().is_empty());
                    if response_id.is_some_and(|v| v != account_id)
                        || response_email.is_some_and(|v| !v.eq_ignore_ascii_case(email))
                    {
                        return Err(Failure::code_str("identity_mismatch").with_phase("quota"));
                    }
                    if response_email.is_none() || response_id.is_none() {
                        return Err(Failure::code_str("schema").with_phase("quota"));
                    }
                    normalize_limits(&raw, email, self.clock.now_unix())?;
                    Ok(raw)
                });
            check_delivery(path, before, cancel)?;
            let mut failure = match response {
                Ok(mut raw) => {
                    if let Some(stamp) = last_sent_at {
                        raw.set("quota_sent_at", stamp.into());
                    }
                    self.diagnose_attempt(email, round, attempt, start, sent_at.is_some(), None);
                    return Ok(raw);
                }
                Err(failure) => failure,
            };
            failure
                .details
                .set("request_sent", last_sent_at.is_some().into());
            if let Some(stamp) = last_sent_at {
                failure.details.set("quota_sent_at", stamp.into());
            }
            self.diagnose_attempt(
                email,
                round,
                attempt,
                start,
                sent_at.is_some(),
                Some(&failure),
            );
            let delay = 700 + nx_providers::refresh_schedule::spread(&round, 601);
            if self.context.is_none()
                || self
                    .context
                    .is_some_and(|ctx| ctx.trigger == "relay_preflight" && ctx.tier == Tier::NextUp)
                || attempt == 2
                || !retryable_primary(&failure)
                || self.clock.monotonic_ms().saturating_add(delay + 1) >= deadline_ms
            {
                return Err(failure);
            }
            let until = self.clock.monotonic_ms().saturating_add(delay);
            while self.clock.monotonic_ms() < until {
                if cancel.is_some_and(CancelFlag::is_cancelled) {
                    return Err(Failure::code_str("cancelled").with_phase("quota"));
                }
                self.clock
                    .wait_ms(until.saturating_sub(self.clock.monotonic_ms()).min(25));
            }
            first_failure = Some(failure);
        }
        unreachable!("primary query uses at most two attempts")
    }

    fn http_get_json(
        &self,
        endpoint: &str,
        token: &str,
        account_id: &str,
        deadline_ms: u64,
    ) -> Result<Json, Failure> {
        let phase = endpoint_phase(endpoint);
        if !matches!(
            endpoint,
            PRIMARY_ENDPOINT | PROFILE_ENDPOINT | RESET_DETAIL_ENDPOINT
        ) {
            return Err(Failure::code_str("schema").with_phase(phase));
        }
        let request = HttpRequest {
            method: "GET".to_owned(),
            url: format!("{BASE_URL}{endpoint}"),
            headers: quota_headers(token, account_id),
            body: Vec::new(),
        };
        let response = self.send_request(&request, phase, deadline_ms)?;
        decode_json_response(response, phase, self.clock.now_unix())
    }

    fn send_request(
        &self,
        request: &HttpRequest,
        phase: &str,
        deadline_ms: u64,
    ) -> Result<HttpResponse, Failure> {
        self.send_with_cancel(request, phase, deadline_ms, None, None)
    }

    fn send_with_cancel(
        &self,
        request: &HttpRequest,
        phase: &str,
        deadline_ms: u64,
        cancel: Option<&CancelFlag>,
        on_send: Option<&mut dyn FnMut()>,
    ) -> Result<HttpResponse, Failure> {
        let now = self.clock.monotonic_ms();
        if now >= deadline_ms {
            return Err(Failure::code_str("timeout").with_phase(phase));
        }
        let remaining_ms = deadline_ms.saturating_sub(now).max(1);
        let started = self.clock.monotonic_ms();
        nx_providers::proxy::take_mode();
        let response = if let Some(on_send) = on_send {
            self.http.send_quota(request, remaining_ms, cancel, on_send)
        } else {
            self.http.send_with_timeout(request, remaining_ms)
        };
        if let Some(mode) = nx_providers::proxy::take_mode() {
            crate::service::diagnostics::append(
                &self.state.store,
                &view! {
                    phase: phase, proxy_mode: mode.label(),
                    result: response.as_ref().map_or(Json::from("connection_failed"), |r| i64::from(r.status).into()),
                    timestamp: self.clock.now_unix(),
                },
            );
        }
        let response = response.map_err(|error| {
            let (code, transport) = match error {
                PortError::Timeout => ("timeout", "timeout"),
                PortError::Unavailable | PortError::Io(_) => ("network", "connection_error"),
                PortError::Transport(crate::ports::TransportError::Certificate) => {
                    ("tls_certificate", "tls_certificate")
                }
                PortError::Transport(error) => ("network", error.code()),
                PortError::Invalid(_) => ("schema", "http_protocol"),
                PortError::Cancelled => ("cancelled", "cancelled"),
            };
            Failure::code_str(code).with_details(view! {
                phase: phase, transport_error: transport,
                timeout_ms: Json::Int(i64::try_from(remaining_ms).unwrap_or(i64::MAX)),
                elapsed_ms: Json::Int(self.clock.monotonic_ms().saturating_sub(started) as i64),
            })
        })?;
        if self.clock.monotonic_ms() >= deadline_ms
            && phase != RENEWAL_PHASE
            && !matches!(response.status, 401 | 429)
        {
            let mut failure = Failure::code_str("timeout").with_phase(phase);
            failure.details.set("transport_error", "timeout".into());
            return Err(failure);
        }
        Ok(response)
    }

    fn diagnose_attempt(
        &self,
        email: &str,
        round: i64,
        attempt: i64,
        start: u64,
        request_sent: bool,
        failure: Option<&Failure>,
    ) {
        let Some(context) = self.context else { return };
        let mut row = view! {
            round: round, attempt: attempt, request_sent: request_sent,
            elapsed_ms: self.clock.monotonic_ms().saturating_sub(start) as i64,
            phase: "quota",
            result: failure.map_or("ok".into(), |failure| failure.code.clone()),
        };
        if let Some(transport) = failure
            .and_then(|f| f.details.str_at("transport_error"))
            .filter(|code| valid_transport_error(code))
        {
            row.set("transport_error", transport.into());
        }
        self.state.diagnose(email, context, row);
    }

    pub fn verify_candidate(
        &self,
        email: &str,
        expected_id: &str,
        raw: &[u8],
        cancel: &CancelFlag,
    ) -> Json {
        self.verify_with_timeout(
            email,
            expected_id,
            raw,
            cancel,
            query_timeout(&self.state.store),
        )
    }

    pub(crate) fn verify_rotation(&self, email: &str, expected_id: &str, raw: &[u8]) -> Json {
        self.verify_with_timeout(
            email,
            expected_id,
            raw,
            &CancelFlag::new(),
            query_timeout(&self.state.store).min(3.0),
        )
    }

    fn verify_with_timeout(
        &self,
        email: &str,
        expected_id: &str,
        raw: &[u8],
        cancel: &CancelFlag,
        timeout_seconds: f64,
    ) -> Json {
        let now_i = self.clock.now_unix();
        let Ok((who, workspace)) = strict_login_identity(raw) else {
            return candidate_failure("identity_mismatch", None);
        };
        if !who.eq_ignore_ascii_case(email) || workspace != expected_id {
            return candidate_failure("identity_mismatch", None);
        }
        let Ok(document) = credential_document(raw) else {
            return candidate_failure("identity_mismatch", None);
        };
        if document.access_token.trim().is_empty() {
            return candidate_failure("reauth_required", None);
        }
        if cancel.is_cancelled() {
            return candidate_failure("cancelled", None);
        }
        let deadline_ms = self
            .clock
            .monotonic_ms()
            .saturating_add((timeout_seconds * 1000.0) as u64);
        let response = match self.http_get_json(
            PRIMARY_ENDPOINT,
            &document.access_token,
            &document.account_id,
            deadline_ms,
        ) {
            Ok(value) => value,
            Err(failure) => {
                let retry_at = failure
                    .details
                    .get("retry_after_at")
                    .and_then(Json::as_number);
                return candidate_failure(failure.code.clone(), retry_at);
            }
        };
        if cancel.is_cancelled() {
            return candidate_failure("cancelled", None);
        }
        let response_account = response.get("account_id").and_then(Json::as_str);
        let response_email = response.get("email").and_then(Json::as_str).unwrap_or("");
        if response_account != Some(document.account_id.as_str())
            || !response_email.eq_ignore_ascii_case(email)
        {
            return candidate_failure("identity_mismatch", None);
        }
        match normalize_limits(&response, email, now_i) {
            Ok(mut result) => {
                result.set("identity_verified", Json::Bool(true));
                result.set("retry_at", Json::Null);
                result
            }
            Err(failure) => candidate_failure(failure.code, None),
        }
    }
}
impl<H: HttpPort + ?Sized, C: Clock + ?Sized> CandidateVerifier for QuotaNet<'_, H, C> {
    fn verify_candidate(
        &self,
        email: &str,
        expected_id: &str,
        raw: &[u8],
        cancel: &CancelFlag,
    ) -> Json {
        QuotaNet::verify_candidate(self, email, expected_id, raw, cancel)
    }

    fn record_login(&self, email: &str, raw: &[u8], checked: &Json) -> Result<(), String> {
        let credential = credential_fingerprint(raw).map_err(|error| error.0)?;
        policy_succeeded(self.state, email, &credential)
            .map_err(|_| "配额状态保存失败".to_owned())?;
        if checked.bool_at("ok") != Some(true) {
            return Ok(());
        }
        let store = &self.state.store;
        let identity = credential_identity_key(raw, email).map_err(|e| e.0)?;
        store
            .update_state(|state| {
                let mut row = checked.clone();
                row.set("identity_key", identity.into());
                crate::vault_store::upsert_quota(state, email, row, Some(self.clock.now_unix()));
                Ok(())
            })
            .map_err(|_| "配额缓存保存失败".to_owned())
    }
}

fn query_timeout(store: &Store) -> f64 {
    settings::read_state(&store.state_path())
        .ok()
        .and_then(|state| {
            state
                .get_path(&["settings", "query_timeout"])
                .and_then(Json::as_i64)
        })
        .filter(|value| (5..=180).contains(value))
        .map_or(DEFAULT_QUERY_TIMEOUT_SECONDS as f64, |value| value as f64)
}

fn quota_headers(token: &str, account_id: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_owned(), format!("Bearer {token}")),
        ("ChatGPT-Account-Id".to_owned(), account_id.to_owned()),
        ("Accept".to_owned(), "application/json".to_owned()),
        (
            "User-Agent".to_owned(),
            format!("ChatGPTnx/{PRODUCT_VERSION}"),
        ),
    ]
}

fn endpoint_phase(endpoint: &str) -> &'static str {
    match endpoint {
        PRIMARY_ENDPOINT => "quota",
        PROFILE_ENDPOINT => "usage",
        RESET_DETAIL_ENDPOINT | RESET_CONSUME_ENDPOINT => "reset_credits",
        _ => "quota",
    }
}

fn check_deadline<C: Clock + ?Sized>(clock: &C, deadline_ms: u64) -> Result<(), Failure> {
    if clock.monotonic_ms() >= deadline_ms {
        Err(Failure::code_str("timeout").with_phase("quota"))
    } else {
        Ok(())
    }
}

fn refresh_token(document: &Json) -> Option<&str> {
    document
        .get_path(&["tokens", "refresh_token"])
        .and_then(Json::as_str)
        .filter(|value| !value.trim().is_empty())
}

fn check_delivery(path: &Path, before: &str, cancel: Option<&CancelFlag>) -> Result<(), Failure> {
    if cancel.is_some_and(CancelFlag::is_cancelled) {
        return Err(Failure::code_str("cancelled").with_phase("quota"));
    }
    match nx_vault::credential::try_fingerprint(path) {
        Ok(actual) if actual == before => Ok(()),
        Err(error) if nx_vault::credential::read_unavailable(&error) => {
            Err(Failure::code_str("credential_unreadable").with_phase("quota"))
        }
        _ => Err(Failure::code_str("identity_mismatch").with_phase("quota")),
    }
}

fn number_json(value: f64) -> Json {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        Json::Int(value as i64)
    } else if value.is_finite() {
        Json::Float(value)
    } else {
        Json::Int(0)
    }
}

fn optional_number(value: Option<f64>) -> Json {
    value.map_or(Json::Null, number_json)
}

fn message_for(code: &Json) -> String {
    match code {
        Json::Str(value) => match value.as_str() {
            "reauth_required" => "登录已失效，请重新登录该账号",
            "network" => "查询连接失败或超时，等待冷却后重试",
            "timeout" => "查询超时，等待冷却后重试",
            "tls_certificate" => "服务器证书校验失败",
            "schema" => "查询结构无法识别",
            "cancelled" => "后台查询已暂停",
            "response_too_large" => "查询响应超过读取上限",
            "missing_snapshot" => "未找到该账号的凭据快照",
            "identity_mismatch" => "本地凭据或查询身份与账号不一致",
            "credential_unreadable" => "本地凭据暂不可读",
            "query_policy_unavailable" => "查询保护状态暂不可读，已暂停查询",
            "reset_uncertain" => "重置结果未确认，请点击重试",
            _ => "查询服务暂时不可用",
        }
        .to_owned(),
        Json::Int(403) => "当前账号无权访问此接口，已暂停查询；可人工恢复".to_owned(),
        Json::Int(429) => "查询过于频繁，等待冷却后重试".to_owned(),
        _ => "查询服务暂时不可用".to_owned(),
    }
}

fn message_for_code_placeholder() -> String {
    "账号信息已变化，请重新打开详情".to_owned()
}

fn decode_json_response(response: HttpResponse, phase: &str, now: i64) -> Result<Json, Failure> {
    if (300..400).contains(&response.status) {
        let mut failure = Failure::new(Json::Int(i64::from(response.status)));
        failure.details = view! {
            phase: phase, http_status: Json::Int(i64::from(response.status)),
            redirect_rejected: true,
        };
        return Err(failure);
    }
    if !(200..300).contains(&response.status) {
        let details = http_diagnostics(&response, now, phase);
        let code = if response.status == 401 {
            Json::from("reauth_required")
        } else if (100..=599).contains(&response.status) {
            Json::Int(i64::from(response.status))
        } else {
            Json::from("unexpected")
        };
        return Err(Failure::new(code).with_details(details));
    }
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(Failure::code_str("response_too_large").with_phase(phase));
    }
    let value = Json::parse_bytes(&response.body)
        .map_err(|_| Failure::code_str("schema").with_phase(phase))?;
    if !matches!(value, Json::Object(_)) {
        return Err(Failure::code_str("schema").with_phase(phase));
    }
    Ok(value)
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn http_diagnostics(response: &HttpResponse, now: i64, phase: &str) -> Json {
    let mut details = view! { phase: phase, http_status: Json::Int(i64::from(response.status)) };
    if let Some(request) = header_value(&response.headers, "x-request-id") {
        if valid_request_id(request) {
            details.set("request_id", Json::from(request));
        }
    }
    if response.body.len() <= 16 * 1024 {
        if let Ok(body) = Json::parse_bytes(&response.body) {
            let detail = body.get("error").unwrap_or(&body);
            if let Some(code) = detail.str_at("code") {
                if SERVER_CODES.contains(&code) {
                    details.set("server_error_code", Json::from(code));
                }
            }
        }
    }
    if let Some(value) = header_value(&response.headers, "retry-after") {
        details.set("has_retry_after", true.into());
        let at = std::time::UNIX_EPOCH + Duration::from_secs(now.max(0) as u64);
        if let Some(end) = nx_providers::parse_retry_after(value, at)
            .and_then(|end| end.duration_since(std::time::UNIX_EPOCH).ok())
        {
            details.set("retry_after_at", number_json(end.as_secs_f64().ceil()));
        }
    }
    details
}

fn candidate_failure(code: impl Into<Json>, retry_at: Option<f64>) -> Json {
    let code = code.into();
    view! {ok: false, identity_verified: false, error_code: code, retry_at: optional_number(retry_at)}
}
#[cfg(windows)]
pub struct WinHttpPort;

#[cfg(windows)]
pub(crate) fn zcode_plan(provider: &str, key: &str) -> Result<HttpResponse, PortError> {
    winhttp_impl::plan(provider, key)
}
#[cfg(windows)]
pub(crate) fn dsh_wallet(token: &str) -> Result<HttpResponse, PortError> {
    winhttp_impl::wallet(token)
}

#[cfg(windows)]
pub(crate) fn release_with_progress(
    request: &HttpRequest,
    limit: usize,
    cancel: &std::sync::atomic::AtomicBool,
    progress: crate::updater::DownloadProgress<'_>,
) -> Result<HttpResponse, PortError> {
    if request.method != "GET"
        || !crate::updater::allow_url(&request.url)
        || !request.body.is_empty()
    {
        return Err(PortError::Io("invalid release request".into()));
    }
    winhttp_impl::send_release(request, limit, cancel, Some(progress))
}

#[cfg(windows)]
impl HttpPort for WinHttpPort {
    #[cfg(windows)]
    fn probe_relay(
        &self,
        origin: &str,
        identity: Option<&crate::relay_client::RelayIdentity>,
    ) -> Result<(), &'static str> {
        crate::relay_winhttp::probe(origin, identity)
    }
    fn send_bounded(
        &self,
        request: &HttpRequest,
        limit: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<HttpResponse, PortError> {
        if request.method != "GET"
            || !crate::updater::allow_url(&request.url)
            || !request.body.is_empty()
        {
            return Err(PortError::Io("invalid release request".into()));
        }
        winhttp_impl::send_release(request, limit, cancel, None)
    }

    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, PortError> {
        winhttp_impl::send(request, winhttp_impl::DEFAULT_TIMEOUT_MS)
    }

    fn send_with_timeout(
        &self,
        request: &HttpRequest,
        timeout_ms: u64,
    ) -> Result<HttpResponse, PortError> {
        winhttp_impl::send(request, timeout_ms)
    }

    fn send_quota(
        &self,
        request: &HttpRequest,
        timeout_ms: u64,
        cancel: Option<&CancelFlag>,
        on_send: &mut dyn FnMut(),
    ) -> Result<HttpResponse, PortError> {
        winhttp_impl::send_quota(request, timeout_ms, cancel, on_send)
    }
}

#[cfg(windows)]
#[doc(hidden)]
pub fn winhttp_probe_request_phase_timeouts(
    timeout_ms: u64,
) -> Result<(usize, Vec<usize>, u32), PortError> {
    winhttp_impl::probe_request_phase_timeouts(timeout_ms)
}

#[cfg(all(test, windows))]
pub(crate) use winhttp_impl::{send_early_anchor_loopback, send_quota_loopback};

#[cfg(windows)]
pub(crate) use winhttp_impl::send_early_anchor;
