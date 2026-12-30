use super::*;
use crate::{
    login::CancelFlag,
    ports::SystemClock,
    quota_net::{QueryMode, QuotaNet, QuotaState, RefreshContext, Tier, WinHttpPort},
};
use nx_vault::{credential::credential_facts, quota::AccountQuota};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
const USAGE_TTL_SECS: i64 = 600;
const USAGE_WORKERS: usize = Tier::ALL.len() - 1;

fn recent_usage(value: &Json, key: &str, now: i64) -> bool {
    value.bool_at("ok") == Some(true)
        && value.str_at("identity_key") == Some(key)
        && value
            .int_at("fetched_at")
            .is_some_and(|t| (0..USAGE_TTL_SECS).contains(&now.saturating_sub(t)))
}

fn usage_workers<T: Sync>(accounts: &[T], cancel: &CancelFlag, query: impl Fn(usize, &T) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for slot in 0..USAGE_WORKERS.min(accounts.len()) {
            let (next, query) = (&next, &query);
            scope.spawn(move || {
                while !cancel.is_cancelled() {
                    let Some(account) = accounts.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    query(slot, account);
                }
            });
        }
    });
}

struct ActiveUsage {
    key: String,
    rx: mpsc::Receiver<Reply>,
}

struct Reply {
    name: String,
    key: String,
    data: Json,
    fingerprint: Option<String>,
}
struct Recovery {
    request: Json,
    source: String,
    target: String,
    until: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item210_usage_cache_matches_identity_and_expires_at_ten_minutes() {
        let cached = Json::object([
            ("ok", true.into()),
            ("identity_key", "workspace".into()),
            ("fetched_at", 100.into()),
        ]);
        assert!(recent_usage(&cached, "workspace", 699));
        assert!(!recent_usage(&cached, "workspace", 700));
        assert!(!recent_usage(&cached, "new-workspace", 101));
        assert!(!recent_usage(&cached, "workspace", 99));
    }

    #[test]
    fn item210_usage_workers_are_bounded_and_process_every_account() {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let finished = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(USAGE_WORKERS);
        usage_workers(&[0, 1, 2, 3, 4, 5], &CancelFlag::new(), |_, account| {
            let count = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(count, Ordering::SeqCst);
            if *account < USAGE_WORKERS {
                barrier.wait();
            }
            finished.fetch_add(1, Ordering::SeqCst);
            active.fetch_sub(1, Ordering::SeqCst);
        });
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(finished.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn refresh_contention_distinguishes_query_from_other_operations() {
        let mut service = Service::new();
        assert_eq!(service.query_conflict(), None);
        let (_tx, rx) = mpsc::channel();
        service.extra.operation = Some(Json::object([("kind", Json::from("refresh"))]));
        service.extra.jobs.rx = Some(rx);
        assert_eq!(service.query_conflict(), Some("refresh_in_progress"));
        service.begin_operation("switch", None);
        assert_eq!(service.query_conflict(), Some("busy"));
        service.stop_queries();
        assert_eq!(service.query_conflict(), Some("busy"));
    }
}
#[derive(Default)]
pub(in crate::service) struct Worker {
    rx: Option<mpsc::Receiver<Reply>>,
    cancel: CancelFlag,
    active_usage: Option<ActiveUsage>,
    adopt_active_usage: bool,
    usage_attempts: HashMap<String, i64>,
    pub(in crate::service) source_priority: Arc<AtomicUsize>,
    failed: usize,
    completed: usize,
    recovery: Option<std::thread::JoinHandle<Option<Recovery>>>,
    due: Option<Instant>,
}
fn verify(s: Store, request: Json, cancel: CancelFlag) -> Option<Recovery> {
    let origin = request.str_at("origin")?;
    let name = request.str_at("email")?;
    let source = credential_facts(s.auth_path())?;
    let target = credential_facts(&s.snapshot_path(name).ok()?)?;
    if origin == name
        || source.email.as_deref() != Some(origin)
        || target.email.as_deref() != Some(name)
        || source.account_key == target.account_key
    {
        return None;
    }
    let state = QuotaState::new(s);
    let net = QuotaNet::new(&WinHttpPort, &SystemClock, &state).scheduled(RefreshContext {
        tier: Tier::NextUp,
        trigger: "relay_preflight",
        recovering: false,
    });
    let data = net.query(name, false, QueryMode::Preflight, Some(&cancel));
    let quota = AccountQuota::from_json(&data)?;
    use crate::ports::Clock;
    let now = SystemClock.now_unix();
    if quota.email != name
        || data.bool_at("identity_verified") != Some(true)
        || !quota.paid_target(now as f64)
    {
        return None;
    }
    let until = quota
        .windows
        .iter()
        .map(|w| w.resets_at as i64)
        .min()?
        .min(now + 60);
    Some(Recovery {
        request,
        source: source.digest,
        target: target.digest,
        until,
    })
}
impl Service {
    pub(in crate::service) fn stop_queries(&mut self) {
        self.extra.jobs.cancel.cancel();
        self.extra.jobs.rx = None;
        self.extra.jobs.active_usage = None;
        self.stop_quota_schedule();
        self.extra.operation = None;
    }

    fn query_conflict(&self) -> Option<&'static str> {
        let active = self.active_operations();
        match (self.login_flow.borrow().is_some(), active) {
            (false, 0) => None,
            (false, 1) if self.extra.operation.is_some() && self.extra.jobs.rx.is_some() => {
                Some("refresh_in_progress")
            }
            _ => Some("busy"),
        }
    }

    fn usage_query(
        &self,
        store: &Store,
    ) -> Option<impl Fn(usize, &str, &str, &CancelFlag) -> Reply + Send + Sync + use<>> {
        let state = self.quota_state.clone()?;
        let store = store.clone();
        let (http, clock) = self.extra.quota_jobs.as_ref()?.query_ports();
        Some(
            move |slot: usize, name: &str, key: &str, cancel: &CancelFlag| {
                let current = store.current_account().as_deref() == Some(name);
                let mut fingerprint = None;
                let data = QuotaNet::new(&*http, &*clock, &state)
                    .scheduled_slot(slot)
                    .query_with_delivery(
                        name,
                        current,
                        QueryMode::UsageWithQuota,
                        Some(cancel),
                        &mut fingerprint,
                    );
                Reply {
                    name: name.to_owned(),
                    key: key.to_owned(),
                    data,
                    fingerprint,
                }
            },
        )
    }

    pub(super) fn warm_active_usage(&mut self, store: &Store) {
        if self.extra.jobs.active_usage.is_some()
            || self.query_conflict().is_some()
            || self.quitting
            || self.switching()
            || self.quota_recovering()
        {
            return;
        }
        let Some(name) = store.current_account().filter(|name| {
            store
                .read_accounts()
                .is_ok_and(|accounts| accounts.contains(name))
        }) else {
            return;
        };
        let Some(key) = usage::key(store, &name) else {
            return;
        };
        let now = self.ports.clock.now_unix();
        self.extra
            .jobs
            .usage_attempts
            .retain(|_, until| *until > now);
        if self.extra.jobs.usage_attempts.contains_key(&key) {
            return;
        }
        let fresh = |value: &Json| recent_usage(value, &key, now);
        if self.usage_results.values().any(fresh)
            || store
                .raw_state()
                .ok()
                .and_then(|state| state.get("usage").cloned())
                .and_then(|usage| {
                    usage
                        .as_object()
                        .map(|rows| rows.iter().any(|(_, result)| fresh(result)))
                })
                == Some(true)
        {
            return;
        }
        let Some(query) = self.usage_query(store) else {
            return;
        };
        let cancel = self.extra.jobs.cancel.clone();
        let (tx, rx) = mpsc::channel();
        let worker_key = key.clone();
        if std::thread::Builder::new()
            .name("nx-usage-active".into())
            .spawn(move || {
                let _ = tx.send(query(USAGE_WORKERS, &name, &worker_key, &cancel));
            })
            .is_ok()
        {
            self.extra
                .jobs
                .usage_attempts
                .insert(key.clone(), now + USAGE_TTL_SECS);
            self.extra.jobs.active_usage = Some(ActiveUsage { key, rx });
        }
    }

    pub(super) fn start_usage_queries(
        &mut self,
        s: &Store,
        mut accounts: Vec<String>,
    ) -> Result<Json> {
        if let Some(code) = self.query_conflict() {
            return Err(code);
        }
        let current = s.current_account();
        accounts.sort_by_key(|name| current.as_ref() != Some(name));
        let mut seen = std::collections::HashSet::new();
        let accounts: Vec<_> = accounts
            .into_iter()
            .map(|name| {
                let key = usage::key(s, &name).unwrap_or_default();
                (name, key)
            })
            .filter(|(_, key)| key.is_empty() || seen.insert(key.clone()))
            .collect();
        let mut out = ok();
        out.set("accepted", (!accounts.is_empty()).into());
        if accounts.is_empty() {
            return Ok(out);
        }
        let id = token()?;
        out.set("operation_id", Json::from(&id));
        let query = self.usage_query(s).ok_or("network_unavailable")?;
        let cancel = self.extra.jobs.cancel.clone();
        let total = accounts.len();
        let active = self
            .extra
            .jobs
            .active_usage
            .as_ref()
            .filter(|active| seen.contains(&active.key))
            .map(|active| active.key.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nx-usage".into())
            .spawn(move || {
                usage_workers(&accounts, &cancel, |slot, (name, key)| {
                    if active.as_ref() != Some(key) {
                        let _ = tx.send(query(slot, name, key, &cancel));
                    }
                });
            })
            .map_err(|_| "worker_failed")?;
        self.extra.jobs.adopt_active_usage = self
            .extra
            .jobs
            .active_usage
            .as_ref()
            .is_some_and(|active| seen.contains(&active.key));
        self.extra.operation = Some(Json::object([
            ("id", id.into()),
            ("kind", "usage".into()),
            ("completed", 0.into()),
            ("total", total.into()),
        ]));
        self.extra.jobs.rx = Some(rx);
        self.extra.jobs.failed = 0;
        self.extra.jobs.completed = 0;
        Ok(out)
    }

    fn apply_usage_reply(&mut self, store: &Store, mut reply: Reply) -> bool {
        let now = self.ports.clock.now_unix();
        if let Some(until) = reply.data.int_at("retry_at").filter(|t| *t > now) {
            self.extra
                .jobs
                .usage_attempts
                .insert(reply.key.clone(), until);
        }
        let path = if store.current_account().as_deref() == Some(&reply.name) {
            Some(store.auth_path().to_path_buf())
        } else {
            store.snapshot_path(&reply.name).ok()
        };
        if reply.data.bool_at("ok") != Some(true)
            || reply.fingerprint.is_none()
            || reply.fingerprint != path.as_deref().and_then(|path| store.raw_fingerprint(path))
            || usage::key(store, &reply.name).as_ref() != Some(&reply.key)
            || !store
                .read_accounts()
                .is_ok_and(|accounts| accounts.contains(&reply.name))
        {
            return false;
        }
        if let Some(quota) = reply.data.remove("rateLimits") {
            self.record_quota(store, &reply.name, quota);
        }
        self.record_usage(store, &reply.name, reply.data);
        self.bump_revision();
        true
    }

    fn usage_progress(&mut self, succeeded: bool) {
        self.extra.jobs.completed += 1;
        self.extra.jobs.failed += usize::from(!succeeded);
        if let Some(op) = &mut self.extra.operation {
            op.set("completed", self.extra.jobs.completed.into());
        }
        self.bump_revision();
    }

    pub(in crate::service) fn poll_queries(&mut self) -> bool {
        self.poll_quota_schedule(crate::service::quota_network_online);
        if self.quitting {
            return false;
        }
        let Some(s) = self.store.clone() else {
            return false;
        };
        if let Some(active) = &self.extra.jobs.active_usage {
            match active.rx.try_recv() {
                Ok(reply) => {
                    let succeeded = self.apply_usage_reply(&s, reply);
                    self.extra.jobs.active_usage = None;
                    if self.extra.jobs.adopt_active_usage {
                        self.usage_progress(succeeded);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.extra.jobs.active_usage = None;
                    if self.extra.jobs.adopt_active_usage {
                        self.usage_progress(false);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = self.extra.jobs.rx.as_ref() {
            match rx.try_recv() {
                Ok(reply) => {
                    let succeeded = self.apply_usage_reply(&s, reply);
                    self.usage_progress(succeeded);
                }
                Err(mpsc::TryRecvError::Disconnected)
                    if !self.extra.jobs.adopt_active_usage
                        || self.extra.jobs.active_usage.is_none() =>
                {
                    self.extra.jobs.rx = None;
                    self.extra.jobs.adopt_active_usage = false;
                    let id = self
                        .extra
                        .operation
                        .take()
                        .and_then(|v| v.get("id").cloned())
                        .unwrap_or(Json::Null);
                    let failed = self.extra.jobs.failed;
                    self.extra.result = Some(Json::object([
                        ("id", id),
                        ("ok", (failed < self.extra.jobs.completed).into()),
                        ("failed", failed.into()),
                    ]));
                    self.bump_revision()
                }
                _ => {}
            }
            return true;
        }
        if self.bot_resume.is_none()
            || self.quota_recovering()
            || self.login_flow.borrow().is_some()
            || self.active_operations() != 0
            || self.switching()
        {
            return false;
        }
        if let Some(job) = self.extra.jobs.recovery.as_ref() {
            if !job.is_finished() {
                return true;
            }
            if let Some(v) = self
                .extra
                .jobs
                .recovery
                .take()
                .and_then(|j| j.join().ok().flatten())
            {
                let now = self.ports.clock.now_unix();
                if now < v.until
                    && self.relay_wait() == v.request
                    && crate::desktop_resume::switch_idle(
                        s.codex_home(),
                        now,
                        &*self.ports.process,
                        &v.request,
                    )
                {
                    let from = v.request.str_at("origin").unwrap_or_default();
                    let to = v.request.str_at("email").unwrap_or_default();
                    if self
                        .switch_automatic(from, to, &v.source, &v.target, v.until, false)
                        .bool_at("ok")
                        == Some(true)
                    {
                        let _ = self.roster(&s, "cancel_relay_pick", to, None);
                    }
                }
            }
        }
        if self.extra.jobs.due.is_none_or(|t| Instant::now() >= t) {
            self.extra.jobs.due = Some(Instant::now() + Duration::from_secs(5));
            let request = self.relay_wait();
            if let (Some(origin), Some(target)) =
                (request.str_at("origin"), request.str_at("email"))
            {
                if let Some(current) = s.current_account() {
                    if current == target
                        || s.read_accounts()
                            .is_ok_and(|a| !a.iter().any(|n| n == target))
                    {
                        let _ = self.roster(&s, "cancel_relay_pick", target, None);
                    } else if current != origin {
                        let _ = s.update_state(|state| {
                            if let Some(mut row) = state
                                .get("relay_wait")
                                .filter(|v| v.str_at("id") == request.str_at("id"))
                                .cloned()
                            {
                                row.set("origin", current.into());
                                state.set("relay_wait", row)
                            }
                            Ok(())
                        });
                    } else {
                        self.extra.jobs.due = Some(Instant::now() + Duration::from_secs(60));
                        let cancel = self.extra.jobs.cancel.clone();
                        self.extra.jobs.recovery =
                            Some(std::thread::spawn(move || verify(s, request, cancel)));
                        return true;
                    }
                }
            }
        }
        false
    }
}
