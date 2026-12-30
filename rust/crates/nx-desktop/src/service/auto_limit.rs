//! Require opt-in and confirmed exhaustion. Only a proven failed turn may be replayed.
use super::operations::{relay_snapshot_digest, RelaySnapshot};
use super::{Json, QuotaNet, QuotaState, Service, Store};
use crate::{
    account_switch::SWITCH_RESERVE,
    codex_cli_resume::CliProcesses,
    desktop_resume,
    login::CancelFlag,
    ports::{Clock, HttpPort, NativeProcess, SystemClock},
    quota_net::{QueryMode, RefreshContext, Tier, WinHttpPort},
    switch_timing::{utc_ms, SwitchTiming},
};
use nx_vault::{
    credential::{credential_facts, CredentialFacts},
    quota::{
        automatic_targets, relay_candidates, relay_ineligible, relay_rank_summary, AccountQuota,
    },
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};

pub(super) mod db_watch;
use db_watch::{Database, Schedule, Signal, Wake};

const COOLDOWN: Duration = Duration::from_secs(30);
const HOT: Duration = Duration::from_secs(45);
// Leave time for lock acquisition and the final check before stopping the desktop.
const CANDIDATE_RESERVE: Duration = Duration::from_secs(SWITCH_RESERVE as u64 + 6);
const IDLE_WAIT: Duration = Duration::from_secs(18);
const FRESH_ZERO_MAX_AGE: i64 = 90;
const ADMIT_ZERO: i64 = 30;

pub(super) struct Watcher {
    home: std::path::PathBuf,
    pub(super) cli_processes: Arc<CliProcesses>,
    schedule: Schedule,
    signal: Signal,
    stop: Arc<AtomicBool>,
    listeners: Vec<JoinHandle<()>>,
    health: Vec<db_watch::Health>,
    source_job: Option<JoinHandle<(State, Option<CandidateWork>)>>,
    source_warmup: Option<mpsc::Receiver<CandidateWork>>,
    candidate_job: Option<JoinHandle<(Candidates, Option<Plan>)>>,
    queued: Option<CandidateWork>,
    candidates: Candidates,
    plan: Option<Plan>,
    state: State,
    dispatched: HashMap<FailureKey, Instant>,
    cancelled: CancelFlag,
    fresh_zero: Option<FreshZero>,
    last_zero_round: Option<i64>,
    last_admitted_round: Option<i64>,
    last_switch: Option<Instant>,
}
impl Watcher {
    pub(super) fn new(store: &Store) -> Self {
        let mut watcher = Self::with_roots(
            store.codex_home().to_path_buf(),
            crate::orca_read::resolve_orca_root(None).ok(),
        );
        watcher
            .listeners
            .extend(watcher.cli_processes.observe(watcher.stop.clone()));
        watcher
    }

    fn with_roots(home: std::path::PathBuf, orca: Option<std::path::PathBuf>) -> Self {
        let now = Instant::now();
        let signal = Signal::default();
        let stop = Arc::new(AtomicBool::new(false));
        let mut listeners = Vec::new();
        let mut health = Vec::new();
        let mut start = |root, kind| {
            let status = db_watch::Health::default();
            match db_watch::start_with_health(
                root,
                kind,
                signal.clone(),
                stop.clone(),
                status.clone(),
            ) {
                Ok(listener) => listeners.push(listener),
                Err(_) => *status.lock().unwrap() = (false, 1, None),
            }
            health.push(status);
        };
        start(home.clone(), Database::Desktop);
        if let Some(root) = orca {
            start(root, Database::Orca);
        }
        Self {
            home,
            cli_processes: Arc::default(),
            schedule: Schedule {
                due: now,
                scan_due: now,
                retry: None,
            },
            signal,
            stop,
            listeners,
            health,
            source_job: None,
            source_warmup: None,
            candidate_job: None,
            queued: None,
            candidates: Candidates::new(),
            plan: None,
            state: State::default(),
            dispatched: HashMap::new(),
            cancelled: CancelFlag::default(),
            fresh_zero: None,
            last_zero_round: None,
            last_admitted_round: None,
            last_switch: None,
        }
    }
    pub(super) fn busy(&self) -> bool {
        (self.candidate_job.is_some() || self.queued.is_some() || self.plan.is_some())
            && !self.cancelled.is_cancelled()
    }

    fn cooled(&self, now: Instant) -> bool {
        self.last_switch
            .is_none_or(|at| now.saturating_duration_since(at) >= COOLDOWN)
    }

    fn admit_fresh_zero(&mut self, store: &Store, now: i64) {
        if self.cancelled.is_cancelled()
            || self.candidate_job.is_some()
            || self.plan.is_some()
            || !self.cooled(Instant::now())
        {
            return;
        }
        if let Some(proof) = self
            .fresh_zero
            .as_ref()
            .filter(|proof| self.last_admitted_round != Some(proof.round))
        {
            if let Some(work) = zero_candidate_work(store, proof, now) {
                self.last_admitted_round = Some(proof.round);
                self.plan = None;
                self.queued = Some(work);
            }
        }
    }

    pub(super) fn health(&self, now: i64) -> Json {
        let status: Vec<_> = self
            .health
            .iter()
            .filter_map(|status| status.lock().ok())
            .collect();
        let failures = status.iter().map(|status| status.1).sum::<i64>();
        let retry = status.iter().filter_map(|status| status.2).min().map(|at| {
            now + at
                .saturating_duration_since(Instant::now())
                .as_secs_f64()
                .ceil() as i64
        });
        let state = if failures > 0 {
            "degraded"
        } else if status.iter().all(|status| status.0) {
            "healthy"
        } else {
            "starting"
        };
        super::monitor_status(state, failures, retry)
    }

    fn next_source(&mut self, now: Instant) -> Option<Wake> {
        if self.cancelled.is_cancelled() || self.source_job.is_some() {
            return None;
        }
        self.schedule.next(now, &self.signal)
    }

    pub(super) fn shutdown(&mut self) -> bool {
        self.cancel();
        self.stop.store(true, Ordering::Release);
        for thread in &self.listeners {
            thread.thread().unpark();
        }
        let mut clean = true;
        for thread in self.listeners.drain(..) {
            clean &= thread.join().is_ok();
        }
        clean
    }

    pub(super) fn cancel(&mut self) {
        self.cancelled.cancel();
        self.candidates.clear();
        self.source_warmup = None;
        self.queued = None;
        self.plan = None;
        self.fresh_zero = None;
        self.state.near = None;
        self.state.source_trace = None;
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default)]
struct State {
    last_balance_probe: Option<Instant>,
    seen: HashMap<FailureKey, (Instant, SwitchTiming)>,
    near: Option<(String, AccountQuota)>,
    source_trace: Option<SwitchTiming>,
}

#[derive(PartialEq, Eq, Hash, Clone)]
struct FailureKey {
    route: String,
    thread: String,
    turn: String,
    credential: String,
}
impl FailureKey {
    fn new(event: &Json, credential: &str) -> Option<Self> {
        Some(Self {
            route: event.str_at("route")?.into(),
            thread: event.str_at("thread_id")?.into(),
            turn: event.str_at("turn_id")?.into(),
            credential: credential.into(),
        })
    }
}

#[derive(Clone)]
struct Candidate {
    quota: AccountQuota,
    digest: String,
    checked: Instant,
}
impl Candidate {
    fn valid(&self, digest: &str, at: Instant, now: i64) -> bool {
        self.digest == digest
            && at.saturating_duration_since(self.checked) + CANDIDATE_RESERVE < HOT
            && self.quota.paid_target(now as f64)
    }
}

type Candidates = HashMap<String, Candidate>;

#[derive(Debug)]
struct CandidateRejection {
    reason: &'static str,
    quota: Option<Box<AccountQuota>>,
}

impl From<&'static str> for CandidateRejection {
    fn from(reason: &'static str) -> Self {
        Self {
            reason,
            quota: None,
        }
    }
}

struct CandidateTrace {
    quota: Option<AccountQuota>,
    reason: &'static str,
    slot: Option<usize>,
}

impl CandidateTrace {
    fn summary(&self, index: usize, selected: bool) -> Json {
        let mut row = self.quota.as_ref().map_or_else(
            || {
                Json::object([
                    ("plan_type", "unknown".into()),
                    ("remaining_5h", Json::Null),
                    ("remaining_7d", Json::Null),
                    ("health", Json::Null),
                    ("bottleneck_pct", Json::Null),
                ])
            },
            relay_rank_summary,
        );
        row.set("candidate", format!("cand_{}", index + 1).into());
        row.set(
            "reason",
            (if selected { "selected" } else { self.reason }).into(),
        );
        row.set(
            "slot",
            self.slot.map_or(Json::Null, |slot| Json::Int(slot as i64)),
        );
        row
    }
}

#[derive(Clone)]
struct CandidateWork {
    before: CredentialFacts,
    list: Vec<String>,
    excluded: Vec<String>,
    settings: Json,
    trigger: Option<Json>,
    source: Option<AccountQuota>,
    fresh_zero_round: Option<i64>,
    timing: SwitchTiming,
    started: i64,
}

struct Plan {
    balance: bool,
    recheck_at: Option<Instant>,
    wait_until: Option<Instant>,
    from: String,
    to: String,
    before: String,
    target: String,
    until: i64,
    settings: Json,
    trigger: Option<Json>,
    timing: SwitchTiming,
    candidate_expiry: Instant,
    fresh_zero_round: Option<i64>,
}

struct FreshZero {
    round: i64,
    stamp: i64,
    source: AccountQuota,
    credential: String,
    observed: Instant,
    observed_utc_ms: u128,
}

fn fresh_zero(value: &Json, email: &str, now: i64, credential: String) -> Option<FreshZero> {
    let round = value.int_at("quota_round").filter(|round| *round > 0)?;
    let stamp = value.int_at("fetched_at")?;
    if !(0..ADMIT_ZERO).contains(&now.saturating_sub(stamp))
        || value.bool_at("policy_shortcut") == Some(true)
    {
        return None;
    }
    let source = exhausted(value, email, now)?;
    Some(FreshZero {
        round,
        stamp,
        source,
        credential,
        observed: Instant::now(),
        observed_utc_ms: crate::switch_timing::utc_ms(std::time::SystemTime::now()),
    })
}

fn zero_candidate_work(store: &Store, proof: &FreshZero, now: i64) -> Option<CandidateWork> {
    let before = credential_facts(store.auth_path())?;
    let from = before.email.as_ref()?;
    let settings = policy(store)?;
    let list = store.read_accounts().ok()?;
    let excluded = settings
        .get("auto_relay_excluded")?
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    if before.digest != proof.credential
        || *from != proof.source.email
        || !list.contains(from)
        || excluded.contains(from)
        || !proof.source.fresh_windows(now as f64, true)
        || proof.source.relay_exhaustion().is_empty()
        || !(0..ADMIT_ZERO).contains(&now.saturating_sub(proof.stamp))
        || !list
            .iter()
            .any(|target| target != from && !excluded.contains(target))
    {
        return None;
    }
    let timing = SwitchTiming::new(store.data_dir());
    timing.at("quota_zero_observed", proof.observed, proof.observed_utc_ms);
    Some(CandidateWork {
        before,
        list,
        excluded,
        settings,
        trigger: None,
        source: Some(proof.source.clone()),
        fresh_zero_round: Some(proof.round),
        timing,
        started: proof.stamp,
    })
}
fn policy(store: &Store) -> Option<Json> {
    let doc = nx_vault::settings::read_state(&store.state_path()).ok()?;
    let mut settings = nx_vault::settings::settings_from_state(&doc);
    if settings.bool_at("auto_relay") != Some(true) {
        return None;
    }
    settings.set(
        "relay_pick",
        doc.get("relay_pick").cloned().unwrap_or(Json::Null),
    );
    Some(settings)
}
fn exhausted(value: &Json, email: &str, now: i64) -> Option<AccountQuota> {
    source_quota(value, email, now).filter(|q| !q.relay_exhaustion().is_empty())
}
fn source_quota(value: &Json, email: &str, now: i64) -> Option<AccountQuota> {
    let quota = AccountQuota::from_json(value)?;
    (value.bool_at("identity_verified") == Some(true)
        && quota.email == email
        && nx_vault::quota::relay_plan_supported(&quota.plan)
        && quota.fresh_windows(now as f64, true))
    .then_some(quota)
}

pub(super) fn near_limit(quota: &AccountQuota, now: i64) -> bool {
    if !quota.fresh_windows(now as f64, true) || quota.credits_available() {
        return false;
    }
    if quota.relay_plan() == "pro" {
        return [300.0, 10080.0].into_iter().any(|duration| {
            quota
                .quota_window(duration)
                .is_some_and(|window| window.remaining() <= 20.0)
        });
    }
    quota
        .windows
        .iter()
        .any(|window| window.remaining() <= 20.0)
}

fn locate_trigger(
    store: &Store,
    now: i64,
    digest: &str,
    dispatched: &HashMap<FailureKey, Instant>,
    cli_processes: &CliProcesses,
) -> Option<Json> {
    let ledger =
        nx_continuation::store::ContinuationStore::open(store.data_dir(), now as f64).ok()?;
    if ledger.blocked {
        return None;
    }
    let pending = |row: &Json| {
        !ledger.consumed(row)
            && FailureKey::new(row, digest).is_some_and(|key| !dispatched.contains_key(&key))
    };
    let orca = || {
        crate::OrcaRead::system()
            .with_store_dir(store.data_dir())
            .orca_limit_trigger(store.codex_home(), &ledger, now, digest, None)
            .filter(pending)
    };
    let local = || {
        desktop_resume::capture(store, &NativeProcess, now, digest)
            .into_iter()
            .chain(crate::codex_cli_resume::capture(
                store,
                now,
                digest,
                Some(cli_processes),
            ))
            .filter(pending)
            .max_by_key(|row| row.int_at("completed_at"))
    };
    let (local, orca) = std::thread::scope(|scope| {
        let job = scope.spawn(orca);
        (local(), job.join().ok().flatten())
    });
    local
        .into_iter()
        .chain(orca)
        .max_by_key(|row| client_time(row).map(|(_, ms)| ms))
}

fn observe(state: &mut State, store: &Store, event: &Json, digest: &str) -> Option<SwitchTiming> {
    state
        .seen
        .retain(|_, (time, _)| time.elapsed() <= Duration::from_secs(305));
    let key = FailureKey::new(event, digest)?;
    let (_, timing) = state.seen.entry(key).or_insert_with(|| {
        let at = Instant::now();
        let timing = SwitchTiming::new(store.data_dir());
        let wall = utc_ms(SystemTime::now());
        if let Some((stage, rejected)) = client_time(event) {
            timing.external(stage, rejected);
        }
        timing.at("data_visible", at, wall);
        timing.mark("first_observation");
        (at, timing)
    });
    Some(timing.clone())
}

fn client_time(event: &Json) -> Option<(&'static str, u128)> {
    match event.str_at("route")? {
        "desktop" | "cli" => Some((
            "client_rejection_seconds",
            u128::try_from(event.int_at("completed_at")?)
                .ok()?
                .checked_mul(1000)?,
        )),
        "orca" => {
            let stage = if event.bool_at("completion_recorded") == Some(false) {
                "submission_time_fallback_ms"
            } else {
                "client_rejection_ms"
            };
            Some((stage, u128::try_from(event.int_at("completed")?).ok()?))
        }
        _ => None,
    }
}

fn probe_candidate<H: HttpPort>(
    store: &Store,
    net: &QuotaNet<'_, H, SystemClock>,
    email: &str,
    digest: &str,
    cancel: &CancelFlag,
    timing: &SwitchTiming,
    slot: usize,
) -> Result<Candidate, CandidateRejection> {
    let [start, end] = if slot == 0 {
        ["candidate_1_start", "candidate_1_end"]
    } else {
        ["candidate_2_start", "candidate_2_end"]
    };
    timing.mark(start);
    let result = net.query(email, false, QueryMode::Preflight, Some(cancel));
    let checked = Instant::now();
    timing.mark(end);
    let now = SystemClock.now_unix();
    match relay_snapshot_digest(store, email, None) {
        RelaySnapshot::Ready(actual) if actual == digest => {}
        RelaySnapshot::Unreadable => return Err("snapshot_unreadable".into()),
        _ => return Err("credential_changed".into()),
    }
    // A lock may have been released between the transport's delivery check
    // and this read. Matching bytes do not turn a failed probe into proof.
    if matches!(
        result.str_at("error_code"),
        Some("credential_unreadable" | "missing_snapshot")
    ) {
        return Err("snapshot_unreadable".into());
    }
    if result.bool_at("identity_verified") != Some(true) || result.str_at("email") != Some(email) {
        return Err(if result.bool_at("ok") == Some(true) {
            "identity_unverified"
        } else {
            "preflight_failed"
        }
        .into());
    }
    let quota = AccountQuota::from_json(&result).ok_or("quota_unreadable")?;
    if let Some(reason) = relay_ineligible(&quota, None, &[], now as f64, None) {
        return Err(CandidateRejection {
            reason,
            quota: Some(Box::new(quota)),
        });
    }
    Ok(Candidate {
        quota,
        digest: digest.to_owned(),
        checked,
    })
}

fn candidate_batch(
    list: &[(String, String)],
    candidates: &mut Candidates,
    timing: &SwitchTiming,
    allowed: impl Fn(&str, &str) -> Result<(), &'static str>,
    probe: impl Fn(&str, &str, usize) -> Result<Candidate, CandidateRejection> + Sync,
) -> Vec<Result<Candidate, CandidateRejection>> {
    let results = std::thread::scope(|scope| {
        let jobs: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, (email, digest))| {
                if let Err(reason) = allowed(email, digest) {
                    candidates.remove(email);
                    return (Some(Err(reason.into())), None);
                }
                if let Some(hot) = candidates
                    .get(email)
                    .filter(|c| c.valid(digest, Instant::now(), SystemClock.now_unix()))
                {
                    timing.mark(if i == 0 {
                        "candidate_1_hot"
                    } else {
                        "candidate_2_hot"
                    });
                    return (Some(Ok(hot.clone())), None);
                }
                let probe = &probe;
                (None, Some(scope.spawn(move || probe(email, digest, i))))
            })
            .collect();
        jobs.into_iter()
            .map(|(hot, job)| {
                hot.unwrap_or_else(|| {
                    job.and_then(|job| job.join().ok())
                        .unwrap_or_else(|| Err("preflight_failed".into()))
                })
            })
            .collect::<Vec<_>>()
    });
    for ((email, _), result) in list.iter().zip(&results) {
        if let Ok(candidate) = result {
            candidates.insert(email.clone(), candidate.clone());
        }
    }
    results
}

fn prepare_source(
    store: &Store,
    state: &mut State,
    cancel: &CancelFlag,
    wake: Wake,
    dispatched: &HashMap<FailureKey, Instant>,
    warming: &mpsc::Sender<CandidateWork>,
    source_priority: Arc<AtomicUsize>,
    cli_processes: &CliProcesses,
) -> Option<CandidateWork> {
    let now = SystemClock.now_unix();
    let settings = policy(store)?;
    let before = credential_facts(store.auth_path())?;
    let from = before.email.as_ref()?;
    let list = store.read_accounts().ok()?;

    let excluded = settings
        .get("auto_relay_excluded")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    if !list.contains(from) || excluded.contains(from) || cancel.is_cancelled() {
        return None;
    }

    let event = locate_trigger(store, now, &before.digest, dispatched, cli_processes);
    let poll = matches!(wake, Wake::Poll);
    let cached = poll.then(|| cached_accounts(store)).flatten();
    let cached_source = cached.as_ref().and_then(|rows| {
        let key = super::operations::usage::key(store, from)?;
        rows.iter().find(|v| {
            v.str_at("email") == Some(from) && v.str_at("identity_key") == Some(key.as_str())
        })
    });
    let cached_exhausted =
        event.is_none() && cached_source.is_some_and(|row| exhausted(row, from, now).is_some());
    let query_state = QuotaState::new(store.clone());
    let net = QuotaNet::new(&WinHttpPort, &SystemClock, &query_state).scheduled(RefreshContext {
        tier: Tier::Active,
        trigger: "relay_preflight",
        recovering: false,
    });
    let cached_quota = cached_source.and_then(|v| source_quota(v, from, now));
    let warm = cached_quota.as_ref().is_some_and(|q| near_limit(q, now))
        || state
            .near
            .as_ref()
            .is_some_and(|(digest, quota)| digest == &before.digest && near_limit(quota, now));
    // Cached percentages only authorize a preflight, never a switch.
    let proactive = nx_vault::settings::RelayPolicy::enabled(&settings);
    let balance = event.is_none()
        && !cached_exhausted
        && proactive.is_some()
        && state
            .last_balance_probe
            .is_none_or(|at| at.elapsed() >= COOLDOWN)
        && cached_quota.as_ref().is_some_and(|origin| {
            cached.iter().flatten().any(|row| {
                let Some(email) = row.str_at("email") else {
                    return false;
                };
                email != from
                    && list.iter().any(|e| e == email)
                    && !excluded.iter().any(|e| e == email)
                    && source_quota(row, email, now).is_some_and(|q| {
                        proactive.is_some_and(|policy| {
                            nx_vault::quota::balance_target(policy, origin, &q, now as f64, None)
                        })
                    })
            })
        });
    if event.is_none() && !cached_exhausted && !balance && !(warm && poll) {
        return None;
    }

    let timing = if let Some(event) = &event {
        observe(state, store, event, &before.digest)?
    } else {
        state
            .source_trace
            .get_or_insert_with(|| SwitchTiming::new(store.data_dir()))
            .clone()
    };
    let can_preflight = || {
        timing.mark("idle_check_start");
        match desktop_resume::switch_idle_status(
            store.codex_home(),
            now,
            &NativeProcess,
            event.as_ref().unwrap_or(&Json::Null),
        ) {
            Ok(true) => timing.mark("idle_ready"),
            Ok(false)
                if (balance || cached_exhausted)
                    && settings.bool_at("task_continuation") == Some(true) =>
            {
                timing.mark("handoff_check_pending");
            }
            Ok(false) => {
                timing.mark("waiting_for_desktop_idle");
                return false;
            }
            Err(()) => {
                timing.mark("desktop_state_unreadable");
                return false;
            }
        }
        if crate::account_switch::journal_requires_recovery(store).unwrap_or(true) {
            timing.mark("waiting_for_recovery");
            return false;
        }
        true
    };
    let preflight = (event.is_some() || cached_exhausted || balance) && can_preflight();
    if balance {
        state.last_balance_probe = Some(Instant::now());
    }
    let mut work = CandidateWork {
        before: before.clone(),
        list,
        excluded,
        settings,
        trigger: event,
        source: None,
        fresh_zero_round: None,
        timing,
        started: now,
    };
    if preflight || warm && poll {
        // Target validation can start while the source HTTP confirmation is pending.
        let _ = warming.send(work.clone());
    }
    if preflight {
        // Local observation does not preempt an account-pool request.
        let _priority = Priority::enter(source_priority);
        work.timing.mark("source_preflight_start");
        let data = net.query(from, true, QueryMode::Preflight, Some(cancel));
        work.timing.mark("source_preflight_end");
        let read_at = SystemClock.now_unix();
        if credential_facts(store.auth_path()).is_none_or(|facts| facts.digest != before.digest)
            || cancel.is_cancelled()
        {
            return None;
        }
        let quota = source_quota(&data, from, read_at);
        let near = quota.as_ref().is_some_and(|q| near_limit(q, read_at));
        work.source = exhausted(&data, from, read_at).or_else(|| {
            quota
                .clone()
                .filter(|q| balance && q.paid_target(read_at as f64))
        });
        state.near = quota
            .filter(|_| near)
            .map(|quota| (before.digest.clone(), quota));
        if work.source.is_none() {
            work.timing.mark("source_exhaustion_unconfirmed");
        }
    }
    if work.source.is_none() && !warm && state.near.is_none() {
        state.source_trace = None;
    }
    work.source.is_some().then_some(work)
}

fn cached_accounts(store: &Store) -> Option<Vec<Json>> {
    let doc = nx_vault::settings::read_state(&store.state_path()).ok()?;
    Some(
        doc.get_path(&["cache", "accounts"])?
            .as_array()?
            .iter()
            .cloned()
            .map(super::operations::usage::project_quota)
            .collect(),
    )
}

fn prepare_candidates<H: HttpPort + Sync>(
    store: &Store,
    mut work: CandidateWork,
    cache: &mut Candidates,
    cancel: &CancelFlag,
    http: &H,
) -> Option<Plan> {
    let from = work.before.email.as_ref()?;
    let picked = work.settings.str_at("relay_pick").map(str::to_owned);
    let picked = picked.as_deref();
    let now = SystemClock.now_unix();
    let timing = &work.timing;
    let state = QuotaState::new(store.clone());
    let net = QuotaNet::new(http, &SystemClock, &state).scheduled(RefreshContext {
        tier: Tier::NextUp,
        trigger: "relay_preflight",
        recovering: false,
    });
    let allowed = |email: &str, digest: &str| {
        // Check policy and the original proof against one read. A second
        // open could turn a sharing violation into a policy denial.
        let path = store
            .snapshot_path(email)
            .map_err(|_| "credential_changed")?;
        match store.try_read_credential_file_with_fingerprint(&path) {
            Ok((bytes, actual)) if actual == digest => net
                .candidate_policy_for_bytes(email, &bytes)
                .then_some(())
                .ok_or("query_policy_blocked"),
            Err(error) if nx_vault::credential::read_unavailable(&error) => {
                Err("snapshot_unreadable")
            }
            _ => Err("credential_changed"),
        }
    };
    let probe = |email: &str, digest: &str, slot| {
        let lane = if slot == 0 { Tier::NextUp } else { Tier::Pool };
        let probe_net = QuotaNet::new(http, &SystemClock, &state)
            .scheduled(RefreshContext {
                tier: Tier::NextUp,
                trigger: "relay_preflight",
                recovering: false,
            })
            .scheduled_slot(lane.index());
        probe_candidate(store, &probe_net, email, digest, cancel, timing, slot)
    };
    cache.retain(|email, c| work.list.contains(email) && c.valid(&c.digest, Instant::now(), now));
    let known: Vec<_> = cached_accounts(store)
        .unwrap_or_default()
        .iter()
        .filter(|row| row.bool_at("identity_verified") == Some(true))
        .filter_map(|row| {
            let quota = AccountQuota::from_json(row)?;
            let key = super::operations::usage::key(store, &quota.email)?;
            (work.list.contains(&quota.email) && row.str_at("identity_key") == Some(&key))
                .then_some(quota)
        })
        .collect();
    let proactive = nx_vault::settings::RelayPolicy::enabled(&work.settings).filter(|_| {
        work.fresh_zero_round.is_none()
            && work.trigger.is_none()
            && work.source.as_ref().is_some_and(|q| {
                q.relay_plan() == "pro"
                    && q.paid_target(now as f64)
                    && q.relay_exhaustion().is_empty()
            })
    });
    let mut ordered = relay_candidates(&known, Some(from), &work.excluded, now as f64, None);
    if proactive.is_some_and(|p| p.prefer_plus_over_pro) {
        ordered.sort_by_key(|&i| known[i].relay_plan() != "plus");
    }
    let preferred = picked.or_else(|| ordered.first().map(|&index| known[index].email.as_str()));
    let mut trace: HashMap<_, _> = work
        .list
        .iter()
        .map(|email| {
            let quota = known.iter().find(|q| q.email == *email).cloned();
            let reason = if email == from {
                "current_account"
            } else if work.excluded.contains(email) {
                "excluded"
            } else {
                "preflight_not_reached"
            };
            (
                email.clone(),
                CandidateTrace {
                    quota,
                    reason,
                    slot: None,
                },
            )
        })
        .collect();
    let mut ordered_roster = work.list.clone();
    ordered_roster.sort_by_key(|email| {
        (
            Some(email.as_str()) != preferred,
            ordered
                .iter()
                .position(|&index| &known[index].email == email)
                .unwrap_or(usize::MAX),
        )
    });
    let mut candidates = Vec::new();
    for email in ordered_roster {
        if email == *from || work.excluded.contains(&email) {
            continue;
        }
        match relay_snapshot_digest(store, &email, work.before.account_key.as_deref()) {
            RelaySnapshot::Ready(digest) => candidates.push((email, digest)),
            RelaySnapshot::Invalid => trace.get_mut(&email)?.reason = "credential_unavailable",
            RelaySnapshot::Unreadable => trace.get_mut(&email)?.reason = "snapshot_unreadable",
        }
    }
    let mut candidates = candidates.into_iter();
    let Some(source) = work.source else {
        candidate_batch(
            &candidates
                .take(if preferred.is_some() { 1 } else { 2 })
                .collect::<Vec<_>>(),
            cache,
            timing,
            allowed,
            probe,
        );
        return None;
    };
    let balance = proactive.is_some();
    let exhaustion = if balance {
        source.windows.clone()
    } else {
        source.relay_exhaustion()
    };

    let mut until = exhaustion
        .into_iter()
        .map(|w| w.resets_at as i64)
        .min()?
        .min(work.started.saturating_add(FRESH_ZERO_MAX_AGE));
    let mut quotas = vec![source];
    let choose = |rows: &[AccountQuota]| {
        automatic_targets(
            rows,
            Some(from),
            &work.excluded,
            picked,
            proactive,
            SystemClock.now_unix() as f64,
            None,
        )
        .into_iter()
        .next()
    };
    while let Some(first) = candidates.next() {
        let now = SystemClock.now_unix();
        if cancel.is_cancelled() {
            return None;
        }
        if now.saturating_add(SWITCH_RESERVE) > until {
            break;
        }
        if let Some(best) = choose(&quotas).and_then(|email| cache.get(&email)) {
            if now + CANDIDATE_RESERVE.as_secs() as i64 >= until
                || best.checked.elapsed() + CANDIDATE_RESERVE >= HOT
            {
                break;
            }
        }
        let single = Some(first.0.as_str()) == preferred || cache.contains_key(&first.0);
        let mut batch = vec![first];
        if !single {
            batch.extend(candidates.next());
        }
        for (index, result) in candidate_batch(&batch, cache, timing, allowed, probe)
            .into_iter()
            .enumerate()
        {
            let row = trace.get_mut(&batch[index].0)?;
            row.slot = Some(index + 1);
            match result {
                Ok(candidate) => {
                    row.reason = "ranked_lower";
                    row.quota = Some(candidate.quota.clone());
                    quotas.push(candidate.quota);
                }
                Err(rejected) => {
                    row.reason = rejected.reason;
                    if let Some(quota) = rejected.quota {
                        row.quota = Some(*quota);
                    }
                }
            }
        }
        if choose(&quotas).is_some_and(|email| {
            picked == Some(email.as_str())
                || (!balance
                    && (preferred == Some(email.as_str()) || work.fresh_zero_round.is_some()))
        }) {
            break;
        }
    }
    let now = SystemClock.now_unix();
    quotas.retain(|q| {
        if q.email == *from {
            return true;
        }
        let checked = cache
            .get(&q.email)
            .ok_or("proof_expired_or_changed")
            .and_then(|c| {
                allowed(&q.email, &c.digest)?;
                c.valid(&c.digest, Instant::now(), now)
                    .then_some(())
                    .ok_or("proof_expired_or_changed")
            });
        if let (Err(reason), Some(row)) = (checked, trace.get_mut(&q.email)) {
            row.reason = reason;
        }
        checked.is_ok()
    });
    let invalid_pick = picked.and_then(|pick| {
        if quotas
            .iter()
            .any(|quota| quota.email == pick && pick != from)
        {
            None
        } else {
            Some(trace.get(pick).map_or("account_removed", |row| row.reason))
        }
    });
    if let Some((pick, reason)) = picked.zip(invalid_pick) {
        if !super::operations::pending_relay_proof(reason)
            && (super::operations::clear_invalid_relay_pick(store, pick, reason)
                || policy(store).is_some_and(|settings| settings.str_at("relay_pick").is_none()))
        {
            work.settings.set("relay_pick", Json::Null);
        }
    }
    let to = choose(&quotas)?;
    let candidate = cache.get(&to)?;
    until = until.min(
        candidate
            .quota
            .windows
            .iter()
            .map(|w| w.resets_at as i64)
            .min()?,
    );
    if now >= until {
        return None;
    }
    let rows = work
        .list
        .iter()
        .enumerate()
        .map(|(index, email)| trace[email].summary(index, email == &to))
        .collect();
    timing.automatic_source(balance, &quotas[0]);
    timing.candidate_selected(rows, picked == Some(to.as_str()));
    Some(Plan {
        balance,
        recheck_at: None,
        wait_until: None,
        from: from.clone(),
        to,
        before: work.before.digest,
        target: candidate.digest.clone(),
        until,
        settings: work.settings,
        trigger: work.trigger,
        timing: work.timing,
        candidate_expiry: candidate.checked + HOT,
        fresh_zero_round: work.fresh_zero_round,
    })
}

struct Priority(Arc<AtomicUsize>);

impl Priority {
    fn enter(active: Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self(active)
    }
}

impl Drop for Priority {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Service {
    pub(super) fn observe_fresh_quota(&mut self, store: &Store, email: &str, value: &Json) {
        if self.settings.bool_at("auto_relay") != Some(true)
            || store.current_account().as_deref() != Some(email)
        {
            return;
        }
        let Some(round) = value.int_at("quota_round") else {
            return;
        };
        let Some(credential) = credential_facts(store.auth_path()) else {
            return;
        };
        let proof = fresh_zero(value, email, self.ports.clock.now_unix(), credential.digest);
        if proof.is_none() && self.auto_limit.is_none() {
            return;
        }
        let watcher = self.auto_limit.get_or_insert_with(|| Watcher::new(store));
        if watcher.last_zero_round.is_some_and(|seen| seen >= round) {
            return;
        }
        watcher.last_zero_round = Some(round);
        watcher.fresh_zero = proof;
    }

    pub(super) fn note_relay_switch(&mut self) {
        if let Some(watcher) = &mut self.auto_limit {
            watcher.last_switch = Some(Instant::now());
        }
    }

    pub(super) fn poll_limit(&mut self) -> bool {
        self.poll_limit_with_idle_check(desktop_resume::switch_idle)
    }

    fn poll_limit_with_idle_check(
        &mut self,
        switch_idle: fn(&std::path::Path, i64, &dyn crate::ports::ProcessPort, &Json) -> bool,
    ) -> bool {
        let active_operations = self.active_operations();
        let busy = active_operations != 0;
        let full_refresh_only = active_operations == 1 && self.full_refresh_running();
        let recovering = self.quota_recovering();
        if self.settings.bool_at("auto_relay") != Some(true)
            || self.recovery_needed
            || self.desktop_login.is_some()
            || self.login_flow.borrow().is_some()
            || self.switching()
            || self.quitting
            || (busy && !full_refresh_only)
            || (recovering
                && !(full_refresh_only
                    && self
                        .auto_limit
                        .as_ref()
                        .is_some_and(|watcher| watcher.fresh_zero.is_some())))
        {
            return false;
        }
        let Some(store) = self.store.clone() else {
            return false;
        };
        if self
            .auto_limit
            .as_ref()
            .is_none_or(|watcher| watcher.home != store.codex_home())
        {
            self.auto_limit = Some(Watcher::new(&store));
        }
        let w = self.auto_limit.as_mut().expect("watcher initialized");
        // Source and candidate probes have separate workers. Finishing or
        // waiting on a candidate batch cannot hold the next source admission.
        if let Some(work) = w.source_warmup.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if w.queued.is_none() {
                w.queued = Some(work);
            }
        }
        if w.source_job.as_ref().is_some_and(|j| j.is_finished()) {
            w.source_warmup = None;
            if let Ok((state, work)) = w.source_job.take().unwrap().join() {
                if !w.cancelled.is_cancelled() {
                    w.state = state;
                    if let Some(work) = work {
                        if w.queued.as_ref().is_none_or(|queued| {
                            queued.fresh_zero_round.is_none() && work.source.is_some()
                        }) {
                            w.queued = Some(work);
                        }
                    }
                }
            }
        }
        if w.candidate_job.as_ref().is_some_and(|j| j.is_finished()) {
            if let Ok((cache, plan)) = w.candidate_job.take().unwrap().join() {
                if !w.cancelled.is_cancelled() {
                    w.candidates = cache;
                    if plan.is_some() && w.plan.is_none() {
                        w.plan = plan;
                    }
                }
            }
        }
        w.admit_fresh_zero(&store, SystemClock.now_unix());
        if !busy
            || w.plan
                .as_ref()
                .is_some_and(|plan| plan.fresh_zero_round.is_some())
        {
            if w.plan
                .as_ref()
                .and_then(|plan| plan.recheck_at)
                .is_some_and(|at| Instant::now() < at)
            {
                return true;
            }
            if let Some(mut p) = w.plan.take() {
                let now = SystemClock.now_unix();
                let failure_key = p
                    .trigger
                    .as_ref()
                    .and_then(|event| FailureKey::new(event, &p.before));
                let fresh = p.fresh_zero_round.is_none_or(|round| {
                    w.fresh_zero.as_ref().is_some_and(|proof| {
                        proof.round >= round
                            && proof.credential == p.before
                            && proof.source.email == p.from
                            && (0..FRESH_ZERO_MAX_AGE).contains(&now.saturating_sub(proof.stamp))
                            && proof.source.fresh_windows(now as f64, true)
                    })
                });
                let cooled = w.cooled(Instant::now());
                let no_desktop = p.fresh_zero_round.is_some()
                    && self
                        .ports
                        .process
                        .desktop_processes()
                        .is_ok_and(|list| list.is_empty());
                let idle = no_desktop
                    || switch_idle(
                        store.codex_home(),
                        now,
                        &*self.ports.process,
                        p.trigger.as_ref().unwrap_or(&Json::Null),
                    );
                let mut zero_turns = vec![];
                if !idle
                    && fresh
                    && cooled
                    && now < p.until
                    && p.trigger.is_none()
                    && p.settings.bool_at("task_continuation") == Some(true)
                    && Instant::now() < p.candidate_expiry
                {
                    let rows = desktop_resume::capture_for_switch(
                        true,
                        &store,
                        &*self.ports.process,
                        now,
                        &p.before,
                    );
                    if desktop_resume::resumable_zero(&store, now, &rows, &p.settings) {
                        zero_turns = rows;
                    }
                }
                if now.saturating_add(SWITCH_RESERVE) <= p.until
                    && fresh
                    && cooled
                    && p.candidate_expiry.saturating_duration_since(Instant::now())
                        >= CANDIDATE_RESERVE
                    && failure_key
                        .as_ref()
                        .is_none_or(|key| !w.dispatched.contains_key(key))
                    && policy(&store).as_ref() == Some(&p.settings)
                    && store
                        .read_accounts()
                        .is_ok_and(|a| a.contains(&p.to) && a.contains(&p.from))
                    && (idle || !zero_turns.is_empty())
                    && store.snapshot_path(&p.to).is_ok_and(|path| {
                        let qs = QuotaState::new(store.clone());
                        QuotaNet::new(&WinHttpPort, &SystemClock, &qs)
                            .candidate_policy_allows(&p.to, &path)
                    })
                {
                    let make_request = if p.trigger.is_some() {
                        crate::account_switch::SwitchRequest::auto_limit
                    } else {
                        crate::account_switch::SwitchRequest::auto
                    };
                    let label = if p.trigger.is_some() {
                        "auto-limit"
                    } else {
                        "auto"
                    };
                    let mut request = make_request(&p.from, &p.to, &p.before, &p.target, p.until);
                    request.balance = p.balance;
                    request.zero_turns = zero_turns;
                    request.events = p.trigger.map(|event| vec![event]);
                    request.timing = Some(p.timing);
                    request.preflight_expiry = Some(p.candidate_expiry);
                    if full_refresh_only {
                        self.pause_full_refresh_for_switch();
                    }
                    let result = self.execute_switch_operation(request, label);
                    if result.bool_at("committed") == Some(true) {
                        if let Some(key) = failure_key {
                            if let Some(w) = &mut self.auto_limit {
                                w.dispatched.insert(key, Instant::now());
                            }
                        }
                    }
                    return true;
                }
                p.timing.mark("plan_recheck_deferred");
                // The desktop bridge can briefly disagree with history as
                // a turn fails. Recheck this same proof, never issue a new
                // switch or spend another full quota polling interval.
                if !idle
                    && fresh
                    && now.saturating_add(SWITCH_RESERVE) <= p.until
                    && Instant::now()
                        < *p.wait_until
                            .get_or_insert_with(|| Instant::now() + IDLE_WAIT)
                    && Instant::now() < p.candidate_expiry
                {
                    p.recheck_at = Some(Instant::now() + Duration::from_millis(500));
                    w.plan = Some(p);
                    return true;
                }
            }
        }
        if w.source_job.is_none() && w.candidate_job.is_none() && w.cancelled.is_cancelled() {
            w.cancelled = CancelFlag::default();
        }
        if let Some(wake) = (!recovering)
            .then(|| w.next_source(Instant::now()))
            .flatten()
        {
            let cancel = w.cancelled.clone();
            let mut state = std::mem::take(&mut w.state);
            let store = store.clone();
            w.dispatched
                .retain(|_, at| at.elapsed() < Duration::from_secs(360));
            let dispatched = w.dispatched.clone();
            let (warm, rx) = mpsc::channel();
            w.source_warmup = Some(rx);
            let priority = self.extra.jobs.source_priority.clone();
            let cli_processes = w.cli_processes.clone();
            w.source_job = std::thread::Builder::new()
                .name("nx-limit-source".into())
                .spawn(move || {
                    let work = prepare_source(
                        &store,
                        &mut state,
                        &cancel,
                        wake,
                        &dispatched,
                        &warm,
                        priority,
                        &cli_processes,
                    );
                    (state, work)
                })
                .ok();
        }
        if !w.cancelled.is_cancelled() && w.candidate_job.is_none() && w.plan.is_none() {
            if let Some(work) = w.queued.take() {
                let cancel = w.cancelled.clone();
                let mut cache = std::mem::take(&mut w.candidates);
                w.candidate_job = std::thread::Builder::new()
                    .name("nx-limit-candidates".into())
                    .spawn(move || {
                        let plan =
                            prepare_candidates(&store, work, &mut cache, &cancel, &WinHttpPort);
                        (cache, plan)
                    })
                    .ok();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{FakeProcess, HttpRequest, HttpResponse, PortError, Ports};
    use std::sync::Mutex;

    struct CandidateReply(Mutex<Option<HttpResponse>>);

    impl HttpPort for CandidateReply {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, PortError> {
            assert_eq!(request.method, "GET");
            Ok(self.0.lock().unwrap().take().expect("one candidate probe"))
        }
    }

    impl Service {
        pub(in crate::service) fn isolate_test_relay_watcher(&mut self) {
            let home = self.store.as_ref().unwrap().codex_home().to_owned();
            self.auto_limit = Some(Watcher::with_roots(home, None));
        }

        pub(in crate::service) fn prepare_test_relay_from_hot_candidate(&mut self, email: &str) {
            let store = self.store.as_ref().unwrap();
            let watcher = self.auto_limit.as_mut().unwrap();
            let now = self.ports.clock.now_unix();
            watcher.admit_fresh_zero(store, now);
            let work = watcher.queued.take().expect("active account's zero proof");
            let quota = AccountQuota::from_json(&self.quota_results[email]).unwrap();
            let digest = credential_facts(&store.snapshot_path(email).unwrap())
                .unwrap()
                .digest;
            watcher.candidates.insert(
                email.into(),
                Candidate {
                    quota,
                    digest,
                    checked: Instant::now(),
                },
            );
            watcher.plan = prepare_candidates(
                store,
                work,
                &mut watcher.candidates,
                &watcher.cancelled,
                &CandidateReply(Mutex::new(None)),
            );
            assert_eq!(
                watcher.plan.as_ref().map(|plan| plan.to.as_str()),
                Some(email)
            );
        }
    }

    #[test]
    fn panel_snapshot_projects_monitor_recovery_and_recent_external_ownership() {
        let root =
            std::env::temp_dir().join(format!("nx-monitor-state-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let clock = crate::ports::FakeClock::new(1000);
        let ports = Ports {
            clock: Box::new(clock.clone()),
            ..Ports::headless()
        };
        let mut service = Service::with_ports(ports).with_store(store.clone());
        service.settings.set("auto_relay", true.into());
        let mut watcher = Watcher::with_roots(store.codex_home().to_owned(), None);
        let health = Arc::new(Mutex::new((
            false,
            2,
            Some(Instant::now() + Duration::from_secs(10)),
        )));
        watcher.health = vec![health.clone()];
        service.auto_limit = Some(watcher);
        let mut ledger =
            nx_continuation::store::ContinuationStore::open(store.data_dir(), 1000.0).unwrap();
        ledger
            .transaction(1000.0, |ledger| {
                ledger.data.set(
                    "work",
                    Json::object([(
                        "fixture",
                        Json::object([
                            ("thread_id", "fixture".into()),
                            ("turn_id", "turn".into()),
                            ("state", "skipped".into()),
                            ("reason", "owned_by_orca_native".into()),
                            ("updated_at", 999.into()),
                        ]),
                    )]),
                );
                Ok(())
            })
            .unwrap();
        let data = service.get_data(false);
        let status = data.get("monitor_health").unwrap();
        assert_eq!(status.str_at("state"), Some("degraded"));
        assert_eq!(status.int_at("failures"), Some(2));
        assert!(status.int_at("retry_at").is_some_and(|time| time > 1000));
        assert_eq!(
            data.get("terminal_relay").unwrap().str_at("notice"),
            Some("Orca 正在管理此派工，nx 已避让")
        );
        *health.lock().unwrap() = (true, 0, None);
        clock.set(1300);
        let data = service.get_data(false);
        assert_eq!(
            data.get("monitor_health").unwrap().str_at("state"),
            Some("healthy")
        );
        assert!(data
            .get("terminal_relay")
            .unwrap()
            .str_at("notice")
            .is_none());
        drop(service);
        let _ = std::fs::remove_dir_all(root);
    }

    fn auth(email: &str) -> String {
        let claims = nx_vault::base64::encode_url_nopad(
                format!(r#"{{"sub":"{email}","email":"{email}","https://api.openai.com/auth":{{"chatgpt_account_id":"{email}"}}}}"#).as_bytes(),
            );
        format!(
            r#"{{"tokens":{{"account_id":"{email}","access_token":"fixture","id_token":"e30.{claims}.fixture"}}}}"#
        )
    }

    fn quota_reply(email: &str, reset: i64) -> CandidateReply {
        quota_reply_for_plan(email, reset, "plus", 20, 40)
    }

    fn quota_reply_for_plan(
        email: &str,
        reset: i64,
        plan: &str,
        five: u8,
        week: u8,
    ) -> CandidateReply {
        CandidateReply(Mutex::new(Some(HttpResponse {
            status: 200,
            headers: vec![],
            body: format!(
                r#"{{"email":"{email}","account_id":"{email}","plan_type":"{plan}",
                "rate_limit":{{"allowed":true,"primary_window":{{"used_percent":{five},"limit_window_seconds":18000,"reset_at":{reset}}},
                "secondary_window":{{"used_percent":{week},"limit_window_seconds":604800,"reset_at":{reset}}}}}}}"#
            ).into_bytes(),
        })))
    }

    #[test]
    fn preflight_preserves_pick_when_snapshot_is_locked_during_delivery() {
        check_pending_pick(None);
    }

    #[test]
    fn r6_unavailable_preflight_keeps_pick_without_a_candidate() {
        check_pending_pick(Some(false));
    }

    #[test]
    fn unified_timeout_preserves_manual_pick() {
        check_pending_pick(Some(true));
    }

    fn check_pending_pick(timeout: Option<bool>) {
        use std::os::windows::fs::OpenOptionsExt;
        struct OnReply<F>(CandidateReply, F);
        impl<F: Fn()> HttpPort for OnReply<F> {
            fn send(&self, request: &HttpRequest) -> Result<HttpResponse, PortError> {
                let response = self.0.send(request)?;
                (self.1)();
                Ok(response)
            }
        }

        let root = std::env::temp_dir().join(format!("nx-lock-probe-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let active = "active@example.invalid";
        let pick = "next@example.invalid";
        store.write_live_raw(auth(active).as_bytes()).unwrap();
        store
            .write_snapshot(active, auth(active).as_bytes())
            .unwrap();
        store.write_snapshot(pick, auth(pick).as_bytes()).unwrap();
        nx_vault::accounts::write_accounts(store.order_path(), &[active.into(), pick.into()])
            .unwrap();
        store
            .update_state(|state| {
                state.set("settings", Json::object([("auto_relay", true.into())]));
                state.set("relay_pick", pick.into());
                Ok(())
            })
            .unwrap();
        let now = SystemClock.now_unix();
        let reset = now + 1800;
        let value = Json::parse(&format!(
            r#"{{"email":"{active}","ok":true,"identity_verified":true,"plan":"plus","quota_round":7,
            "fetched_at":{now},"windows":[{{"duration_mins":300,"used":100,"resets_at":{reset}}}]}}"#
        )).unwrap();
        let proof = fresh_zero(
            &value,
            active,
            now,
            credential_facts(store.auth_path()).unwrap().digest,
        )
        .unwrap();
        let work = || zero_candidate_work(&store, &proof, now).unwrap();
        let path = store.snapshot_path(pick).unwrap();
        let before = std::fs::read(&path).unwrap();
        let lock = Mutex::new(None);
        let http = OnReply(quota_reply(pick, reset), || {
            *lock.lock().unwrap() = Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&path)
                    .unwrap(),
            );
        });
        let cancel = CancelFlag::default();
        let mut cache = Candidates::new();
        if let Some(timeout) = timeout {
            struct Unavailable(bool);
            impl HttpPort for Unavailable {
                fn send(&self, _: &HttpRequest) -> Result<HttpResponse, PortError> {
                    if self.0 {
                        return Err(PortError::Timeout);
                    }
                    Ok(HttpResponse {
                        status: 503,
                        headers: vec![],
                        body: vec![],
                    })
                }
            }
            assert!(
                prepare_candidates(&store, work(), &mut cache, &cancel, &Unavailable(timeout))
                    .is_none()
            );
            assert!(cache.is_empty());
            assert_eq!(policy(&store).unwrap().str_at("relay_pick"), Some(pick));
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        assert!(prepare_candidates(&store, work(), &mut cache, &cancel, &http).is_none());
        assert!(cache.is_empty());
        assert_eq!(std::fs::read(&path).unwrap_err().raw_os_error(), Some(32));
        drop(lock.lock().unwrap().take());
        assert!(std::fs::read(&path).unwrap() == before);
        assert!(matches!(
            relay_snapshot_digest(&store, pick, None),
            RelaySnapshot::Ready(_)
        ));
        let state = nx_vault::settings::read_state(&store.state_path()).unwrap();
        assert!(!super::super::operations::clear_invalid_relay_pick(
            &store,
            pick,
            "preflight_failed"
        ));
        assert_eq!(policy(&store).unwrap().str_at("relay_pick"), Some(pick));
        assert_eq!(state.str_at("relay_pick_clear_reason"), None);
        assert_eq!(state.str_at("relay_pick"), Some(pick));

        let retry = prepare_candidates(
            &store,
            work(),
            &mut cache,
            &cancel,
            &quota_reply(pick, reset),
        );
        assert_eq!(retry.map(|plan| plan.to).as_deref(), Some(pick));
        cache.clear();
        let replace = OnReply(quota_reply(pick, reset), || {
            store
                .write_snapshot(pick, auth(pick).replace("fixture", "rotated").as_bytes())
                .unwrap();
        });
        assert!(prepare_candidates(&store, work(), &mut cache, &cancel, &replace).is_none());
        let state = nx_vault::settings::read_state(&store.state_path()).unwrap();
        assert_eq!(
            state.str_at("relay_pick_clear_reason"),
            Some("credential_changed")
        );
        assert_eq!(state.get("relay_pick"), Some(&Json::Null));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn verified_zero_windows_commit_through_the_automatic_switch_transaction() {
        let active = "active@example.invalid";
        let standby = "standby@example.invalid";
        let missing = "missing@example.invalid";
        for (duration, pick, reason) in [
            (300, active, Some("current_account")),
            (10080, missing, Some("credential_unavailable")),
            (300, missing, None),
        ] {
            let root =
                std::env::temp_dir().join(format!("nx-zero-switch-{}", nx_vault::random_hex(8)));
            let store = Store::new(root.join("store"), root.join("codex")).unwrap();
            store.ensure_layout().unwrap();
            store.write_live_raw(auth(active).as_bytes()).unwrap();
            store
                .write_snapshot(active, auth(active).as_bytes())
                .unwrap();
            store
                .write_snapshot(standby, auth(standby).as_bytes())
                .unwrap();
            nx_vault::accounts::write_accounts(
                store.order_path(),
                &[active.into(), standby.into(), missing.into()],
            )
            .unwrap();
            store
                .update_state(|state| {
                    state.set(
                        "settings",
                        Json::object([
                            ("auto_relay", true.into()),
                            ("task_continuation", false.into()),
                        ]),
                    );
                    state.set("relay_pick", pick.into());
                    Ok(())
                })
                .unwrap();
            let now = SystemClock.now_unix();
            let reset = now + 1800;
            let value = Json::parse(&format!(
                r#"{{"email":"{active}","ok":true,"identity_verified":true,"plan":"plus","quota_round":7,
                "allowed":false,"fetched_at":{now},"windows":[{{"duration_mins":{duration},"used":100,"resets_at":{reset}}}]}}"#
            ))
            .unwrap();
            let http = quota_reply(standby, reset);
            let ports = Ports {
                clock: Box::new(SystemClock),
                process: Box::new(FakeProcess::new(false)),
                ..Ports::headless()
            };
            let mut service = Service::with_ports(ports).with_store(store.clone());
            service.auto_limit = Some(Watcher::with_roots(store.codex_home().to_owned(), None));
            service.record_quota(&store, active, value);
            let watcher = service.auto_limit.as_mut().unwrap();
            watcher.admit_fresh_zero(&store, now);
            let work = watcher.queued.take().expect("fresh zero admission");
            let lock = reason.is_none().then(|| {
                use std::os::windows::fs::OpenOptionsExt;
                store.write_snapshot(pick, auth(pick).as_bytes()).unwrap();
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(store.snapshot_path(pick).unwrap())
                    .unwrap()
            });
            watcher.plan = prepare_candidates(
                &store,
                work,
                &mut watcher.candidates,
                &watcher.cancelled,
                &http,
            );
            assert_eq!(
                watcher.plan.as_ref().map(|plan| plan.to.as_str()),
                Some(standby)
            );
            let state = nx_vault::settings::read_state(&store.state_path()).unwrap();
            if lock.is_some() {
                assert_eq!(state.str_at("relay_pick"), Some(pick));
            } else {
                assert_eq!(state.get("relay_pick"), Some(&Json::Null));
            }
            assert_eq!(state.str_at("relay_pick_clear_reason"), reason);
            drop(lock);
            assert!(service.poll_limit());
            assert_eq!(store.current_account().as_deref(), Some(standby));
            assert!(http.0.lock().unwrap().is_none());
            assert!(!service.auto_limit.as_ref().unwrap().cooled(Instant::now()));
            drop(service);
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn r7_automatic_source_requires_a_relay_plan() {
        for duration in [300, 10080] {
            for plan in [
                "team", "free", "business", "unknown", "plus", "pro", "pro_lite",
            ] {
                let eligible = matches!(plan, "plus" | "pro" | "pro_lite");
                let value=Json::parse(&format!(r#"{{"email":"active","ok":true,"identity_verified":true,"allowed":false,
                    "plan":"{plan}","quota_round":7,"fetched_at":1000,"windows":[{{"duration_mins":{duration},"used":100,"resets_at":3000}}]}}"#)).unwrap();
                assert_eq!(
                    fresh_zero(&value, "active", 1001, "fixture".into()).is_some(),
                    eligible,
                    "delivery {plan}/{duration}"
                );
                assert_eq!(
                    source_quota(&value, "active", 1001).is_some(),
                    eligible,
                    "preflight {plan}/{duration}"
                );
                assert_eq!(
                    exhausted(&value, "active", 1001).is_some(),
                    eligible,
                    "exhaustion {plan}/{duration}"
                );
            }
        }
    }

    #[test]
    fn delivered_zero_quota_can_only_admit_a_fresh_verified_five_hour_or_weekly_result() {
        for (duration, used, expected) in [
            (300, 100, true),
            (10080, 100, true),
            (60, 100, false),
            (300, 99, false),
        ] {
            let mut value = Json::parse(&format!(r#"{{"email":"active","ok":true,"identity_verified":true,"allowed":false,
                "plan":"plus","quota_round":7,"fetched_at":1000,"windows":[{{"duration_mins":{duration},"used":{used},"resets_at":3000}}]}}"#)).unwrap();
            let proof = |value: &Json, name, now| fresh_zero(value, name, now, "credential".into());
            assert_eq!(proof(&value, "active", 1001).is_some(), expected);
            assert!(proof(&value, "active", 1030).is_none());
            assert!(proof(&value, "other", 1001).is_none());
            value.set("policy_shortcut", true.into());
            assert!(proof(&value, "active", 1001).is_none());
            value.set("policy_shortcut", false.into());
            value.set("ok", false.into());
            assert!(proof(&value, "active", 1001).is_none());
        }
    }

    #[test]
    fn allowed_or_credits_never_admits_fresh_zero() {
        let root = std::env::temp_dir().join(format!("nx-zero-gates-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let active = "active@example.invalid";
        let next = "next@example.invalid";
        store.write_live_raw(auth(active).as_bytes()).unwrap();
        store
            .write_snapshot(active, auth(active).as_bytes())
            .unwrap();
        store.write_snapshot(next, auth(next).as_bytes()).unwrap();
        nx_vault::accounts::write_accounts(store.order_path(), &[active.into(), next.into()])
            .unwrap();
        store
            .update_state(|state| {
                state.set("settings", Json::object([("auto_relay", true.into())]));
                Ok(())
            })
            .unwrap();
        let now = SystemClock.now_unix();
        let reset = now + 1800;
        let mut value = Json::parse(&format!(
            r#"{{"email":"{active}","ok":true,"identity_verified":true,"plan":"plus","quota_round":7,
            "allowed":false,"fetched_at":{now},"windows":[{{"duration_mins":300,"used":100,"resets_at":{reset}}}]}}"#
        )).unwrap();
        let digest = credential_facts(store.auth_path()).unwrap().digest;
        let proof = fresh_zero(&value, active, now, digest.clone()).unwrap();
        let work = zero_candidate_work(&store, &proof, now).unwrap();
        let mut service = Service::with_ports(Ports {
            clock: Box::new(SystemClock),
            process: Box::new(FakeProcess::new(false)),
            ..Ports::headless()
        })
        .with_store(store.clone());
        service.isolate_test_relay_watcher();
        service.record_quota(&store, active, value.clone());
        let watcher = service.auto_limit.as_mut().unwrap();
        assert!(watcher.fresh_zero.is_some());
        // Even a prepared plan must honor a switch that happened during preflight.
        watcher.plan = prepare_candidates(
            &store,
            work,
            &mut watcher.candidates,
            &watcher.cancelled,
            &quota_reply(next, reset),
        );
        assert!(watcher.plan.is_some());
        watcher.schedule.due = Instant::now() + HOT;
        watcher.schedule.scan_due = watcher.schedule.due;
        service.note_relay_switch();
        assert!(service.poll_limit());
        assert_eq!(store.current_account().as_deref(), Some(active));
        for (round, allowed, status, balance) in [
            (8, true, "empty", 0),
            (9, false, "available", 1),
            (10, false, "unlimited", 0),
        ] {
            value.set("quota_round", Json::Int(round));
            value.set("allowed", allowed.into());
            value.set("credits_declared", true.into());
            value.set(
                "credit_info",
                Json::object([("status", status.into()), ("balance", Json::Int(balance))]),
            );
            assert!(fresh_zero(&value, active, now, digest.clone()).is_none());
            service.record_quota(&store, active, value.clone());
            let watcher = service.auto_limit.as_mut().unwrap();
            assert!(watcher.fresh_zero.is_none());
            assert_eq!(watcher.last_zero_round, Some(round));
            assert!(watcher.plan.is_none());
            // Recheck work queued before the new allowance arrived.
            let updated = FreshZero {
                source: source_quota(&value, active, now).unwrap(),
                credential: digest.clone(),
                ..proof
            };
            assert!(zero_candidate_work(&store, &updated, now).is_none());
            let mut work = zero_candidate_work(&store, &proof, now).unwrap();
            work.source = Some(updated.source);
            assert!(prepare_candidates(
                &store,
                work,
                &mut watcher.candidates,
                &watcher.cancelled,
                &CandidateReply(Mutex::new(None))
            )
            .is_none());
        }
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_zero_candidate_admission_honors_roster_and_switch_cooldown() {
        let root = std::env::temp_dir().join(format!("nx-zero-quota-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let email = "active@example.invalid";
        let claims = nx_vault::base64::encode_url_nopad(
            format!(r#"{{"sub":"active","email":"{email}"}}"#).as_bytes(),
        );
        store.write_live_raw(format!(r#"{{"tokens":{{"account_id":"active","access_token":"fixture","id_token":"e30.{claims}.fixture"}}}}"#).as_bytes()).unwrap();
        let digest = credential_facts(store.auth_path()).unwrap().digest;
        let value = Json::parse(&format!(
            r#"{{"email":"{email}","ok":true,"identity_verified":true,"plan":"plus","quota_round":7,
            "allowed":false,"fetched_at":1000,"windows":[{{"duration_mins":300,"used":100,"resets_at":3000}}]}}"#
        ))
        .unwrap();
        store
            .update_state(|state| {
                state.set("settings", Json::object([("auto_relay", true.into())]));
                Ok(())
            })
            .unwrap();
        nx_vault::accounts::write_accounts(store.order_path(), &[email.into()]).unwrap();
        let proof = fresh_zero(&value, email, 1000, digest).unwrap();
        assert!(zero_candidate_work(&store, &proof, 1000).is_none());
        nx_vault::accounts::write_accounts(
            store.order_path(),
            &[email.into(), "next@example.invalid".into()],
        )
        .unwrap();
        let mut watcher = Watcher::with_roots(store.codex_home().to_owned(), None);
        let instant = Instant::now();
        watcher.last_switch = Some(instant);
        assert!(!watcher.cooled(instant + Duration::from_millis(29_999)));
        assert!(watcher.cooled(instant + Duration::from_secs(30)));
        watcher.fresh_zero = Some(proof);
        watcher.admit_fresh_zero(&store, 1001);
        assert!(watcher.queued.is_none());
        assert!(watcher.last_admitted_round.is_none());
        watcher.last_switch = Some(instant - COOLDOWN);
        watcher.admit_fresh_zero(&store, 1001);
        assert_eq!(watcher.queued.take().unwrap().fresh_zero_round, Some(7));
        watcher.admit_fresh_zero(&store, 1001);
        assert!(watcher.queued.is_none());
        drop(watcher);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn weekly_lite_balances_to_plus_through_automatic_switch_with_continuation_enabled() {
        check_lite_switch("prolite", "idle");
    }

    #[test]
    fn active_lite_balance_requires_a_verified_turn_at_both_captures() {
        for plan in ["prolite", "pro_lite"] {
            for case in ["disabled", "conflict", "changed", "active"] {
                check_lite_switch(plan, case);
            }
        }
    }

    fn check_lite_switch(plan_type: &str, case: &str) {
        use crate::ports::ProcessPort;
        use desktop_resume::tests::{idle_windows, sql};
        use std::{cell::Cell, rc::Rc};
        const ID: &str = "aaaaaaaa-1111-2222-3333-444444444444";
        const TURN: &str = "bbbbbbbb-1111-2222-3333-444444444444";
        const CALLER: &str = "cccccccc-1111-2222-3333-444444444444";
        const PID: u32 = 1; // FakeProcess starts with PID 1.

        struct Desktop {
            process: FakeProcess,
            since: i64,
            probes: Rc<Cell<u32>>,
            changed: bool,
        }
        impl ProcessPort for Desktop {
            fn chatgpt_running(&self) -> Result<bool, PortError> {
                self.process.chatgpt_running()
            }
            fn running_names(&self) -> Result<Vec<String>, PortError> {
                self.process.running_names()
            }
            fn desktop_started_at(&self) -> Option<i64> {
                Some(self.since)
            }
            fn desktop_turn_owner(&self, pid: u32, start: i64, id: &str, turn: &str) -> bool {
                pid == PID && start >= self.since && (id, turn) == (ID, TURN)
            }
            fn desktop_turn_active(&self, id: &str, turn: &str) -> bool {
                self.probes.set(self.probes.get() + 1);
                (id, turn) == (ID, TURN) && (!self.changed || self.probes.get() == 1)
            }
            fn can_stop_desktop(&self, _: &std::path::Path, _: i64) -> bool {
                false
            }
            fn stop_desktop(&self) -> Result<(), PortError> {
                self.process.stop_desktop()
            }
            fn start_desktop(&self) -> Result<(), PortError> {
                self.process.start_desktop()
            }
            fn wait_desktop_window(&self, ms: u64) -> Result<bool, PortError> {
                self.process.wait_desktop_window(ms)
            }
        }
        let idle = case == "idle";
        let enabled = case != "disabled";
        let root = std::env::temp_dir().join(format!("nx-lite-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let from = "amazlulu@example.invalid";
        let to = "plus@example.invalid";
        store.write_live_raw(auth(from).as_bytes()).unwrap();
        for email in [from, to] {
            store.write_snapshot(email, auth(email).as_bytes()).unwrap();
        }
        nx_vault::accounts::write_accounts(store.order_path(), &[from.into(), to.into()]).unwrap();
        store
            .update_state(|state| {
                state.set(
                    "settings",
                    Json::object([
                        ("auto_relay", true.into()),
                        ("balance_quota", false.into()),
                        ("task_continuation", enabled.into()),
                        ("resume_source_thread_id", CALLER.into()),
                    ]),
                );
                Ok(())
            })
            .unwrap();
        let now = SystemClock.now_unix();
        let reset = now + 1800;
        let value = Json::parse(&format!(
            r#"{{"email":"{from}","ok":true,"identity_verified":true,"plan":"{plan_type}","allowed":true,
            "fetched_at":{now},"windows":[{{"duration_mins":10080,"used":23,"resets_at":{reset}}}]}}"#
        )).unwrap();
        let home = store.codex_home();
        let since = now - 60;
        if !idle {
            let cwd = home.display().to_string().replace('\'', "''");
            let started = now - 5;
            sql(home, "state_5.sqlite", &format!("CREATE TABLE threads(id,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source,cwd,rollout_path);
                INSERT INTO threads VALUES('{ID}',0,NULL,NULL,NULL,'user','vscode','{cwd}','{cwd}/turn.jsonl'),
                ('{CALLER}',0,NULL,NULL,NULL,'user','vscode','{cwd}','{cwd}/caller.jsonl');"));
            sql(home, "thread_history_1.sqlite", &format!("CREATE TABLE thread_turns(thread_id,turn_id,started_at,completed_at,error_json,status,rollout_ordinal,root_turn_id);
                INSERT INTO thread_turns VALUES('{ID}','{TURN}',{started},NULL,NULL,'inProgress',1,'{TURN}');"));
            sql(
                home,
                "logs_2.sqlite",
                &format!(
                    r#"CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid);
                INSERT INTO logs VALUES('{ID}',{started},'codex_core::session::turn','submission.id="{TURN}"','pid:{PID}:{ID}');"#
                ),
            );
            if case == "conflict" {
                sql(home, "logs_2.sqlite", &format!("INSERT INTO logs SELECT thread_id,ts,target,feedback_log_body,'pid:26045:{ID}' FROM logs"));
            }
        }
        let process = FakeProcess::new(!idle);
        let probes = Rc::new(Cell::new(0));
        let ports = Ports {
            clock: Box::new(SystemClock),
            process: if idle {
                Box::new(process.clone())
            } else {
                Box::new(Desktop {
                    process: process.clone(),
                    since,
                    probes: probes.clone(),
                    changed: case == "changed",
                })
            },
            ..Ports::headless()
        };
        let mut service = Service::with_ports(ports).with_store(store.clone());
        let mut watcher = Watcher::with_roots(store.codex_home().to_owned(), None);
        let work = CandidateWork {
            before: credential_facts(store.auth_path()).unwrap(),
            list: store.read_accounts().unwrap(),
            excluded: vec![],
            settings: policy(&store).unwrap(),
            trigger: None,
            source: source_quota(&value, from, now),
            fresh_zero_round: None,
            timing: SwitchTiming::new(store.data_dir()),
            started: now,
        };
        watcher.plan = prepare_candidates(
            &store,
            work,
            &mut watcher.candidates,
            &watcher.cancelled,
            &quota_reply_for_plan(to, reset, "plus", 0, 16),
        );
        let plan = watcher.plan.as_ref().expect("weekly 77% to Plus 84%");
        assert!(plan.balance && plan.to == to && plan.trigger.is_none());
        assert_eq!(plan.settings.bool_at("task_continuation"), Some(enabled));
        watcher.schedule.due = Instant::now() + HOT;
        watcher.schedule.scan_due = watcher.schedule.due;
        service.auto_limit = Some(watcher);
        if idle {
            // Repeated busy observations must retain this exact plan. Simulate
            // twelve seconds of ticks without sleeping or issuing another probe.
            for _ in 0..24 {
                assert!(service.poll_limit_with_idle_check(|_, _, _, _| false));
                let w = service.auto_limit.as_mut().unwrap();
                let plan = w
                    .plan
                    .as_mut()
                    .expect("keep the plan while finishing a turn");
                assert_eq!(plan.to, to);
                assert!(w.candidate_job.is_none());
                plan.recheck_at = None;
            }
            assert!(service.poll_limit_with_idle_check(|_, _, _, _| true));
        } else {
            idle_windows::with_desktop(PID, since, || {
                assert_eq!(
                    desktop_resume::switch_idle_status(
                        home,
                        now,
                        &*service.ports.process,
                        &Json::Null
                    ),
                    Ok(false)
                );
                service.poll_limit();
            });
        }
        let switched = idle || case == "active";
        let ledger =
            nx_continuation::store::ContinuationStore::open(&store.data_dir(), now as f64).unwrap();
        assert_eq!(
            probes.get(),
            if matches!(case, "changed" | "active") {
                2
            } else {
                0
            },
            "{plan_type} {case}"
        );
        assert_eq!(
            store.current_account().as_deref(),
            Some(if switched { to } else { from }),
            "{plan_type} {case}"
        );
        assert_eq!(process.stop_calls(), usize::from(case == "active"));
        assert_eq!(process.start_calls(), usize::from(case == "active"));
        let facts = nx_continuation::SwitchFact::from_switches(&ledger.data);
        assert_eq!(facts.len(), usize::from(switched));
        if case == "active" {
            let rows = ledger.work_rows();
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(row.str_at("thread_id"), Some(ID));
            assert_eq!(row.str_at("turn_id"), Some(TURN));
            assert_eq!(row.str_at("state"), Some("queued"));
            let fact = &facts[0];
            assert!(fact.balance && fact.enabled && fact.desktop_handoff(row));
            assert_eq!((fact.origin.as_str(), fact.target.as_str()), (from, to));
            assert_eq!(
                row.str_at("desktop_switch"),
                Some(fact.operation_id.as_str())
            );
        } else {
            assert!(ledger.work_rows().is_empty());
        }
        if switched {
            assert!(!service.auto_limit.as_ref().unwrap().cooled(Instant::now()));
        }
        drop(ledger);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn weekly_pro_balance_rechecks_both_plans_and_gap() {
        let root = std::env::temp_dir().join(format!("nx-balance-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let from = "lite@example.invalid";
        let to = "target@example.invalid";
        store.write_live_raw(auth(from).as_bytes()).unwrap();
        store.write_snapshot(to, auth(to).as_bytes()).unwrap();
        nx_vault::accounts::write_accounts(store.order_path(), &[from.into(), to.into()]).unwrap();
        let now = SystemClock.now_unix();
        let reset = now + 1800;
        for (plan, target, enabled, prefer, used, target_used, expected) in [
            ("pro", "pro", false, true, 71, 40, false),
            ("prolite", "plus", true, true, 23, 16, true),
            ("prolite", "plus", true, false, 23, 16, true),
            ("pro", "plus", true, false, 15, 12, false),
            ("pro", "plus", true, false, 23, 22, true),
            ("pro", "plus", false, true, 1, 80, true),
            ("pro", "plus", true, true, 23, 81, true),
            ("prolite", "plus", true, true, 10, 88, true),
            ("prolite", "plus", false, true, 10, 95, true),
            ("pro", "plus", true, false, 90, 82, true),
            ("pro", "plus", true, false, 85, 88, false),
            ("pro", "prolite", true, false, 90, 86, false),
            ("prolite", "pro", true, false, 86, 90, false),
            ("pro", "plus", true, true, 23, 100, false),
            ("pro", "prolite", true, true, 25, 23, false),
            ("prolite", "pro", true, true, 23, 25, false),
            ("pro", "pro", true, true, 25, 20, true),
            ("prolite", "pro", true, true, 24, 20, false),
        ] {
            let mut settings = nx_vault::settings::normalize_settings(&Json::object([(
                "auto_relay",
                true.into(),
            )]));
            settings.set("balance_quota", enabled.into());
            settings.set("prefer_plus_over_pro", prefer.into());
            let value = Json::parse(&format!(
                r#"{{"email":"{from}","ok":true,"identity_verified":true,"plan":"{plan}","allowed":true,
                "fetched_at":{now},"windows":[{{"duration_mins":10080,"used":{used},"resets_at":{reset}}}]}}"#
            )).unwrap();
            let work = CandidateWork {
                before: credential_facts(store.auth_path()).unwrap(),
                list: vec![from.into(), to.into()],
                excluded: vec![],
                settings,
                trigger: None,
                source: source_quota(&value, from, now),
                fresh_zero_round: None,
                timing: SwitchTiming::new(store.data_dir()),
                started: now,
            };
            let plan = prepare_candidates(
                &store,
                work,
                &mut Candidates::new(),
                &CancelFlag::default(),
                &quota_reply_for_plan(to, reset, target, 0, target_used),
            );
            assert_eq!(plan.is_some_and(|p| p.balance && p.to == to), expected);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn require_verified_exhaustion_before_automatic_switch() {
        let mut v=Json::parse(r#"{"email":"a","ok":true,"identity_verified":true,"allowed":false,"plan":"plus","fetched_at":1000,"windows":[{"used":100,"duration_mins":300,"resets_at":3000}]}"#).unwrap();
        assert!(exhausted(&v, "a", 1001).is_some());
        assert!(exhausted(&v, "b", 1001).is_none());
        assert!(exhausted(&v, "a", 1800).is_none());
        v.set("allowed", Json::Bool(true));
        assert!(exhausted(&v, "a", 1001).is_none());
        v.set("allowed", Json::Bool(false));
        v.set("identity_verified", Json::Bool(false));
        assert!(exhausted(&v, "a", 1001).is_none());
    }

    #[test]
    fn eighty_percent_warms_the_source_without_authorizing_a_switch() {
        for (used, want_near) in [(79, false), (80, true), (100, true)] {
            let value = Json::parse(&format!(
                r#"{{"email":"a","ok":true,"identity_verified":true,
                "allowed":false,"plan":"plus","fetched_at":1000,
                "windows":[{{"used":{used},"duration_mins":300,"resets_at":3000}}]}}"#
            ))
            .unwrap();
            let quota = source_quota(&value, "a", 1001).unwrap();
            assert_eq!(near_limit(&quota, 1001), want_near);
            assert_eq!(exhausted(&value, "a", 1001).is_some(), used == 100);
            assert!(source_quota(&value, "other", 1001).is_none());
        }
    }

    #[test]
    fn candidate_selected_log_contains_only_anonymous_ranking_evidence() {
        let root =
            std::env::temp_dir().join(format!("nx-candidate-trace-{}", nx_vault::random_hex(8)));
        std::fs::create_dir_all(&root).unwrap();
        let quota = AccountQuota::from_json(
            &Json::parse(
                r#"{
            "email":"private-account@example.invalid","plan":"prolite","ok":true,
            "identity_key":"private-identity","workspace_id":"private-workspace",
            "quota_credential":"private-credential","reject_reason":"private-raw-error",
            "access_token":"private-token","cookie":"private-cookie","fetched_at":1000,
            "windows":[{"used":0,"duration_mins":10080,"resets_at":2000}]
        }"#,
            )
            .unwrap(),
        )
        .unwrap();
        let trace = CandidateTrace {
            quota: Some(quota),
            reason: "ranked_lower",
            slot: Some(2),
        };
        let missing = CandidateTrace {
            quota: None,
            reason: "credential_unavailable",
            slot: None,
        };
        let timing = SwitchTiming::new(&root);
        timing.candidate_selected(
            vec![trace.summary(0, true), missing.summary(1, false)],
            true,
        );
        let contents = std::fs::read_to_string(root.join("switch-timing.jsonl")).unwrap();
        assert!(!contents.contains("private-"));
        let event = Json::parse(contents.trim()).unwrap();
        let mut event_keys: Vec<_> = event
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        event_keys.sort_unstable();
        assert_eq!(
            event_keys,
            [
                "candidates",
                "elapsed_ms",
                "id",
                "pick_hit",
                "rule",
                "stage",
                "utc_ms"
            ]
        );
        assert_eq!(event.str_at("stage"), Some("candidate_selected"));
        assert_eq!(event.bool_at("pick_hit"), Some(true));
        assert_eq!(event.str_at("rule"), Some(nx_vault::quota::RELAY_RANK_RULE));
        let rows = event.get("candidates").unwrap().as_array().unwrap();
        for row in rows {
            let mut row_keys: Vec<_> = row
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, _)| key.as_str())
                .collect();
            row_keys.sort_unstable();
            assert_eq!(
                row_keys,
                [
                    "bottleneck_pct",
                    "candidate",
                    "health",
                    "plan_type",
                    "reason",
                    "remaining_5h",
                    "remaining_7d",
                    "slot"
                ]
            );
        }
        let row = &rows[0];
        assert_eq!(row.str_at("candidate"), Some("cand_1"));
        assert_eq!(row.str_at("plan_type"), Some("prolite"));
        assert_eq!(row.get("remaining_5h"), Some(&Json::Null));
        assert_eq!(row.number_at("remaining_7d"), Some(100.0));
        assert_eq!(row.number_at("bottleneck_pct"), Some(100.0));
        assert_eq!(row.str_at("health"), Some("healthy"));
        assert_eq!(row.int_at("slot"), Some(2));
        assert_eq!(row.str_at("reason"), Some("selected"));
        assert_eq!(rows[1].str_at("reason"), Some("credential_unavailable"));
        assert_eq!(rows[1].get("slot"), Some(&Json::Null));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn candidate_preflight_is_parallel_and_hot_proof_expires() {
        let root = std::env::temp_dir();
        let timing = SwitchTiming::new(&root);
        let now = SystemClock.now_unix();
        let quota = AccountQuota::from_json(&Json::parse(&format!(
            r#"{{"email":"fixture","ok":true,"plan":"plus","fetched_at":{now},"windows":[{{"used":20,"duration_mins":300,"resets_at":{reset}}},{{"used":20,"duration_mins":10080,"resets_at":{reset}}}]}}"#,
            reset = now + 120
        )).unwrap()).unwrap();
        let list = [
            ("one".into(), "fixture-1".into()),
            ("two".into(), "fixture-2".into()),
        ];
        let barrier = std::sync::Barrier::new(2);
        let mut cache = Candidates::new();
        let begin = Instant::now();
        let mut elapsed = [Duration::ZERO; 2];
        let cold = candidate_batch(
            &list,
            &mut cache,
            &timing,
            |_, _| Ok(()),
            |_, digest, slot| {
                barrier.wait();
                std::thread::sleep(Duration::from_millis(if slot == 0 { 200 } else { 350 }));
                Ok(Candidate {
                    quota: quota.clone(),
                    digest: digest.to_owned(),
                    checked: Instant::now(),
                })
            },
        );
        elapsed[0] = begin.elapsed();
        assert!(cold.iter().all(Result::is_ok));
        let begin = Instant::now();
        let hot = candidate_batch(
            &list,
            &mut cache,
            &timing,
            |_, _| Ok(()),
            |_, _, _| panic!("hot proof must skip network"),
        );
        elapsed[1] = begin.elapsed();
        assert!(hot.iter().all(Result::is_ok));
        let blocked = candidate_batch(
            &list,
            &mut cache,
            &timing,
            |_, _| Err("query_policy_blocked"),
            |_, _, _| panic!("a cooling-down account must neither query nor use hot proof"),
        );
        assert!(blocked.iter().all(Result::is_err));
        assert!(cache.is_empty());
        let candidate = hot[0].as_ref().unwrap();
        assert!(candidate.valid(
            &candidate.digest,
            candidate.checked + Duration::from_secs(23),
            now
        ));
        assert!(!candidate.valid(
            &candidate.digest,
            candidate.checked + Duration::from_millis(29_862),
            now
        ));
        assert!(!candidate.valid("different-generation", candidate.checked, now));
        assert!(!candidate.valid(&candidate.digest, candidate.checked + HOT, now));
        assert!(!candidate.valid(&candidate.digest, candidate.checked, now + 120));
        eprintln!(
            "fixture candidate_cold_parallel_ms={} candidate_hot_ms={} injected_serial_ms=550",
            elapsed[0].as_millis(),
            elapsed[1].as_millis()
        );
    }

    #[test]
    fn dispatch_identity_ignores_repeat_notifications_and_captured_timestamps() {
        let mut event = Json::object([
            ("route", "desktop".into()),
            ("thread_id", "fixture-thread".into()),
            ("turn_id", "fixture-turn".into()),
        ]);
        let key = FailureKey::new(&event, "generation").unwrap();
        let mut dispatched = HashMap::new();
        dispatched.insert(key, Instant::now());
        event.set("detected_at", 42.into());
        assert!(dispatched.contains_key(&FailureKey::new(&event, "generation").unwrap()));
        assert!(!dispatched.contains_key(&FailureKey::new(&event, "next-generation").unwrap()));
    }

    #[test]
    fn event_admits_source_while_candidate_worker_is_blocked() {
        let root = std::env::temp_dir().join("nx-test-missing-history");
        let mut watcher = Watcher::with_roots(root, None);
        let (resume, blocked) = std::sync::mpsc::channel();
        watcher.candidate_job = Some(std::thread::spawn(move || {
            blocked.recv().unwrap();
            (Candidates::new(), None)
        }));
        let now = Instant::now();
        watcher.schedule.due = now + Duration::from_secs(20);
        *watcher.signal.lock().unwrap() = Some(now - Duration::from_millis(200));
        assert!(matches!(watcher.next_source(now), Some(Wake::Event)));
        assert!(!watcher.candidate_job.as_ref().unwrap().is_finished());
        resume.send(()).unwrap();
        assert!(watcher.candidate_job.take().unwrap().join().is_ok());
    }

    #[test]
    fn watching_local_events_does_not_preempt_the_account_pool() {
        let root = std::env::temp_dir().join("nx-test-missing-history");
        let mut watcher = Watcher::with_roots(root, None);
        let (resume, blocked) = mpsc::channel();
        watcher.source_job = Some(std::thread::spawn(move || {
            blocked.recv().unwrap();
            (State::default(), None)
        }));
        assert!(!watcher.busy());
        resume.send(()).unwrap();
        assert!(watcher.source_job.take().unwrap().join().is_ok());
    }

    #[test]
    fn service_shutdown_waits_for_listener_completion() {
        let root = std::env::temp_dir().join("nx-test-missing-history");
        let mut watcher = Watcher::with_roots(root, None);
        let stop = watcher.stop.clone();
        let (done, exited) = std::sync::mpsc::channel();
        watcher.listeners.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(100));
            }
            std::thread::sleep(Duration::from_millis(25));
            done.send(()).unwrap();
        }));
        let mut service = Service::new();
        service.auto_limit = Some(watcher);
        assert!(service.shutdown());
        assert!(exited.try_recv().is_ok());
        assert!(service.auto_limit.is_none());
    }

    #[test]
    fn failure_timestamp_uses_route_precision_and_never_directory_time() {
        let mut event = Json::object([
            ("route", "desktop".into()),
            ("completed_at", 123.into()),
            ("completed", 987_654.into()),
        ]);
        assert_eq!(
            client_time(&event),
            Some(("client_rejection_seconds", 123_000))
        );
        event.set("route", "orca".into());
        assert_eq!(client_time(&event), Some(("client_rejection_ms", 987_654)));
        event.set("completion_recorded", false.into());
        assert_eq!(
            client_time(&event),
            Some(("submission_time_fallback_ms", 987_654))
        );
        event.remove("completed");
        assert!(client_time(&event).is_none());
    }

    #[test]
    fn replacing_source_worker_preserves_refresh_priority_until_both_exit() {
        let service = Service::new();
        let refresh = service.extra.jobs.source_priority.clone();
        assert!(service.auto_limit.is_none());
        let old = Priority::enter(service.extra.jobs.source_priority.clone());
        let new = Priority::enter(service.extra.jobs.source_priority.clone());
        drop(old);
        assert_eq!(refresh.load(Ordering::Acquire), 1);
        drop(new);
        assert_eq!(refresh.load(Ordering::Acquire), 0);
    }
}

#[test]
fn reliability_zero_window() {
    assert!(FRESH_ZERO_MAX_AGE >= 90);
    assert!(HOT >= Duration::from_secs(SWITCH_RESERVE as u64 + IDLE_WAIT.as_secs()));
}
