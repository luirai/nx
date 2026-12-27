//! A dedicated CLI child with its own JSON stream. Its stdout is never logged.
use crate::{
    continuation_exec as exec,
    desktop_resume::{database, latest, no_orca, text},
    orca_read::OrcaRead,
    ports::{Clock, SystemClock},
    resume_dispatch::valid_thread_id,
    sqlite_ro::{SqlValue, SqliteRead, Winsqlite3},
    vault_store::Store,
};
use nx_continuation::{
    machine::{Attempt, Cut, Host, State, Target, TurnCondition},
    store::ContinuationStore,
    SwitchFact,
};
use nx_vault::{
    credential::{credential_facts, CredentialFacts},
    json::Json,
};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicBool, mpsc},
    time::{Duration, Instant},
};

const WINDOW: i64 = exec::LOCAL_WINDOW;
const CLI_PROOF: &str = "standalone_submission_v2";

pub(super) fn independent_proof(row: &Json, start: i64, end: i64) -> Option<()> {
    let mut owner = row.str_at("cli_owner")?.split(':');
    let pid = owner.next()?.parse::<u32>().ok()?;
    let birth = owner.next()?.parse::<i64>().ok()?;
    let token = owner.next()?;
    let auth = row.int_at("origin_auth_mtime_ns")?;
    let submitted = row.int_at("submission_ns")?;
    (row.str_at("cli_proof") == Some(CLI_PROOF)
        && Path::new(row.str_at("cli_program")?).is_absolute()
        && pid > 0
        && valid_thread_id(token)
        && owner.next().is_none()
        && auth > 0
        && birth > auth
        && submitted > birth
        && (start..=end).contains(&(submitted / 1_000_000_000)))
    .then_some(())
}

#[cfg(windows)]
mod processes;
#[cfg(windows)]
pub(crate) use processes::CliProcesses;
#[cfg(not(windows))]
#[derive(Debug)]
pub(crate) struct CliProcesses;

#[derive(Clone, Debug)]
struct ProcessEvidence {
    birth_ns: u64,
    exit_ns: Option<u64>,
    program: String,
}

#[cfg(windows)]
pub(crate) fn is_limit_proof(row: &Json) -> bool {
    row.str_at("route") == Some("cli") && row.str_at("cli_proof") == Some(CLI_PROOF)
}

#[cfg(not(windows))]
pub(crate) fn capture(_: &Store, _: i64, _: &str, _: Option<&CliProcesses>) -> Vec<Json> {
    vec![]
}

#[cfg(windows)]
pub(crate) fn capture(
    store: &Store,
    now: i64,
    origin: &str,
    tracked: Option<&CliProcesses>,
) -> Vec<Json> {
    capture_owned(
        store,
        now,
        origin,
        &OrcaRead::system(),
        |pid| match tracked {
            Some(tracked) => tracked.evidence(pid),
            None => processes::live_evidence(pid),
        },
    )
}

fn capture_owned(
    store: &Store,
    now: i64,
    origin: &str,
    reader: &OrcaRead,
    owner: impl Fn(u32) -> Option<ProcessEvidence>,
) -> Vec<Json> {
    let Some(auth) = credential_facts(store.auth_path()).filter(|a| a.digest == origin) else {
        return vec![];
    };
    let home = store.codex_home();
    let Some(history) = database(home, "thread_history_") else {
        return vec![];
    };
    let rows = Winsqlite3::system().query(&history,
        "SELECT DISTINCT thread_id FROM thread_turns WHERE status='failed' AND completed_at BETWEEN ?1 AND ?2",
        &[SqlValue::Integer(now - WINDOW), SqlValue::Integer(now)]).unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            let thread = row.str("thread_id")?;
            let (turn, status, start, end, quota) = latest(home, thread)?;
            if !valid_thread_id(thread)
                || status != "failed"
                || !quota
                || start > end
                || !(now - WINDOW..=now).contains(&end)
                || !no_orca(reader, thread, &turn)
            {
                return None;
            }
            let (writer, submitted) = exact_cli_writer(home, thread, &turn, start, end)?;
            let (pid, token) = writer.strip_prefix("pid:")?.split_once(':')?;
            let pid = pid.parse::<u32>().ok().filter(|pid| *pid > 0)?;
            if !valid_thread_id(token) {
                return None;
            }
            let process = owner(pid)?;
            let original = owned_cli_thread(home, thread, &auth).is_some_and(|created_ms| {
                matches_generation(&auth, &process, created_ms, submitted)
            });
            if !original
                && !(process_matches(&auth, &process, submitted)
                    && verified_child(store, thread, &turn, pid, &auth, now))
            {
                return None;
            }
            let (cwd, rollout) = exec::thread_location(home, thread)?;
            let generation = i64::try_from(auth.mtime_ns).ok()?;
            let birth = i64::try_from(process.birth_ns).ok()?;
            let submitted = i64::try_from(submitted).ok()?;
            Some(Json::object([
                ("thread_id", thread.into()),
                ("turn_id", turn.into()),
                ("state", "queued".into()),
                ("route", "cli".into()),
                ("channel", "cli".into()),
                ("failure_kind", "usage_limit".into()),
                ("cli_proof", CLI_PROOF.into()),
                ("cli_program", process.program.into()),
                ("cli_cwd", cwd.into()),
                ("cli_rollout", rollout.into()),
                ("cli_owner", format!("{pid}:{birth}:{token}").into()),
                ("started_at", Json::Int(start)),
                ("completed_at", Json::Int(end)),
                ("submission_ns", Json::Int(submitted)),
                ("origin_auth_mtime_ns", Json::Int(generation)),
                ("origin_auth_sha", origin.into()),
            ]))
        })
        .collect()
}

// A resumed CLI thread keeps its original creator. Only the exact previously
// confirmed local child can substitute for that creator, never a thread ID alone.
fn verified_child(
    store: &Store,
    thread: &str,
    turn: &str,
    pid: u32,
    auth: &CredentialFacts,
    now: i64,
) -> bool {
    let home = store.codex_home();
    if !store.data_dir().join("continuation.json").is_file() || !standalone_thread(home, thread) {
        return false;
    }
    let Ok(ledger) = ContinuationStore::open(store.data_dir(), now as f64) else {
        return false;
    };
    let Some(fact) = SwitchFact::from_switches(&ledger.data).pop() else {
        return false;
    };
    if ledger.blocked
        || fact.target_auth_sha != auth.digest
        || fact.commit_fence != auth.mtime_ms()
        || auth.account_key.as_ref() != Some(&fact.expected_account_key)
    {
        return false;
    }
    let location = exec::thread_location(home, thread);
    let profile = home.canonicalize().ok();
    let found = ledger.visible_attempts().any(|a| {
        let target = &a.action().cut.target;
        let Some(nx_continuation::machine::Admission::Accepted { operation, .. }) = a.admission()
        else {
            return false;
        };
        target.host == Host::CodexCli
            && target.execution_host == "local"
            && target.provider_thread == thread
            && target.session == thread
            && profile.as_deref() == Some(Path::new(&target.profile))
            && location
                .as_ref()
                .is_some_and(|(cwd, path)| cwd == &target.workspace && path == &target.epoch)
            && a.successor() == Some(turn)
            && a.account_route() == fact.expected_account_key
            && a.action().expected.switch_operation.as_ref() == Some(&fact.operation_id)
            && *operation == format!("child:{pid}:{}", a.request().request)
    });
    found
}

fn process_matches(auth: &CredentialFacts, process: &ProcessEvidence, submitted: u64) -> bool {
    auth.mtime_ns > 0
        && process.birth_ns > auth.mtime_ns
        && process.birth_ns < submitted
        && process.exit_ns.is_none_or(|exit| submitted <= exit)
}

fn owned_cli_thread(home: &Path, thread: &str, auth: &CredentialFacts) -> Option<u64> {
    let rows = Winsqlite3::system().query(
        &database(home, "state_")?,
        "SELECT creator_user_id,creator_account_id,created_at_ms FROM threads
         WHERE id=?1 AND archived=0 AND thread_source='user' AND model_provider='openai'
           AND ((source='cli' AND originator='codex_cli_rs') OR (source='exec' AND originator='codex_exec'))
           AND attached_thread_parent_id IS NULL AND agent_role IS NULL AND agent_nickname IS NULL LIMIT 2",
        &[text(thread)],
    ).ok()?;
    let [row] = rows.as_slice() else { return None };
    let (Some(user), Some(account), Some(_)) =
        (&auth.chatgpt_user_id, &auth.workspace, &auth.account_key)
    else {
        return None;
    };
    if row.str("creator_user_id") != Some(user) || row.str("creator_account_id") != Some(account) {
        return None;
    }
    u64::try_from(row.int("created_at_ms")?).ok()
}

fn exact_cli_writer(
    home: &Path,
    thread: &str,
    turn: &str,
    start: i64,
    end: i64,
) -> Option<(String, u64)> {
    let rows = Winsqlite3::system()
        .query(
            &database(home, "logs_")?,
            "SELECT process_uuid, MIN(CASE WHEN ts_nanos BETWEEN 0 AND 999999999
                 THEN ts*1000000000+ts_nanos END) AS submitted FROM logs
         WHERE thread_id=?1 AND ts BETWEEN ?2 AND ?3
           AND target='codex_core::session::turn' AND instr(feedback_log_body,?4)>0
         GROUP BY process_uuid LIMIT 2",
            &[
                text(thread),
                SqlValue::Integer(start),
                SqlValue::Integer(end),
                text(&format!("submission.id=\"{turn}\"")),
            ],
        )
        .ok()?;
    let [row] = rows.as_slice() else { return None };
    Some((
        row.str("process_uuid")?.to_owned(),
        u64::try_from(row.int("submitted")?).ok()?,
    ))
}

fn matches_generation(
    auth: &CredentialFacts,
    process: &ProcessEvidence,
    created_ms: u64,
    submitted: u64,
) -> bool {
    // The thread creator can survive a resume under another account. Require
    // both the creator match and a process born after this exact auth write.
    // The submission belongs to that process only inside its OS lifetime.
    created_ms.checked_mul(1_000_000).is_some_and(|created| {
        created > auth.mtime_ns && created <= submitted && process_matches(auth, process, submitted)
    })
}

fn standalone_thread(home: &Path, thread: &str) -> bool {
    database(home, "state_").is_some_and(|path| {
        Winsqlite3::system().query(&path,
        "SELECT id FROM threads WHERE id=?1 AND archived=0 AND thread_source='user' AND source IN ('cli','exec')
         AND attached_thread_parent_id IS NULL AND agent_role IS NULL AND agent_nickname IS NULL",
        &[text(thread)]).is_ok_and(|rows| rows.len() == 1)
    })
}

fn no_cli_writers(now: i64, child: Option<u32>) -> Option<bool> {
    #[cfg(windows)]
    {
        crate::ports::win_desktop::codex_processes()
            .ok()
            .map(|processes| {
                processes.into_iter().all(|pid| {
                    Some(pid) == child || crate::desktop_resume::desktop_runtime(pid, now)
                })
            })
    }
    #[cfg(not(windows))]
    {
        let _ = (now, child);
        None
    }
}

pub(crate) fn poll(
    store: &Store,
    reader: &OrcaRead,
    settings: &Json,
    cancelled: &AtomicBool,
) -> i64 {
    let now = SystemClock.now_unix();
    let Ok(mut ledger) = ContinuationStore::open(store.data_dir(), now as f64) else {
        return 0;
    };
    let switches = SwitchFact::from_switches(&ledger.data);
    let Some(fact) = switches.last() else {
        return 0;
    };
    let home = store.codex_home();
    let mut deadline = 0;
    for attempt in ledger
        .attempts()
        .filter(|a| a.action().cut.target.host == Host::CodexCli)
        .cloned()
        .collect::<Vec<_>>()
    {
        deadline = deadline.max(review(&mut ledger, home, &attempt, now));
    }
    let until = (fact.commit_fence / 1000).saturating_add(WINDOW);
    if now >= until || !fact.enabled || fact.balance || fact.origin == fact.target {
        return deadline;
    }
    let can_dispatch = crate::desktop_resume::guard(store, fact, settings, cancelled);
    for row in ledger.work_rows() {
        if row.str_at("cli_proof") != Some(CLI_PROOF)
            || row.str_at("route") != Some("cli")
            || row.str_at("operation_id") != Some(&fact.operation_id)
            || row.str_at("state") != Some("queued")
            || ledger.consumed(&row)
            || ["hidden", "paused", "unresolved"]
                .iter()
                .any(|k| row.get(k).is_some_and(Json::truthy))
        {
            continue;
        }
        if !can_dispatch {
            deadline = deadline.max(until);
            continue;
        }
        if latest(home, row.str_at("thread_id").unwrap_or("")).is_some_and(
            |(last, status, start, end, quota)| {
                row.str_at("turn_id") != Some(&last)
                    || status != "failed"
                    || !quota
                    || row.int_at("started_at") != Some(start)
                    || row.int_at("completed_at") != Some(end)
            },
        ) {
            crate::desktop_resume::update(
                &mut ledger,
                &row,
                Json::object([
                    ("state", "retired".into()),
                    ("note", "原回合已变化，未发送".into()),
                ]),
                now,
            );
            continue;
        }
        deadline = deadline.max(until);
        dispatch(
            store,
            reader,
            &mut ledger,
            &row,
            fact,
            settings,
            cancelled,
            now,
        );
    }
    deadline
}

fn dispatch(
    store: &Store,
    reader: &OrcaRead,
    ledger: &mut ContinuationStore,
    row: &Json,
    fact: &SwitchFact,
    settings: &Json,
    cancelled: &AtomicBool,
    now: i64,
) -> Option<()> {
    let thread = row.str_at("thread_id")?;
    let turn = row.str_at("turn_id")?;
    let owner = row.str_at("cli_owner")?;
    let home = store.codex_home();
    let (cwd, rollout) = exec::thread_location(home, thread)?;
    let program = Path::new(row.str_at("cli_program")?);
    let prompt = settings.str_at("resume_message")?;
    if row.str_at("cli_cwd") != Some(&cwd)
        || row.str_at("cli_rollout") != Some(&rollout)
        || row.int_at("commit_fence") != Some(fact.commit_fence)
        || row.str_at("target_auth_sha") != Some(&fact.target_auth_sha)
        || row.str_at("origin_auth_sha") != Some(&fact.origin_auth_sha)
        || !valid_thread_id(thread)
        || !valid_thread_id(turn)
        || !program.is_absolute()
        || !program.is_file()
        || !Path::new(&cwd).is_dir()
        || ["OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
    {
        return None;
    }
    let _account = nx_vault::exclusive_store_lock(store.snapshots_dir()).ok()?;
    let _settings =
        nx_vault::exclusive_file_lock(&store.state_path().with_extension("mobile-settings.lock"))
            .ok()?;
    #[cfg(windows)]
    let _session = crate::ports::win_desktop::try_codex_session_lock(thread)?;
    let eligible = || {
        crate::desktop_resume::guard(store, fact, settings, cancelled)
            && no_orca(reader, thread, turn)
            && standalone_thread(home, thread)
            && latest(home, thread).is_some_and(|(last, status, start, end, quota)| {
                last == turn
                    && status == "failed"
                    && quota
                    && row.int_at("started_at") == Some(start)
                    && row.int_at("completed_at") == Some(end)
            })
    };
    if !eligible() || no_cli_writers(SystemClock.now_unix(), None) != Some(true) {
        return None;
    }
    let ordinal = exec::turn_ordinal(home, thread, turn)?;
    let cut = Cut {
        target: Target {
            host: Host::CodexCli,
            execution_host: "local".into(),
            profile: home.canonicalize().ok()?.to_str()?.into(),
            session: thread.into(),
            epoch: rollout,
            provider_thread: thread.into(),
            workspace: cwd.clone(),
        },
        old_turn: turn.into(),
        host_item: None,
    };
    let reserved = exec::reserve(
        ledger,
        row,
        cut,
        TurnCondition::UsageLimit,
        owner,
        &ordinal.to_string(),
        &fact.expected_account_key,
        owner,
        now,
    )
    .ok()
    .flatten()?;
    let now = SystemClock.now_unix().max(now);
    if !eligible() {
        exec::change(ledger, &reserved, now, |a| {
            a.stop_before_dispatch(State::Cancelled)
        })
        .ok()?;
        return None;
    }
    let pending = exec::change(ledger, &reserved, now, Attempt::begin)
        .ok()
        .flatten()?;
    let mut command = plan(program, home, Path::new(&cwd), thread, prompt);
    // Journal persistence can take time. Re-read the cut and process list
    // under the session mutex after that write, immediately before spawning.
    let still_eligible = eligible()
        && exec::single_successor(home, &pending.action().cut, ordinal)
            == Some(exec::Successor::Pending)
        && no_cli_writers(SystemClock.now_unix(), None) == Some(true);
    let child = match still_eligible.then(|| command.spawn()) {
        Some(Ok(child)) => child,
        result => {
            let ready = exec::change(ledger, &pending, now, |a| {
                a.record_admission(nx_continuation::machine::Admission::NotInvoked)
            })
            .ok()
            .flatten()?;
            exec::change(ledger, &ready, now, |a| {
                a.stop_before_dispatch(if result.is_none() {
                    State::Cancelled
                } else {
                    State::Blocked
                })
            })
            .ok()?;
            return None;
        }
    };
    let operation = format!("child:{}:{}", child.id(), pending.request().request);
    let attempt = exec::admission(ledger, &pending, now, Some(&operation), None, false)
        .ok()
        .flatten()
        .unwrap_or(pending);
    let store = store.clone();
    let target_digest = fact.target_auth_sha.clone();
    let commit = fact.commit_fence;
    let _ = std::thread::Builder::new()
        .name("nx-codex-resume".into())
        .spawn(move || follow(child, store, attempt, target_digest, commit));
    Some(())
}

fn plan(program: &Path, home: &Path, cwd: &Path, thread: &str, prompt: &str) -> Command {
    let mut command = Command::new(program);
    command
        .args(["exec", "resume", "--json", "--", thread, prompt])
        .current_dir(cwd)
        .env("CODEX_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

#[derive(Default)]
struct Stream {
    thread_seen: bool,
    started: bool,
    turn: Option<String>,
    invalid: bool,
    finished: Option<bool>,
}

impl Stream {
    fn event(&mut self, value: &Json, target: &str) {
        match value.str_at("type") {
            Some("thread.started") => {
                self.invalid |=
                    self.thread_seen || self.started || value.str_at("thread_id") != Some(target);
                self.thread_seen = true;
            }
            Some("turn.started") => {
                self.invalid |= !self.thread_seen || self.started;
                self.started = true;
                self.turn = value.str_at("turn_id").map(str::to_owned);
                self.invalid |= value.get("turn_id").is_some()
                    && !self.turn.as_deref().is_some_and(valid_thread_id);
            }
            Some(kind @ ("turn.completed" | "turn.failed")) => {
                self.invalid |= !self.started || self.finished.is_some();
                self.finished = Some(kind == "turn.failed");
            }
            _ => {}
        }
    }
}

fn read_event_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    const LIMIT: usize = 256 * 1024;
    line.clear();
    let mut overflow = false;
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(!line.is_empty());
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let length = newline.map_or(buffer.len(), |at| at + 1);
        overflow |= line.len() + length > LIMIT;
        if overflow {
            line.clear();
        } else {
            line.extend_from_slice(&buffer[..length]);
        }
        input.consume(length);
        if newline.is_some() {
            return Ok(true);
        }
    }
}

fn child_successor(
    history: Option<exec::Successor>,
    stream: Option<&(bool, Option<String>, Option<bool>)>,
    no_other_process: Option<bool>,
) -> Option<exec::Successor> {
    use exec::Successor;
    if no_other_process == Some(false)
        || history == Some(Successor::Conflict)
        || stream.is_some_and(|(invalid, _, _)| *invalid)
    {
        return Some(Successor::Conflict);
    }
    let (Some(Successor::Only(turn)), Some((_, observed, _))) = (history, stream) else {
        return None;
    };
    // The CLI normally emits an empty turn.started. A valid stream snapshot
    // already proves the ordered start. The unique history row is only a
    // candidate until follow verifies the child writer and rereads history.
    if observed.as_ref().is_some_and(|id| id != &turn) {
        return Some(Successor::Conflict);
    }
    (no_other_process == Some(true)).then_some(Successor::Only(turn))
}

fn follow(mut child: Child, store: Store, mut attempt: Attempt, digest: String, commit: i64) {
    let pid = child.id();
    let thread = attempt.action().cut.target.provider_thread.clone();
    let ordinal = attempt.action().expected.cursor.parse().ok();
    let (sender, receiver) = mpsc::sync_channel(8);
    if let Some(stdout) = child.stdout.take() {
        let thread = thread.clone();
        let _ = std::thread::Builder::new()
            .name("nx-codex-json".into())
            .spawn(move || {
                let mut stream = Stream::default();
                let mut lines = BufReader::new(stdout);
                let mut line = Vec::new();
                while let Ok(true) = read_event_line(&mut lines, &mut line) {
                    if let Ok(value) = Json::parse_bytes(&line) {
                        stream.event(&value, &thread);
                        if matches!(
                            value.str_at("type"),
                            Some("turn.started" | "turn.completed" | "turn.failed")
                        ) || stream.invalid
                        {
                            if sender
                                .send((stream.invalid, stream.turn.clone(), stream.finished))
                                .is_err()
                            {
                                break;
                            }
                        }
                        if stream.invalid || stream.finished.is_some() {
                            let _ = std::io::copy(&mut lines, &mut std::io::sink());
                            break;
                        }
                    }
                }
            });
    }
    let mut seen = None;
    let mut exit = None;
    let mut disconnected = false;
    let mut conflict = false;
    let mut competing_input = false;
    loop {
        if disconnected {
            std::thread::sleep(Duration::from_millis(250));
        } else {
            match receiver.recv_timeout(Duration::from_millis(250)) {
                Ok(event) => seen = Some(event),
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
        if exit.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => exit = Some((status.success(), Instant::now())),
                Ok(None) => (),
                Err(_) => break,
            }
        }
        let now = SystemClock.now_unix();
        let expired = exit.is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(10));
        let Ok(mut ledger) = ContinuationStore::open(store.data_dir(), now as f64) else {
            if expired {
                break;
            }
            continue;
        };
        if let Some(saved) = ledger.attempt(&attempt.action().cut) {
            attempt = saved.clone();
        }
        let home = store.codex_home();
        let cut = &attempt.action().cut;
        let current = now < (commit / 1000).saturating_add(WINDOW)
            && SwitchFact::from_switches(&ledger.data)
                .last()
                .is_some_and(|f| {
                    Some(&f.operation_id) == attempt.action().expected.switch_operation.as_ref()
                        && f.commit_fence == commit
                });
        if !current && attempt.state() == State::AwaitingStart {
            conflict = true;
        }
        let turn = if conflict {
            None
        } else if let Some(turn) = attempt.successor() {
            Some(turn.to_owned())
        } else if attempt.state() == State::AwaitingStart {
            match child_successor(
                ordinal.and_then(|ordinal| exec::single_successor(home, cut, ordinal)),
                seen.as_ref(),
                no_cli_writers(now, Some(pid)),
            ) {
                Some(exec::Successor::Only(turn)) => Some(turn),
                other => {
                    conflict = other == Some(exec::Successor::Conflict);
                    None
                }
            }
        } else {
            None
        };
        if let Some(turn) = turn {
            if let Some(mut start) =
                exec::history_start(home, &thread, &turn, attempt.dispatched_at())
            {
                let owns_turn = if attempt.successor() == Some(&turn) {
                    true
                } else {
                    let writers = exec::exact_writers(home, &thread, &turn, start.started_at, now);
                    let owns_turn = writers.as_ref().is_some_and(|writers| {
                        crate::desktop_resume::owner(writers, start.started_at, |writer, _| {
                            writer == pid
                        })
                    });
                    let other =
                        exec::competing_submission(home, cut, &turn, attempt.dispatched_at(), now);
                    competing_input = other == Some(true)
                        && owns_turn
                        && credential_facts(store.auth_path())
                            .is_some_and(|a| a.digest == digest && a.mtime_ms() == commit);
                    conflict = other == Some(true)
                        || writers.is_some_and(|writers| !writers.is_empty() && !owns_turn);
                    let candidate = owns_turn
                        && other == Some(false)
                        && start.started_at <= now
                        && exec::thread_location(home, &thread).as_ref()
                            == Some(&(cut.target.workspace.clone(), cut.target.epoch.clone()))
                        && credential_facts(store.auth_path())
                            .is_some_and(|a| a.digest == digest && a.mtime_ms() == commit);
                    if candidate {
                        let history = ordinal.and_then(|n| exec::single_successor(home, cut, n));
                        let processes = no_cli_writers(now, Some(pid));
                        conflict = processes == Some(false)
                            || history == Some(exec::Successor::Conflict)
                            || matches!(&history, Some(exec::Successor::Only(next)) if next != &turn);
                        matches!(&history, Some(exec::Successor::Only(next)) if next == &turn)
                            && processes == Some(true)
                    } else {
                        false
                    }
                };
                if owns_turn {
                    if let Some((false, _, Some(failed))) = seen.as_ref() {
                        start.finished = start.finished.or(Some(*failed));
                    } else if expired && exit.is_some_and(|(success, _)| !success) {
                        start.finished = Some(true);
                    }
                    if let Ok(Some(current)) =
                        exec::confirm(&mut ledger, &attempt, now, &turn, &start)
                    {
                        attempt = current;
                    }
                }
            }
        }
        if conflict && attempt.state() == State::AwaitingStart {
            let closed = if competing_input {
                exec::supersede(&mut ledger, &attempt, now)
            } else {
                exec::change(&mut ledger, &attempt, now, Attempt::reconcile)
                    .ok()
                    .flatten()
            };
            if let Some(closed) = closed {
                attempt = closed;
            }
        }
        if exit.is_some()
            && matches!(
                attempt.state(),
                State::Finished | State::TurnFailed | State::Superseded | State::Reconciling
            )
        {
            break;
        }
        if expired {
            let _ = exec::change(&mut ledger, &attempt, now, Attempt::reconcile);
            break;
        }
    }
}

fn review(ledger: &mut ContinuationStore, home: &Path, attempt: &Attempt, now: i64) -> i64 {
    let until = attempt.dispatched_at().saturating_add(WINDOW);
    if let Some(turn) = attempt
        .successor()
        .filter(|_| attempt.state() == State::Started)
    {
        if let Some(start) = exec::history_start(
            home,
            &attempt.action().cut.target.provider_thread,
            turn,
            attempt.dispatched_at(),
        ) {
            let _ = exec::confirm(ledger, attempt, now, turn, &start);
            if start.finished.is_some() {
                return 0;
            }
        }
        return now.saturating_add(60);
    }
    if now >= until {
        let _ = exec::change(ledger, attempt, now, |a| {
            if a.state() == State::Reserved {
                a.stop_before_dispatch(State::Cancelled)
            } else {
                a.reconcile()
            }
        });
        return 0;
    }
    if matches!(
        attempt.state(),
        State::Reserved | State::Dispatching | State::AwaitingStart
    ) {
        until.saturating_add(30)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_plan_retains_context_and_default_permissions() {
        let command = plan(
            Path::new("codex.exe"),
            Path::new("isolated-home"),
            Path::new("worktree"),
            "thread-uuid",
            "continue with literal \"quotes\"",
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "exec",
                "resume",
                "--json",
                "--",
                "thread-uuid",
                "continue with literal \"quotes\""
            ]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("worktree")));
        assert_eq!(
            command.get_envs().collect::<Vec<_>>(),
            [(
                std::ffi::OsStr::new("CODEX_HOME"),
                Some(std::ffi::OsStr::new("isolated-home"))
            )]
        );
    }

    #[test]
    fn dedicated_stream_rejects_wrong_thread_and_out_of_order_start() {
        let thread = r#"{"type":"thread.started","thread_id":"target"}"#;
        let wrong = r#"{"type":"thread.started","thread_id":"manual"}"#;
        let turn = r#"{"type":"turn.started"}"#;
        let failed = r#"{"type":"turn.failed"}"#;
        for (events, invalid) in [
            (vec![thread, turn, failed], false),
            (
                vec![thread, r#"{"type":"turn.started","turn_id":null}"#],
                true,
            ),
            (
                vec![thread, r#"{"type":"turn.started","turn_id":23}"#],
                true,
            ),
            (vec![wrong, turn], true),
            (vec![turn, thread], true),
            (vec![thread, turn, turn], true),
        ] {
            let mut stream = Stream::default();
            for event in events {
                stream.event(&Json::parse(event).unwrap(), "target");
            }
            assert_eq!(stream.invalid, invalid);
            if !invalid {
                assert!(stream.started);
                assert_eq!(stream.finished, Some(true));
            }
        }
    }

    #[test]
    fn cli_requires_stdout_to_identify_the_sparse_successor() {
        let next = "cccccccc-1111-2222-3333-444444444444";
        let history = || Some(exec::Successor::Only(next.into()));
        assert_eq!(child_successor(history(), None, Some(true)), None);
        assert_eq!(
            child_successor(history(), Some(&(false, None, None)), None),
            None
        );
        assert_eq!(
            child_successor(history(), Some(&(false, None, None)), Some(false)),
            Some(exec::Successor::Conflict)
        );
    }

    #[cfg(windows)]
    #[test]
    fn receipt_cli_empty_turn_started_claims_sparse_child_for_next_switch() {
        use crate::{continuation_exec::tests::Fixture, desktop_resume::tests::sql};
        let mut fixture = Fixture::new(Host::CodexCli);
        let home = fixture.folder.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::new(&fixture.folder, &home).unwrap();
        store.ensure_layout().unwrap();
        let target = &mut fixture.cut.target;
        target.profile = home.canonicalize().unwrap().to_str().unwrap().into();
        target.workspace = home.to_str().unwrap().into();
        target.epoch = home.join("rollout.jsonl").to_str().unwrap().into();
        let thread = target.provider_thread.clone();
        let next = "cccccccc-1111-2222-3333-444444444444";
        sql(&home, "state_5.sqlite", &format!(
            "CREATE TABLE threads(id,cwd,rollout_path,archived,thread_source,source,attached_thread_parent_id,agent_role,agent_nickname);
             INSERT INTO threads VALUES('{thread}','{}','{}',0,'user','exec',NULL,NULL,NULL)",
            target.workspace, target.epoch
        ));
        sql(&home, "thread_history_1.sqlite", &format!(
            "CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status);
             INSERT INTO thread_turns VALUES('{thread}','{}',1,1,10,NULL,'failed'),('{thread}','{next}',3983,13,14,NULL,'failed')",
            fixture.cut.old_turn
        ));
        sql(&home, "logs_2.sqlite", &format!(
            "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid);
             INSERT INTO logs VALUES('{thread}',13,'codex_core::session::turn','submission.id=\"{next}\"','pid:42:aaaaaaaa-1111-2222-3333-444444444444')"
        ));
        let mut ledger = fixture.open();
        let first = fixture.reserve(&mut ledger).unwrap();
        let pending = exec::change(&mut ledger, &first, 12, Attempt::begin)
            .unwrap()
            .unwrap();
        let operation = format!("child:42:{}", pending.request().request);
        let accepted = exec::admission(&mut ledger, &pending, 12, Some(&operation), None, false)
            .unwrap()
            .unwrap();
        let mut stream = Stream::default();
        stream.event(
            &Json::object([
                ("type", "thread.started".into()),
                ("thread_id", thread.as_str().into()),
            ]),
            &thread,
        );
        stream.event(&Json::parse(r#"{"type":"turn.started"}"#).unwrap(), &thread);
        assert!(stream.started && !stream.invalid);
        let history = exec::single_successor(&home, &fixture.cut, 1);
        assert_eq!(history, Some(exec::Successor::Only(next.into())));
        let seen = (stream.invalid, stream.turn, stream.finished);
        assert_eq!(
            child_successor(history, Some(&seen), Some(true)),
            Some(exec::Successor::Only(next.into()))
        );
        let start = exec::history_start(&home, &thread, next, 12).unwrap();
        let writers = exec::exact_writers(&home, &thread, next, start.started_at, 14).unwrap();
        assert!(crate::desktop_resume::owner(
            &writers,
            start.started_at,
            |pid, _| pid == 42
        ));
        assert_eq!(
            exec::competing_submission(&home, &fixture.cut, next, 12, 14),
            Some(false)
        );
        let auth = CredentialFacts {
            digest: "b".repeat(64),
            content: String::new(),
            email: None,
            subject: None,
            chatgpt_user_id: None,
            workspace: None,
            account_key: Some("account".into()),
            mtime_ns: 10_000_000_000,
        };
        assert!(!verified_child(&store, &thread, next, 42, &auth, 14));
        let confirmed = exec::confirm(&mut ledger, &accepted, 14, next, &start)
            .unwrap()
            .unwrap();
        assert_eq!(confirmed.successor(), Some(next));
        assert!(verified_child(&store, &thread, next, 42, &auth, 15));
        assert!(!verified_child(&store, &thread, next, 43, &auth, 15));
        assert!(!verified_child(
            &store,
            &thread,
            &fixture.cut.old_turn,
            42,
            &auth,
            15
        ));
    }
    #[test]
    fn cli_start_rejects_concurrent_process_or_inserted_turn() {
        use crate::continuation_exec::{tests::Fixture, Successor};
        let automatic = "cccccccc-1111-2222-3333-444444444444";
        let human = "dddddddd-1111-2222-3333-444444444444";
        let stream = (false, Some(automatic.to_owned()), None);
        for (history, processes) in [
            (Successor::Only(automatic.into()), Some(false)),
            (Successor::Only(human.into()), Some(true)),
            (Successor::Conflict, Some(true)),
        ] {
            let fixture = Fixture::new(Host::CodexCli);
            let mut ledger = fixture.open();
            let reserved = fixture.reserve(&mut ledger).unwrap();
            let pending = exec::change(&mut ledger, &reserved, 12, Attempt::begin)
                .unwrap()
                .unwrap();
            let accepted = exec::admission(&mut ledger, &pending, 12, Some("child"), None, false)
                .unwrap()
                .unwrap();
            assert_eq!(
                child_successor(Some(history), Some(&stream), processes),
                Some(Successor::Conflict)
            );
            let closed = exec::supersede(&mut ledger, &accepted, 13).unwrap();
            assert_eq!(closed.state(), State::Superseded);
            assert!(closed.successor().is_none());
            assert!(fixture.reserve(&mut fixture.open()).is_none());
        }
        assert_eq!(
            child_successor(Some(Successor::Only(automatic.into())), Some(&stream), None),
            None
        );
        assert_eq!(
            child_successor(
                Some(Successor::Only(automatic.into())),
                Some(&stream),
                Some(true)
            ),
            Some(Successor::Only(automatic.into()))
        );
    }

    #[cfg(windows)]
    #[test]
    fn cli_session_mutex_blocks_only_the_same_session() {
        use crate::ports::win_desktop::try_codex_session_lock;
        let thread = nx_vault::random_hex(16);
        let other = nx_vault::random_hex(16);
        let guard = try_codex_session_lock(&thread).unwrap();
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert!(try_codex_session_lock(&thread).is_none());
                    assert!(try_codex_session_lock(&other).is_some());
                })
                .join()
                .unwrap();
        });
        drop(guard);
        assert!(try_codex_session_lock(&thread).is_some());
    }

    #[test]
    fn streaming_parser_skips_large_output_and_resumes_at_the_next_event() {
        let mut input = vec![b'a'; 300_000];
        input.extend_from_slice(b"\n{\"type\":\"turn.started\"}\n");
        let mut input = BufReader::new(input.as_slice());
        let mut line = Vec::new();
        assert!(read_event_line(&mut input, &mut line).unwrap());
        assert!(line.is_empty());
        assert!(read_event_line(&mut input, &mut line).unwrap());
        assert_eq!(
            Json::parse_bytes(&line).unwrap().str_at("type"),
            Some("turn.started")
        );
    }
}

#[cfg(all(test, windows))]
mod quota_proof_tests;
