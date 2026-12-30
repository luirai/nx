//! Synthetic, offline dual-switch regression. No native process or pipe.
use super::tests::{sql, Reply};
use super::*;
use crate::{
    continuation_exec::tests::Fixture,
    ports::{Clock, PortError},
};
use nx_continuation::switch::{apply_commit, CommitInput};
use nx_vault::credential::CredentialFacts;
use std::{
    fs,
    time::{Duration, UNIX_EPOCH},
};

const ID: &str = "abcdefff-1234-4567-8abc-000000000000";
const SECOND: &str = "fedcba98-1234-4567-8abc-000000000000";
const A: &str = "aaaa0001-1234-4567-8abc-000000000001";
const B: &str = "bbbb0002-1234-4567-8abc-000000000002";
const PRIOR: &str = "eeee0005-1234-4567-8abc-000000000005";
const C: &str = "cccc0003-1234-4567-8abc-000000000003";
const SOURCE: &str = "dddd0004-1234-4567-8abc-000000000004";
const HISTORY: &str = "thread_history_1.sqlite";
const LOGS: &str = "logs_2.sqlite";
const BASE: i64 = 2_000_000_000;
const START: i64 = BASE + 41;
const END: i64 = START + 1836;
struct Desktop;
impl ProcessPort for Desktop {
    fn desktop_turn_owner(&self, pid: u32, _: i64, id: &str, _: &str) -> bool {
        pid == 42 && matches!(id, ID | SECOND)
    }
    fn desktop_turn_active(&self, id: &str, turn: &str) -> bool {
        id == ID && turn == A
    }
    fn chatgpt_running(&self) -> Result<bool, PortError> {
        Ok(true)
    }
    fn running_names(&self) -> Result<Vec<String>, PortError> {
        Ok(vec![])
    }
}
// Fire only after the real Dispatching revision is visible on disk.
struct RaceClock<'a> {
    clock: &'a crate::ports::FakeClock,
    folder: &'a Path,
    home: &'a Path,
    rollout: &'a Path,
    human: &'a str,
    mode: &'a str,
    fired: AtomicBool,
}
impl crate::ports::Clock for RaceClock<'_> {
    fn now_unix(&self) -> i64 {
        if self.mode == "after_begin_lock" {
            // ERROR_SHARING_VIOLATION marks the transaction under both real locks.
            if File::open(self.folder.join("state.mobile-settings.lock"))
                .is_err_and(|e| e.raw_os_error() == Some(32))
                && !self.fired.swap(true, Ordering::SeqCst)
            {
                self.clock.wait_ms(500);
            }
            return self.clock.now_unix();
        }
        if self.mode.starts_with("after_begin_") && !self.fired.load(Ordering::SeqCst) {
            let bytes = fs::read(self.folder.join("continuation.json")).unwrap();
            let data = Json::parse_bytes(&bytes).unwrap();
            if data
                .get("attempts")
                .unwrap()
                .as_object()
                .unwrap()
                .iter()
                .any(|(_, a)| {
                    a.str_at("old_turn") == Some(B) && a.str_at("state") == Some("Dispatching")
                })
                && !self.fired.swap(true, Ordering::SeqCst)
            {
                if self.mode == "after_begin_expired" {
                    self.clock.set(END + 4 + BRIDGE_WINDOW);
                } else {
                    use std::io::Write;
                    File::options()
                        .append(true)
                        .open(self.rollout)
                        .unwrap()
                        .write_all(self.human.as_bytes())
                        .unwrap();
                    if self.mode == "after_begin_changed" {
                        sql(self.home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{ID}','{C}',4052,{},NULL,'{C}','inProgress',NULL,NULL)",END+9));
                        writer(self.home, C, END + 9, 42);
                    }
                }
            }
        }
        self.clock.now_unix()
    }
    fn monotonic_ms(&self) -> u64 {
        self.clock.monotonic_ms()
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Schema {
    Installed,
    Conditional,
}

impl Schema {
    fn catalog(self) -> Json {
        // OpenAI.Codex 26.1218.6710.0 uses a strict object with these five
        // allowed send arguments. No atomic target-turn check on this host.
        let mut doc=Json::parse(r#"{"tools":[
            {"namespace":"codex_app","name":"read_thread","inputSchema":{"properties":{"threadId":{"type":"string"}}}},
            {"namespace":"codex_app","name":"send_message_to_thread",
             "inputSchema":{"type":"object","additionalProperties":false,
              "properties":{"threadId":{"type":"string"},"hostId":{"type":"string"},
                            "prompt":{"type":"string"},"model":{},"thinking":{}},
              "required":["threadId","prompt"]}}
        ]}"#).unwrap();
        if self == Self::Conditional {
            send_properties(&mut doc)
                .set("expectedTurnId", Json::object([("type", "string".into())]));
        }
        doc
    }
}

fn require_turn(enhanced: &mut Json) {
    enhanced.get_mut("tools").unwrap().as_array_mut().unwrap()[1]
        .get_mut("inputSchema")
        .unwrap()
        .get_mut("required")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push("expectedTurnId".into());
}

fn send_properties(doc: &mut Json) -> &mut Json {
    doc.get_mut("tools").unwrap().as_array_mut().unwrap()[1]
        .get_mut("inputSchema")
        .unwrap()
        .get_mut("properties")
        .unwrap()
}

struct Pipe<'a> {
    unlocked: Option<&'a Store>,
    schema: Schema,
    calls: &'a std::sync::atomic::AtomicUsize,
    mode: &'a str,
    turn: &'static str,
    sends: usize,
}
impl Bridge for Pipe<'_> {
    fn mode(&self) -> Result<SendMode, Outcome> {
        let mut doc = self.schema.catalog();
        if self.mode == "unsupported" {
            send_properties(&mut doc).remove("prompt");
        }
        if self.mode == "numeric_required" {
            send_properties(&mut doc)
                .set("expectedTurnId", Json::object([("type", "number".into())]));
            require_turn(&mut doc);
        }
        send_mode(&doc)
    }

    fn generation(&self) -> String {
        "new".into()
    }
    fn request(&mut self, method: &str, params: Json) -> Option<Json> {
        if let Some(store) = self.unlocked {
            let _account = nx_vault::exclusive_store_lock(store.snapshots_dir())
                .expect("store lock held across pipe I/O");
            let _settings = nx_vault::exclusive_file_lock(
                &store.state_path().with_extension("mobile-settings.lock"),
            )
            .expect("settings lock held across pipe I/O");
        }
        assert_eq!(params.str_at("threadId"), Some(SOURCE));
        assert_eq!(
            params
                .get_path(&["arguments", "threadId"])
                .and_then(Json::as_str),
            Some(ID)
        );
        let doc = match params.str_at("tool")? {
            "read_thread" => {
                let status = if self.turn == A {
                    "inProgress"
                } else {
                    "failed"
                };
                let missing = self
                    .mode
                    .strip_prefix("later_missing_thread_")
                    .filter(|_| self.turn == B);
                let state = if missing.is_some() {
                    "notLoaded"
                } else if self.turn == B && self.mode == "later_busy" {
                    "active"
                } else {
                    "idle"
                };
                let last = if self.turn == B && self.mode == "later_newer" {
                    C
                } else {
                    self.turn
                };
                let mut reply = Json::parse(&format!(r#"{{"thread":{{"id":"{ID}","kind":"codex","status":{{"type":"{state}"}}}},"turns":[{{"id":"{last}","status":"{status}"}}]}}"#)).unwrap();
                if let Some(field) = missing {
                    reply.get_mut("thread").unwrap().remove(field);
                }
                reply
            }
            "send_message_to_thread" => {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let args = params.get("arguments").unwrap();
                let mut catalog = self.schema.catalog();
                let allowed = send_properties(&mut catalog);
                assert!(args
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(k, _)| allowed.contains_key(k)));
                assert_eq!(args.str_at("hostId"), Some("local"));
                assert_eq!(args.str_at("prompt"), Some("继续"));
                match self.schema {
                    Schema::Installed => assert!(!args.contains_key("expectedTurnId")),
                    Schema::Conditional => {
                        assert_eq!(args.str_at("expectedTurnId"), Some(self.turn))
                    }
                }
                if self.mode == "host_cas" {
                    // Latest turn changed inside the host after the last successful read.
                    return Some(Json::object([("success", false.into())]));
                }
                self.sends += 1;
                if self.turn == A && self.mode == "later_lost" {
                    return None;
                }
                Json::object([
                    ("threadId", ID.into()),
                    (
                        "turnId",
                        if self.turn == C {
                            SOURCE
                        } else if self.turn != A {
                            C
                        } else if self.mode.starts_with("later_") {
                            PRIOR
                        } else {
                            B
                        }
                        .into(),
                    ),
                ])
            }
            _ => panic!(),
        };
        Reply(Some(doc)).request(method, params)
    }
}

struct TimedPipe<'a> {
    clock: &'a crate::ports::FakeClock,
    index: usize,
    inner: Pipe<'a>,
    reads: usize,
    timeout: bool,
    lost: bool,
    budgets: usize,
}
impl Bridge for TimedPipe<'_> {
    fn mode(&self) -> Result<SendMode, Outcome> {
        self.inner.mode()
    }
    fn generation(&self) -> String {
        format!("pipe-{}", self.index)
    }
    fn set_deadline(&mut self, until: Instant) {
        let remaining = until.saturating_duration_since(Instant::now());
        if self.budgets == 0 {
            assert!(remaining <= Duration::from_millis(500));
        } else {
            assert!(remaining > Duration::from_secs(4) && remaining <= Duration::from_secs(5));
        }
        self.budgets += 1;
    }
    fn failure(&self) -> &'static str {
        "timeout"
    }
    fn request(&mut self, method: &str, params: Json) -> Option<Json> {
        if params.str_at("tool") == Some("read_thread") {
            self.reads += 1;
            assert_eq!(self.budgets, self.reads);
            if self.reads == 1 {
                self.clock.wait_ms(501);
            } else if self.timeout {
                return None;
            }
        }
        let send = params.str_at("tool") == Some("send_message_to_thread");
        let result = self.inner.request(method, params);
        if send {
            assert_eq!(self.budgets, 3);
            if self.lost {
                return None;
            }
        }
        result
    }
}

fn auth(store: &Store, key: &str, at: i64) -> CredentialFacts {
    auth_token(store, key, "fixture", at)
}
fn auth_token(store: &Store, key: &str, token: &str, at: i64) -> CredentialFacts {
    let claims = nx_vault::base64::encode_url_nopad(
        format!(r#"{{"email":"{key}@example.invalid","sub":"{key}"}}"#).as_bytes(),
    );
    store.write_live_raw(format!(r#"{{"tokens":{{"id_token":"e30.{claims}.fixture","account_id":"{key}","access_token":"{token}"}}}}"#).as_bytes()).unwrap();
    File::options()
        .write(true)
        .open(store.auth_path())
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(at as u64))
        .unwrap();
    credential_facts(store.auth_path()).unwrap()
}
fn commit(
    store: &Store,
    prior: &CredentialFacts,
    rows: &[Json],
    at: i64,
    source: &str,
    recipient: &str,
    audit: &CaptureAudit,
) -> SwitchFact {
    let live = auth(store, recipient, at);
    let now = (at + 4) as f64;
    let mut l = ContinuationStore::open(store.data_dir(), now).unwrap();
    l.transaction(now, |l| {
        let mut data = l.data.clone();
        let fact = apply_commit(
            &mut data,
            &CommitInput {
                origin: prior.email.as_deref().unwrap(),
                target: live.email.as_deref().unwrap(),
                source: match source {
                    "manual-recovery" => "relay",
                    "balance" => "auto",
                    other => other,
                },
                before_auth_sha: &prior.digest,
                expected_content_sha: Some(&live.content),
                live: Some(&live),
                wanted_account_key: live.account_key.as_deref(),
                events: Some(&[]),
                source_events: None,
                balance: source == "balance",
                switch_started_at: Some((at - 3) as f64),
                enabled: true,
                operation_id: source,
                now,
                consumed: &|row| l.consumed(row),
            },
        )?
        .fact;
        audit.commit(&mut data, rows, &fact, now, true);
        bind(&mut data, rows, &fact, now, l);
        l.data = data;
        Ok(fact)
    })
    .unwrap()
}
fn writer(home: &Path, turn: &str, at: i64, pid: u32) {
    sql(
        home,
        LOGS,
        &format!(
            r#"INSERT INTO logs VALUES('{ID}',{at},'codex_core::session::turn','submission.id="{turn}"','pid:{pid}:{SOURCE}')"#
        ),
    );
}

fn login_fixture(published_at: Option<i64>) -> (Fixture, Store) {
    let f = Fixture::new(Host::ChatGptDesktop);
    let home = f.folder.join("home");
    fs::create_dir_all(&home).unwrap();
    let store = Store::new(&f.folder, &home).unwrap();
    store.ensure_layout().unwrap();
    f.open()
        .transaction(BASE as f64, |l| {
            l.data.set("work", Json::Object(vec![]));
            l.data.set("switches", Json::Array(vec![]));
            Ok(())
        })
        .unwrap();
    if let Some(at) = published_at {
        let old = auth(&store, "old", at - 10);
        let fact = commit(
            &store,
            &old,
            &[],
            at,
            "manual",
            "a",
            &CaptureAudit::default(),
        );
        assert_eq!(fact.commit_fence, at * 1000);
    }
    assert_eq!(last_switch(&store).is_some(), published_at.is_some());
    (f, store)
}

fn login_turn(store: &Store, start: i64, running: bool) {
    let home = store.codex_home();
    sql(
        home,
        "state_5.sqlite",
        &format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source);
            INSERT INTO threads VALUES('{ID}','Codex Desktop',0,NULL,NULL,NULL,'user','vscode')"),
    );
    sql(
        home,
        HISTORY,
        &format!("CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status,error_json);
            INSERT INTO thread_turns VALUES('{ID}','{A}',1,{start},NULL,'{A}','inProgress',NULL)"),
    );
    if !running {
        sql(
            home,
            HISTORY,
            r#"UPDATE thread_turns SET completed_at=started_at+1,status='failed',error_json='{"codexErrorInfo":"usageLimitExceeded"}'"#,
        );
    }
    sql(
        home,
        LOGS,
        "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
    );
    writer(home, A, start, 42);
}

#[test]
fn auto_limit_unknown_turn_after_preflight_keeps_trigger_retryable() {
    use crate::account_switch::{AccountSwitch, StoreSwitchIo, SwitchRequest};
    let (fixture, store) = login_fixture(None);
    let target = "next@example.invalid";
    let prior = auth(&store, "next", BASE - 20);
    store
        .write_snapshot(target, &store.read_live_raw().unwrap())
        .unwrap();
    commit(
        &store,
        &prior,
        &[],
        BASE - 10,
        "manual",
        "active",
        &CaptureAudit::default(),
    );
    let source = credential_facts(store.auth_path()).unwrap();
    login_turn(&store, BASE - 5, false);
    let trigger = capture(&store, &Desktop, BASE, &source.digest)
        .pop()
        .unwrap();
    let mut request = SwitchRequest::auto_limit(
        "active@example.invalid",
        target,
        &source.digest,
        &store.snapshot_raw_fingerprint(target).unwrap(),
        BASE + 60,
    );
    request.events = Some(vec![trigger.clone()]);
    let clock = crate::ports::FakeClock::new(BASE);
    let home = store.codex_home();
    tests::idle_windows::with_desktop(42, BASE - 30, || {
        assert_eq!(switch_idle_status(home, BASE, &Desktop, &trigger), Ok(true));
        sql(home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{SECOND}','{B}',1,{},NULL,'{B}','inProgress',NULL)",BASE-3));
        // Desktop has no stop implementation. Any attempt to stop it would fail with stop_failed.
        for _ in 0..2 {
            let err = AccountSwitch::new(&store, &Desktop, &clock, &StoreSwitchIo)
                .execute(&request)
                .unwrap_err();
            assert_eq!(err.code, "desktop_state_unreadable");
            assert!(!fixture.open().consumed(&trigger));
            assert_eq!(
                credential_facts(store.auth_path()).unwrap().digest,
                source.digest
            );
        }
    });
}

fn check_login_capture(store: &Store, now: i64, accepted: bool) {
    let mut audit = CaptureAudit::default();
    let live = credential_facts(store.auth_path()).unwrap();
    let rows = capture_audited(true, store, &Desktop, now, &live.digest, &mut audit);
    assert!(audit.pending.is_empty());
    if accepted {
        assert_eq!(rows.len(), 1, "{:?}", audit.events);
        assert_eq!(rows[0].str_at("turn_id"), Some(A));
    } else {
        assert!(rows.is_empty());
        assert!(audit
            .events
            .iter()
            .any(|(row, reason)| row.str_at("turn_id") == Some(A) && *reason == "origin_changed"));
    }
}

#[test]
fn r5_each_credential_change_invalidates_the_observation() {
    let (_f, store) = login_fixture(None);
    let mut b = auth(&store, "b", BASE);
    let (id, change) = login_file(&File::open(store.auth_path()).unwrap()).unwrap();
    let observe = |facts: &CredentialFacts, stamp, offset| {
        external_login_fence(&store, "", false, facts, Some((id, stamp)), BASE + offset)
    };
    // Keep file identity constant so replacement alone cannot mask a missing check.
    assert_eq!(observe(&b, change, 1), Some((BASE + 1) * 1000));
    assert_eq!(observe(&b, change, 2), Some((BASE + 1) * 1000));
    b.digest = "1".repeat(64);
    assert_eq!(observe(&b, change, 3), Some((BASE + 3) * 1000));
    b.mtime_ns += 100;
    assert_eq!(observe(&b, change, 4), Some((BASE + 4) * 1000));
    assert_eq!(observe(&b, change + 1, 5), Some((BASE + 5) * 1000));
}

#[test]
fn r5_restored_login_cannot_inherit_intervening_failure() {
    for published_at in [Some(BASE), None] {
        for (token, stamp) in [("new", BASE), ("fixture", BASE + 1), ("fixture", BASE)] {
            let (_f, store) = login_fixture(published_at);
            let b = auth(&store, "b", BASE);
            assert!(capture(&store, &Desktop, BASE + 3, &b.digest).is_empty());
            auth(&store, "d", BASE + 4);
            login_turn(&store, BASE + 4, false);
            // No capture saw D. Even a byte-identical replacement can preserve mtime.
            auth_token(&store, "b", token, stamp);
            check_login_capture(&store, BASE + 6, false);
        }
    }
}

#[test]
fn r5_external_login_rejects_running_turn_with_old_or_unknown_mtime() {
    for stamp in [BASE, 0] {
        let (_f, store) = login_fixture(Some(BASE));
        login_turn(&store, BASE + 1, true);
        auth(&store, "b", stamp);
        check_login_capture(&store, BASE + 2, false);
    }
    let (_f, store) = login_fixture(Some(BASE));
    let b = auth(&store, "b", 0);
    capture(&store, &Desktop, BASE + 3, &b.digest);
    login_turn(&store, BASE + 4, true);
    check_login_capture(&store, BASE + 5, false);
}

#[test]
fn r5_unchanged_observation_allows_later_turns_only() {
    for (published_at, running) in [(Some(BASE), true), (Some(BASE), false), (None, false)] {
        for offset in [3, 4] {
            let (_f, store) = login_fixture(published_at);
            let b = auth(&store, "b", BASE);
            capture(&store, &Desktop, BASE + 3, &b.digest);
            login_turn(&store, BASE + offset, running);
            check_login_capture(&store, BASE + 5, offset > 3);
        }
    }
}

#[test]
fn r5_first_failure_without_observation_is_ambiguous() {
    let (_f, store) = login_fixture(None);
    auth(&store, "a", BASE);
    login_turn(&store, BASE + 1, false);
    check_login_capture(&store, BASE + 3, false);
}

#[test]
fn r5_published_account_refresh_keeps_live_turn() {
    let (_f, store) = login_fixture(Some(BASE));
    let a = credential_facts(store.auth_path()).unwrap();
    capture(&store, &Desktop, BASE + 1, &a.digest);
    login_turn(&store, BASE + 2, true);
    let refreshed = auth_token(&store, "a", "refreshed", BASE + 3);
    assert_ne!(refreshed.digest, a.digest);
    assert_ne!(refreshed.mtime_ns, a.mtime_ns);
    check_login_capture(&store, BASE + 4, true);
}

#[test]
fn r5_observed_departure_breaks_published_continuity() {
    let (_f, store) = login_fixture(Some(BASE));
    let d = auth(&store, "d", BASE + 2);
    capture(&store, &Desktop, BASE + 3, &d.digest);
    login_turn(&store, BASE + 4, true);
    auth(&store, "a", BASE);
    check_login_capture(&store, BASE + 5, false);
    check_login_capture(&store, BASE + 6, false);
}

fn replay(legacy: bool, mode: &str) {
    replay_hosts(legacy, mode, Schema::Conditional, Schema::Conditional)
}

fn replay_hosts(legacy: bool, mode: &str, first_host: Schema, second_host: Schema) {
    let f = Fixture::new(Host::ChatGptDesktop);
    let home = f.folder.join("home");
    fs::create_dir_all(&home).unwrap();
    let store = Store::new(&f.folder, &home).unwrap();
    store.ensure_layout().unwrap();
    let open = || ContinuationStore::open(store.data_dir(), BASE as f64).unwrap();
    open()
        .transaction(BASE as f64, |l| {
            l.data.set("work", Json::Object(vec![]));
            l.data.set("switches", Json::Array(vec![]));
            Ok(())
        })
        .unwrap();
    let reader = OrcaRead::with_root(f.folder.join("orca"));
    fs::write(store.state_path(),format!(r#"{{"settings":{{"task_continuation":true,"resume_source_thread_id":"{SOURCE}","resume_message":"继续"}}}}"#)).unwrap();
    let settings = crate::service::bot_resume::read_settings(&store).unwrap();
    let path = home.join("rollout.jsonl");
    let filler = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"padding\"}}\n";
    let mut log=filler.repeat(2730)+&format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{A}\"}}}}\n")+&filler.repeat(1251);
    assert_eq!(log.lines().count(), 3982);
    fs::write(&path, &log).unwrap();
    sql(&home,"state_5.sqlite",&format!("CREATE TABLE threads(id,cwd,rollout_path,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source);
        INSERT INTO threads VALUES('{ID}','{}','{}',0,NULL,NULL,NULL,'user','vscode'),('{SOURCE}','','',0,NULL,NULL,NULL,'user','vscode')",home.display(),path.display()));
    sql(
        &home,
        LOGS,
        "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
    );
    sql(&home,HISTORY,&format!("CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status,error_json,duration_ms);
        INSERT INTO thread_turns VALUES('{ID}','{A}',2730,{},NULL,'{A}','inProgress',NULL,NULL)",BASE-3699));
    writer(&home, A, BASE - 3699, 42);
    let origin = auth(&store, "one", BASE - 4000);
    let mut audit = CaptureAudit::default();
    let mut rows = capture_audited(true, &store, &Desktop, BASE - 8, &origin.digest, &mut audit);
    before_stop(&home, &mut rows, BASE - 2);
    assert_eq!(rows.len(), 1);
    let cross_target = mode.starts_with("pending_cross");
    let recipient = if cross_target { "three" } else { "two" };
    if mode.starts_with("pending_") {
        let path = store.data_dir().join("pending-desktop-turns.json");
        let delay = if mode.ends_with("_long") { 400 } else { 10 };
        rows[0].set("detected_at", Json::Int(BASE - delay - 8));
        rows[0].set("stop_at", Json::Int(BASE - delay - 2));
        let expected = nx_vault::sha256::digest_hex(b"two");
        let actual = nx_vault::sha256::digest_hex(recipient.as_bytes());
        pending_turn::save(&path, &rows, &expected, BASE - delay - 2).unwrap();
        rows.clear();
        sql(
            &home,
            HISTORY,
            &format!(
                "UPDATE thread_turns SET status='interrupted', completed_at={}",
                BASE - delay
            ),
        );
        for _ in 0..2 {
            pending_turn::recover(&path, &home, &mut rows, &origin.digest, &actual, BASE);
        }
        assert_eq!(rows.len(), usize::from(!cross_target));
    }
    let first = commit(&store, &origin, &rows, BASE, "relay", recipient, &audit);
    let cancelled = AtomicBool::new(false);
    let clock = crate::ports::FakeClock::new(BASE + 37);
    let ctx = Review {
        clock: &clock,
        store: &store,
        reader: &reader,
        settings: &settings,
        cancelled: &cancelled,
        fact: &first,
    };
    if mode == "budgets" {
        // A slow discovery returning at its deadline cannot charge the next row.
        let mut first_deadline = None;
        for id in [ID, SOURCE] {
            let row = Json::object([("thread_id", id.into()), ("turn_id", A.into())]);
            let outcome = ctx.discover::<()>(&row, BASE + 37, |until| {
                if let Some(previous) = first_deadline {
                    assert!(until > previous);
                    assert!(until.duration_since(Instant::now()) > Duration::from_secs(4));
                } else {
                    first_deadline = Some(until);
                    std::thread::sleep(Duration::from_millis(15));
                    clock.set(BASE + 42);
                }
                Err("timeout")
            });
            assert_eq!(outcome, Err(wait("timeout")));
        }
        clock.set(BASE + BRIDGE_WINDOW - 1);
        assert!(ctx.deadline().unwrap().duration_since(Instant::now()) <= Duration::from_secs(1));
        clock.set(BASE + BRIDGE_WINDOW);
        assert_eq!(ctx.deadline(), Err(skip("expired")));
        return;
    }
    let first_calls = std::sync::atomic::AtomicUsize::new(0);
    let mut pipe = Pipe {
        unlocked: Some(&store),
        schema: first_host,
        calls: &first_calls,
        mode: if mode.starts_with("later_") {
            mode
        } else {
            "await"
        },
        turn: A,
        sends: 0,
    };
    if cross_target {
        for row in open().work_rows() {
            let _ = ctx.dispatch(
                &mut open(),
                &row,
                std::slice::from_mut(&mut pipe),
                BASE + 37,
            );
        }
        assert_eq!(pipe.sends, 0);
        assert!(open().work_rows().is_empty());
        return;
    }
    let old = open().work_rows().remove(0);
    if matches!(
        mode,
        "late_writer_conflict" | "manual_user_input" | "manual_finished" | "manual_stopped"
    ) {
        match mode {
            "late_writer_conflict" => writer(&home, A, BASE, 43),
            "manual_user_input" => sql(&home, HISTORY, &format!("INSERT INTO thread_turns VALUES('{ID}','{B}',3983,{},NULL,'{B}','inProgress',NULL,NULL)",BASE+1)),
            "manual_finished" => sql(&home, HISTORY, &format!("UPDATE thread_turns SET status='completed', completed_at={BASE}")),
            _ => sql(&home, HISTORY, &format!("UPDATE thread_turns SET status='interrupted', completed_at={}",BASE-3)),
        }
        let result = ctx.dispatch(
            &mut open(),
            &old,
            std::slice::from_mut(&mut pipe),
            BASE + 37,
        );
        assert_eq!(result.0, "skipped", "{mode}: {result:?}");
        assert_eq!(first_calls.load(Ordering::SeqCst), 0);
        assert_eq!(open().attempts().count(), 0);
        return;
    }
    if legacy {
        let cut = Cut {
            target: Target {
                host: Host::ChatGptDesktop,
                execution_host: "local".into(),
                profile: home.canonicalize().unwrap().to_str().unwrap().into(),
                session: ID.into(),
                provider_thread: ID.into(),
                epoch: path.to_str().unwrap().into(),
                workspace: home.to_str().unwrap().into(),
            },
            old_turn: A.into(),
            host_item: None,
        };
        let mut l = open();
        let reserved = exec::reserve(
            &mut l,
            &old,
            cut,
            TurnCondition::SwitchInterrupted,
            "runtime",
            &format!("2730:{}:{}", log.len(), message_sha("继续")),
            &first.expected_account_key,
            "runtime",
            BASE + 37,
        )
        .unwrap()
        .unwrap();
        dispatch_reserved(&mut l, &reserved, &mut pipe, SOURCE, "继续", BASE + 37).unwrap();
    } else {
        assert_eq!(
            ctx.dispatch(
                &mut open(),
                &old,
                std::slice::from_mut(&mut pipe),
                BASE + 37
            ),
            if mode == "later_lost" {
                ("consumed", "admission_unknown")
            } else {
                ("consumed", "accepted")
            }
        );
    }
    assert_eq!(pipe.sends, 1);
    if mode.starts_with("pending_") {
        let _ = ctx.dispatch(
            &mut open(),
            &old,
            std::slice::from_mut(&mut pipe),
            BASE + 38,
        );
        assert_eq!(pipe.sends, 1);
        return;
    }
    assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    let attempt = || {
        open()
            .attempts()
            .find(|a| a.action().cut.old_turn == A)
            .unwrap()
            .clone()
    };
    let later = mode.starts_with("later_");
    let accepted = if later { PRIOR } else { B };
    if mode == "later_lost" {
        assert!(matches!(
            attempt().admission(),
            Some(Admission::Unknown { .. })
        ));
    } else {
        assert!(
            matches!(attempt().admission(),Some(Admission::Accepted{operation,..}) if operation==accepted)
        );
    }
    sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{ID}','{accepted}',3983,{START},NULL,'{accepted}','inProgress',NULL,NULL)"));
    assert_eq!(
        exec::single_successor(&home, &attempt().action().cut, 2730),
        Some(exec::Successor::Only(accepted.into()))
    );
    log+=&format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"thread_settings_applied\"}}}}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{accepted}\"}}}}\n");
    log += &filler.repeat(4);
    log += r#"{"type":"response_item","payload":{"role":"user","internal_chat_message_metadata_passthrough":{"content_item_kinds":["agents_md.instructions"]}}}"#;
    log += "\n";
    log += filler;
    let output=format!("<codex_delegation><source_thread_id>{SOURCE}</source_thread_id><input>继续</input></codex_delegation>");
    log += &format!(
        r#"{{"type":"response_item","payload":{{"type":"function_call_output","name":"send_message_to_thread","namespace":"codex_app","output":"{output}","internal_chat_message_metadata_passthrough":{{"turn_id":"{accepted}"}}}}}}
{{"type":"event_msg","payload":{{"type":"item_completed","item":{{"type":"FunctionCallOutput","output":"{output}"}}}}}}
"#
    );
    assert_eq!(log.lines().count(), 3992);
    fs::write(&path, &log).unwrap();
    let terminal = if mode == "later_lost" {
        State::Cancelled
    } else {
        State::Finished
    };
    assert_eq!(attempt().state(), terminal);
    assert!(open().consumed(&old));
    writer(&home, accepted, START + 20, 42);
    let stale = mode.starts_with("later_stale_started");
    let finished = mode.starts_with("later_finished");
    let meai = mode.starts_with("later_finished_meai");
    let recovery = mode.starts_with("later_finished_recover");
    if finished {
        sql(&home,HISTORY,&format!("UPDATE thread_turns SET status='completed',completed_at={} WHERE turn_id='{PRIOR}'",BASE+80));
    }
    if later {
        // A different user turn fails an hour later.
        if mode == "later_generation" || meai || recovery {
            let prior = credential_facts(store.auth_path()).unwrap();
            commit(
                &store,
                &prior,
                &[],
                BASE + 1000,
                "intermediate",
                "three",
                &CaptureAudit::default(),
            );
        }
        if mode == "later_finished_active" {
            sql(&home,HISTORY,&format!("UPDATE thread_turns SET status='inProgress',completed_at=NULL WHERE turn_id='{PRIOR}'"));
        } else if mode != "later_active" && !stale {
            let completed = if mode == "later_overlap" || mode == "later_finished_overlap" {
                BASE + 3600
            } else {
                BASE + 350
            };
            sql(&home,HISTORY,&format!("UPDATE thread_turns SET status='completed',completed_at={completed} WHERE turn_id='{PRIOR}'"));
        }
        if meai || recovery || stale {
            sql(
                &home,
                HISTORY,
                &format!(
                    "INSERT INTO thread_turns VALUES
                ('{ID}','{SOURCE}',3987,{},{},'{SOURCE}','failed',NULL,NULL),
                ('{ID}','{C}',3989,{},{},'{C}','completed',NULL,NULL)",
                    BASE + 400,
                    BASE + 510,
                    BASE + 700,
                    BASE + 800
                ),
            );
        }
        sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{ID}','{B}',3992,{},NULL,'{B}','inProgress',NULL,NULL)",BASE+3600));
        writer(&home, B, BASE + 3601, 42);
        log += &format!(
            r#"{{"type":"event_msg","payload":{{"type":"task_started","turn_id":"{B}"}}}}
{{"type":"response_item","payload":{{"role":"user","content":[{{"type":"input_text","text":"new task"}}]}}}}
"#
        );
    }
    // 03:09 -> 11:32. Leave the old inProgress row without an end timestamp.
    let end = if stale {
        START + (8 * 60 + 23) * 60
    } else if later {
        BASE + 3641
    } else {
        END
    };
    if meai || recovery {
        for i in 0..3 {
            let child = format!("ffff000{i}-1234-4567-8abc-000000000001");
            sql(&home,"state_5.sqlite",&format!("INSERT INTO threads VALUES('{child}','','',0,NULL,NULL,NULL,'subagent','vscode')"));
            sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{child}','{child}',4000,{}, {end},'{B}','failed',NULL,NULL)",BASE+3601));
        }
        log+=&format!(r#"{{"type":"event_msg","payload":{{"type":"item_completed","turn_id":"{B}","item":{{"type":"UserMessage"}}}}}}
"#).repeat(2);
    }
    log += &filler.repeat(58);
    log += r#"{"type":"event_msg","payload":{"type":"task_complete","duration_ms":1835530,"error":{"codex_error_info":"usage_limit_exceeded"}}}"#;
    log += "\n";
    fs::write(&path, &log).unwrap();
    sql(
        &home,
        HISTORY,
        &format!(
            r#"UPDATE thread_turns SET completed_at={end},duration_ms=1835530,status='failed',error_json='{{"codexErrorInfo":"usageLimitExceeded"}}' WHERE turn_id='{B}'"#
        ),
    );
    let prior = credential_facts(store.auth_path()).unwrap();
    if mode == "capture_conflict" {
        writer(&home, B, START + 21, 43);
    }
    let mut audit = CaptureAudit::default();
    if mode == "later_missing_offset" {
        fs::remove_file(&path).unwrap();
    }
    if mode == "later_pair" {
        let other = home.join("other.jsonl");
        fs::write(&other, log.replace(B, C).replace(ID, SECOND)).unwrap();
        sql(&home,"state_5.sqlite",&format!("INSERT INTO threads SELECT '{SECOND}',cwd,'{}',0,NULL,NULL,NULL,'user','vscode' FROM threads WHERE id='{ID}'",other.display()));
        sql(&home,HISTORY,&format!("INSERT INTO thread_turns SELECT '{SECOND}','{C}',rollout_ordinal,started_at,completed_at,'{C}',status,error_json,duration_ms FROM thread_turns WHERE turn_id='{B}'"));
        sql(&home,LOGS,&format!("INSERT INTO logs SELECT '{SECOND}',ts,target,replace(feedback_log_body,'{B}','{C}'),process_uuid FROM logs WHERE thread_id='{ID}' AND feedback_log_body LIKE '%{B}%'"));
    }
    let mut captured = capture_audited(false, &store, &Desktop, end + 1, &prior.digest, &mut audit);
    if mode == "later_pair" {
        assert_eq!(captured.len(), 2);
    } else if mode != "capture_conflict" {
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].str_at("turn_id"), Some(B));
    } else {
        assert!(captured.is_empty())
    }
    if mode == "later_missing_offset" {
        assert!(captured[0].get("desktop_failure_offset").is_none());
        fs::write(&path, &log).unwrap();
    }
    let pre = attempt();
    if recovery {
        // The failed automatic restart has no commit. Only the sealed
        // pre-stop snapshot survives for a same-target manual recovery.
        let pending = store.data_dir().join("pending-desktop-turns.json");
        let recipient = message_sha("one");
        pending_turn::save(&pending, &captured, &recipient, end + 1).unwrap();
        captured.clear();
        audit.events.retain(|(_, reason)| *reason != "captured");
        audit.add(ID, B, "owner_unverified");
        pending_turn::recover(
            &pending,
            &home,
            &mut captured,
            &prior.digest,
            &recipient,
            end + 3,
        );
        assert_eq!(captured.len(), 1);
    }
    if matches!(mode, "occupied" | "later_finished_occupied") {
        let mut claim = captured[0].clone();
        assert!(open()
            .append(
                &mut claim,
                nx_continuation::store::AppendMode::Claim,
                (end + 1) as f64
            )
            .unwrap());
    }
    if matches!(mode, "hidden" | "paused") {
        open()
            .transaction((end + 2) as f64, |l| {
                l.data
                    .get_mut("work")
                    .unwrap()
                    .get_mut(ID)
                    .unwrap()
                    .set(mode, true.into());
                Ok(())
            })
            .unwrap();
    }
    match mode {
        "later_finished_owner" => {
            captured[0].remove("desktop_writer_sha");
        }
        "later_finished_target" => {
            captured[0].set("desktop_cwd", home.join("other").to_str().unwrap().into())
        }
        "later_finished_host" => captured[0].set("route", "cli".into()),
        _ => {}
    }
    if matches!(mode, "generation" | "later_finished_generation") {
        captured[0].set("desktop_origin_fence", Json::Int(first.commit_fence + 1));
        captured[0].set("origin_auth_sha", "f".repeat(64).into());
    }
    if mode == "later_stale_started_other_route" {
        open()
            .transaction(end as f64, |l| {
                l.data
                    .get_mut("work")
                    .unwrap()
                    .get_mut(ID)
                    .unwrap()
                    .set("route", "orca".into());
                Ok(())
            })
            .unwrap();
    }
    let second = commit(
        &store,
        &prior,
        &captured,
        end + 4,
        if recovery {
            "manual-recovery"
        } else {
            "auto-limit"
        },
        "one",
        &audit,
    );
    if mode == "later_pair" {
        use std::cell::Cell;
        struct Pair<'a>(&'a Cell<[u8; 2]>, &'a Cell<[u8; 2]>);
        impl Bridge for Pair<'_> {
            fn mode(&self) -> Result<SendMode, Outcome> {
                Ok(SendMode::LocalChecks)
            }
            fn generation(&self) -> String {
                "pair".into()
            }
            fn request(&mut self, method: &str, params: Json) -> Option<Json> {
                assert_eq!(method, "tools/call");
                assert_eq!(params.str_at("threadId"), Some(SOURCE));
                let id = params.get("arguments")?.str_at("threadId")?;
                let (i, turn, state, next) = match id {
                    ID => (0, B, "idle", A),
                    SECOND => (1, C, "notLoaded", PRIOR),
                    _ => panic!("unexpected target"),
                };
                let read = params.str_at("tool") == Some("read_thread");
                let counts = if read { self.0 } else { self.1 };
                let mut n = counts.get();
                n[i] += 1;
                counts.set(n);
                let reply = if read {
                    Json::parse(&format!(r#"{{"thread":{{"id":"{id}","kind":"codex","status":{{"type":"{state}"}}}},"turns":[{{"id":"{turn}","status":"failed"}}]}}"#)).unwrap()
                } else {
                    assert_eq!(params.str_at("tool"), Some("send_message_to_thread"));
                    Json::object([("threadId", id.into()), ("turnId", next.into())])
                };
                Reply(Some(reply)).request(method, params)
            }
        }
        let (reads, sends) = (Cell::new([0; 2]), Cell::new([0; 2]));
        for tick in 0..=21 {
            clock.set(end + 5 + tick);
            let mut probes = 0;
            let deadline = poll_bridges(&store, &reader, &settings, &cancelled, &clock, |_, _| {
                probes += 1;
                if tick < 20 {
                    Err("timeout")
                } else {
                    Ok(vec![Pair(&reads, &sends)])
                }
            });
            assert_eq!(probes, usize::from(tick <= 20));
            assert_eq!(deadline > 0, tick < 20);
            assert_eq!(reads.get(), [u8::from(tick >= 20); 2]);
            assert_eq!(sends.get(), reads.get());
        }
        assert!(captured.iter().all(|row| open().consumed(row)));
        assert_eq!(
            open()
                .attempts()
                .filter(|a| a.state() == State::Finished)
                .count(),
            3
        );
        return;
    }
    if meai || recovery {
        assert_eq!(
            open()
                .data
                .get("local_decisions")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e.str_at("reason") == Some("latest_unavailable"))
                .count(),
            3
        );
        if meai {
            open()
                .transaction((end + 8) as f64, |l| {
                    let work = l.data.get_mut("work").unwrap();
                    for i in 0..4 {
                        let thread = format!("abcd000{i}-1234-4567-8abc-000000000000");
                        work.set(
                            &thread,
                            Json::object([
                                ("thread_id", thread.as_str().into()),
                                ("turn_id", thread.as_str().into()),
                                ("route", "orca".into()),
                                ("state", "delegated".into()),
                                ("reason", "owned_by_orca_native".into()),
                                ("operation_id", second.operation_id.as_str().into()),
                            ]),
                        );
                    }
                    Ok(())
                })
                .unwrap();
        }
    }
    let human = format!(
        r#"{{"type":"event_msg","payload":{{"type":"task_started","turn_id":"{C}"}}}}
{{"type":"response_item","payload":{{"role":"user","content":[{{"type":"input_text","text":"other"}}],"internal_chat_message_metadata_passthrough":{{"turn_id":"{C}","content_item_kinds":["user.text"]}}}}}}
{{"type":"event_msg","payload":{{"type":"item_completed","turn_id":"{C}","item":{{"type":"UserMessage"}}}}}}
"#
    );
    if matches!(mode, "later_finished_host" | "later_finished_occupied") {
        assert_eq!(open().work_rows()[0].str_at("turn_id"), Some(A), "{mode}");
        assert_eq!(attempt().state(), State::Finished);
        return;
    }
    if mode == "later_finished_cancel" {
        cancelled.store(true, Ordering::Release);
    }
    if mode == "later_expired" {
        assert_eq!(open().work_rows()[0].str_at("turn_id"), Some(B));
        assert_eq!(exec::expire_local(store.data_dir(), end + 310).unwrap(), 0);
        assert_eq!(open().work_rows()[0].str_at("state"), Some("retired"));
        assert_eq!(attempt(), pre);
        let start = end + 400;
        let finish = start + 30;
        let ordinal = log.lines().count();
        log += &human;
        log += r#"{"type":"event_msg","payload":{"type":"task_complete","error":{"codex_error_info":"usage_limit_exceeded"}}}"#;
        log.push('\n');
        fs::write(&path, log).unwrap();
        sql(
            &home,
            HISTORY,
            &format!(
                r#"INSERT INTO thread_turns VALUES('{ID}','{C}',{ordinal},{start},{finish},'{C}','failed','{{"codexErrorInfo":"usageLimitExceeded"}}',30000)"#
            ),
        );
        writer(&home, C, start + 1, 42);
        let prior = credential_facts(store.auth_path()).unwrap();
        let mut audit = CaptureAudit::default();
        let rows = capture_audited(
            false,
            &store,
            &Desktop,
            finish + 1,
            &prior.digest,
            &mut audit,
        );
        assert_eq!(rows.len(), 1);
        let third = commit(&store, &prior, &rows, finish + 4, "third", "three", &audit);
        let at = finish + 9;
        clock.set(at);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let mut pipe = Pipe {
            unlocked: None,
            schema: second_host,
            calls: &calls,
            mode,
            turn: C,
            sends: 0,
        };
        let review = Review {
            clock: &clock,
            store: &store,
            reader: &reader,
            settings: &settings,
            cancelled: &cancelled,
            fact: &third,
        };
        let row = open().work_rows().remove(0);
        let result = review.dispatch(&mut open(), &row, std::slice::from_mut(&mut pipe), at);
        assert_eq!(pipe.sends, 1, "{result:?}");
        review.dispatch(&mut open(), &row, std::slice::from_mut(&mut pipe), at);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(attempt(), pre);
        assert!(open().consumed(&old) && open().consumed(&rows[0]));
        return;
    }
    let mut at = end + 9;
    if stale
        || mode.starts_with("later_missing_thread_")
        || matches!(
            mode,
            "later_busy" | "later_newer" | "later_input" | "later_orca" | "later_missing_offset"
        )
    {
        if matches!(mode, "later_input" | "later_missing_offset") {
            fs::write(&path, format!("{log}{human}")).unwrap();
        }
        if mode == "later_orca" {
            let root = f.folder.join("orca");
            fs::create_dir_all(&root).unwrap();
            sql(&root,"agent-session-domain.db",&format!("CREATE TABLE journal_submission_attempts(codex_thread_id,codex_turn_id); INSERT INTO journal_submission_attempts VALUES('{ID}','{B}')"));
        }
        let calls = std::sync::atomic::AtomicUsize::new(0);
        clock.set(end + 17);
        for _ in 0..2 {
            let deadline = poll_bridges(&store, &reader, &settings, &cancelled, &clock, |_, _| {
                assert!(
                    !matches!(mode, "later_input" | "later_orca" | "later_missing_offset"),
                    "local conflict reached bridge discovery: {mode}"
                );
                Ok(vec![Pipe {
                    unlocked: Some(&store),
                    schema: second_host,
                    calls: &calls,
                    mode,
                    turn: B,
                    sends: 0,
                }])
            });
            assert_eq!(
                calls.load(Ordering::SeqCst),
                usize::from(stale),
                "send on the first ready poll, never on reopen: {mode}"
            );
            assert_eq!(attempt(), pre);
            assert!(open().consumed(&old));
            assert_eq!(open().consumed(&captured[0]), stale);
            if !stale {
                assert_eq!(deadline, 0, "{mode}");
                assert_eq!(open().work_rows()[0].str_at("state"), Some("retired"));
                if mode.starts_with("later_missing_thread_") {
                    assert_eq!(
                        open().work_rows()[0].str_at("reason"),
                        Some("desktop_not_ready")
                    );
                }
            }
        }
        return;
    }
    if mode.starts_with("later_timeout") || mode == "later_ack_lost" {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let connections = std::sync::atomic::AtomicUsize::new(0);
        let run = |timeout: bool, barrier: Option<&std::sync::Barrier>| {
            let local = OrcaRead::with_root(f.folder.join("orca"));
            poll_bridges(&store, &local, &settings, &cancelled, &clock, |_, _| {
                let index = connections.fetch_add(1, Ordering::SeqCst);
                if index < 3 {
                    return Err("timeout");
                }
                if let Some(barrier) = barrier {
                    barrier.wait();
                }
                // Probing for an unlocked store is meaningful only without
                // a competing poller legitimately taking that same lock.
                Ok(vec![TimedPipe {
                    clock: &clock,
                    index,
                    inner: Pipe {
                        unlocked: barrier.is_none().then_some(&store),
                        schema: second_host,
                        calls: &calls,
                        mode,
                        turn: B,
                        sends: 0,
                    },
                    reads: 0,
                    timeout,
                    lost: mode == "later_ack_lost",
                    budgets: 0,
                }])
            })
        };
        let current = || {
            open()
                .attempts()
                .find(|a| a.action().cut.old_turn == B)
                .unwrap()
                .clone()
        };
        for tick in 0..3 {
            clock.set(at + tick);
            run(true, None);
            assert_eq!(open().attempts().count(), 1);
        }
        clock.set(at + 3);
        let deadline = run(mode != "later_ack_lost", None);
        assert_eq!(attempt(), pre);
        let proof = current();
        if mode == "later_ack_lost" {
            assert_eq!(deadline, 0);
            assert_eq!(proof.state(), State::Cancelled);
            assert!(matches!(proof.admission(), Some(Admission::Unknown { .. })));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(proof.admission(), Some(&Admission::NotInvoked));
            assert!(proof.desktop_timeout_pending());
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            run(false, None);
            assert_eq!(connections.load(Ordering::SeqCst), 4);
            if mode == "later_timeout_backoff_input" {
                fs::write(&path, format!("{log}{human}")).unwrap();
                assert_eq!(run(false, None), 0);
                assert_eq!(current().state(), State::Cancelled);
                assert_eq!(connections.load(Ordering::SeqCst), 4);
                assert_eq!(calls.load(Ordering::SeqCst), 0);
                return;
            }
            clock.set(at + 5);
            match mode {
                "later_timeout_all" => {
                    run(true, None);
                    clock.set(at + 8);
                    run(true, None);
                    assert_eq!(connections.load(Ordering::SeqCst), 6);
                }
                "later_timeout_expired" => {
                    clock.set(end + 4 + BRIDGE_WINDOW);
                    assert_eq!(
                        exec::expire_local(store.data_dir(), end + 4 + BRIDGE_WINDOW).unwrap(),
                        0
                    );
                }
                "later_timeout_cancel" => cancelled.store(true, Ordering::Release),
                "later_timeout_generation" => {
                    auth(&store, "three", at + 4);
                }
                "later_timeout_writer" => writer(&home, B, end - 1, 43),
                "later_timeout_input" => {
                    fs::write(&path, format!("{log}{human}")).unwrap();
                }
                "later_timeout_race" => {
                    let gate = std::sync::Barrier::new(2);
                    std::thread::scope(|scope| {
                        let other = scope.spawn(|| run(false, Some(&gate)));
                        run(false, Some(&gate));
                        other.join().unwrap();
                    });
                    assert_eq!(calls.load(Ordering::SeqCst), 1);
                }
                "later_timeout_retry" => {
                    assert_eq!(run(false, None), 0);
                }
                _ => panic!(),
            }
        }
        run(false, None);
        run(false, None);
        assert_eq!(current().request().operation, proof.request().operation);
        assert_eq!(current().request().request, proof.request().request);
        let success = matches!(mode, "later_timeout_retry" | "later_timeout_race");
        if success {
            assert_eq!(current().state(), State::Finished);
            assert_ne!(current().runtime_generation(), proof.runtime_generation());
        } else if mode == "later_ack_lost" {
            assert_eq!(current(), proof);
        } else {
            assert_eq!(current().state(), State::Cancelled, "{mode}");
            if matches!(mode, "later_timeout_all" | "later_timeout_expired") {
                assert_eq!(
                    nx_continuation::presenter::attempt_row(&current()).str_at("note"),
                    Some("等待超时")
                );
            }
        }
        clock.set(end + 305);
        run(false, None);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            usize::from(success || mode == "later_ack_lost")
        );
        let timing = fs::read_to_string(store.data_dir().join("switch-timing.jsonl")).unwrap();
        assert!(![ID, B, SOURCE, "继续", "pipe-3"]
            .iter()
            .any(|s| timing.contains(s)));
        assert!(timing.contains("desktop_discovery") && timing.contains("desktop_read_refresh"));
        let events = timing
            .lines()
            .map(|s| Json::parse(s).unwrap())
            .filter(|e| e.str_at("turn") == Some(&message_sha(B)[..12]))
            .collect::<Vec<_>>();
        let sent = events
            .iter()
            .filter(|e| e.bool_at("invoked") == Some(true))
            .collect::<Vec<_>>();
        assert_eq!(sent.len(), usize::from(success || mode == "later_ack_lost"));
        assert_eq!(
            events
                .iter()
                .filter(|e| e.str_at("stage") == Some("desktop_discovery")
                    && e.str_at("reason") == Some("timeout"))
                .count(),
            3
        );
        if mode == "later_ack_lost" {
            assert_eq!(sent[0].str_at("reason"), Some("timeout"));
            assert_eq!(sent[0].bool_at("receipt"), Some(false));
        }
        return;
    }
    let reject = match mode {
        "later_finished_meai" | "later_finished_recover" => None,
        "later_finished_meai_input" | "later_finished_recover_input" => {
            log += &human;
            Some("rollout_changed")
        }
        "later_finished" => None,
        "later_finished_generation" => Some("origin_changed"),
        "later_finished_target" => Some("location_changed"),
        "later_finished_owner" => Some("writer_changed"),
        "later_finished_active" | "later_finished_overlap" => None,
        "later_finished_cancel" => Some("cancelled"),
        "after_begin_expired" => Some("expired"),
        "after_begin_changed" => Some("turn_changed"),
        "after_begin_input" => Some("rollout_changed"),
        "after_begin_lock" => Some("desktop_read_timeout"),
        "host_cas" => Some("admission_unknown"),
        "numeric_required" => Some("required_expected_turn_id_not_string"),
        "unsupported" => Some("send_parameters_unavailable"),
        "forged" | "delegation" | "duplicate" => {
            let output = log
                .lines()
                .find(|l| l.contains("function_call_output"))
                .unwrap()
                .to_owned();
            let output = if mode == "forged" {
                output.replace(SOURCE, C)
            } else {
                output
            };
            log += &(output + "\n").repeat(if mode == "duplicate" { 2 } else { 1 });
            Some("rollout_changed")
        }
        "input" => {
            log += &human;
            Some("rollout_changed")
        }
        "echo" => {
            log += human.lines().last().unwrap();
            log += "\n";
            Some("rollout_changed")
        }
        "multiple" => {
            sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{ID}','{C}',4052,{START},NULL,'{C}','inProgress',NULL,NULL)"));
            Some("turn_changed")
        }
        "writer" => {
            writer(&home, B, START + 22, 43);
            Some("writer_conflict")
        }
        "capture_conflict" => Some("writer_conflict"),
        "generation" => Some("origin_changed"),
        "hidden" | "paused" => Some("restricted"),
        "occupied" => Some("turn_claimed"),
        "changed" | "cold" => {
            if mode == "cold" {
                // 03:12:44 -> 11:19:17 cold start, followed by 13:04:48 manual input.
                assert_eq!(
                    exec::expire_local(store.data_dir(), END + 29193).unwrap(),
                    0
                );
                at = END + 35524;
            }
            log += &human;
            sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{ID}','{C}',4052,{at},NULL,'{C}','inProgress',NULL,NULL)"));
            Some(if mode == "cold" {
                "expired"
            } else {
                "turn_changed"
            })
        }
        "expired" => {
            at = END + 304;
            Some("expired")
        }
        "later_active" | "later_overlap" => None,
        "later_done" | "later_lost" | "later_generation" | "await" | "reconcile" | "verify"
        | "superseded" | "started" => None,
        _ => panic!("unexpected case"),
    };
    fs::write(&path, log).unwrap();
    let race = RaceClock {
        clock: &clock,
        folder: store.data_dir(),
        home: &home,
        rollout: &path,
        human: &human,
        mode,
        fired: AtomicBool::new(false),
    };
    let second_calls = std::sync::atomic::AtomicUsize::new(0);
    let dispatch = |barrier: Option<&std::sync::Barrier>| {
        let mut l = open();
        let row = l
            .work_rows()
            .into_iter()
            .find(|r| r.str_at("thread_id") == Some(ID))
            .unwrap();
        let mut pipe = Pipe {
            unlocked: None,
            schema: second_host,
            calls: &second_calls,
            mode,
            turn: B,
            sends: 0,
        };
        if let Some(barrier) = barrier {
            barrier.wait();
        }
        if matches_switch(&row, &second) {
            let local_reader = OrcaRead::with_root(f.folder.join("orca"));
            let outcome = Review {
                clock: &race,
                store: &store,
                reader: &local_reader,
                settings: &settings,
                cancelled: &cancelled,
                fact: &second,
            }
            .dispatch(&mut l, &row, std::slice::from_mut(&mut pipe), at);
            let mut batch = decision::Batch::new(&l.data);
            batch.push(&row, at, outcome);
            batch.flush(&mut l, at);
        }
        pipe.sends
    };
    clock.set(at);
    let barrier = std::sync::Barrier::new(2);
    let mut sends = if mode.starts_with("after_begin_") {
        let count = dispatch(None);
        assert!(race.fired.load(Ordering::SeqCst));
        count
    } else {
        std::thread::scope(|scope| {
            let peer = scope.spawn(|| dispatch(Some(&barrier)));
            dispatch(Some(&barrier)) + peer.join().unwrap()
        })
    };
    for _ in 0..2 {
        let before = second_calls.load(Ordering::SeqCst);
        poll_bridges(&store, &reader, &settings, &cancelled, &clock, |_, _| {
            Ok(vec![Pipe {
                unlocked: None,
                schema: second_host,
                calls: &second_calls,
                mode,
                turn: B,
                sends: 0,
            }])
        });
        sends += second_calls.load(Ordering::SeqCst) - before;
    }
    let l = open();
    let decisions = l.data.get("local_decisions").unwrap().as_array().unwrap();
    if meai || recovery {
        assert_eq!(attempt(), pre);
        assert_eq!(
            l.work_rows()
                .iter()
                .filter(|r| r.str_at("state") == Some("delegated"))
                .count(),
            if meai { 4 } else { 0 }
        );
        let mut details = l.work_rows();
        let count = details.len();
        decision::append_skipped_details(&l, &SwitchFact::from_switches(&l.data), &mut details);
        assert_eq!(details.len(), count);
    }
    let recorded = |phase: &str, reason: &str| {
        decisions.iter().any(|e| {
            e.str_at("turn") == Some(&B[..13])
                && e.str_at("phase") == Some(phase)
                && e.str_at("reason") == Some(reason)
        })
    };
    if let Some(reason) = reject {
        if finished {
            assert_eq!(attempt().state(), State::Finished);
        } else if later {
            assert_eq!(attempt(), pre);
            assert!(recorded("bind", "bound"));
        }
        assert_eq!(sends, 0, "case={mode}");
        assert_eq!(
            second_calls.load(Ordering::SeqCst),
            usize::from(mode == "host_cas"),
            "case={mode}"
        );
        assert!(
            decisions
                .iter()
                .any(|e| e.str_at("turn") == Some(&B[..13]) && e.str_at("reason") == Some(reason)),
            "missing {reason} for {mode}"
        );
        assert!(l.consumed(&old));
        if mode.starts_with("after_begin_") || mode == "host_cas" {
            assert_eq!(l.attempts().count(), 2);
            assert!(l.consumed(&captured[0]));
            if mode.starts_with("after_begin_") {
                assert_eq!(
                    l.attempts()
                        .find(|a| a.action().cut.old_turn == B)
                        .unwrap()
                        .state(),
                    if mode == "after_begin_lock" {
                        State::Ready
                    } else {
                        State::Cancelled
                    }
                );
            }
        } else {
            assert_eq!(l.attempts().count(), 1);
        }
        return;
    }
    if finished {
        assert_eq!(attempt().state(), State::Finished);
    } else if later {
        assert!(!recorded("bind", "work_conflict"));
        assert_eq!(attempt(), pre);
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    }
    assert_eq!(
        sends,
        1,
        "B dispatches, legacy={legacy}, mode={mode}, reasons={:?}",
        decisions
            .iter()
            .filter(|e| e.str_at("turn") == Some(&B[..13]))
            .filter_map(|e| e.str_at("reason"))
            .collect::<Vec<_>>()
    );
    assert_eq!(second_calls.load(Ordering::SeqCst), 1);
    assert!(recorded(
        "capture",
        if recovery {
            "owner_unverified"
        } else {
            "owner_verified"
        }
    ));
    assert!(recorded("bind", "bound"));
    let old_state = pre.state();
    assert!(decisions.iter().any(|e| e.str_at("turn") == Some(&B[..13])
        && e.str_at("phase") == Some("bind")
        && e.str_at("old_state") == Some(old_state.name())
        && e.str_at("result") == Some("queued")));
    assert!(recorded("dispatch", "accepted"));
    assert!(recorded("dispatch", "turn_claimed"));
    assert_eq!(open().attempts().count(), 2);
    assert!(open().consumed(&old) && open().consumed(&captured[0]));
    if recovery {
        let prior = credential_facts(store.auth_path()).unwrap();
        let mut audit = CaptureAudit::default();
        let rows = capture_audited(
            false,
            &store,
            &Desktop,
            end + 165,
            &prior.digest,
            &mut audit,
        );
        assert!(rows.is_empty());
        assert!(audit
            .events
            .iter()
            .any(|(r, reason)| r.str_at("turn_id") == Some(B) && *reason == "origin_changed"));
        let balance = commit(&store, &prior, &rows, end + 168, "balance", "two", &audit);
        assert!(balance.balance);
        clock.set(end + 175);
        poll_bridges::<Reply>(&store, &reader, &settings, &cancelled, &clock, |_, _| {
            panic!("cross-generation resend")
        });
        let ledger = open();
        assert_eq!(ledger.attempts().count(), 2);
        let mut details = ledger.work_rows();
        decision::append_skipped_details(
            &ledger,
            &SwitchFact::from_switches(&ledger.data),
            &mut details,
        );
        assert!(!details.iter().any(|r| r.contains_key("audit_cut")));
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
    }
    assert_eq!(attempt(), pre);
    assert_eq!(
        l.attempts()
            .find(|a| a.action().cut.old_turn == B)
            .unwrap()
            .state(),
        State::Finished
    );
}
#[test]
fn thread_not_loaded_and_foreground_share_one_discovery_and_send_on_first_ready_poll() {
    replay(false, "later_pair")
}
#[test]
fn native_two_tasks_receive_fresh_bounded_budgets() {
    replay(false, "budgets");
}
#[test]
fn native_retry_after_three_discovery_timeouts_and_restart() {
    replay(false, "later_timeout_retry");
}
#[test]
fn native_retry_exhaustion_and_window_expiry() {
    for mode in ["later_timeout_all", "later_timeout_expired"] {
        replay(false, mode);
    }
}
#[test]
fn native_retry_racing_pollers_share_one_proof() {
    replay(false, "later_timeout_race");
}
#[test]
fn native_retry_does_not_replay_a_lost_receipt() {
    replay(false, "later_ack_lost");
}
#[test]
fn native_retry_stops_on_input_cancel_generation_or_ownership_change() {
    for mode in [
        "later_timeout_input",
        "later_timeout_cancel",
        "later_timeout_generation",
        "later_timeout_writer",
    ] {
        replay(false, mode);
    }
}
#[test]
fn native_finished_meai_across_switches_and_delegates() {
    replay(false, "later_finished_meai");
    replay(false, "later_finished_meai_input");
}
#[test]
fn native_finished_recovered_after_rollback_then_balance() {
    replay(false, "later_finished_recover");
    replay(false, "later_finished_recover_input");
}
#[test]
fn stale_started_0309_does_not_delay_1132_usage_limit() {
    replay(false, "later_stale_started");
    replay(false, "later_stale_started_other_route");
}
#[test]
fn local_conflict_missing_offset() {
    replay(false, "later_missing_offset");
}
#[test]
fn local_conflict_during_backoff() {
    replay(false, "later_timeout_backoff_input");
}
#[test]
fn local_conflict_without_bridge() {
    for mode in ["later_input", "later_orca"] {
        replay(false, mode);
    }
}
#[test]
fn live_conflict_retires_immediately_without_a_claim() {
    for mode in ["later_busy", "later_newer"] {
        replay(false, mode);
    }
}
#[test]
fn native_finished_allows_distinct_later_failure_once() {
    replay(false, "later_finished");
    replay(false, "later_finished_active");
    replay(false, "later_finished_overlap");
}
#[test]
fn native_finished_rejects_unsafe_replacement() {
    for mode in [
        "owner",
        "target",
        "host",
        "occupied",
        "generation",
        "cancel",
    ] {
        replay(false, &format!("later_finished_{mode}"));
    }
}
#[test]
fn terminal_receipt_does_not_block_later_user_turn() {
    for legacy in [true, false] {
        replay(legacy, "later_done");
        replay(legacy, "later_active");
        replay(legacy, "later_generation");
        replay(legacy, "later_lost");
        replay(legacy, "later_overlap");
    }
}
#[test]
fn accepted_send_allows_next_limit() {
    replay(false, "await")
}
#[test]
fn accepted_send_allows_next_limit_after_reopen() {
    replay(false, "reconcile")
}
#[test]
fn legacy_double_switch() {
    replay(true, "verify")
}
#[test]
fn sourced_double_switch() {
    replay(false, "verify");
    replay(false, "started")
}

#[test]
fn legacy_accepted_keeps_claim() {
    replay(true, "superseded")
}
#[test]
fn independent_failure_rejects_conflicting_inputs() {
    for case in [
        "input",
        "echo",
        "multiple",
        "changed",
        "delegation",
        "forged",
        "duplicate",
    ] {
        replay(false, case);
    }
    replay(true, "forged");
}
#[test]
fn independent_failure_rejects_stale_or_occupied_targets() {
    for case in [
        "writer",
        "capture_conflict",
        "generation",
        "hidden",
        "paused",
        "occupied",
        "expired",
        "cold",
    ] {
        replay(false, case);
    }
}
#[test]
fn diagnostics_are_bounded_and_do_not_copy_sensitive_fields() {
    let mut data = Json::Object(vec![]);
    let secret = "private.example.invalid";
    let row = Json::object([
        ("thread_id", ID.into()),
        ("turn_id", secret.into()),
        ("state", secret.into()),
        ("title", secret.into()),
        ("token", secret.into()),
    ]);
    for at in 0..310 {
        decision::record(
            &mut data,
            &row,
            secret,
            at,
            "bind",
            decision::state(&row),
            skip("invalid_turn"),
        );
    }
    let events = data.get("local_decisions").unwrap().as_array().unwrap();
    assert_eq!(events.len(), 256);
    assert_eq!(events[0].int_at("at"), Some(54));
    let encoded = data.to_compact().unwrap();
    assert!(!encoded.contains(secret) && !encoded.contains(ID));
}

#[test]
fn stale_local_probe_under_final_locks_never_sends() {
    replay_hosts(
        false,
        "after_begin_lock",
        Schema::Installed,
        Schema::Installed,
    );
}
#[test]
fn not_loaded_missing_thread_identity_retires_on_first_poll() {
    for mode in ["later_missing_thread_id", "later_missing_thread_kind"] {
        replay_hosts(false, mode, Schema::Installed, Schema::Installed);
    }
}
#[test]
fn dispatching_rechecks_expiry() {
    replay(false, "after_begin_expired")
}
#[test]
fn dispatching_rechecks_new_turn() {
    replay(false, "after_begin_changed")
}
#[test]
fn dispatching_rechecks_rollout_before_history() {
    replay(false, "after_begin_input")
}
#[test]
fn host_conditional_send_rejects_new_turn() {
    replay(false, "host_cas")
}
#[test]
fn interrupted_turn_never_sends_after_conflict_completion_stop_or_user_input() {
    for mode in [
        "late_writer_conflict",
        "manual_user_input",
        "manual_finished",
        "manual_stopped",
    ] {
        replay_hosts(false, mode, Schema::Installed, Schema::Installed);
    }
}

#[test]
fn strict_object_first_resume_omits_turn_precondition() {
    replay_hosts(false, "verify", Schema::Installed, Schema::Conditional);
}
#[test]
fn strict_object_second_limit_sends_once_and_keeps_final_guards() {
    // Start with a conditional sender so a failure of the first-send compatibility
    // test cannot mask an independent B regression.
    replay_hosts(false, "reconcile", Schema::Conditional, Schema::Installed);
    for mode in [
        "await",
        "after_begin_changed",
        "after_begin_expired",
        "after_begin_input",
    ] {
        replay_hosts(false, mode, Schema::Installed, Schema::Installed);
    }
}
#[test]
fn required_numeric_turn_does_not_reserve() {
    replay(false, "numeric_required")
}

#[test]
fn unsupported_host_does_not_reserve() {
    replay(false, "unsupported")
}
#[test]
fn repeated_257_decisions_do_not_rewrite_projection() {
    let f = Fixture::new(Host::ChatGptDesktop);
    let mut l = f.open();
    let rows = (0..257)
        .map(|i| {
            Json::object([
                (
                    "thread_id",
                    format!("{i:08x}-1234-4567-8abc-000000000000").into(),
                ),
                ("turn_id", B.into()),
                ("state", "queued".into()),
                ("operation_id", "op".into()),
            ])
        })
        .collect::<Vec<_>>();
    let mut scan = |at, changed| {
        let mut batch = decision::Batch::new(&l.data);
        let mut writes = 0;
        for (i, row) in rows.iter().enumerate() {
            let before = fs::read(&l.path).unwrap();
            let outcome = if Some(i) == changed {
                skip("turn_changed")
            } else {
                wait("guard_changed")
            };
            batch.push(row, at, outcome);
            writes += usize::from(before != fs::read(&l.path).unwrap());
        }
        let before = fs::read(&l.path).unwrap();
        batch.flush(&mut l, at);
        writes + usize::from(before != fs::read(&l.path).unwrap())
    };
    assert_eq!((scan(10, None), scan(11, None)), (1, 0));
    // A changed outcome must not start a one-eviction-per-poll cascade.
    assert_eq!((scan(12, Some(100)), scan(13, Some(100))), (1, 0));
    assert_eq!((scan(14, Some(0)), scan(15, Some(0))), (1, 0));
    let disk = f.open();
    assert_eq!(
        disk.data
            .get("local_decisions")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        256
    );
}

#[test]
fn catalog_requires_send_arguments_but_not_a_turn_precondition() {
    let mut doc = Schema::Installed.catalog();
    assert_eq!(bridge_capability(&doc), (true, true));
    assert_eq!(send_mode(&doc), Ok(SendMode::LocalChecks));
    let mut enhanced = Schema::Conditional.catalog();
    assert_eq!(bridge_capability(&enhanced), (true, true));
    assert_eq!(send_mode(&enhanced), Ok(SendMode::ExpectedTurn));
    send_properties(&mut enhanced).set("expectedTurnId", Json::object([("type", "number".into())]));
    assert_eq!(send_mode(&enhanced), Ok(SendMode::LocalChecks));
    require_turn(&mut enhanced);
    assert_eq!(
        send_mode(&enhanced),
        Err(skip("required_expected_turn_id_not_string"))
    );
    assert_eq!(bridge_capability(&enhanced), (true, false));
    send_properties(&mut doc).remove("threadId");
    assert_eq!(bridge_capability(&doc), (true, false));
    assert_eq!(send_mode(&doc), Err(skip("send_parameters_unavailable")));
    doc.get_mut("tools").unwrap().as_array_mut().unwrap().pop();
    assert_eq!(bridge_capability(&doc), (false, false));
    assert_eq!(send_mode(&doc), Err(skip("send_tool_unavailable")));
}

#[test]
fn pending_turn_after_recovery() {
    replay(false, "pending_recovery");
}
#[test]
fn pending_turn_after_300_seconds() {
    replay(false, "pending_long");
}

#[test]
fn pending_turn_rejects_different_recipient() {
    replay(false, "pending_cross");
}

#[test]
fn pending_turn_rejects_different_recipient_after_300_seconds() {
    replay(false, "pending_cross_long");
}

#[test]
fn lineage_mixed_hosts_do_not_retry_or_report_orca() {
    let (fixture, store) = login_fixture(Some(BASE - 100));
    let home = fixture.folder.join("home");
    let origin = credential_facts(store.auth_path()).unwrap();
    sql(&home,"state_5.sqlite","CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source)");
    sql(&home,HISTORY,"CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status,error_json)");
    sql(
        &home,
        LOGS,
        "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
    );
    let fact = SwitchFact::from_switches(&fixture.open().data).remove(0);
    struct Routed(OrcaRead, windows::lineage_tests::Tree);
    impl ProcessPort for Routed {
        fn orca_submission(&self, id: &str, turn: &str) -> Option<bool> {
            orca_submission(&self.0, id, turn)
        }
        fn desktop_turn_live(
            &self,
            id: &str,
            turn: &str,
            writer: Option<u32>,
            started: i64,
            deadline: std::time::Instant,
        ) -> Result<(), &'static str> {
            assert_eq!(id, ID);
            assert_eq!(writer, Some(self.1.writer));
            self.1.live_turn(&self.0, id, turn, started, deadline)
        }
        fn chatgpt_running(&self) -> Result<bool, PortError> {
            Ok(true)
        }
        fn running_names(&self) -> Result<Vec<String>, PortError> {
            Ok(vec![])
        }
    }
    sql(&home,"agent-session-domain.db",&format!("CREATE TABLE journal_submission_attempts(codex_thread_id,codex_turn_id);
        INSERT INTO journal_submission_attempts VALUES('{B}','{A}'),('{C}','{A}'),('{SOURCE}','{A}'),('{ID}','{C}')"));
    let routed = Routed(
        OrcaRead::with_root(home.clone()),
        windows::lineage_tests::Tree::new(),
    );
    // Enumerate all 4! orders, including the missing Orca writer last.
    for index in 0..24 {
        sql(&home, HISTORY, "DELETE FROM thread_turns");
        sql(&home, LOGS, "DELETE FROM logs");
        sql(&home, "state_5.sqlite", "DELETE FROM threads");
        let mut ids = [B, C, SOURCE, ID];
        let mut order = index;
        for size in (2..=4).rev() {
            ids.swap(size - 1, order % size);
            order /= size;
        }
        for id in ids {
            let host = if id == ID {
                "Codex Desktop"
            } else {
                "orca_desktop"
            };
            sql(
                &home,
                "state_5.sqlite",
                &format!(
                    "INSERT INTO threads VALUES('{id}','{host}',0,NULL,NULL,NULL,'user','vscode')"
                ),
            );
            sql(&home,HISTORY,&format!("INSERT INTO thread_turns VALUES('{id}','{A}',1,{},NULL,'{A}','inProgress',NULL)",BASE-30));
            if id != SOURCE {
                let pid = if id == ID { 42 } else { 43 };
                sql(
                    &home,
                    LOGS,
                    &format!(
                        r#"INSERT INTO logs VALUES('{id}',{},'codex_core::session::turn','submission.id="{A}"','pid:{pid}:{SOURCE}')"#,
                        BASE - 29
                    ),
                );
            }
        }
        let mut audit = CaptureAudit {
            deadline: Some(std::time::Instant::now() + Duration::from_secs(2)),
            ..Default::default()
        };
        let rows = capture_audited(true, &store, &Desktop, BASE, &origin.digest, &mut audit);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].str_at("thread_id"), Some(ID));
        let mut data = Json::Object(vec![]);
        audit.commit(&mut data, &rows, &fact, BASE as f64, true);
        assert!(
            decision::skipped_reasons(&data, &fact.operation_id, &Default::default()).is_empty()
        );
        assert_eq!(audit.events.len(), 1);
        sql(
            &home,
            LOGS,
            &format!(
                "UPDATE logs SET process_uuid='pid:{}:{SOURCE}' WHERE thread_id='{ID}'",
                routed.1.writer
            ),
        );
        let clock = crate::ports::FakeClock::new(BASE);
        let (rows, _) = manual_capture(&store, &routed, &clock, &origin.digest, true, &mut audit);
        assert_eq!(rows.len(), 1);
        assert_eq!(audit.events.len(), 1);
        assert_eq!(crate::ports::Clock::monotonic_ms(&clock), 0);
    }
}

#[test]
fn r2_expired_middle_v1() {
    replay(true, "later_expired");
}
#[test]
fn r2_expired_middle_v2() {
    replay(false, "later_expired");
}

fn cli_capture(manual: bool, pid: Option<u32>) {
    let (f, store) = login_fixture(Some(BASE - 100));
    let home = f.folder.join("home");
    let origin = credential_facts(store.auth_path()).unwrap();
    sql(&home,"state_5.sqlite",&format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source);
        INSERT INTO threads VALUES('{ID}','codex_cli_rs',0,NULL,NULL,NULL,'user','cli')"));
    sql(
        &home,
        HISTORY,
        &format!(
            r#"CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status,error_json);
        INSERT INTO thread_turns VALUES('{ID}','{A}',1,{},{},'{A}','{}','{{"codexErrorInfo":"usageLimitExceeded"}}')"#,
            BASE - 30,
            if manual {
                "NULL".into()
            } else {
                (BASE - 1).to_string()
            },
            if manual { "inProgress" } else { "failed" }
        ),
    );
    sql(
        &home,
        LOGS,
        "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
    );
    if let Some(pid) = pid {
        writer(&home, A, BASE - 29, pid);
    }
    let mut audit = CaptureAudit {
        deadline: Some(std::time::Instant::now() + Duration::from_secs(2)),
        ..Default::default()
    };
    let rows = capture_audited(manual, &store, &Desktop, BASE, &origin.digest, &mut audit);
    assert_eq!(rows.len(), usize::from(pid == Some(42)));
    assert_eq!(audit.events.len(), rows.len(), "{:?}", audit.events);
}
#[test]
fn r2_cli_missing() {
    cli_capture(false, None);
}
#[test]
fn r2_cli_other() {
    cli_capture(false, Some(43));
}
#[test]
fn r2_cli_running() {
    cli_capture(true, None);
    cli_capture(true, Some(43));
    cli_capture(true, Some(42));
}
