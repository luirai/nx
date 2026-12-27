use super::*;
use std::{
    ffi::{c_char, c_void, CString},
    fs::{self, FileTimes, OpenOptions},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr::{null, null_mut},
    time::UNIX_EPOCH,
};

const THREAD: &str = "aaaaaaaa-1111-2222-3333-444444444444";
const TURN: &str = "bbbbbbbb-1111-2222-3333-444444444444";
const WRITER: &str = "pid:42:cccccccc-1111-2222-3333-444444444444";
const START: i64 = 1_800_000_000;
const SECOND: u64 = START as u64 * 1_000_000_000;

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

struct Fixture {
    root: PathBuf,
    store: Store,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("nx-cli-proof-{}", nx_vault::random_hex(8)));
        let home = root.join("codex");
        fs::create_dir_all(&home).unwrap();
        let store = Store::new(root.join("nx"), &home).unwrap();
        store.ensure_layout().unwrap();
        let claims = nx_vault::base64::encode_url_nopad(
            br#"{
            "email":"fixture@example.invalid","sub":"fixture-subject",
            "https://api.openai.com/auth":{"chatgpt_user_id":"fixture-user"}
        }"#,
        );
        let auth = format!(
            r#"{{"tokens":{{"id_token":"e30.{claims}.fixture",
            "account_id":"fixture-account","access_token":"fixture-only"}}}}"#
        );
        store.write_live_raw(auth.as_bytes()).unwrap();
        let f = Self { root, store };
        f.auth_written(SECOND + 100_000_000);
        f.sql("state_5.sqlite", &format!(
            "CREATE TABLE threads(id, created_at_ms INTEGER, creator_user_id, creator_account_id, \
                source, originator, model_provider, archived INTEGER, thread_source, attached_thread_parent_id, \
                agent_role, agent_nickname, cwd, rollout_path);
             INSERT INTO threads VALUES('{THREAD}',{},'fixture-user','fixture-account','exec',
                'codex_exec','openai',0,'user',NULL,NULL,NULL,'C:/fixture','C:/fixture/rollout.jsonl');",
            START * 1000 + 400
        ));
        f.sql(
            "thread_history_1.sqlite",
            &format!(
                r#"CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal INTEGER,status,
                started_at INTEGER,completed_at INTEGER,error_json,root_turn_id);
               INSERT INTO thread_turns VALUES('{THREAD}','{TURN}',1,'failed',{START},{START},
                 '{{"codexErrorInfo":"usageLimitExceeded"}}','{TURN}');"#
            ),
        );
        f.sql("logs_2.sqlite", &format!(
            r#"CREATE TABLE logs(thread_id,ts INTEGER,ts_nanos INTEGER,target,process_uuid,feedback_log_body);
               INSERT INTO logs VALUES('{THREAD}',{START},500000000,'codex_core::session::turn','{WRITER}',
                 'submission.id="{TURN}"');"#
        ));
        f
    }

    fn auth_written(&self, ns: u64) {
        OpenOptions::new()
            .write(true)
            .open(self.store.auth_path())
            .unwrap()
            .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)))
            .unwrap();
    }

    fn sql(&self, name: &str, sql: &str) {
        let path: Vec<_> = self
            .store
            .codex_home()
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

    fn scan(&self, process: Option<ProcessEvidence>) -> Vec<Json> {
        let digest = credential_facts(self.store.auth_path()).unwrap().digest;
        capture_owned(
            &self.store,
            START + 1,
            &digest,
            &OrcaRead::with_root(self.root.join("orca")),
            |pid| {
                assert_eq!(pid, 42);
                process.clone()
            },
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn evidence(birth: u64, exit: Option<u64>) -> ProcessEvidence {
    ProcessEvidence {
        birth_ns: SECOND + birth,
        exit_ns: exit.map(|ns| SECOND + ns),
        program: r"C:\fixture\codex.exe".into(),
    }
}

#[test]
fn cli_limit_rejects_a_previous_generation_and_another_account() {
    let f = Fixture::new();
    let proof = evidence(250_000_000, None);
    assert_eq!(f.scan(Some(proof.clone())).len(), 1);
    // The previous and current writes and the submission share a Unix second.
    // Rewriting identical bytes must still change the credential generation.
    f.auth_written(SECOND + 300_000_000);
    assert!(f.scan(Some(proof.clone())).is_empty());
    f.auth_written(SECOND + 100_000_000);
    for (column, incorrect, original) in [
        ("creator_user_id", "unrelated-user", "fixture-user"),
        (
            "creator_account_id",
            "unrelated-workspace",
            "fixture-account",
        ),
    ] {
        f.sql(
            "state_5.sqlite",
            &format!("UPDATE threads SET {column}='{incorrect}'"),
        );
        assert!(f.scan(Some(proof.clone())).is_empty());
        f.sql(
            "state_5.sqlite",
            &format!("UPDATE threads SET {column}='{original}'"),
        );
    }
    f.sql("logs_2.sqlite", "UPDATE logs SET ts_nanos=NULL");
    assert!(f.scan(Some(proof)).is_empty());
}

#[test]
fn cli_limit_keeps_the_same_exact_turn_proof_when_the_process_exits() {
    let f = Fixture::new();
    let live = f.scan(Some(evidence(250_000_000, None)));
    assert_eq!(live.len(), 1);
    let exited = evidence(250_000_000, Some(600_000_000));
    assert_eq!(f.scan(Some(exited.clone())), live);

    // A first lookup after exit can use the held process lifetime together
    // with the durable failed-turn evidence. A missing lifetime proves nothing.
    let first_scan_after_exit = Fixture::new();
    let rows = first_scan_after_exit.scan(Some(exited));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].str_at("turn_id"), Some(TURN));
    assert!(first_scan_after_exit.scan(None).is_empty());
    assert!(first_scan_after_exit
        .scan(Some(evidence(550_000_000, None)))
        .is_empty());
    assert!(first_scan_after_exit
        .scan(Some(evidence(250_000_000, Some(450_000_000))))
        .is_empty());
    first_scan_after_exit.sql("logs_2.sqlite",
        "INSERT INTO logs SELECT thread_id,ts,ts_nanos,target,'pid:43:dddddddd-1111-2222-3333-444444444444',feedback_log_body FROM logs");
    assert!(first_scan_after_exit
        .scan(Some(evidence(250_000_000, None)))
        .is_empty());
}

#[test]
fn cli_owner_process_handle_keeps_exact_lifetime_after_exit() {
    use std::{io::Write, os::windows::process::CommandExt};

    let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe");
    let mut child = Command::new(cmd)
        .args(["/D", "/Q", "/C", "set /p nx_exit="])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    let held = crate::maintenance::PlatformProcess::open(child.id()).unwrap();
    let (birth, exit) = held.lifetime().unwrap();
    assert_eq!(exit, None);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"finished\r\n")
        .unwrap();
    assert!(held.exited(Duration::from_secs(5)).unwrap());
    child.wait().unwrap();
    let (same_birth, ended) = held.lifetime().unwrap();
    assert_eq!(same_birth, birth);
    assert!(ended.unwrap() >= birth);
}

#[test]
fn sparse_cli_history_requires_one_rechecked_stdout_turn() {
    let f = Fixture::new();
    let mut cut = exec::tests::Fixture::new(Host::CodexCli).cut.clone();
    cut.target.provider_thread = THREAD.into();
    let next = "cccccccc-1111-2222-3333-444444444444";
    f.sql("thread_history_1.sqlite",&format!("INSERT INTO thread_turns(thread_id,turn_id,rollout_ordinal) VALUES('{THREAD}','{next}',3983)"));
    let history = || exec::single_successor(f.store.codex_home(), &cut, 1);
    let stdout = (false, Some(next.into()), None);
    assert_eq!(
        child_successor(history(), Some(&stdout), Some(true)),
        Some(exec::Successor::Only(next.into()))
    );
    f.sql("thread_history_1.sqlite",&format!("INSERT INTO thread_turns(thread_id,turn_id,rollout_ordinal) VALUES('{THREAD}','{THREAD}',3)"));
    assert_eq!(
        child_successor(history(), Some(&stdout), Some(true)),
        Some(exec::Successor::Conflict)
    );
    f.sql(
        "thread_history_1.sqlite",
        "UPDATE thread_turns SET rollout_ordinal=NULL WHERE rollout_ordinal=3",
    );
    assert_eq!(history(), None);
}

#[test]
fn cli_relay_recaptures_only_the_confirmed_child_when_creator_is_stale() {
    let f = Fixture::new();
    let home = f.store.codex_home();
    let auth = credential_facts(f.store.auth_path()).unwrap();
    let mut ledger = ContinuationStore::open(f.store.data_dir(), START as f64).unwrap();
    let prior = exec::tests::Fixture::new(Host::CodexCli);
    let mut fact = SwitchFact::from_switches(&prior.open().data).remove(0);
    fact.target_auth_sha = auth.digest.clone();
    fact.commit_fence = auth.mtime_ms();
    fact.switch_at = START as f64;
    fact.expected_account_key = auth.account_key.clone().unwrap();
    let mut cut = prior.cut.clone();
    cut.target.profile = home.canonicalize().unwrap().to_str().unwrap().into();
    cut.target.session = THREAD.into();
    cut.target.provider_thread = THREAD.into();
    cut.old_turn = "dddddddd-1111-2222-3333-444444444444".into();
    (cut.target.workspace, cut.target.epoch) = exec::thread_location(home, THREAD).unwrap();
    let mut row = prior.open().work_rows().remove(0);
    row.set("route", "cli".into());
    row.set("thread_id", THREAD.into());
    row.set("turn_id", cut.old_turn.clone().into());
    ledger
        .transaction(START as f64, |l| {
            l.data.set("switches", Json::Array(vec![fact.to_json()]));
            l.data.get_mut("work").unwrap().set(THREAD, row.clone());
            Ok(())
        })
        .unwrap();
    let r = exec::reserve(
        &mut ledger,
        &row,
        cut,
        TurnCondition::UsageLimit,
        "owner",
        "1",
        &fact.expected_account_key,
        "owner",
        START,
    )
    .unwrap()
    .unwrap();
    let pending = exec::change(&mut ledger, &r, START, Attempt::begin)
        .unwrap()
        .unwrap();
    let child = format!("child:42:{}", pending.request().request);
    let accepted = exec::admission(&mut ledger, &pending, START, Some(&child), None, false)
        .unwrap()
        .unwrap();
    f.sql("state_5.sqlite","UPDATE threads SET created_at_ms=1,creator_user_id='previous-user',creator_account_id='previous-workspace'");
    let process = evidence(250_000_000, None);
    assert!(f.scan(Some(process.clone())).is_empty());
    exec::confirm(
        &mut ledger,
        &accepted,
        START,
        TURN,
        &exec::StartedTurn {
            started_at: START,
            ordinal: 3983,
            finished: Some(true),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(f.scan(Some(process.clone())).len(), 1);
    f.auth_written(SECOND + 200_000_000);
    assert!(f.scan(Some(process)).is_empty());
}
