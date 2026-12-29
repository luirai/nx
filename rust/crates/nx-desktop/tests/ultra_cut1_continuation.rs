#![cfg(windows)]

use nx_continuation::{
    store::ContinuationStore,
    switch::{dispatch_fence_guard, ready_account},
    SwitchFact,
};
use nx_desktop::{
    account_switch::{AccountSwitch, StoreSwitchIo, SwitchRequest},
    login::{CancelFlag, CandidateVerifier, LoginEngine},
    ports::{DesktopExitCheck, FakeClock, FakeProcess, PortError, ProcessPort},
    vault_store::Store,
};
use nx_vault::{credential::credential_facts, json::Json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

struct Fixture(PathBuf, Store);
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn auth(user: &str, workspace: &str, token: &str) -> Vec<u8> {
    let payload = nx_vault::base64::encode_url_nopad(
        format!(r#"{{"email":"{user}@example.invalid","sub":"{user}"}}"#).as_bytes(),
    );
    format!(r#"{{"tokens":{{"id_token":"e30.{payload}.fixture","account_id":"{workspace}","access_token":"{token}","refresh_token":"r-{token}"}}}}"#).into_bytes()
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(nx_vault::random_hex(12));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let store = Store::new(root.join("root"), home).unwrap();
        store.ensure_layout().unwrap();
        store.write_live_raw(&auth("a", "one", "old")).unwrap();
        store
            .write_snapshot("b@example.invalid", &auth("b", "two", "new"))
            .unwrap();
        Self(root, store)
    }
    fn switch(&self, process: &dyn ProcessPort) -> SwitchFact {
        let mut request = SwitchRequest::manual("b@example.invalid");
        request.task_continuation = true;
        let outcome = AccountSwitch::new(
            &self.1,
            process,
            &FakeClock::new(1_700_000_000),
            &StoreSwitchIo,
        )
        .execute(&request)
        .unwrap();
        assert!(outcome.committed);
        let ledger = ContinuationStore::open(self.1.data_dir(), 1_700_000_000.).unwrap();
        let mut facts = SwitchFact::from_switches(&ledger.data);
        assert_eq!(facts.len(), 1);
        let fact = facts.pop().unwrap();
        assert_eq!(Some(&fact.operation_id), outcome.operation_id.as_ref());
        assert_eq!(self.1.read_live_raw().unwrap(), auth("b", "two", "new"));
        fact
    }
}
#[test]
fn ultra_cut1_probe_or_stop_failure_blocks_publication_only_before_commit() {
    struct Orphan(std::rc::Rc<std::cell::Cell<bool>>);
    impl ProcessPort for Orphan {
        fn running_names(&self) -> Result<Vec<String>, PortError> {
            Ok(vec![])
        }
        fn chatgpt_running(&self) -> Result<bool, PortError> {
            Ok(!self.0.get())
        }
        fn pin_desktop_writers(&self) -> Result<Option<DesktopExitCheck>, PortError> {
            let stopped = self.0.clone();
            assert!(!stopped.get());
            Ok(Some(Box::new(move || {
                assert!(stopped.get());
                Err(PortError::Timeout) // The original child is still alive.
            })))
        }
        fn stop_desktop(&self) -> Result<(), PortError> {
            self.0.set(true);
            Ok(())
        }
    }
    let orphan = Orphan(Default::default());
    let failed = FakeProcess::new(true);
    failed.push_stop_result(Err(PortError::Unavailable));
    let unknown = nx_desktop::ports::UnavailableProcess;
    for process in [&unknown as &dyn ProcessPort, &failed, &orphan] {
        let f = Fixture::new();
        let outcome = AccountSwitch::new(
            &f.1,
            process,
            &FakeClock::new(1_700_000_000),
            &StoreSwitchIo,
        )
        .execute(&SwitchRequest::manual("b@example.invalid"));
        assert!(outcome.is_err());
        assert_eq!(f.1.read_live_raw().unwrap(), auth("a", "one", "old"));
        let ledger = ContinuationStore::open(f.1.data_dir(), 1_700_000_000.).unwrap();
        assert!(SwitchFact::from_switches(&ledger.data).is_empty());
    }
    assert!(orphan.0.get());
    assert_eq!(failed.stop_calls(), 1);
    let process = FakeProcess::new(true);
    process.push_start_result(false);
    Fixture::new().switch(&process);
}
#[test]
fn ultra_cut1_dispatch_accepts_rotation_and_rejects_workspace_or_operation_change() {
    let f = Fixture::new();
    let fact = f.switch(&FakeProcess::new(false));
    let mut row = Json::object([
        ("route", "desktop".into()),
        ("failure_kind", "usage_limit".into()),
    ]);
    ready_account(&mut row, &fact, fact.switch_at);
    let check = |row: &Json| {
        dispatch_fence_guard(
            row,
            credential_facts(f.1.auth_path()).as_ref(),
            Some(&fact.target),
            std::slice::from_ref(&fact),
        )
    };
    f.1.write_live_raw(&auth("b", "two", "rotated")).unwrap();
    fs::File::options()
        .write(true)
        .open(f.1.auth_path())
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(fact.commit_fence as u64 + 5000))
        .unwrap();
    let latest = credential_facts(f.1.auth_path()).unwrap();
    assert_ne!(latest.digest, fact.target_auth_sha);
    assert_ne!(latest.mtime_ms(), fact.commit_fence);
    check(&row).unwrap();
    for token in ["id_token", "access_token"] {
        let mut invalid = Json::parse_bytes(&auth("b", "two", "rotated")).unwrap();
        let claims = nx_vault::base64::encode_url_nopad(br#"{"email":"b@example.invalid","sub":"b","https://api.openai.com/auth":{"chatgpt_account_id":"other"}}"#);
        invalid
            .get_mut("tokens")
            .unwrap()
            .set(token, format!("e30.{claims}.fixture").into());
        f.1.write_live_raw(&invalid.to_bytes().unwrap()).unwrap();
        assert!(check(&row).is_err());
    }
    let mut conflicting = Json::parse_bytes(&auth("b", "two", "rotated")).unwrap();
    let tokens = conflicting.get_mut("tokens").unwrap();
    for (token, org) in [("id_token", "first"), ("access_token", "second")] {
        let claims = nx_vault::base64::encode_url_nopad(format!(
            r#"{{"email":"b@example.invalid","sub":"b","https://api.openai.com/auth":{{"chatgpt_account_id":"two","organization_id":"{org}"}}}}"#
        ).as_bytes());
        tokens.set(token, format!("e30.{claims}.fixture").into());
    }
    f.1.write_live_raw(&conflicting.to_bytes().unwrap())
        .unwrap();
    assert!(check(&row).is_err());
    f.1.write_live_raw(&auth("b", "two", "rotated")).unwrap();
    let mut stale = row.clone();
    stale.set("operation_id", "other".into());
    assert!(check(&stale).is_err());
    for bytes in [
        auth("b", "three", "other"),
        auth("a", "one", "old"),
        b"{}".to_vec(),
    ] {
        f.1.write_live_raw(&bytes).unwrap();
        assert!(check(&row).is_err());
    }
}

struct Verified;
impl CandidateVerifier for Verified {
    fn verify_candidate(&self, _: &str, _: &str, _: &[u8], _: &CancelFlag) -> Json {
        Json::object([
            ("ok", true.into()),
            ("identity_verified", true.into()),
            ("windows", Json::Array(vec![Json::Null])),
        ])
    }
    fn record_login(&self, _: &str, _: &[u8], _: &Json) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn ultra_cut1_reauth_respects_external_lock_and_live_rotation() {
    let f = Fixture::new();
    let store = &f.1;
    let email = "a@example.invalid";
    let initial = store.read_live_raw().unwrap();
    store.write_snapshot(email, &initial).unwrap();
    store.activate_account(email).unwrap();
    let process = FakeProcess::new(false);
    let clock = FakeClock::new(1_700_000_000);
    let engine = LoginEngine::new(store, &process, &clock);
    let mut flow = engine.prepare_reauth(email, false).unwrap();
    flow.set_live_raw(initial);
    let lock = fs::File::create(store.codex_home().join("auth.lock")).unwrap();
    lock.try_lock().unwrap();
    let rotated = auth("a", "one", "rotated");
    store.write_live_raw(&rotated).unwrap();
    let busy = engine.finish(&mut flow, &Verified);
    assert_eq!(busy.str_at("error_code"), Some("lock_busy"));
    assert_eq!(busy.bool_at("retryable"), Some(true));
    assert_eq!(store.read_live_raw().unwrap(), rotated);
    drop(lock);
    let result = engine.finish(&mut flow, &Verified);
    assert_eq!(result.bool_at("updated"), Some(true), "{result:?}");
    assert_eq!(store.read_live_raw().unwrap(), rotated);
    assert_eq!(store.read_snapshot(email).unwrap(), rotated);
}

#[test]
fn ultra_cut1_live_sample_before_prepare_never_overwrites_rotation_but_oauth_can() {
    let f = Fixture::new();
    let store = &f.1;
    let email = "a@example.invalid";
    let sample = store.read_live_raw().unwrap();
    store.write_snapshot(email, &sample).unwrap();
    store.activate_account(email).unwrap();
    let process = FakeProcess::new(false);
    let clock = FakeClock::new(1_700_000_000);
    let engine = LoginEngine::new(store, &process, &clock);
    let rotated = auth("a", "one", "rotated");
    store.write_live_raw(&rotated).unwrap();
    let mut sync = engine.prepare_reauth(email, false).unwrap();
    sync.set_live_raw(sample);
    assert_eq!(
        engine.finish(&mut sync, &Verified).bool_at("updated"),
        Some(true)
    );
    assert_eq!(store.read_live_raw().unwrap(), rotated);
    assert_eq!(store.read_snapshot(email).unwrap(), rotated);
    let mut oauth = engine.prepare_reauth(email, false).unwrap();
    let grant = auth("a", "one", "grant");
    oauth.set_raw(grant.clone());
    store
        .write_live_raw(&auth("a", "one", "rotated-again"))
        .unwrap();
    assert_eq!(
        engine.finish(&mut oauth, &Verified).bool_at("updated"),
        Some(true)
    );
    assert_eq!(store.read_live_raw().unwrap(), grant);
    assert_eq!(store.read_snapshot(email).unwrap(), grant);
}

fn sql(home: &Path, name: &str, sql: &str) {
    use std::{
        ffi::{c_char, c_void, CString},
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    #[link(name = "winsqlite3")]
    extern "C" {
        fn sqlite3_open16(path: *const u16, db: *mut *mut c_void) -> i32;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            callback: *const c_void,
            data: *mut c_void,
            error: *mut *mut c_char,
        ) -> i32;
        fn sqlite3_close(db: *mut c_void) -> i32;
    }

    let path: Vec<_> = home
        .join(name)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let sql = CString::new(sql).unwrap();
    let mut db = null_mut();
    // SAFETY: both strings are terminated and SQLite takes ownership only of its database handle.
    unsafe {
        assert_eq!(sqlite3_open16(path.as_ptr(), &mut db), 0);
        let result = sqlite3_exec(db, sql.as_ptr(), null(), null_mut(), null_mut());
        assert_eq!(sqlite3_close(db), 0);
        assert_eq!(result, 0);
    }
}

const THREAD: &str = "aaaaaaaa-1111-2222-3333-444444444444";
const TURN: &str = "bbbbbbbb-1111-2222-3333-444444444444";

struct Desktop<'a> {
    home: &'a Path,
    lag: &'static str,
    probes: std::cell::Cell<usize>,
    stopped: std::cell::Cell<bool>,
}
impl Desktop<'_> {
    fn log_writer(&self) {
        sql(
            self.home,
            "logs_2.sqlite",
            &format!(
                r#"INSERT INTO logs VALUES('{THREAD}',1699999998,'codex_core::session::turn','submission.id="{TURN}"','pid:42:{THREAD}')"#
            ),
        );
    }
}

impl ProcessPort for Desktop<'_> {
    fn running_names(&self) -> Result<Vec<String>, PortError> {
        Ok(vec![])
    }
    fn chatgpt_running(&self) -> Result<bool, PortError> {
        Ok(!self.stopped.get())
    }
    fn stop_desktop(&self) -> Result<(), PortError> {
        self.stopped.set(true);
        Ok(())
    }
    fn desktop_writer_generations(
        &self,
        _: &str,
        _: &str,
        _: i64,
        _: bool,
        _: std::time::Instant,
    ) -> Vec<(u32, i64)> {
        assert!(!self.stopped.get());
        vec![(42, 1_699_999_980_000)]
    }
    fn can_handoff_desktop(&self, _: &Store, _: i64, rows: &[Json]) -> bool {
        rows.len() == 1
    }
    fn desktop_turn_owner(&self, pid: u32, _: i64, thread: &str, turn: &str) -> bool {
        (pid, thread, turn) == (42, THREAD, TURN)
    }
    fn desktop_turn_live(
        &self,
        thread: &str,
        turn: &str,
        writer: Option<u32>,
        _: i64,
        _: std::time::Instant,
    ) -> Result<(), &'static str> {
        assert_eq!((thread, turn), (THREAD, TURN));
        self.probes.set(self.probes.get() + 1);
        if self.lag == "writer_missing" && writer.is_none() {
            if self.probes.get() == 2 {
                self.log_writer();
            }
            return Ok(());
        }
        assert_eq!(writer, Some(42));
        if matches!(self.lag, "response_shape" | "unknown_read") && self.probes.get() < 5 {
            return Err("owner_unverified");
        }
        if self.lag == "persistent" {
            return Err("owner_unverified");
        }
        if self.probes.get() == 1 || self.probes.get() == 5 {
            return Err(self.lag);
        }
        Ok(())
    }
}

fn retry_capture(lag: &'static str) {
    let f = Fixture::new();
    let home = f.1.codex_home();
    sql(home, "state_5.sqlite",&format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source);
    INSERT INTO threads VALUES('{THREAD}','Codex Desktop',0,NULL,NULL,NULL,'user','vscode')"));
    sql(home,"thread_history_1.sqlite",&format!("CREATE TABLE thread_turns(thread_id,turn_id,started_at,completed_at,error_json,status,rollout_ordinal,root_turn_id);
    INSERT INTO thread_turns VALUES('{THREAD}','{TURN}',1699999990,NULL,NULL,'inProgress',1,'{TURN}')"));
    sql(
        home,
        "logs_2.sqlite",
        "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
    );
    let desktop = Desktop {
        home,
        lag,
        probes: std::cell::Cell::new(0),
        stopped: std::cell::Cell::new(false),
    };
    if lag != "writer_missing" {
        desktop.log_writer();
    }
    let fact = f.switch(&desktop);
    assert!(desktop.probes.get() >= 2);
    let ledger = ContinuationStore::open(f.1.data_dir(), fact.switch_at).unwrap();
    let row = ledger.data.get_path(&["work", THREAD]).unwrap();
    let persistent = matches!(lag, "persistent" | "response_shape" | "unknown_read");
    if persistent {
        assert_eq!(desktop.probes.get(), 5);
    }
    let lag = if persistent { "owner_unverified" } else { lag };
    assert_eq!(row.str_at("state"), Some("queued"));
    assert_eq!(
        row.str_at("desktop_proof"),
        Some(if persistent {
            "pending_owner"
        } else {
            "submission_process_v1"
        })
    );
    assert_eq!(row.str_at("turn_id"), Some(TURN));
    assert_eq!(row.str_at("operation_id"), Some(fact.operation_id.as_str()));
    let events = ledger
        .data
        .get("local_decisions")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(events
        .iter()
        .any(|e| e.str_at("reason") == Some(lag) && e.str_at("result") == Some("pending_verify")));
    assert!(!events
        .iter()
        .any(|e| e.str_at("reason") == Some(lag) && e.str_at("result") == Some("skipped")));
}

#[test]
fn r3_final_read_error_keeps_unverified_owner() {
    retry_capture("response_shape");
    retry_capture("unknown_read");
}

#[test]
fn r3_preserved_mtime_cannot_assign_a_failure_to_external_b_on_switch_to_c() {
    preserved_mtime_after_failure(true);
}

#[test]
fn first_switch_cannot_assign_a_failure_to_external_b_with_preserved_mtime() {
    preserved_mtime_after_failure(false);
}

fn preserved_mtime_after_failure(publish_a: bool) {
    let f = Fixture::new();
    let store = &f.1;
    let a = auth("a", "one", "old");
    let b = auth("b", "two", "new");
    store.write_snapshot("a@example.invalid", &a).unwrap();
    store
        .write_snapshot("c@example.invalid", &auth("c", "three", "next"))
        .unwrap();
    let start = if publish_a {
        store.write_live_raw(&b).unwrap();
        let mut request = SwitchRequest::manual("a@example.invalid");
        request.task_continuation = true;
        let previous = AccountSwitch::new(
            store,
            &FakeProcess::new(false),
            &FakeClock::new(1_700_000_000),
            &StoreSwitchIo,
        )
        .execute(&request)
        .unwrap();
        previous.commit_fence.unwrap() / 1000 + 2
    } else {
        fs::File::options()
            .write(true)
            .open(store.auth_path())
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        1_700_000_002
    };
    let stamp = fs::metadata(store.auth_path()).unwrap().modified().unwrap();
    let end = start + 1;
    let home = store.codex_home();
    sql(home, "state_5.sqlite",&format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source);
    INSERT INTO threads VALUES('{THREAD}','Codex Desktop',0,NULL,NULL,NULL,'user','vscode')"));
    sql(
        home,
        "thread_history_1.sqlite",
        &format!(
            r#"CREATE TABLE thread_turns(thread_id,turn_id,started_at,completed_at,error_json,status,rollout_ordinal,root_turn_id);
    INSERT INTO thread_turns VALUES('{THREAD}','{TURN}',{start},{end},'{{"codexErrorInfo":"usageLimitExceeded"}}','failed',1,'{TURN}')"#
        ),
    );
    sql(
        home,
        "logs_2.sqlite",
        &format!(
            r#"CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid);
    INSERT INTO logs VALUES('{THREAD}',{start},'codex_core::session::turn','submission.id="{TURN}"','pid:42:{THREAD}')"#
        ),
    );
    store.write_live_raw(&b).unwrap();
    fs::File::options()
        .write(true)
        .open(store.auth_path())
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let desktop = Desktop {
        home,
        lag: "",
        probes: 0.into(),
        stopped: false.into(),
    };
    let mut request = SwitchRequest::manual("c@example.invalid");
    request.task_continuation = true;
    let outcome = AccountSwitch::new(store, &desktop, &FakeClock::new(end + 1), &StoreSwitchIo)
        .execute(&request)
        .unwrap();
    assert!(outcome.committed);
    assert_eq!(outcome.origin.as_deref(), Some("b@example.invalid"));
    let ledger = ContinuationStore::open(store.data_dir(), (end + 1) as f64).unwrap();
    assert!(ledger.data.get_path(&["work", THREAD]).is_none());
    assert!(ledger
        .data
        .get("local_decisions")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event.str_at("reason") == Some("origin_changed")));
}

#[test]
fn ultra_cut1_delayed_writer_and_unverified_owner_are_retried() {
    retry_capture("writer_missing");
    retry_capture("owner_unverified");
    retry_capture("persistent");
}

// The Windows lineage test exercises real two-pipe discovery. At the switch
// boundary ambiguity must retry with the same thread, turn and writer.
#[test]
fn ultra_cut1_multiple_candidates_retries_the_exact_writer_and_turn() {
    retry_capture("multiple_candidates");
    retry_capture("ambiguous_writer");
}
