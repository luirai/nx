//! Cross-client handoff for a failed, user-owned desktop turn.
//! Originator describes creation, never the owner of a later submission.
use crate::{
    continuation_exec as exec,
    ports::ProcessPort,
    resume_dispatch::valid_thread_id,
    sqlite_ro::{SqlValue, SqliteRead, Winsqlite3},
    vault_store::Store,
    OrcaRead,
};
use nx_continuation::{
    machine::{Admission, Attempt, Cut, Host, State, Target, TurnCondition},
    model::stamp_json,
    store::ContinuationStore,
    switch::ready_account,
    SwitchFact,
};
use nx_vault::{credential::credential_facts, json::Json};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use crate::switch_timing::{ResumeDelay, SwitchTiming};
#[cfg(windows)]
pub(crate) use windows::{
    desktop_runtime, desktop_since, pin_standalone_cli, writer_generations, PinnedCli,
};
#[cfg(not(windows))]
pub(crate) fn desktop_runtime(_: u32, _: i64) -> bool {
    false
}

pub(crate) fn shadow_process(
    pid: u32,
    started: i64,
) -> Option<crate::continuation_shadow::ProcessOwner> {
    #[cfg(windows)]
    {
        windows::shadow_process(pid, started)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, started);
        None
    }
}

pub(crate) mod decision;
mod predecessor;
use decision::{skip, wait, Outcome};
const WINDOW: i64 = exec::LOCAL_WINDOW;
pub(crate) mod pending_turn;

pub(crate) fn database(home: &Path, prefix: &str) -> Option<PathBuf> {
    let mut versions = Vec::new();
    for item in std::fs::read_dir(home).ok()? {
        let item = item.ok()?;
        let name = item.file_name();
        let Some(v) = name
            .to_str()
            .and_then(|s| s.strip_prefix(prefix))
            .and_then(|s| s.strip_suffix(".sqlite"))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        versions.push((v, item.path()));
    }
    let (_, path) = versions.into_iter().max()?;
    nx_vault::atomic::assert_safe_path(&path).ok()?;
    Some(path)
}

pub(crate) fn text(s: &str) -> SqlValue {
    SqlValue::Text(s.to_owned())
}

#[cfg(windows)]
pub(crate) fn switch_idle(
    home: &Path,
    now: i64,
    process: &dyn ProcessPort,
    trigger: &Json,
) -> bool {
    switch_idle_status(home, now, process, trigger).is_ok_and(|idle| idle)
}

#[cfg(windows)]
pub(crate) fn switch_idle_status(
    home: &Path,
    now: i64,
    process: &dyn ProcessPort,
    trigger: &Json,
) -> Result<bool, ()> {
    if trigger.str_at("orca_proof") == Some("live_system_v1")
        || crate::codex_cli_resume::is_limit_proof(trigger)
    {
        match process.desktop_processes() {
            Ok(list) if list.is_empty() => return Ok(true),
            Err(_) => return Err(()),
            _ => {}
        }
    }
    idle_except(home, now, &[])
}

#[cfg(windows)]
pub(crate) fn idle(home: &Path, now: i64) -> bool {
    idle_except(home, now, &[]).is_ok_and(|idle| idle)
}

fn captured(row: &Json, id: &str, turn: &str, start: i64) -> bool {
    row.str_at("failure_kind") == Some(INTERRUPTED)
        && row.str_at("desktop_proof") == Some("submission_process_v1")
        && row.str_at("thread_id") == Some(id)
        && row.str_at("turn_id") == Some(turn)
        && row.int_at("started_at") == Some(start)
        && row.int_at("completed_at") == Some(0)
}

#[cfg(windows)]
fn idle_except(home: &Path, now: i64, saved: &[Json]) -> Result<bool, ()> {
    #[cfg(test)]
    use tests::idle_windows as windows;
    let path = database(home, "thread_history_").ok_or(())?;
    let db = Winsqlite3::system();
    let since = windows::desktop_since().ok_or(())?;
    let active = db.query(&path, "SELECT thread_id,turn_id,started_at,status FROM thread_turns t WHERE (started_at>=?1 OR started_at IS NULL) AND completed_at IS NULL AND NOT EXISTS
 (SELECT 1 FROM thread_turns n WHERE n.thread_id=t.thread_id AND n.rollout_ordinal>t.rollout_ordinal)", &[SqlValue::Integer(since)]).map_err(|_| ())?;
    let logs = database(home, "logs_").ok_or(())?;
    let mut matched = 0;
    for row in active {
        let (id, turn, start) = (
            row.str("thread_id").ok_or(())?,
            row.str("turn_id").ok_or(())?,
            row.int("started_at").ok_or(())?,
        );
        if !valid_thread_id(id) || !valid_thread_id(turn) {
            return Err(());
        }
        if let Some(saved) = saved.iter().find(|row| captured(row, id, turn, start)) {
            // A second writer may have appeared while the bridge was being queried.
            let writers = exec::exact_writers(home, id, turn, start, now).ok_or(())?;
            let [writer] = writers.as_slice() else {
                return Ok(false);
            };
            if row.str("status") != Some("inProgress")
                || saved.str_at("desktop_writer_sha") != Some(&message_sha(writer))
                || !no_orca(&OrcaRead::system(), id, turn)
                || !owner(&writers, start, windows::desktop_runtime)
            {
                return Ok(false);
            }
            matched += 1;
            continue;
        }
        if orca_submission(&OrcaRead::system(), id, turn) == Some(true) {
            continue;
        }
        if start >= now - 2 {
            return Ok(false);
        }
        let rows = db.query(&logs, "SELECT DISTINCT process_uuid FROM logs WHERE thread_id=?1 AND ts>=?2 AND target='codex_core::session::turn'
        AND instr(feedback_log_body,?3)>0 LIMIT 2", &[text(id), SqlValue::Integer(start), text(&format!("submission.id=\"{turn}\""))]).map_err(|_| ())?;
        let values = rows
            .iter()
            .map(|row| row.string_or("process_uuid", ""))
            .collect::<Vec<_>>();
        if !owner(&values, start, windows::independent_cli) {
            return Ok(false);
        }
    }
    Ok(matched
        == saved
            .iter()
            .filter(|r| r.str_at("failure_kind") == Some(INTERRUPTED))
            .count())
}
// Only resolve display names for the details page. A desktop "title"
// can contain the entire first prompt, so never use it as a name.
pub(crate) fn fill_names(home: &Path, groups: &mut Json) {
    let Some(path) = database(home, "state_") else {
        return;
    };
    let Some(groups) = groups.as_array_mut() else {
        return;
    };
    let ids = groups
        .iter()
        .filter_map(|g| g.get("items").and_then(Json::as_array))
        .flatten()
        .filter_map(|i| i.str_at("thread_id"))
        .filter(|id| valid_thread_id(id))
        .collect::<std::collections::BTreeSet<_>>();
    let mut names = std::collections::BTreeMap::new();
    let ids: Vec<_> = ids.into_iter().map(text).collect();
    for batch in ids.chunks(200) {
        let sql=format!("SELECT id,substr(name,1,240) AS name FROM threads WHERE id IN ({}) AND length(trim(name))>0",vec!["?";batch.len()].join(","));
        let Ok(rows) = Winsqlite3::system().query(&path, &sql, batch) else {
            break;
        };
        for row in rows {
            if let (Some(id), Some(name)) = (row.str("id"), row.str("name")) {
                let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
                if !name.is_empty() {
                    names.insert(id.to_owned(), name);
                }
            }
        }
    }
    for group in groups {
        let Some(items) = group.get_mut("items").and_then(Json::as_array_mut) else {
            continue;
        };
        for item in items {
            if item.str_at("route") == Some("orca")
                && item.str_at("title").is_some_and(|v| !v.trim().is_empty())
            {
                continue;
            }
            if let Some(name) = item.str_at("thread_id").and_then(|id| names.get(id)) {
                item.set("title", Json::from(name.as_str()));
            }
        }
    }
}

fn user_thread(home: &Path, id: &str) -> bool {
    let Some(path) = database(home, "state_") else {
        return false;
    };
    valid_thread_id(id)&&Winsqlite3::system().query(&path,
 "SELECT id FROM threads WHERE id=?1 AND archived=0 AND attached_thread_parent_id IS NULL
 AND agent_role IS NULL AND agent_nickname IS NULL AND thread_source='user' AND source IN ('vscode','cli','appServer')",
 &[text(id)]).is_ok_and(|r|r.len()==1)
}

// Attached user chats have their own submission and receipt. Never use
// the parent as a substitute target, or an attached chat as the caller.
fn attached_parent(home: &Path, id: &str) -> Option<String> {
    if !valid_thread_id(id) {
        return None;
    }
    let path = database(home, "state_")?;
    let rows = Winsqlite3::system()
        .query(
            &path,
            "SELECT attached_thread_parent_id AS parent FROM threads
         WHERE id=?1 AND archived=0 AND source='vscode' AND thread_source='user'
         AND agent_role IS NULL AND agent_nickname IS NULL
         AND (agent_path IS NULL OR agent_path='/root')
         AND attached_thread_parent_id IS NOT NULL",
            &[text(id)],
        )
        .ok()?;
    let [row] = rows.as_slice() else { return None };
    let parent = row.str("parent")?;
    (parent != id && user_thread(home, parent)).then(|| parent.to_owned())
}

// A goal may be owned by an app-created desktop root. Never use that
// exception for a caller, subagent, or attached conversation. Only the
// goal identifier crosses the restart, never its objective.
fn goal_root(home: &Path, id: &str) -> bool {
    let Some(state) = database(home, "state_") else {
        return false;
    };
    valid_thread_id(id)
        && Winsqlite3::system()
            .query(
                &state,
                "SELECT id FROM threads WHERE id=?1 AND archived=0 AND source='vscode'
         AND thread_source='agent_created_thread' AND attached_thread_parent_id IS NULL
         AND agent_role IS NULL AND agent_nickname IS NULL
         AND (agent_path IS NULL OR agent_path='/root')",
                &[text(id)],
            )
            .is_ok_and(|rows| rows.len() == 1)
}

// Outer None means unavailable, deferred, or inactive. Some(None) means
// an ordinary conversation on a client with or without goal support.
fn goal_binding(home: &Path, id: &str) -> Option<Option<String>> {
    let Some(path) = database(home, "goals_") else {
        return Some(None);
    };
    let rows = Winsqlite3::system()
        .query(
            &path,
            "SELECT goal_id, status, EXISTS(SELECT 1 FROM thread_goal_continuation_deferrals
         WHERE thread_id=?1) AS deferred FROM thread_goals WHERE thread_id=?1 LIMIT 2",
            &[text(id)],
        )
        .ok()?;
    match rows.as_slice() {
        [] => Some(None),
        [r] if r.str("status") == Some("active") && r.int("deferred") == Some(0) => {
            let key = r.str("goal_id")?;
            valid_thread_id(key).then(|| Some(key.to_owned()))
        }
        _ => None,
    }
}

fn same_target(home: &Path, id: &str, row: &Json) -> bool {
    let Some(goal) = goal_binding(home, id) else {
        return false;
    };
    if row.str_at("desktop_goal") != goal.as_deref() {
        return false;
    }
    match row.get("desktop_parent") {
        None => user_thread(home, id) || (goal.is_some() && goal_root(home, id)),
        Some(Json::Str(parent)) => attached_parent(home, id).as_ref() == Some(parent),
        _ => false,
    }
}

fn resume_text<'a>(row: &Json, configured: &'a str) -> &'a str {
    if row.str_at("desktop_goal").is_some() && configured.trim() == "继续" {
        "继续当前会话中未完成的目标，沿用已有进度和约束。"
    } else {
        configured
    }
}

pub(crate) fn no_orca(reader: &OrcaRead, id: &str, turn: &str) -> bool {
    orca_submission(reader, id, turn) == Some(false)
}

pub(crate) fn orca_submission(reader: &OrcaRead, id: &str, turn: &str) -> Option<bool> {
    let db = reader.root().ok()?.join("agent-session-domain.db");
    if !db.try_exists().ok()? {
        return Some(false);
    }
    Winsqlite3::system()
        .query(
            &db,
            "SELECT 1 FROM journal_submission_attempts
             WHERE codex_thread_id=?1 AND codex_turn_id=?2 LIMIT 1",
            &[text(id), text(turn)],
        )
        .ok()
        .map(|rows| !rows.is_empty())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Creator {
    Orca,
    Cli,
    Other,
}

fn creator(home: &Path, id: &str) -> Creator {
    database(home, "state_").and_then(|state| {
        let rows = Winsqlite3::system()
            .query(
                &state,
                "SELECT lower(originator) AS origin, lower(source) AS source FROM threads WHERE id=?1 LIMIT 1",
                &[text(id)],
            ).ok()?;
        let row = rows.first()?;
        match row.str("origin")? {
            "orca_desktop" => Some(Creator::Orca),
            "codex_cli_rs" if row.str("source") == Some("cli") => Some(Creator::Cli),
            _ => None,
        }
    }).unwrap_or(Creator::Other)
}

pub(super) fn owner(
    values: &[String],
    started: i64,
    verify: impl FnOnce(u32, i64) -> bool,
) -> bool {
    writer_pid(Some(values)).is_ok_and(|pid| verify(pid, started))
}

fn writer_pid(values: Option<&[String]>) -> Result<u32, &'static str> {
    let uuid = match values {
        None => return Err("writer_unavailable"),
        Some([]) => return Err("writer_missing"),
        Some([uuid]) => uuid,
        Some(_) => return Err("writer_conflict"),
    };
    let (pid, token) = uuid
        .strip_prefix("pid:")
        .and_then(|s| s.split_once(':'))
        .ok_or("writer_invalid")?;
    pid.parse::<u32>()
        .ok()
        .filter(|p| *p != 0 && valid_thread_id(token))
        .ok_or("writer_invalid")
}

pub(super) fn latest(home: &Path, id: &str) -> Option<(String, String, i64, i64, bool)> {
    let path = database(home, "thread_history_")?;
    let rows=Winsqlite3::system().query(&path,
 "SELECT turn_id,status,started_at,completed_at,error_json,root_turn_id FROM thread_turns
 WHERE thread_id=?1 ORDER BY rollout_ordinal DESC LIMIT 1",&[text(id)]).ok()?;
    let r = rows.first()?;
    let turn = r.str("turn_id")?;
    if !valid_thread_id(turn) {
        return None;
    }
    if let Some(root) = r.str("root_turn_id").filter(|v| *v != turn) {
        // A user may explicitly continue from the side chat into its parent.
        // Prove both ends of that link instead of accepting arbitrary worker turns.
        if !valid_thread_id(root) {
            return None;
        }
        let roots=Winsqlite3::system().query(&path,
            "SELECT thread_id FROM thread_turns WHERE turn_id=?1 AND (root_turn_id IS NULL OR root_turn_id=turn_id) LIMIT 2",
            &[text(root)]).ok()?;
        let [origin] = roots.as_slice() else {
            return None;
        };
        let origin = origin.str("thread_id")?;
        if attached_parent(home, origin).as_deref() != Some(id)
            && attached_parent(home, id).as_deref() != Some(origin)
        {
            return None;
        }
    }
    let quota = r
        .str("error_json")
        .and_then(|s| Json::parse(s).ok())
        .is_some_and(|e| e.str_at("codexErrorInfo") == Some("usageLimitExceeded"));
    Some((
        turn.into(),
        r.str("status")?.into(),
        r.int("started_at")?,
        r.int("completed_at").unwrap_or_default(),
        quota,
    ))
}

pub(crate) fn capture(
    store: &Store,
    process: &dyn ProcessPort,
    now: i64,
    origin: &str,
) -> Vec<Json> {
    capture_for_switch(false, store, process, now, origin)
}

const INTERRUPTED: &str = "manual_restart";
pub(crate) fn capture_for_switch(
    manual: bool,
    store: &Store,
    process: &dyn ProcessPort,
    now: i64,
    origin: &str,
) -> Vec<Json> {
    capture_audited(
        manual,
        store,
        process,
        now,
        origin,
        &mut CaptureAudit::default(),
    )
}

// Capture runs before the desktop stops. Publish only if the switch commits.
#[derive(Default)]
pub(crate) struct CaptureAudit {
    events: Vec<(Json, &'static str)>,
    deadline: Option<std::time::Instant>,
    retry: bool,
    origin: Option<(String, String)>,
    pending: Vec<Json>,
}
impl CaptureAudit {
    pub(crate) fn pin(&mut self, email: &str, key: &str) {
        self.origin = Some((email.to_lowercase(), key.to_owned()));
    }
    fn add(&mut self, id: &str, turn: &str, reason: &'static str) {
        self.retry |= transient(reason);
        self.events.push((
            Json::object([("thread_id", id.into()), ("turn_id", turn.into())]),
            reason,
        ));
    }
    pub(crate) fn pending(&mut self, process: &dyn ProcessPort, stop: i64) -> Option<Vec<Json>> {
        let deadline = Instant::now() + Duration::from_millis(500);
        for row in &mut self.pending {
            let start = row.int_at("started_at")?;
            let generations = process.desktop_writer_generations(
                row.str_at("thread_id")?,
                row.str_at("turn_id")?,
                start,
                row.str_at("failure_kind") == Some(INTERRUPTED),
                deadline,
            );
            if generations.is_empty() {
                return None;
            }
            row.set(
                "desktop_generations",
                Json::Array(
                    generations
                        .into_iter()
                        .map(|(pid, birth)| {
                            Json::object([
                                ("pid", Json::Int(i64::from(pid))),
                                ("birth_ms", Json::Int(birth)),
                            ])
                        })
                        .collect(),
                ),
            );
            row.set("desktop_proof", "pending_owner".into());
            if row.str_at("failure_kind") == Some(INTERRUPTED) {
                row.set("stop_at", Json::Int(stop));
            }
        }
        Some(std::mem::take(&mut self.pending))
    }
    pub(crate) fn commit(
        &self,
        data: &mut Json,
        rows: &[Json],
        fact: &SwitchFact,
        now: f64,
        restarted: bool,
    ) {
        for (key, reason) in &self.events {
            let outcome = if transient(reason) {
                wait(reason)
            } else if *reason != "captured" {
                skip(reason)
            } else if !restarted {
                wait("desktop_not_restarted")
            } else if !rows.iter().any(|r| {
                r.get("thread_id") == key.get("thread_id") && r.get("turn_id") == key.get("turn_id")
            }) {
                skip("changed_before_stop")
            } else {
                ("captured", "owner_verified")
            };
            decision::record(
                data,
                key,
                &fact.operation_id,
                now as i64,
                "capture",
                "none",
                outcome,
            );
        }
    }
}

fn transient(reason: &str) -> bool {
    matches!(
        reason,
        "writer_missing"
            | "writer_unavailable"
            | "owner_unverified"
            | "multiple_candidates"
            | "ambiguous_writer"
            | "zero_candidates"
            | "pipe_open"
            | "timeout"
            | "host_unavailable"
            | "latest_unavailable"
            | "response_shape"
    )
}

fn last_switch(store: &Store) -> Option<SwitchFact> {
    let bytes = std::fs::read(store.data_dir().join("continuation.json")).ok()?;
    SwitchFact::from_json(
        Json::parse_bytes(&bytes)
            .ok()?
            .get("switches")?
            .as_array()?
            .last()?,
    )
    .ok()
}

fn target_matches(auth: &nx_vault::credential::CredentialFacts, f: &SwitchFact) -> bool {
    auth.email.as_deref() == Some(&f.target)
        && nx_vault::credential::live_credential(auth, &f.expected_account_key).is_ok()
}

// File identity detects replacements, ChangeTime also covers in-place rewrites
// with restored last-write time. Neither is used as a login timestamp.
#[cfg(windows)]
type LoginFile = (nx_vault::FileIdentity, i64);
#[cfg(windows)]
fn login_file(file: &File) -> Option<LoginFile> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
    };
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the open handle and writable FILE_BASIC_INFO outlive the call.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((nx_vault::file_identity(file).ok()?, info.ChangeTime))
}
#[cfg(not(windows))]
type LoginFile = ();
#[cfg(not(windows))]
fn login_file(_: &File) -> Option<LoginFile> {
    Some(())
}

// None means the published account has remained current. Once we see a
// departure, even a return to that target needs its own observation.
fn external_login_fence(
    store: &Store,
    operation: &str,
    matches_target: bool,
    auth: &nx_vault::credential::CredentialFacts,
    file: Option<LoginFile>,
    now: i64,
) -> Option<i64> {
    struct Observation {
        home: PathBuf,
        operation: String,
        email: String,
        key: String,
        digest: String,
        mtime_ns: u64,
        file: Option<LoginFile>,
        since: Option<i64>,
    }
    // Keep independent homes separate. Eviction requires a fresh observation.
    static LAST: std::sync::Mutex<Vec<Observation>> = std::sync::Mutex::new(Vec::new());
    let email = auth.email.as_deref().unwrap_or_default();
    let key = auth.account_key.as_deref().unwrap_or_default();
    let mut external = !matches_target;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = last.iter().position(|old| old.home == store.codex_home()) {
        let old = &last[i];
        if old.operation == operation {
            let same_account = old.email.eq_ignore_ascii_case(email) && old.key == key;
            external |= !same_account || old.since.is_some();
            if same_account
                && old.digest == auth.digest
                && old.mtime_ns == auth.mtime_ns
                && file.is_some()
                && old.file == file
            {
                return old.since;
            }
        }
        last.swap_remove(i);
    } else if last.len() >= 32 {
        last.remove(0);
    }
    // A token refresh alone cannot break continuity with a published target.
    let since = external.then(|| now.saturating_mul(1000));
    last.push(Observation {
        home: store.codex_home().into(),
        operation: operation.into(),
        email: email.into(),
        key: key.into(),
        digest: auth.digest.clone(),
        mtime_ns: auth.mtime_ns,
        file,
        since,
    });
    since
}

// One shared budget for all live turns, including discovery and bridge reads.
// Never carry a positive result across passes: ownership or the latest turn can change.
pub(crate) fn manual_capture(
    store: &Store,
    process: &dyn ProcessPort,
    clock: &dyn crate::ports::Clock,
    origin: &str,
    enabled: bool,
    audit: &mut CaptureAudit,
) -> Option<Vec<Json>> {
    let budget = std::time::Instant::now() + std::time::Duration::from_millis(2250);
    let start = clock.monotonic_ms();
    let mut verified = Vec::new();
    for at in [0, 250, 750, 1250, 2000] {
        let delay = u64::saturating_sub(at, clock.monotonic_ms().saturating_sub(start));
        if delay > 0 {
            clock.wait_ms(delay);
        }
        if std::time::Instant::now() >= budget {
            break;
        }
        audit.retry = false;
        audit.deadline = Some(budget);
        audit.events.retain(|(_, reason)| transient(reason));
        let mut previous = std::mem::take(&mut audit.pending);
        previous.append(&mut verified);
        let first_event = audit.events.len();
        let mut rows = if enabled {
            capture_audited(true, store, process, clock.now_unix(), origin, audit)
        } else {
            Vec::new()
        };
        let now = clock.now_unix();
        previous.extend(rows.iter().cloned());
        before_stop(store.codex_home(), &mut rows, now);
        // A read gap is not evidence of completion. Keep only a candidate,
        // never a prior positive, until latest + exact writer are rechecked.
        for mut old in previous {
            let id = old.str_at("thread_id")?;
            let turn = old.str_at("turn_id")?;
            let same =
                |r: &Json| r.str_at("thread_id") == Some(id) && r.str_at("turn_id") == Some(turn);
            if rows.iter().chain(&audit.pending).any(same)
                || audit.events[first_event..]
                    .iter()
                    .any(|(r, reason)| same(r) && !transient(reason) && *reason != "captured")
                || process.orca_submission(id, turn) == Some(true)
                || latest(store.codex_home(), id).is_some_and(|v| !eligible(&old, &v))
            {
                continue;
            }
            audit.add(id, turn, "latest_unavailable");
            old.remove("desktop_proof");
            audit.pending.push(old);
        }
        let live = rows
            .iter()
            .any(|r| r.str_at("failure_kind") == Some(INTERRUPTED));
        let ready = if audit.retry {
            false
        } else if live {
            process.can_handoff_desktop(store, now, &rows)
        } else {
            process.can_stop_desktop(store.codex_home(), now)
        };
        if ready {
            return Some(rows);
        }
        verified = rows;
        if !enabled
            || audit
                .events
                .iter()
                .any(|(_, reason)| *reason == "writer_conflict")
        {
            break;
        }
    }
    Some(verified)
}

pub(crate) fn capture_audited(
    manual: bool,
    store: &Store,
    process: &dyn ProcessPort,
    now: i64,
    origin: &str,
    audit: &mut CaptureAudit,
) -> Vec<Json> {
    let Some((auth, file)) =
        nx_vault::credential::credential_facts_with(store.auth_path(), login_file)
    else {
        return vec![];
    };
    let (Some(email), Some(key)) = (auth.email.as_deref(), auth.account_key.as_deref()) else {
        return vec![];
    };
    if nx_vault::credential::live_credential(&auth, key).is_err() {
        return vec![];
    }
    let previous = last_switch(store);
    let prior = previous.as_ref().filter(|f| target_matches(&auth, f));
    let operation = previous.as_ref().map_or("", |f| f.operation_id.as_str());
    // Even a different identity rejected by a pinned retry breaks continuity.
    let observed = external_login_fence(store, operation, prior.is_some(), &auth, file, now);
    if let Some((expected, expected_key)) = &audit.origin {
        if !expected.eq_ignore_ascii_case(email) || expected_key != key {
            return vec![];
        }
    } else if auth.digest == origin || prior.is_some_and(|f| f.target_auth_sha == origin) {
        audit.pin(email, key);
    } else {
        return vec![];
    }
    let published = previous.as_ref().map_or(0, |f| f.commit_fence);
    let fence = published.max(observed.unwrap_or(0));
    let home = store.codex_home();
    let Some(history) = database(home, "thread_history_") else {
        return vec![];
    };
    let db = Winsqlite3::system();
    let Ok(rows) = db.query(
        &history,
        "SELECT DISTINCT thread_id,turn_id FROM thread_turns
 WHERE (status='failed' AND completed_at BETWEEN ?1 AND ?2)
 OR (?3=1 AND status='inProgress' AND completed_at IS NULL AND started_at BETWEEN ?4 AND ?2)",
        &[
            SqlValue::Integer(now - WINDOW),
            SqlValue::Integer(now),
            SqlValue::Integer(i64::from(manual)),
            SqlValue::Integer(if manual {
                process.desktop_started_at().unwrap_or(published / 1000)
            } else {
                now
            }),
        ],
    ) else {
        return vec![];
    };
    // Classify before any bridge read. An unrelated host must never spend
    // the desktop budget ahead of known desktop candidates.
    let mut candidates = rows
        .iter()
        .filter_map(|r| {
            let id = r.str("thread_id")?;
            let candidate = r.str("turn_id")?;
            match process.orca_submission(id, candidate) {
                Some(true) => return None,
                None => {
                    if creator(home, id) == Creator::Other {
                        audit.add(id, candidate, "host_unavailable");
                    }
                    return None;
                }
                Some(false) => {}
            }
            Some((creator(home, id), id, candidate))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(host, _, _)| *host != Creator::Other);
    candidates
        .into_iter()
        .filter_map(|(host, id, candidate)| {
            let cross_host = host != Creator::Other;
            let Some((turn, status, start, end, quota)) = latest(home, id) else {
                if cross_host {
                    return None;
                }
                audit.add(id, candidate, "latest_unavailable");
                return None;
            };
            if turn != candidate {
                if cross_host {
                    return None;
                }
                audit.add(id, candidate, "turn_changed");
                return None;
            }
            let deadline = audit.deadline;
            let running = manual && status == "inProgress" && end == 0 && start <= now;
            // An Orca-created conversation can move to Desktop. Demand a
            // positive live read before letting it consume desktop retries.
            if running
                && host == Creator::Orca
                && process
                    .desktop_turn_live(
                        id,
                        &turn,
                        None,
                        start,
                        deadline.unwrap_or_else(bridge_deadline),
                    )
                    .is_err()
            {
                // If the probe raced completion, refresh the snapshot once.
                audit.retry |= deadline.is_some()
                    && latest(home, id).is_some_and(|v| v.0 == turn && v.1 != "inProgress");
                return None;
            }
            let mut reject = |reason| {
                // A CLI-created thread can move to desktop, but only an exact
                // verified writer can promote it to a desktop candidate.
                if host == Creator::Cli {
                    return None;
                }
                if cross_host {
                    // A readable conversation alone does not prove a change of host.
                    // Allow for a delayed log after a positive live probe, but never
                    // present an unverified Orca-created cut as a desktop failure.
                    audit.retry |= running && deadline.is_some() && reason == "writer_missing";
                    return None;
                }
                if running && deadline.is_some() {
                    audit.retry = true;
                }
                audit.add(id, &turn, reason);
                None
            };
            // On the first switch only a live turn can rely on the live writer
            // checks alone. A pre-observation failure is indistinguishable from
            // one under another account with a restored mtime, so skip both.
            // After an external login even a live writer cannot prove account.
            if observed.is_some()
                && (!running || previous.is_some())
                && (auth.mtime_ms() == 0 || start <= fence.max(auth.mtime_ms()) / 1000)
            {
                return reject("origin_changed");
            }
            if !running {
                if !quota || status != "failed" || start > end {
                    return reject("not_limit_failure");
                }
                if !(now - WINDOW..=now).contains(&end) {
                    return reject("expired");
                }
                if start < fence / 1000 {
                    return reject("origin_changed");
                }
            }
            let Some(goal) = goal_binding(home, id) else {
                return reject("goal_unavailable");
            };
            let parent = if user_thread(home, id) || (goal.is_some() && goal_root(home, id)) {
                None
            } else if let Some(parent) = attached_parent(home, id) {
                Some(parent)
            } else {
                return reject("not_user_thread");
            };
            let mut writers =
                exec::exact_writers(home, id, &turn, start, if running { now } else { end });
            if writers.as_ref().is_none_or(Vec::is_empty) {
                // Probe the exact local turn even during log lag. A read alone
                // cannot exclude CLI writers and must never grant ownership.
                if let Some(until) = deadline.filter(|_| running && !cross_host) {
                    if process
                        .desktop_turn_live(id, &turn, None, start, until)
                        .is_ok()
                    {
                        // The bridge read itself can outlast the log flush.
                        writers = exec::exact_writers(home, id, &turn, start, now);
                    }
                }
            }
            let verified = writer_pid(writers.as_deref()).and_then(|writer| {
                if running {
                    process
                        .desktop_turn_live(
                            id,
                            &turn,
                            Some(writer),
                            start,
                            deadline.unwrap_or_else(bridge_deadline),
                        )
                        .map_err(|reason| match reason {
                            "turn_inactive"
                            | "orca_owner"
                            | "writer_process_mismatch"
                            | "writer_generation_mismatch"
                            | "writer_conflict"
                            | "writer_invalid" => reason,
                            other if transient(other) => other,
                            _ => "latest_unavailable",
                        })
                } else {
                    process
                        .desktop_turn_owner(writer, start, id, &turn)
                        .then_some(())
                        .ok_or("owner_unverified")
                }
            });
            if let Err(reason) = verified {
                if reason == "orca_owner" {
                    return None;
                }
                if cross_host || !transient(reason) {
                    return reject(reason);
                }
            }
            let mut row = Json::object([
                ("thread_id", Json::from(id)),
                ("turn_id", Json::from(&turn)),
                ("started_at", Json::Int(start)),
                ("completed_at", Json::Int(end)),
                ("detected_at", Json::Int(now)),
                (
                    "failure_kind",
                    Json::from(if running { INTERRUPTED } else { "usage_limit" }),
                ),
                ("route", Json::from("desktop")),
                ("channel", Json::from("desktop")),
                ("origin_account_key", Json::from(key)),
                ("origin_email", Json::from(email)),
                ("origin_auth_sha", Json::from(origin)),
            ]);
            row.set("desktop_origin_fence", Json::Int(fence));
            if let Some(goal) = goal {
                row.set("desktop_goal", goal.into());
            }
            if let Some(parent) = parent {
                row.set("desktop_parent", Json::from(parent));
            }
            if let Some((cwd, epoch)) = exec::thread_location(home, id) {
                if !running {
                    if let Ok(meta) = std::fs::metadata(&epoch) {
                        row.set("desktop_failure_offset", Json::Int(meta.len() as i64));
                    }
                }
                row.set("desktop_cwd", cwd.into());
                row.set("desktop_rollout", epoch.into());
            }
            if let Err(reason) = verified {
                audit.add(id, &turn, reason);
                if let Some([writer]) = writers.as_deref() {
                    row.set("desktop_writer_sha", message_sha(writer).into());
                }
                audit.pending.push(row);
                return None;
            }
            audit.add(id, &turn, "captured");
            row.set("desktop_proof", "submission_process_v1".into());
            row.set("desktop_writer_sha", message_sha(&writers?[0]).into());
            Some(row)
        })
        .collect()
}

pub(crate) fn before_stop(home: &Path, rows: &mut Vec<Json>, stop_at: i64) {
    // A credential refresh is not a task boundary. Recheck the live turn
    // immediately before stopping its owner, then bind the shutdown time.
    rows.retain_mut(|row| {
        if row.str_at("failure_kind") != Some(INTERRUPTED) {
            return true;
        }
        let Some(id) = row.str_at("thread_id") else {
            return false;
        };
        let Some((turn, status, start, end, quota)) = latest(home, id) else {
            return false;
        };
        if row.str_at("turn_id") != Some(&turn) || row.int_at("started_at") != Some(start) {
            return false;
        }
        if status == "failed" && quota && end >= start && end <= stop_at {
            // The original live submission exhausted its quota during
            // preflight. Bind the failure instead of losing the turn.
            row.set("failure_kind", "usage_limit".into());
            row.set("completed_at", Json::Int(end));
            return true;
        }
        row.set("stop_at", Json::Int(stop_at));
        status == "inProgress" && end == 0
    });
}

fn eligible(row: &Json, current: &(String, String, i64, i64, bool)) -> bool {
    let (turn, status, start, end, quota) = current;
    row.str_at("turn_id") == Some(turn)
        && row.int_at("started_at") == Some(*start)
        && match row.str_at("failure_kind") {
            Some(INTERRUPTED) => {
                row.int_at("completed_at") == Some(0)
                    && ((status == "inProgress" && *end == 0)
                        || (status == "interrupted"
                            && *end >= row.int_at("stop_at").unwrap_or(i64::MAX)
                            && *end <= row.int_at("commit_fence").unwrap_or(0) / 1000 + 30))
            }
            Some("usage_limit") => {
                status == "failed" && *quota && row.int_at("completed_at") == Some(*end)
            }
            _ => false,
        }
}

fn independently_captured(row: &Json, route: &str, since: i64) -> Option<()> {
    let start = row.int_at("started_at")?;
    let end = row.int_at("completed_at")?;
    if start < since
        || !valid_thread_id(row.str_at("turn_id")?)
        || row.str_at("channel")? != route
        || !Path::new(row.str_at(&format!("{route}_cwd"))?).is_absolute()
        || !Path::new(row.str_at(&format!("{route}_rollout"))?).is_absolute()
    {
        return None;
    }
    digest(row.str_at("origin_auth_sha")?)?;
    match route {
        "desktop" if row.str_at("desktop_proof")? == "submission_process_v1" => {
            let detected = row.int_at("detected_at")?;
            match row.str_at("failure_kind")? {
                "usage_limit"
                    if end >= start && (end..=end.saturating_add(WINDOW)).contains(&detected) =>
                {
                    Some(())
                }
                INTERRUPTED if end == 0 && detected >= start => Some(()),
                _ => None,
            }
        }
        "cli" if row.str_at("failure_kind")? == "usage_limit" && end >= start => {
            crate::codex_cli_resume::independent_proof(row, start, end)
        }
        _ => None,
    }
}

fn replaceable<'a>(
    old: &Json,
    row: &Json,
    mut attempts: impl Iterator<Item = &'a Attempt>,
) -> bool {
    if restricted(old) || restricted(row) {
        return false;
    }
    if old.str_at("turn_id") == row.str_at("turn_id") {
        old.str_at("state") == Some("blocked")
            && old.str_at("reason") == Some("orca_no_binding")
            && !["claim", "request_id", "receipt"]
                .iter()
                .any(|k| old.get(k).is_some_and(Json::truthy))
    } else {
        if old.str_at("thread_id") != row.str_at("thread_id")
            || old.str_at("route") != row.str_at("route")
        {
            return false;
        }
        if matches!(old.str_at("state"), Some("done" | "retired")) {
            return true;
        }
        let host = match row.str_at("route") {
            Some("desktop") => Host::ChatGptDesktop,
            Some("cli") => Host::CodexCli,
            _ => return false,
        };
        attempts.any(|attempt| {
            let cut = &attempt.action().cut;
            if cut.target.host != host
                || cut.target.execution_host != "local"
                || old.str_at("thread_id") != Some(&cut.target.provider_thread)
                || old.str_at("turn_id") != Some(&cut.old_turn)
                || old.str_at("operation_id")
                    != attempt.action().expected.switch_operation.as_deref()
            {
                return false;
            }
            match attempt.successor() {
                Some(turn) => row.str_at("turn_id") == Some(turn)
                    || (host == Host::ChatGptDesktop
                        && old.str_at("state")==Some("queued")
                        && !["pending_receipt","claim","request_id","receipt"].iter()
                            .any(|k|old.get(k).is_some_and(Json::truthy))
                        && predecessor::finished_before(attempt,row)) ,
                None => {
                    let legacy = attempt.state() == State::Superseded
                        && attempt.presentation_state() == State::Reconciling;
                    let pending = host == Host::ChatGptDesktop
                        && row.str_at("failure_kind") == Some("usage_limit")
                        && matches!(attempt.state(), State::Reconciling | State::AwaitingStart);
                    let exact = matches!(attempt.admission(), Some(Admission::Accepted { operation, .. })
                        if host != Host::ChatGptDesktop || row.str_at("failure_kind") != Some("usage_limit")
                            || row.str_at("turn_id") == Some(operation));
                    // Candidate only. Require terminal history under the reservation lock.
                    let later = pending && attempt.state() == State::Reconciling
                        && row.int_at("started_at") > Some(attempt.dispatched_at());
                    (((legacy || pending) && exact) || later)
                        && old.str_at("state") == Some("queued")
                        && !["pending_receipt", "claim", "request_id", "receipt"]
                            .iter()
                            .any(|k| old.get(k).is_some_and(Json::truthy))
                        && independently_captured(
                            row,
                            row.str_at("route").unwrap(),
                            attempt.dispatched_at(),
                        )
                        .is_some()
                }
            }
        })
    }
}

// A live zero can interrupt only work that can be resumed by this
// desktop. Repeat the full check at the stop boundary as ownership and
// the latest turn can change while a candidate is being verified.
#[cfg(windows)]
pub(crate) fn resumable_zero(store: &Store, now: i64, rows: &[Json], settings: &Json) -> bool {
    let home = store.codex_home();
    let Ok(ledger) = ContinuationStore::open(store.data_dir(), now as f64) else {
        return false;
    };
    if ledger.blocked {
        return false;
    }
    let reader = OrcaRead::system().with_store_dir(store.data_dir());
    let mut any = false;
    for row in rows
        .iter()
        .filter(|row| row.str_at("failure_kind") == Some(INTERRUPTED))
    {
        let (Some(id), Some(turn)) = (row.str_at("thread_id"), row.str_at("turn_id")) else {
            return false;
        };
        if !same_target(home, id, row)
            || row.str_at("desktop_rollout").is_none()
            || !no_orca(&reader, id, turn)
            || ledger.consumed(row)
            || ledger
                .data
                .get_path(&["work", id])
                .is_some_and(|old| !replaceable(old, row, ledger.visible_attempts()))
            || ledger.attempts().any(|a| {
                a.action().cut.target.provider_thread == id && a.action().cut.old_turn == turn
            })
            || caller(home, settings, id, &ledger).is_none()
        {
            return false;
        }
        any = true;
    }
    any && idle_except(home, now, rows).is_ok_and(|idle| idle)
}

pub(crate) fn same_handoff(rows: &[Json], allowed: &[Json]) -> bool {
    rows.iter()
        .filter(|row| row.str_at("failure_kind") == Some(INTERRUPTED))
        .all(|row| {
            allowed.iter().any(|old| {
                [
                    "thread_id",
                    "turn_id",
                    "started_at",
                    "desktop_parent",
                    "desktop_goal",
                    "desktop_cwd",
                    "desktop_rollout",
                    "origin_account_key",
                    "origin_email",
                ]
                .iter()
                .all(|key| old.get(key) == row.get(key))
                    && old.str_at("failure_kind") == Some(INTERRUPTED)
            })
        })
}

fn restricted(row: &Json) -> bool {
    ["hidden", "paused", "unresolved"]
        .iter()
        .any(|k| row.get(k).is_some_and(Json::truthy))
}

fn occupied(ledger: &ContinuationStore, row: &Json) -> bool {
    ledger.consumed(row)
        || ledger.attempts().any(|a| {
            let cut = &a.action().cut;
            Some(cut.target.provider_thread.as_str()) == row.str_at("thread_id")
                && Some(cut.old_turn.as_str()) == row.str_at("turn_id")
        })
}

fn bind_one(
    data: &mut Json,
    row: &Json,
    fact: &SwitchFact,
    now: f64,
    ledger: &ContinuationStore,
) -> Outcome {
    if !fact.enabled
        || (fact.balance && !fact.desktop_handoff(row))
        || fact.origin == fact.target
        || fact.operation_id.is_empty()
    {
        return skip("switch_ineligible");
    }
    let Some(id) = row.str_at("thread_id").filter(|id| valid_thread_id(id)) else {
        return skip("invalid_thread");
    };
    if !row.str_at("turn_id").is_some_and(valid_thread_id) {
        return skip("invalid_turn");
    }
    if !matches!(row.str_at("route"), Some("desktop" | "cli")) {
        return ("delegated_other_host", "other_route");
    }
    let prior = SwitchFact::from_switches(data);
    let stable_origin = match prior.as_slice() {
        [.., previous, current] => {
            current.operation_id == fact.operation_id
                && previous.target == fact.origin
                && row.str_at("origin_account_key") == Some(&previous.expected_account_key)
                && row.int_at("desktop_origin_fence") == Some(previous.commit_fence)
        }
        _ => false,
    };
    if row
        .str_at("origin_email")
        .is_some_and(|email| !email.eq_ignore_ascii_case(&fact.origin))
        || (!stable_origin && row.str_at("origin_auth_sha") != Some(&fact.origin_auth_sha))
    {
        return skip("origin_changed");
    }
    if restricted(row) {
        return skip("restricted");
    }
    if occupied(ledger, row) {
        return ("consumed", "turn_claimed");
    }
    let mut next = row.clone();
    let desktop = row.str_at("route") == Some("desktop");
    if let Some(old) = data.get_path(&["work", id]) {
        if restricted(old) {
            return skip("restricted");
        }
        if old.str_at("route") != row.str_at("route")
            && old.str_at("turn_id") != row.str_at("turn_id")
        {
            return ("delegated_other_host", "different_route");
        }
        let candidates = || {
            ledger.attempts().filter(|a| {
                data.get_path(&["hidden_attempts", &a.request().operation])
                    .and_then(Json::as_bool)
                    != Some(true)
                    && (a.successor().is_some() || ledger.consumed(old))
            })
        };
        if !replaceable(old, row, candidates()) {
            return skip("work_conflict");
        }
        if desktop
            && row.str_at("failure_kind") == Some("usage_limit")
            && old.str_at("turn_id") != row.str_at("turn_id")
            && !matches!(old.str_at("state"), Some("done" | "retired"))
        {
            let mut prior = candidates().filter(|a| replaceable(old, row, std::iter::once(*a)));
            let Some(a) = prior.next() else {
                return skip("missing_predecessor");
            };
            if prior.next().is_some() {
                return skip("ambiguous_predecessor");
            }
            if a.state() == State::Finished
                && a.successor() != row.str_at("turn_id")
                && ledger.session_conflicts(&a.action().cut).next().is_some()
            {
                return skip("work_conflict");
            }
            // This is only a pending candidate. No attempt or claim is released at bind.
            next.set("desktop_predecessor", a.request().operation.as_str().into());
        }
    }
    if desktop {
        next.set("desktop_switch", Json::from(&fact.operation_id));
    }
    ready_account(&mut next, fact, now);
    let outcome = if row.str_at("desktop_proof") == Some("pending_owner") {
        wait("owner_unverified")
    } else if !desktop {
        ("delegated_other_host", "cli")
    } else if next.get("desktop_predecessor").is_some() {
        ("queued", "verify_predecessor")
    } else {
        ("queued", "bound")
    };
    let Some(work) = data.get_mut("work") else {
        return skip("work_unavailable");
    };
    work.set(id, next);
    outcome
}

pub(crate) fn bind(
    data: &mut Json,
    rows: &[Json],
    fact: &SwitchFact,
    now: f64,
    ledger: &ContinuationStore,
) {
    for row in rows {
        let old = row
            .str_at("thread_id")
            .and_then(|id| data.get_path(&["work", id]));
        let state = old.map_or("none", |w| {
            ledger
                .attempts()
                .find(|a| {
                    let cut = &a.action().cut;
                    w.str_at("thread_id") == Some(&cut.target.provider_thread)
                        && w.str_at("turn_id") == Some(&cut.old_turn)
                })
                .map_or_else(|| decision::state(w), |a| a.state().name())
        });
        let outcome = bind_one(data, row, fact, now, ledger);
        decision::record(
            data,
            row,
            &fact.operation_id,
            now as i64,
            "bind",
            state,
            outcome,
        );
    }
}

trait Bridge {
    fn set_deadline(&mut self, _until: std::time::Instant) {}
    fn failure(&self) -> &'static str {
        "response_shape"
    }
    fn request(&mut self, method: &str, params: Json) -> Option<Json>;
}

// OpenAI.Codex 26.1218.6710.0 rejects undeclared properties. Both modes
// run the same last local checks, but only ExpectedTurn gives the host an
// atomic turn precondition. Choose once before reservation, never on retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendMode {
    LocalChecks,
    ExpectedTurn,
}

fn send_mode(catalog: &Json) -> Result<SendMode, Outcome> {
    let mut matches = catalog
        .get("tools")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|tool| {
            tool.str_at("namespace") == Some("codex_app")
                && tool.str_at("name") == Some("send_message_to_thread")
        });
    let Some(tool) = matches.next() else {
        return Err(skip("send_tool_unavailable"));
    };
    if matches.next().is_some() {
        return Err(skip("ambiguous_send_tool"));
    }
    let fields = tool
        .get_path(&["inputSchema", "properties"])
        .filter(|p| p.contains_key("threadId") && p.contains_key("prompt"))
        .ok_or(skip("send_parameters_unavailable"))?;
    if fields.get("expectedTurnId").and_then(|v| v.str_at("type")) == Some("string") {
        Ok(SendMode::ExpectedTurn)
    } else if tool
        .get_path(&["inputSchema", "required"])
        .and_then(Json::as_array)
        .is_some_and(|keys| {
            keys.iter()
                .any(|key| key.as_str() == Some("expectedTurnId"))
        })
    {
        Err(skip("required_expected_turn_id_not_string"))
    } else {
        Ok(SendMode::LocalChecks)
    }
}

fn tool_fields<'a>(catalog: &'a Json, name: &str) -> Option<&'a Json> {
    let mut tools = catalog.get("tools")?.as_array()?.iter().filter(|tool| {
        tool.str_at("namespace") == Some("codex_app") && tool.str_at("name") == Some(name)
    });
    let fields = tools.next()?.get_path(&["inputSchema", "properties"])?;
    tools.next().is_none().then_some(fields)
}

fn read_fields(catalog: &Json) -> Option<&Json> {
    let fields = tool_fields(catalog, "read_thread")?;
    (fields.contains_key("threadId")
        && fields
            .get("includeTurns")
            .and_then(|v| v.str_at("type"))
            .is_none_or(|kind| kind == "boolean"))
    .then_some(fields)
}

fn bridge_capability(doc: &Json) -> (bool, bool) {
    let Some(tools) = doc.get("tools").and_then(Json::as_array) else {
        return (false, false);
    };
    let send = tools.iter().any(|tool| {
        tool.str_at("namespace") == Some("codex_app")
            && tool.str_at("name") == Some("send_message_to_thread")
    });
    (send, read_fields(doc).is_some() && send_mode(doc).is_ok())
}

#[cfg(windows)]
pub(crate) fn shadow_probe(
    commit: i64,
    caller: Option<&str>,
    cut: &nx_continuation::machine::Cut,
) -> nx_continuation::machine::ChannelCapability {
    let Ok(mut pipe) = windows::Pipe::discover(
        commit,
        bridge_deadline(),
        None,
        None,
        windows::Probe::Target {
            source: caller.unwrap_or(&cut.target.provider_thread),
            thread: &cut.target.provider_thread,
            turn: &cut.old_turn,
            check: Check::Quota,
        },
    ) else {
        return Default::default();
    };
    let (command, parameters) = bridge_capability(pipe.catalog());
    let reachable = caller
        .filter(|id| valid_thread_id(id) && *id != cut.target.provider_thread)
        .is_some_and(|id| {
            verify_state(
                &mut pipe,
                id,
                &cut.target.provider_thread,
                &cut.old_turn,
                Check::Quota,
            )
        });
    nx_continuation::machine::ChannelCapability {
        command,
        parameters,
        reachable,
        preserves_context: reachable,
        // The bridge can return a successor ID, but does not publish a
        // durable admission/operation lookup contract in its tool catalog.
        ..Default::default()
    }
}

#[cfg(not(windows))]
pub(crate) fn shadow_probe(
    _: i64,
    _: Option<&str>,
    _: &nx_continuation::machine::Cut,
) -> nx_continuation::machine::ChannelCapability {
    Default::default()
}

fn call(pipe: &mut dyn Bridge, source: &str, tool: &str, args: Json) -> Option<Json> {
    let call_id = format!("nx-{}", nx_vault::random_hex(16));
    call_with_id(pipe, source, tool, args, &call_id)
}

fn call_with_id(
    pipe: &mut dyn Bridge,
    source: &str,
    tool: &str,
    args: Json,
    call_id: &str,
) -> Option<Json> {
    let reply = pipe.request(
        "tools/call",
        Json::object([
            ("arguments", args),
            ("callerSource", Json::from("codex")),
            ("hostId", Json::from("local")),
            ("callId", Json::from(call_id)),
            ("namespace", Json::from("codex_app")),
            ("threadId", Json::from(source)),
            ("turnId", Json::from(call_id)),
            ("tool", Json::from(tool)),
        ]),
    )?;
    if reply.bool_at("success") != Some(true) {
        return None;
    }
    let [item] = reply.get("contentItems")?.as_array()? else {
        return None;
    };
    if item.str_at("type") != Some("inputText") {
        return None;
    }
    nx_vault::json::parse_unique_keys(item.str_at("text")?.as_bytes()).ok()
}

fn bridge_deadline() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(5)
}
#[cfg(windows)]
pub(crate) fn active(id: &str, turn: &str) -> bool {
    live_on_bridge(&OrcaRead::system(), id, turn, None, 0, bridge_deadline()).is_ok()
}
#[cfg(windows)]
pub(crate) fn live_on_bridge(
    reader: &OrcaRead,
    id: &str,
    turn: &str,
    writer: Option<u32>,
    started: i64,
    deadline: std::time::Instant,
) -> Result<(), &'static str> {
    windows::Pipe::discover(
        0,
        deadline,
        writer.map(|pid| (pid, started)),
        None,
        windows::Probe::Target {
            source: id,
            thread: id,
            turn,
            check: Check::Running,
        },
    )?;
    match orca_submission(reader, id, turn) {
        Some(true) => return Err("orca_owner"),
        None => return Err("host_unavailable"),
        Some(false) => {}
    }
    Ok(())
}
#[derive(Clone, Copy)]
enum Check {
    Running,
    Restart,
    Quota,
}
fn verify_state(pipe: &mut dyn Bridge, source: &str, id: &str, turn: &str, check: Check) -> bool {
    check_state(pipe, source, id, turn, check).is_ok()
}
fn check_state(
    pipe: &mut dyn Bridge,
    source: &str,
    id: &str,
    turn: &str,
    check: Check,
) -> Result<(), &'static str> {
    let doc = call(
        pipe,
        source,
        "read_thread",
        Json::object([
            ("threadId", Json::from(id)),
            ("hostId", Json::from("local")),
            ("turnLimit", Json::Int(1)),
            ("includeOutputs", Json::Bool(false)),
            ("maxOutputCharsPerItem", Json::Int(0)),
        ]),
    )
    .ok_or_else(|| pipe.failure())?;
    let thread = doc.get("thread").ok_or("response_shape")?;
    let Some([last]) = doc.get("turns").and_then(Json::as_array) else {
        return Err("response_shape");
    };
    let state = thread.get("status").and_then(|s| s.str_at("type"));
    if state.is_none()
        || thread.str_at("id").is_none()
        || thread.str_at("kind").is_none()
        || last.str_at("id").is_none()
        || last.str_at("status").is_none()
        || thread
            .get("hostId")
            .is_some_and(|host| host.as_str().is_none())
    {
        return Err("response_shape");
    }
    let idle = matches!(state, Some("idle" | "notLoaded"));
    (thread.str_at("id") == Some(id)
        && thread.str_at("kind") == Some("codex")
        && thread.str_at("hostId").is_none_or(|host| host == "local")
        && thread
            .get_path(&["status", "activeFlags"])
            .is_none_or(|flags| flags.as_array().is_some_and(|a| a.is_empty()))
        && last.str_at("id") == Some(turn)
        && match check {
            Check::Running => {
                state == Some("active") && last.str_at("status") == Some("inProgress")
            }
            Check::Quota => idle && last.str_at("status") == Some("failed"),
            Check::Restart => {
                idle && matches!(last.str_at("status"), Some("interrupted" | "inProgress"))
            }
        })
    .then_some(())
    .ok_or("turn_inactive")
}

fn send(
    pipe: &mut dyn Bridge,
    source: &str,
    id: &str,
    turn: &str,
    message: &str,
    request: &str,
    mode: SendMode,
) -> Option<String> {
    let mut args = Json::object([
        ("threadId", Json::from(id)),
        ("hostId", Json::from("local")),
        ("prompt", Json::from(message)),
    ]);
    if mode == SendMode::ExpectedTurn {
        args.set("expectedTurnId", turn.into());
    }
    let doc = call_with_id(
        pipe,
        source,
        "send_message_to_thread",
        args,
        &format!("nx-{request}"),
    )?;
    let next = doc.str_at("turnId")?;
    (doc.str_at("threadId") == Some(id) && valid_thread_id(next) && turn != next)
        .then(|| next.to_owned())
}

/// Durable checkpoint for the input log before the bridge could send.
struct DesktopCursor<'a> {
    ordinal: i64,
    offset: u64,
    message_sha: &'a str,
    source_sha: Option<&'a str>,
}

fn digest(value: &str) -> Option<&str> {
    (value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())).then_some(value)
}

// Decode only character data. Tags, attributes, comments and nested markup
// cannot supply evidence, even if they contain an otherwise valid envelope.
fn delegation(output: &str) -> Option<(&str, String)> {
    let body = output
        .trim()
        .strip_prefix("<codex_delegation>")?
        .strip_suffix("</codex_delegation>")?
        .trim();
    let (source, rest) = body
        .strip_prefix("<source_thread_id>")?
        .split_once("</source_thread_id>")?;
    if !valid_thread_id(source) {
        return None;
    }
    let text = rest
        .trim()
        .strip_prefix("<input>")?
        .strip_suffix("</input>")?;
    if text.contains('<') {
        return None;
    }
    let mut parts = text.split('&');
    let mut input = parts.next()?.to_owned();
    for part in parts {
        let (entity, tail) = part.split_once(';')?;
        input.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "apos" => '\'',
            "quot" => '"',
            _ if entity.starts_with("#x") => {
                char::from_u32(u32::from_str_radix(&entity[2..], 16).ok()?)?
            }
            _ => char::from_u32(entity.strip_prefix('#')?.parse().ok()?)?,
        });
        input.push_str(tail);
    }
    Some((source, input))
}

// Keep only the identity and content digests until the corresponding
// item_completed event. An echo is never a second source of admission.
struct DelegatedOutput {
    output: String,
    source: String,
    call: Option<String>,
    item: Option<String>,
    echoed: bool,
}

fn output_id(doc: &Json, keys: &[&str]) -> Result<Option<String>, Outcome> {
    let mut result = None;
    for value in keys.iter().filter_map(|key| doc.get(key)) {
        let id = value
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or(skip("echo_id_mismatch"))?;
        let digest = message_sha(id);
        if result.as_ref().is_some_and(|r| r != &digest) {
            return Err(skip("echo_id_mismatch"));
        }
        result = Some(digest);
    }
    Ok(result)
}

impl DelegatedOutput {
    fn check_fields(&self, doc: &Json, turn: &str) -> Result<(), Outcome> {
        if doc.contains_key("role") {
            return Err(skip("invalid_delegation_role"));
        }
        if doc
            .get("namespace")
            .is_some_and(|v| v.as_str() != Some("codex_app"))
            || doc
                .get("name")
                .is_some_and(|v| v.as_str() != Some("send_message_to_thread"))
        {
            return Err(skip("invalid_tool"));
        }
        if ["turn_id", "turnId"]
            .iter()
            .filter_map(|k| doc.get(k))
            .any(|v| v.as_str() != Some(turn))
        {
            return Err(skip("echo_id_mismatch"));
        }
        if output_id(doc, &["source_thread_id", "sourceThreadId"])?
            .is_some_and(|s| s != self.source)
        {
            return Err(skip("source_mismatch"));
        }
        Ok(())
    }

    fn check_echo(&mut self, payload: &Json, item: &Json, turn: &str) -> Result<(), Outcome> {
        if self.echoed {
            return Err(skip("duplicate_output"));
        }
        for doc in [payload, item] {
            self.check_fields(doc, turn)?;
            if let Some(meta) = doc.get("internal_chat_message_metadata_passthrough") {
                self.check_fields(meta, turn)?
            }
        }
        if output_id(item, &["call_id", "callId"])? != self.call
            || output_id(item, &["id", "item_id", "itemId"])? != self.item
            || output_id(payload, &["call_id", "callId"])?
                .is_some_and(|id| Some(&id) != self.call.as_ref())
        {
            return Err(skip("echo_id_mismatch"));
        }
        if !item
            .str_at("output")
            .is_some_and(|s| message_sha(s) == self.output)
        {
            return Err(skip("echo_output_mismatch"));
        }
        self.echoed = true;
        Ok(())
    }
}

impl<'a> DesktopCursor<'a> {
    fn parse(value: &'a str) -> Option<Self> {
        let (fields, versioned) = value
            .strip_prefix("v2:")
            .map_or((value, false), |s| (s, true));
        let mut fields = fields.split(':');
        let ordinal = fields.next()?.parse().ok()?;
        let offset = fields.next()?.parse().ok()?;
        let message_sha = digest(fields.next()?)?;
        let source_sha = if versioned {
            Some(digest(fields.next()?)?)
        } else {
            None
        };
        if fields.next().is_some() || ordinal < 0 || offset == 0 {
            return None;
        }
        Some(Self {
            ordinal,
            offset,
            message_sha,
            source_sha,
        })
    }

    #[cfg(test)]
    fn input(&self, path: &Path, turn: &str) -> Option<bool> {
        self.inspect(path, turn, &mut wait("input_unverified"))
    }

    fn inspect(&self, path: &Path, turn: &str, reason: &mut Outcome) -> Option<bool> {
        self.inspect_receipt(path, turn, reason, false)
    }

    fn inspect_receipt(
        &self,
        path: &Path,
        turn: &str,
        reason: &mut Outcome,
        require_delegation: bool,
    ) -> Option<bool> {
        let mut file = File::open(path).ok()?;
        let before = file.metadata().ok()?;
        let delta = before.len().checked_sub(self.offset)?;
        if !rollout_boundary(&mut file, self.offset) {
            return None;
        }
        let mut reader = BufReader::new((&mut file).take(delta));
        let result = self.scan(&mut reader, turn, reason, require_delegation)?;
        if reader.get_ref().limit() != 0 || !reader.buffer().is_empty() {
            return None;
        }
        drop(reader);
        let after = std::fs::metadata(path).ok()?;
        if before.len() != after.len()
            || before.modified().ok()? != after.modified().ok()?
            || !rollout_boundary(&mut file, self.offset)
            || !rollout_boundary(&mut file, after.len())
        {
            return None;
        }
        Some(result)
    }

    // Some(false) is reserved for positive evidence of another submission.
    // Scan through the final newline before adopting either conclusion.
    #[cfg(test)]
    fn exclusive_input(&self, input: impl BufRead, turn: &str) -> Option<bool> {
        self.scan(input, turn, &mut wait("input_unverified"), false)
    }

    fn scan(
        &self,
        mut input: impl BufRead,
        turn: &str,
        reason: &mut Outcome,
        require_delegation: bool,
    ) -> Option<bool> {
        let mut started = false;
        let mut task_started = false;
        let mut submitted = false;
        let mut delegated: Option<DelegatedOutput> = None;
        let mut ordinary_call = false;
        let mut user_event = false;
        let mut user_item = false;
        let mut competing = false;
        let mut line = Vec::new();
        loop {
            line.clear();
            if input
                .by_ref()
                .take(64 * 1024 * 1024)
                .read_until(b'\n', &mut line)
                .ok()?
                == 0
            {
                break;
            }
            if line.pop() != Some(b'\n') {
                return None;
            }
            let record = nx_vault::json::parse_unique_keys(&line).ok()?;
            let payload = record.get("payload")?;
            match record.str_at("type")? {
                "event_msg"
                    if matches!(
                        payload.str_at("type"),
                        Some("task_started" | "turn_started")
                    ) =>
                {
                    let id = payload.str_at("turn_id")?;
                    if !valid_thread_id(id) {
                        return None;
                    }
                    if id != turn {
                        competing = true;
                    } else if started {
                        return None;
                    } else {
                        started = true;
                        task_started = payload.str_at("type") == Some("task_started");
                    }
                }
                "event_msg"
                    if payload.str_at("type") == Some("item_completed")
                        && payload.get("item").and_then(|i| i.str_at("type"))
                            == Some("FunctionCallOutput") =>
                {
                    let item = payload.get("item")?;
                    let envelope = item
                        .str_at("output")
                        .is_some_and(|s| s.contains("<codex_delegation"));
                    match delegated.as_mut() {
                        Some(d) if !d.echoed || envelope => {
                            if let Err(outcome) = d.check_echo(payload, item, turn) {
                                *reason = outcome;
                                return None;
                            }
                        }
                        None if envelope => {
                            *reason = skip("orphan_echo");
                            return None;
                        }
                        _ => {}
                    }
                }
                "response_item"
                    if payload.str_at("type") == Some("function_call_output")
                        && payload.contains_key("role")
                        && payload
                            .str_at("output")
                            .is_some_and(|s| s.contains("<codex_delegation")) =>
                {
                    *reason = skip("invalid_delegation_role");
                    return None;
                }
                "event_msg"
                    if payload.str_at("type") == Some("item_completed")
                        && payload.get("item").and_then(|item| item.str_at("type"))
                            == Some("UserMessage") =>
                {
                    competing |= user_item
                        || !started
                        || payload.str_at("turn_id").is_some_and(|t| t != turn);
                    user_item = true;
                }
                "event_msg" if payload.str_at("type") == Some("user_message") => {
                    // A user.text response can have one matching event echo. A
                    // delegation is a tool output and cannot own a user event.
                    competing |= user_event
                        || !started
                        || payload
                            .str_at("message")
                            .is_none_or(|text| message_sha(text) != self.message_sha)
                        || payload
                            .get("turn_id")
                            .is_some_and(|id| id.as_str() != Some(turn));
                    user_event = true;
                }
                "response_item" if payload.str_at("type") == Some("function_call") => {
                    let id = payload.str_at("call_id")?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    // A normal tool call cannot authenticate a delegation,
                    // even with another id. Only a completed id-less handoff
                    // can be followed by the new turn's own tool activity.
                    ordinary_call |= !delegated
                        .as_ref()
                        .is_some_and(|d| d.echoed && d.call.is_none());
                }
                "response_item" if payload.str_at("role") == Some("user") => {
                    if payload.str_at("type").is_some_and(|kind| kind != "message") {
                        return None;
                    }
                    let meta = payload.get("internal_chat_message_metadata_passthrough")?;
                    let kinds = meta.get("content_item_kinds")?.as_array()?;
                    if !kinds.is_empty()
                        && kinds.iter().all(|kind| {
                            matches!(
                                kind.as_str(),
                                Some("agents_md.instructions" | "environments.environment_context")
                            )
                        })
                    {
                        continue;
                    }
                    let [kind] = kinds else {
                        return None;
                    };
                    let [item] = payload.get("content")?.as_array()? else {
                        return None;
                    };
                    if kind.as_str() != Some("user.text")
                        || item.str_at("type") != Some("input_text")
                    {
                        return None;
                    }
                    let id = meta.str_at("turn_id")?;
                    if !valid_thread_id(id) {
                        return None;
                    }
                    if !started && !competing {
                        return None;
                    }
                    competing |= submitted
                        || id != turn
                        || message_sha(item.str_at("text")?) != self.message_sha;
                    submitted = true;
                }
                "response_item" if payload.str_at("type") == Some("function_call_output") => {
                    let Some(output) = payload.str_at("output") else {
                        continue;
                    };
                    if !output.contains("<codex_delegation") {
                        continue;
                    }
                    if delegated.is_some() {
                        *reason = skip("duplicate_output");
                        return None;
                    }
                    let (source, message) = delegation(output)?;
                    let meta = payload.get("internal_chat_message_metadata_passthrough")?;
                    if message_sha(source) != self.source_sha? {
                        *reason = skip("source_mismatch");
                        return None;
                    }
                    if !task_started
                        || meta.str_at("turn_id")? != turn
                        || message_sha(&message) != self.message_sha
                    {
                        return None;
                    }
                    let identity = || -> Result<DelegatedOutput, Outcome> {
                        let d = DelegatedOutput {
                            output: message_sha(output),
                            source: message_sha(source),
                            call: output_id(payload, &["call_id", "callId"])?,
                            item: output_id(payload, &["id", "item_id", "itemId"])?,
                            echoed: false,
                        };
                        d.check_fields(payload, turn)?;
                        d.check_fields(meta, turn)?;
                        Ok(d)
                    };
                    delegated = match identity() {
                        Ok(d) => Some(d),
                        Err(outcome) => {
                            *reason = outcome;
                            return None;
                        }
                    };
                    competing |= submitted;
                    submitted = true;
                }
                _ => {}
            }
        }
        let unpaired_event = (user_item || user_event) && (delegated.is_some() || !submitted);
        if unpaired_event || (competing && submitted) {
            Some(false)
        } else if delegated.is_some() && ordinary_call {
            // Check after scanning both orders of the call/output pair.
            *reason = skip("ordinary_tool_call");
            None
        } else {
            (submitted && (!require_delegation || delegated.is_some())).then_some(true)
        }
    }
}

fn message_sha(message: &str) -> String {
    nx_vault::sha256::hex(&nx_vault::sha256::sha256(message.as_bytes()))
}

fn rollout_boundary(file: &mut File, offset: u64) -> bool {
    offset.checked_sub(1).is_some_and(|end| {
        let mut byte = [0];
        file.seek(SeekFrom::Start(end)).is_ok()
            && file.read_exact(&mut byte).is_ok()
            && byte == [b'\n']
    })
}

fn confirm_desktop_start(
    ledger: &mut ContinuationStore,
    attempt: &Attempt,
    now: i64,
    turn: &str,
    start: &exec::StartedTurn,
    input: Option<bool>,
) -> Option<Attempt> {
    match input {
        Some(true) => exec::confirm(ledger, attempt, now, turn, start)
            .ok()
            .flatten(),
        Some(false) => exec::supersede(ledger, attempt, now),
        None => None,
    }
}

fn caller(
    home: &Path,
    settings: &Json,
    target: &str,
    ledger: &ContinuationStore,
) -> Option<String> {
    let configured = settings.str_at("resume_source_thread_id")?;
    let allowed = |id: &str| {
        id != target
            && user_thread(home, id)
            && ledger
                .data
                .get_path(&["work", id])
                .is_none_or(|w| matches!(w.str_at("state"), Some("done" | "retired")))
    };
    let state = database(home, "state_")?;
    let db = Winsqlite3::system();
    if !configured.is_empty() {
        if !valid_thread_id(configured) {
            return None;
        }
        if allowed(configured) {
            return Some(configured.to_owned());
        }
    }
    // A configured caller can itself be interrupted, or disappear when the desktop replaces
    // its history. Current clients use thread_source even with has_user_event=0.
    let rows = db
        .query(
            &state,
            "SELECT b.id FROM threads a JOIN threads b ON b.id<>a.id WHERE a.id=?1 AND b.archived=0 AND b.thread_source='user'
      AND b.source='vscode' AND b.attached_thread_parent_id IS NULL AND b.agent_nickname IS NULL
      AND b.agent_role IS NULL AND (b.agent_path IS NULL OR b.agent_path='/root')
      ORDER BY CASE WHEN a.project_id=b.project_id THEN 0 WHEN a.cwd=b.cwd AND a.project_id IS NULL AND b.project_id IS NULL THEN 1 ELSE 2 END,
      b.updated_at DESC,b.id LIMIT 64",
            &[text(target)],
        )
        .ok()?;
    rows.iter()
        .filter_map(|r| r.str("id"))
        .find(|id| allowed(id))
        .map(str::to_owned)
}

fn matches_switch(row: &Json, f: &SwitchFact) -> bool {
    row.str_at("desktop_proof") == Some("submission_process_v1") && matches_binding(row, f)
}

fn matches_binding(row: &Json, f: &SwitchFact) -> bool {
    f.enabled
        && (!f.balance || f.desktop_handoff(row))
        && f.origin != f.target
        && !f.operation_id.is_empty()
        && row.str_at("route") == Some("desktop")
        && (row.str_at("failure_kind") == Some("usage_limit")
            || (row.str_at("failure_kind") == Some(INTERRUPTED)
                && (matches!(f.source.as_str(), "manual" | "relay") || f.desktop_handoff(row))
                && row.int_at("stop_at").is_some_and(|t| {
                    t <= f.commit_fence / 1000 && t >= row.int_at("detected_at").unwrap_or(i64::MAX)
                })))
        && row.str_at("desktop_switch") == Some(&f.operation_id)
        && row.str_at("operation_id") == Some(&f.operation_id)
        && row.int_at("commit_fence") == Some(f.commit_fence)
        && row.str_at("target_auth_sha") == Some(&f.target_auth_sha)
        && row.str_at("origin_auth_sha") == Some(&f.origin_auth_sha)
        && row.str_at("target") == Some(&f.target)
        && row.str_at("expected_account_key") == Some(&f.expected_account_key)
        && row.str_at("revision").is_some_and(|s| !s.is_empty())
        && !["hidden", "paused", "unresolved"]
            .iter()
            .any(|k| row.get(k).is_some_and(Json::truthy))
}

pub(super) fn update(ledger: &mut ContinuationStore, row: &Json, changes: Json, now: i64) {
    let Some(id) = row.str_at("thread_id") else {
        return;
    };
    let _ = ledger.transaction(now as f64, |s| {
        if s.data.get_path(&["work", id]) == Some(row) {
            let mut next = row.clone();
            stamp_json(&mut next, &changes, now as f64);
            if let Some(work) = s.data.get_mut("work") {
                work.set(id, next)
            }
        }
        Ok(())
    });
}

pub(super) fn guard(
    store: &Store,
    f: &SwitchFact,
    settings: &Json,
    cancelled: &AtomicBool,
) -> bool {
    !cancelled.load(Ordering::Acquire)
        && crate::service::bot_resume::read_settings(store).as_ref() == Some(settings)
        && settings.bool_at("task_continuation") == Some(true)
        && !crate::account_switch::journal_requires_recovery(store).unwrap_or(true)
        && credential_facts(store.auth_path()).is_some_and(|a| target_matches(&a, f))
        && last_switch(store).is_some_and(|last| {
            last.enabled
                && !f.operation_id.is_empty()
                && last.operation_id == f.operation_id
                && last.commit_fence == f.commit_fence
                && last.expected_account_key == f.expected_account_key
                && last.target == f.target
        })
}

struct Review<'a> {
    clock: &'a dyn crate::ports::Clock,
    store: &'a Store,
    reader: &'a OrcaRead,
    settings: &'a Json,
    cancelled: &'a AtomicBool,
    fact: &'a SwitchFact,
}
impl Review<'_> {
    fn window_ms(&self) -> i64 {
        (self.fact.commit_fence / 1000 + WINDOW)
            .saturating_mul(1000)
            .saturating_sub(self.clock.unix_ms())
            .max(0)
    }

    fn deadline(&self) -> Result<Instant, Outcome> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(skip("cancelled"));
        }
        let ms = self.window_ms();
        if ms == 0 {
            return Err(skip("expired"));
        }
        Ok(Instant::now() + Duration::from_millis(ms.min(5000) as u64))
    }

    fn trace(
        &self,
        row: &Json,
        poll: i64,
        runtime: &str,
        stage: &'static str,
        start: Instant,
        until: Instant,
        result: &'static str,
    ) {
        let short = |s: &str| Json::from(&message_sha(s)[..12]);
        crate::switch_timing::SwitchTiming::new(self.store.data_dir()).desktop_stage(Json::object(
            [
                ("id", "desktop".into()),
                ("stage", stage.into()),
                ("reason", result.into()),
                ("switch", short(&self.fact.operation_id)),
                ("thread", short(row.str_at("thread_id").unwrap_or_default())),
                ("turn", short(row.str_at("turn_id").unwrap_or_default())),
                (
                    "generation",
                    if runtime.is_empty() {
                        Json::Null
                    } else {
                        short(runtime)
                    },
                ),
                ("poll_started_at", poll.into()),
                ("elapsed_ms", (start.elapsed().as_millis() as i64).into()),
                (
                    "remaining_ms",
                    (until.saturating_duration_since(Instant::now()).as_millis() as i64).into(),
                ),
                ("window_ms", self.window_ms().into()),
                ("invoked", (stage == "desktop_send").into()),
                (
                    "receipt",
                    (stage == "desktop_send" && result == "accepted").into(),
                ),
            ],
        ));
    }

    #[cfg(windows)]
    fn connect<B: Bridge>(
        &self,
        ledger: &mut ContinuationStore,
        row: &Json,
        now: i64,
        discover: impl FnOnce(Instant) -> Result<(B, String), &'static str>,
    ) -> Outcome {
        let started = Instant::now();
        let until = match self.deadline() {
            Ok(t) => t,
            Err(e) => return e,
        };
        match discover(until) {
            Ok((mut pipe, runtime)) => {
                self.trace(
                    row,
                    now,
                    &runtime,
                    "desktop_discovery",
                    started,
                    until,
                    "ok",
                );
                self.dispatch(ledger, row, &mut pipe, &runtime, now)
            }
            Err(reason) => {
                self.trace(row, now, "", "desktop_discovery", started, until, reason);
                SwitchTiming::pipe_delay(
                    self.store.data_dir(),
                    reason,
                    started,
                    self.fact.commit_fence,
                );
                wait(reason)
            }
        }
    }

    fn retry(&self, ledger: &ContinuationStore, row: &Json) -> Option<Attempt> {
        let revision = row.str_at("revision")?;
        let mut matching = ledger.attempts().filter(|a| {
            let cut = &a.action().cut;
            Some(cut.target.provider_thread.as_str()) == row.str_at("thread_id")
                && Some(cut.old_turn.as_str()) == row.str_at("turn_id")
        });
        let proof = matching.next()?;
        (matching.next().is_none()
            && ledger.attempt_is_visible(proof)
            && ledger.attempt(&proof.action().cut) == Some(proof)
            && ledger.consumed(row)
            && proof.action().expected.switch_operation.as_deref() == Some(&self.fact.operation_id)
            && proof.account_route() == self.fact.expected_account_key
            && proof.desktop_retry_at(revision).is_some()
            && ledger
                .session_conflicts(&proof.action().cut)
                .all(|a| a == proof))
        .then(|| proof.clone())
    }

    fn dispatch(
        &self,
        ledger: &mut ContinuationStore,
        row: &Json,
        pipe: &mut dyn Bridge,
        runtime: &str,
        now: i64,
    ) -> Outcome {
        let proof = self.retry(ledger, row);
        let result = self.try_dispatch(ledger, row, pipe, runtime, now, proof.as_ref());
        if let (Some(old), Err((kind, reason))) = (proof, result) {
            if kind != "pending_verify"
                || matches!(reason, "guard_changed" | "cancelled" | "turn_inactive")
            {
                let _ = exec::change(ledger, &old, self.clock.now_unix(), |a| {
                    a.stop_before_dispatch(State::Cancelled)
                });
            }
        }
        match result {
            Ok(State::AwaitingStart) => ("consumed", "accepted"),
            Ok(_) => wait("admission_unknown"),
            Err(outcome) => outcome,
        }
    }

    fn try_dispatch(
        &self,
        ledger: &mut ContinuationStore,
        row: &Json,
        pipe: &mut dyn Bridge,
        runtime: &str,
        now: i64,
        retry: Option<&Attempt>,
    ) -> Result<State, Outcome> {
        let Self {
            clock,
            store,
            reader,
            settings,
            cancelled,
            fact,
        } = *self;
        let id = row.str_at("thread_id").ok_or(skip("invalid_thread"))?;
        let turn = row.str_at("turn_id").ok_or(skip("invalid_turn"))?;
        let home = store.codex_home();
        let fence = fact.commit_fence / 1000;
        let live = |at| (fence..fence.saturating_add(WINDOW)).contains(&at);
        if !live(now) {
            return Err(skip("expired"));
        }
        if !matches_switch(row, fact) || row.str_at("state") != Some("queued") {
            return Err(skip("switch_mismatch"));
        }
        if let Some(proof) = retry {
            if proof
                .desktop_retry_at(row.str_at("revision").unwrap_or_default())
                .is_none_or(|t| t > self.clock.now_unix())
            {
                return Err(wait("retry_backoff"));
            }
        } else if occupied(ledger, row) {
            return Err(("consumed", "turn_claimed"));
        }
        pipe.set_deadline(self.deadline()?);
        let catalog = pipe
            .request(
                "tools/list",
                Json::object([("threadStartKind", "all".into())]),
            )
            .ok_or_else(|| wait(pipe.failure()))?;
        let mode = send_mode(&catalog)?;
        let source = caller(home, settings, id, ledger).ok_or(wait("caller_unavailable"))?;
        let message = resume_text(
            row,
            settings
                .str_at("resume_message")
                .ok_or(skip("message_missing"))?,
        );
        let interrupted = row.str_at("failure_kind") == Some(INTERRUPTED);
        let check = || {
            if interrupted {
                Check::Restart
            } else {
                Check::Quota
            }
        };
        let read = |pipe: &mut dyn Bridge, stage| {
            let started = Instant::now();
            let until = self.deadline()?;
            pipe.set_deadline(until);
            let result = check_state(pipe, &source, id, turn, check());
            self.trace(
                row,
                now,
                runtime,
                stage,
                started,
                until,
                result.err().unwrap_or("ok"),
            );
            result.map_err(wait)
        };
        read(pipe, "desktop_read_initial")?;
        let admission = || {
            let _account = nx_vault::exclusive_store_lock(store.snapshots_dir())
                .map_err(|_| wait("store_lock"))?;
            let _settings = nx_vault::exclusive_file_lock(
                &store.state_path().with_extension("mobile-settings.lock"),
            )
            .map_err(|_| wait("settings_lock"))?;
            Ok::<_, Outcome>((_account, _settings))
        };
        let locks = admission()?;
        let validate = || {
            if !eligible(row, &latest(home, id).ok_or(wait("history_missing"))?) {
                return Err(skip("turn_changed"));
            }
            if !same_target(home, id, row) || !user_thread(home, &source) {
                return Err(skip("target_changed"));
            }
            if !no_orca(reader, id, turn) {
                return Err(("delegated_other_host", "orca_owner"));
            }
            if !guard(store, fact, settings, cancelled) {
                return Err(wait("guard_changed"));
            }
            Ok(())
        };
        validate()?;
        let (workspace, epoch) = exec::thread_location(home, id).ok_or(wait("location_missing"))?;
        if row
            .str_at("desktop_cwd")
            .is_some_and(|cwd| cwd != workspace)
            || row
                .str_at("desktop_rollout")
                .is_some_and(|rollout| rollout != epoch)
        {
            return Err(skip("location_changed"));
        }
        let ordinal = exec::turn_ordinal(home, id, turn).ok_or(wait("ordinal_missing"))?;
        let mut rollout = File::open(&epoch).map_err(|_| wait("rollout_missing"))?;
        let metadata = rollout.metadata().map_err(|_| wait("rollout_missing"))?;
        let offset = metadata.len();
        // A later independent failure can have several legitimate inputs
        // before the capture. Do not fold subsequent input into that baseline.
        let finished = row.str_at("desktop_predecessor").is_some_and(|op| {
            ledger
                .attempts()
                .any(|a| a.request().operation == op && a.state() == State::Finished)
        });
        if finished || row.contains_key("target_identity_sha") {
            if let Some(saved) = row.int_at("desktop_failure_offset") {
                let saved = saved as u64;
                if saved != offset {
                    if saved > offset
                        || offset - saved > 1_048_576
                        || !rollout_boundary(&mut rollout, saved)
                    {
                        return Err(skip("rollout_changed"));
                    }
                    for line in BufReader::new((&mut rollout).take(offset - saved)).lines() {
                        let event = line
                            .ok()
                            .and_then(|s| Json::parse(&s).ok())
                            .ok_or(wait("rollout_incomplete"))?;
                        if event.str_at("type") != Some("event_msg")
                            || event.get("payload").and_then(|p| p.str_at("type"))
                                != Some("thread_settings_applied")
                        {
                            return Err(skip("rollout_changed"));
                        }
                    }
                }
            }
        }
        let modified = metadata.modified().map_err(|_| wait("rollout_missing"))?;
        if !rollout_boundary(&mut rollout, offset) {
            return Err(wait("rollout_incomplete"));
        }
        let cursor = format!(
            "v2:{ordinal}:{offset}:{}:{}",
            message_sha(message),
            message_sha(&source)
        );
        let cut = Cut {
            target: Target {
                host: Host::ChatGptDesktop,
                execution_host: "local".into(),
                profile: home
                    .canonicalize()
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .ok_or(wait("profile_missing"))?,
                session: id.into(),
                epoch,
                provider_thread: id.into(),
                workspace,
            },
            old_turn: turn.into(),
            host_item: None,
        };
        drop(locks);
        read(pipe, "desktop_read_reserve")?;
        let clock = || clock.now_unix().max(now);
        let locks = admission()?;
        validate()?;
        let verify = |l: &ContinuationStore, at, proof: &Json| {
            if !live(at) {
                return Err(skip("expired"));
            }
            let current = SwitchFact::from_switches(&l.data).pop();
            if current.as_ref().is_none_or(|f| !matches_switch(row, f)) {
                return Err(skip("switch_mismatch"));
            }
            let previous = predecessor::verify(l, home, proof, &cut, &source, at)?;
            if previous.is_some() || row.get("desktop_writer_sha").is_some() {
                let start = row.int_at("started_at").ok_or(skip("failure_changed"))?;
                let writers = exec::exact_writers(home, id, turn, start, clock())
                    .ok_or(wait("writer_unavailable"))?;
                let [writer] = writers.as_slice() else {
                    return Err(if writers.is_empty() {
                        wait("writer_missing")
                    } else {
                        skip("writer_conflict")
                    });
                };
                if row.str_at("desktop_writer_sha") != Some(&message_sha(writer)) {
                    return Err(skip("writer_changed"));
                }
            }
            // Re-check after reading the possibly large rollout, as well as
            // immediately before transitioning Reserved -> Dispatching.
            validate()?;
            if exec::thread_location(home, id)
                != Some((cut.target.workspace.clone(), cut.target.epoch.clone()))
                || exec::single_successor(home, &cut, ordinal) != Some(exec::Successor::Pending)
            {
                return Err(skip("successor_conflict"));
            }
            if !live(clock()) {
                return Err(skip("expired"));
            }
            Ok(previous)
        };
        // Compare the current row and predecessor under the same process/file
        // lock as reserve. Preserve the original claim and never credit v1 as started.
        let mut proof = row.clone();
        let reserved = ledger
            .transaction(now as f64, |l| {
                if l.data.get_path(&["work", id]) != Some(row) {
                    return Ok(Err(skip("work_changed")));
                }
                if let Some(old) = retry {
                    // The journal lock serializes contenders for this exact proof.
                    if self.retry(l,row).as_ref() != Some(old) {
                        return Ok(Err(("consumed","turn_claimed")));
                    }
                    if old.action().cut != cut || old.action().expected.cursor != cursor {
                        return Ok(Err(skip("retry_target_changed")));
                    }
                } else if occupied(l, row) {
                    return Ok(Err(("consumed", "turn_claimed")));
                }
                // An expired queued cut can replace the work row without ever
                // reserving. Pin the actual holder for both pre-send rechecks.
                if proof.get("desktop_predecessor").is_none()
                    && row.str_at("failure_kind") == Some("usage_limit")
                {
                    let mut conflicts = l.session_conflicts(&cut);
                    if let Some(holder) = conflicts.find(|a| Some(*a) != retry) {
                        if conflicts.next().is_some() {
                            return Ok(Err(skip("ambiguous_predecessor")));
                        }
                        if holder.state() == State::Reconciling && holder.action().cut.target == cut.target {
                            proof.set("desktop_predecessor", holder.request().operation.as_str().into());
                        }
                    }
                }
                let old = match verify(l, clock(), &proof) {
                    Ok(old) => old,
                    Err(reason) => return Ok(Err(reason)),
                };
                if let Some(old) = old.filter(|a| a.holds_session()) {
                    let result = if old.state() == State::Started {
                        let Some(start) = exec::history_start(home, id, turn, old.dispatched_at())
                            .filter(|s| s.finished == Some(true))
                        else {
                            return Ok(Err(skip("failure_changed")));
                        };
                        exec::confirm(l, &old, now, turn, &start)?
                    } else {
                        exec::change(l, &old, clock(), |a| {
                            if matches!(a.admission(),Some(Admission::Accepted{operation,..}) if operation == turn) {
                                a.close_shared(turn)
                            } else {
                                a.supersede_desktop(&cut, row.int_at("started_at").unwrap_or(0))
                            }
                        })?
                    };
                    if result.is_none() {
                        return Ok(Err(wait("predecessor_changed")));
                    }
                }
                if let Some(old) = retry {
                    let at=clock();
                    let revision=row.str_at("revision").unwrap_or_default();
                    return Ok(exec::change(l, old, at, |a| a.retry_desktop(revision,runtime,at))?
                        .ok_or(wait("reservation_changed")));
                }
                Ok(exec::reserve(
                    l,
                    row,
                    cut.clone(),
                    if interrupted {
                        TurnCondition::SwitchInterrupted
                    } else {
                        TurnCondition::UsageLimit
                    },
                    runtime,
                    &cursor,
                    &fact.expected_account_key,
                    runtime,
                    clock(),
                )?
                .ok_or(wait("reservation_denied")))
            })
            .map_err(|_| wait("ledger_error"))??;
        let reserved_at = clock();
        // Reopening can add the canonical cut_key. Compare the work revision,
        // restrictions and reservation instead of requiring identical JSON.
        let check_claim = |l: &ContinuationStore, attempt: &Attempt| {
            if !l.data.get_path(&["work", id]).is_some_and(|w| {
                w.str_at("revision") == row.str_at("revision")
                    && w.str_at("turn_id") == Some(turn)
                    && w.str_at("state") == Some("queued")
                    && matches_switch(w, fact)
                    && w.get("desktop_predecessor") == row.get("desktop_predecessor")
            }) || !l.consumed(row)
                || l.attempt(&cut) != Some(attempt)
            {
                return Err(skip("work_changed"));
            }
            verify(l, clock(), &proof).map(|_| ())
        };
        let pending = ledger
            .transaction(reserved_at as f64, |l| {
                let check = check_claim(l, &reserved);
                if let Err(reason) = check {
                    let state = if reason == skip("turn_changed")
                        && exec::competing_submission(
                            home,
                            &cut,
                            turn,
                            reserved.updated_at(),
                            clock(),
                        ) == Some(true)
                        && matches!(
                            exec::single_successor(home, &cut, ordinal),
                            Some(exec::Successor::Only(_))
                        ) {
                        State::Superseded
                    } else {
                        State::Cancelled
                    };
                    exec::change(l, &reserved, clock(), |a| a.stop_before_dispatch(state))?;
                    return Ok(Err(reason));
                }
                Ok(exec::change(l, &reserved, clock(), Attempt::begin)?
                    .ok_or(wait("reservation_changed")))
            })
            .map_err(|_| wait("ledger_error"))??;
        drop(locks);
        // Dispatching is now durable. Its fsync and the last host read can
        // both stall. No more journal writes between this check and submission.
        let mut final_check = || -> Result<(i64, Instant), Outcome> {
            if !live(clock()) {
                return Err(skip("expired"));
            }
            read(pipe, "desktop_read_final").map_err(|(_, reason)| {
                if reason == "timeout" {
                    return wait("desktop_read_timeout");
                }
                skip(if reason == "turn_inactive" {
                    "bridge_turn_changed"
                } else {
                    reason
                })
            })?;
            let _locks = admission()?;
            validate()?;
            if !eligible(row, &latest(home, id).ok_or(wait("history_missing"))?) {
                return Err(skip("turn_changed"));
            }
            ledger
                .transaction(clock() as f64, |l| Ok(check_claim(l, &pending)))
                .map_err(|_| wait("ledger_error"))??;
            let stamp = clock();
            if !live(stamp) {
                return Err(skip("expired"));
            }
            if !eligible(row, &latest(home, id).ok_or(wait("history_missing"))?) {
                return Err(skip("turn_changed"));
            }
            let after =
                std::fs::metadata(&cut.target.epoch).map_err(|_| wait("rollout_missing"))?;
            if after.len() != offset || after.modified().ok() != Some(modified) {
                return Err(skip("rollout_changed"));
            }
            if cancelled.load(Ordering::Acquire) {
                return Err(skip("cancelled"));
            }
            let at = clock();
            if !live(at) {
                return Err(skip("expired"));
            }
            Ok((at, self.deadline()?))
        };
        let (at, until) = match final_check() {
            Ok(at) => at,
            Err(reason) => {
                // Only the dispatch owner may attest that the bridge was
                // never called. Keep the cut claimed even when retrying.
                let at = clock();
                let timeout = reason == wait("desktop_read_timeout");
                let revision = row.str_at("revision").unwrap_or_default();
                let outcome = ledger
                    .transaction(at as f64, |l| {
                        let Some(ready) = exec::change(l, &pending, at, |a| {
                            if timeout {
                                a.desktop_read_timeout(revision)
                            } else {
                                a.record_admission(Admission::NotInvoked)
                            }
                        })?
                        else {
                            return Ok(wait("admission_unknown"));
                        };
                        if timeout
                            && ready
                                .desktop_retry_at(revision)
                                .is_some_and(|next| live(next))
                            && check_claim(l, &ready).is_ok()
                        {
                            return Ok(reason);
                        }
                        exec::change(l, &ready, at, |a| a.stop_before_dispatch(State::Cancelled))?;
                        Ok(if timeout {
                            skip("desktop_read_timeout")
                        } else {
                            reason
                        })
                    })
                    .map_err(|_| wait("ledger_error"))?;
                return Err(outcome);
            }
        };
        let started = Instant::now();
        pipe.set_deadline(until);
        let ack = send(
            pipe,
            &source,
            id,
            turn,
            message,
            &pending.request().request,
            mode,
        );
        let result = if ack.is_some() {
            "accepted"
        } else {
            pipe.failure()
        };
        let recorded = exec::admission(
            ledger,
            &pending,
            clock().max(at),
            ack.as_deref(),
            None,
            false,
        );
        self.trace(row, now, runtime, "desktop_send", started, until, result);
        recorded
            .ok()
            .flatten()
            .map(|a| a.state())
            .ok_or(wait("admission_unavailable"))
    }
}

#[cfg(test)]
fn dispatch_reserved(
    ledger: &mut ContinuationStore,
    reserved: &Attempt,
    pipe: &mut dyn Bridge,
    source: &str,
    message: &str,
    now: i64,
) -> Option<Attempt> {
    let pending = exec::change(ledger, reserved, now, Attempt::begin)
        .ok()
        .flatten()?;
    send_pending(
        ledger,
        &pending,
        pipe,
        source,
        message,
        now,
        SendMode::ExpectedTurn,
    )
}

#[cfg(test)]
fn send_pending(
    ledger: &mut ContinuationStore,
    pending: &Attempt,
    pipe: &mut dyn Bridge,
    source: &str,
    message: &str,
    now: i64,
    mode: SendMode,
) -> Option<Attempt> {
    let cut = &pending.action().cut;
    let ack = send(
        pipe,
        source,
        &cut.target.provider_thread,
        &cut.old_turn,
        message,
        &pending.request().request,
        mode,
    );
    exec::admission(ledger, pending, now, ack.as_deref(), None, false)
        .ok()
        .flatten()
}

fn uncertain() -> Json {
    Json::object([
        ("state", Json::from("blocked")),
        ("reason", Json::from("action_outcome_unknown")),
        ("pending_receipt", Json::Bool(false)),
        ("unresolved", Json::Bool(true)),
        ("note", Json::from("请核对原线程，接续结果未确认")),
    ])
}

#[cfg(windows)]
fn retry_owner(home: &Path, row: &Json, process: &dyn ProcessPort) -> Result<Json, &'static str> {
    let id = row.str_at("thread_id").ok_or("invalid_thread")?;
    let turn = row.str_at("turn_id").ok_or("invalid_turn")?;
    let current = latest(home, id).ok_or("history_missing")?;
    if !eligible(row, &current) || process.orca_submission(id, turn) != Some(false) {
        return Err("turn_changed");
    }
    // Only an original submission can prove ownership. Never consult a
    // replacement process (possibly with the same PID) after shutdown.
    let end = row.int_at("stop_at").unwrap_or(current.3);
    let writers =
        exec::exact_writers(home, id, turn, current.2, end).ok_or("writer_unavailable")?;
    let pid = writer_pid(Some(&writers))?;
    let digest = message_sha(&writers[0]);
    let generations = row
        .get("desktop_generations")
        .and_then(Json::as_array)
        .ok_or("owner_unverified")?;
    if row
        .str_at("desktop_writer_sha")
        .is_some_and(|sha| sha != digest)
        || generations
            .iter()
            .filter(|g| {
                g.int_at("pid") == Some(i64::from(pid))
                    && g.int_at("birth_ms")
                        .is_some_and(|ms| ms > 0 && ms / 1000 <= current.2)
            })
            .count()
            != 1
    {
        return Err("owner_unverified");
    }
    Ok(Json::object([
        ("desktop_proof", "submission_process_v1".into()),
        ("desktop_writer_sha", digest.into()),
    ]))
}

#[cfg(windows)]
pub(crate) fn poll(
    store: &Store,
    reader: &OrcaRead,
    settings: &Json,
    cancelled: &AtomicBool,
) -> i64 {
    poll_with(
        store,
        reader,
        settings,
        cancelled,
        &crate::ports::SystemClock,
        windows::bridge_writer,
        |ctx, ledger, row, now| {
            let Some(id) = row.str_at("thread_id") else {
                return skip("invalid_thread");
            };
            let Some(source) = caller(store.codex_home(), settings, id, ledger) else {
                return wait("caller_unavailable");
            };
            ctx.connect(ledger, row, now, |until| {
                let pipe = windows::Pipe::discover(
                    ctx.fact.commit_fence,
                    until,
                    None,
                    Some(cancelled),
                    windows::Probe::Target {
                        source: &source,
                        thread: id,
                        turn: row.str_at("turn_id").ok_or("invalid_turn")?,
                        check: if row.str_at("failure_kind") == Some(INTERRUPTED) {
                            Check::Restart
                        } else {
                            Check::Quota
                        },
                    },
                )?;
                let generation = pipe.generation();
                Ok((pipe, generation))
            })
        },
    )
}

#[cfg(windows)]
fn poll_with(
    store: &Store,
    reader: &OrcaRead,
    settings: &Json,
    cancelled: &AtomicBool,
    clock: &dyn crate::ports::Clock,
    writer: fn(u32, i64, i64, &str) -> Result<(), &'static str>,
    mut dispatch: impl FnMut(&Review<'_>, &mut ContinuationStore, &Json, i64) -> Outcome,
) -> i64 {
    let now = clock.now_unix();
    let Ok(mut ledger) = ContinuationStore::open(store.data_dir(), now as f64) else {
        return 0;
    };
    let facts = SwitchFact::from_switches(&ledger.data);
    let Some(fact) = facts.last() else {
        let _ = exec::expire_local(store.data_dir(), now);
        return 0;
    };
    let mut deadline = 0;
    let ctx = Review {
        clock,
        store,
        reader,
        settings,
        cancelled,
        fact,
    };
    for attempt in ledger
        .attempts()
        .filter(|a| a.action().cut.target.host == Host::ChatGptDesktop)
        .cloned()
        .collect::<Vec<_>>()
    {
        if attempt.desktop_timeout_pending() {
            let row = ledger
                .data
                .get_path(&["work", &attempt.action().cut.target.provider_thread]);
            if cancelled.load(Ordering::Acquire)
                || ctx.window_ms() == 0
                || !guard(store, fact, settings, cancelled)
                || row.is_none_or(|w| {
                    !matches_switch(w, fact)
                        || w.str_at("state") != Some("queued")
                        || ctx.retry(&ledger, w).as_ref() != Some(&attempt)
                })
            {
                let _ = exec::change(&mut ledger, &attempt, now, |a| {
                    a.stop_before_dispatch(State::Cancelled)
                });
            }
            continue;
        }
        if cancelled.load(Ordering::Acquire) {
            continue;
        }
        deadline = deadline.max(review_attempt(
            &mut ledger,
            &attempt,
            store,
            reader,
            &facts,
            now,
            writer,
        ));
    }
    let mut batch = decision::Batch::new(&ledger.data);
    for row in ledger
        .work_rows()
        .into_iter()
        .filter(|row| row.str_at("route") == Some("desktop"))
    {
        let mut record = |outcome| batch.push(&row, now, outcome);
        if cancelled.load(Ordering::Acquire) {
            record(skip("cancelled"));
            continue;
        }
        let pending_owner = row.str_at("desktop_proof") == Some("pending_owner");
        if !pending_owner && row.str_at("desktop_proof") != Some("submission_process_v1") {
            record(skip("missing_proof"));
            continue;
        }
        let (Some(id), Some(turn)) = (row.str_at("thread_id"), row.str_at("turn_id")) else {
            record(skip("missing_identity"));
            continue;
        };
        if !valid_thread_id(id) || !valid_thread_id(turn) {
            record(skip("invalid_identity"));
            continue;
        }
        let retry = ctx.retry(&ledger, &row);
        if retry.is_none()
            && ledger.attempts().any(|a| {
                a.action().cut.target.provider_thread == id && a.action().cut.old_turn == turn
            })
        {
            record(("consumed", "turn_claimed"));
            continue;
        }
        let state = row.str_at("state");
        if !matches!(state, Some("queued" | "sent" | "sending")) {
            record(skip("inactive_work"));
            continue;
        }
        if state == Some("queued") && !matches_binding(&row, fact) {
            record(skip(if restricted(&row) {
                "restricted"
            } else {
                "switch_mismatch"
            }));
            if row.str_at("desktop_switch") != Some(&fact.operation_id) && !ledger.consumed(&row) {
                update(
                    &mut ledger,
                    &row,
                    Json::object([
                        ("state", Json::from("retired")),
                        ("note", Json::from("账号再次变化，未发送")),
                    ]),
                    now,
                );
            }
            continue;
        }
        let Some(bound) = facts.iter().rev().find(|f| matches_binding(&row, f)) else {
            record(skip("unbound_switch"));
            continue;
        };
        let until = (bound.commit_fence / 1000).saturating_add(WINDOW);
        let current = latest(store.codex_home(), id);
        if state == Some("sent")
            && ledger.consumed(&row)
            && !ledger.attempts().any(|attempt| {
                let cut = &attempt.action().cut;
                cut.target.host == Host::ChatGptDesktop
                    && cut.target.provider_thread == id
                    && cut.old_turn == turn
            })
        {
            if let Some(next) = row.get("receipt").and_then(|r| r.str_at("turn")) {
                if valid_thread_id(next)&&next!=turn&&database(store.codex_home(),"thread_history_").is_some_and(|path|
                  Winsqlite3::system().query(&path,"SELECT 1 FROM thread_turns WHERE thread_id=?1 AND turn_id=?2 AND started_at>=?3 LIMIT 2",
                     &[text(id),text(next),SqlValue::Integer(bound.commit_fence/1000)]).is_ok_and(|r|r.len()==1)) {
                    update(
                        &mut ledger,
                        &row,
                        Json::object([
                            ("state", Json::from("done")),
                            ("linked", Json::from(next)),
                            ("note", Json::from("已在桌面端接续")),
                        ]),
                        now,
                    );
                    record(("consumed","receipt_linked"));
                    continue;
                }
            }
        }
        if state == Some("queued")
            && (now >= until || current.as_ref().is_some_and(|v| !eligible(&row, v)))
        {
            if let Some(old) = &retry {
                let _ = exec::change(&mut ledger, old, now, |a| {
                    a.stop_before_dispatch(State::Cancelled)
                });
            }
            update(
                &mut ledger,
                &row,
                Json::object([
                    ("state", Json::from("retired")),
                    ("note", Json::from("原轮次已变化或等待超时，未发送")),
                ]),
                now,
            );
            record(skip(if now >= until {
                "expired"
            } else {
                "turn_changed"
            }));
            continue;
        }
        if now >= until {
            record(skip("expired"));
            update(&mut ledger, &row, uncertain(), now);
            continue;
        }
        deadline = deadline.max(until);
        if retry
            .as_ref()
            .and_then(|a| a.desktop_retry_at(row.str_at("revision").unwrap_or_default()))
            .is_some_and(|t| t > clock.now_unix())
        {
            record(wait("retry_backoff"));
            continue;
        }
        if state == Some("queued") && current.is_some() && guard(store, fact, settings, cancelled) {
            if pending_owner {
                match retry_owner(store.codex_home(), &row, &crate::ports::NativeProcess) {
                    Ok(proof) => {
                        update(&mut ledger, &row, proof, now);
                        record(("captured", "owner_verified"));
                    }
                    Err(reason) => record(wait(reason)),
                }
            } else {
                record(dispatch(&ctx, &mut ledger, &row, now));
            }
        } else {
            record(wait(if state != Some("queued") {
                "awaiting_receipt"
            } else if current.is_none() {
                "history_missing"
            } else {
                "guard_changed"
            }));
        }
    }
    batch.flush(&mut ledger, now);
    deadline
}

#[cfg(windows)]
fn review_attempt(
    ledger: &mut ContinuationStore,
    attempt: &Attempt,
    store: &Store,
    reader: &OrcaRead,
    facts: &[SwitchFact],
    now: i64,
    verify_writer: impl Fn(u32, i64, i64, &str) -> Result<(), &'static str>,
) -> i64 {
    if attempt.state() == State::Reserved {
        // Reservation alone is not evidence of a send. The original poller
        // still owns admission and must win the revision check before writing.
        if now >= attempt.updated_at().saturating_add(WINDOW) {
            let _ = exec::change(ledger, attempt, now, |a| {
                a.stop_before_dispatch(State::Cancelled)
            });
        }
        return attempt.updated_at().saturating_add(WINDOW);
    }
    if attempt.state() == State::Dispatching && now >= attempt.dispatched_at().saturating_add(15) {
        let _ = exec::change(ledger, attempt, now, Attempt::reconcile);
    }
    let late = attempt.state() == State::Reconciling;
    if !matches!(
        attempt.state(),
        State::AwaitingStart | State::Started | State::Reconciling
    ) {
        return 0;
    }
    let Some(Admission::Accepted {
        operation: turn, ..
    }) = attempt.admission()
    else {
        return 0;
    };
    let cut = &attempt.action().cut;
    let thread = &cut.target.provider_thread;
    let home = store.codex_home();
    let Some(fact) = facts.iter().find(|fact| {
        Some(&fact.operation_id) == attempt.action().expected.switch_operation.as_ref()
    }) else {
        let _ = exec::change(ledger, attempt, now, Attempt::reconcile);
        return 0;
    };
    let until = (fact.commit_fence / 1000).saturating_add(WINDOW);
    let same_generation = || {
        credential_facts(store.auth_path())
            .is_some_and(|a| target_matches(&a, fact) && facts.last() == Some(fact))
    };
    // Reopening may supply delayed evidence, never another dispatch window.
    // Keep the original cut and account, including the exact commit fence.
    if late
        && (now < until
            || attempt.updated_at() < until
            || attempt.updated_at() > now
            || facts.last() != Some(fact)
            || !fact.enabled
            || fact.origin == fact.target
            || cut.target.execution_host != "local"
            || cut.target.session != *thread
            || attempt.action().strategy != nx_continuation::machine::Strategy::SendMessage
            || attempt.successor().is_some()
            || !valid_thread_id(turn)
            || turn == &cut.old_turn
            || !matches!(
                attempt.admission(),
                Some(Admission::Accepted { request, queued: false, .. })
                    if request == &attempt.request().request
            )
            || !(fact.commit_fence / 1000..until).contains(&attempt.dispatched_at())
            || attempt.account_route() != fact.expected_account_key
            || attempt.action().expected.owner_generation != attempt.runtime_generation()
            || home.canonicalize().ok().as_deref() != Some(Path::new(&cut.target.profile))
            || !same_generation())
    {
        return 0;
    }
    if !late && attempt.successor().is_none() && (now >= until || facts.last() != Some(fact)) {
        let _ = exec::change(ledger, attempt, now, Attempt::reconcile);
        return if facts.last() == Some(fact) {
            until.saturating_add(WINDOW)
        } else {
            0
        };
    }
    let delay =
        |reason| SwitchTiming::resume_delay(store.data_dir(), reason, attempt.dispatched_at(), now);
    let start = exec::history_start(
        home,
        thread,
        turn,
        attempt.dispatched_at().max(fact.commit_fence / 1000),
    );
    let cursor = DesktopCursor::parse(&attempt.action().expected.cursor);
    let history = cursor
        .as_ref()
        .and_then(|cursor| exec::single_successor(home, cut, cursor.ordinal));
    if attempt.successor().is_none()
        && (history == Some(exec::Successor::Conflict)
            || matches!(&history,Some(exec::Successor::Only(next)) if next!=turn))
    {
        delay(ResumeDelay::CandidateMismatch);
        if late {
            return 0;
        }
        // An inconsistent index alone is not proof of a competing sender.
        if same_generation()
            && no_orca(reader, thread, turn)
            && exec::thread_location(home, thread)
                == Some((cut.target.workspace.clone(), cut.target.epoch.clone()))
            && exec::competing_submission(home, cut, turn, attempt.dispatched_at(), now)
                == Some(true)
            && cursor
                .as_ref()
                .and_then(|c| exec::single_successor(home, cut, c.ordinal))
                == history
        {
            let _ = exec::supersede(ledger, attempt, now);
        } else {
            let _ = exec::change(ledger, attempt, now, Attempt::reconcile);
        }
        return 0;
    }
    if let Some(start) = start.filter(|start| start.started_at <= now) {
        if no_orca(reader, thread, turn)
            && exec::thread_location(home, thread).as_ref()
                == Some(&(cut.target.workspace.clone(), cut.target.epoch.clone()))
        {
            let input = if attempt.successor() == Some(turn) {
                Some(true)
            } else if history == Some(exec::Successor::Only(turn.to_owned())) && same_generation() {
                cursor.and_then(|cursor| {
                    let writers = exec::exact_writers(home, thread, turn, start.started_at, now);
                    let proof = writer_pid(writers.as_deref()).and_then(|pid| {
                        verify_writer(
                            pid,
                            start.started_at,
                            fact.commit_fence,
                            attempt.runtime_generation(),
                        )
                        .map(|_| pid)
                    });
                    let pid = match proof {
                        Ok(pid) => pid,
                        Err(reason) => {
                            decision::review(ledger, attempt, now, reason);
                            return None;
                        }
                    };
                    let mut reason = wait("input_unverified");
                    let result = cursor.inspect_receipt(
                        Path::new(&cut.target.epoch),
                        turn,
                        &mut reason,
                        late,
                    );
                    if result.is_none() {
                        delay(ResumeDelay::MissingInput);
                        decision::review(ledger, attempt, now, reason.1);
                    }
                    if exec::single_successor(home, cut, cursor.ordinal) != history
                        || exec::exact_writers(home, thread, turn, start.started_at, now) != writers
                        || !same_generation()
                        || !no_orca(reader, thread, turn)
                        || exec::thread_location(home, thread)
                            != Some((cut.target.workspace.clone(), cut.target.epoch.clone()))
                    {
                        return None;
                    }
                    if exec::competing_submission(home, cut, turn, attempt.dispatched_at(), now)? {
                        decision::review(ledger, attempt, now, "competing_submission");
                        return Some(false);
                    }
                    if late && result == Some(true) {
                        let repeated =
                            exec::history_start(home, thread, turn, attempt.dispatched_at())?;
                        if repeated.started_at != start.started_at
                            || repeated.ordinal != start.ordinal
                            || repeated.finished != start.finished
                            || !no_orca(reader, thread, &cut.old_turn)
                            || !same_generation()
                            || verify_writer(
                                pid,
                                start.started_at,
                                fact.commit_fence,
                                attempt.runtime_generation(),
                            )
                            .is_err()
                        {
                            return None;
                        }
                    }
                    result
                })
            } else {
                None
            };
            let confirmed = match (late, input) {
                (true, Some(true)) => {
                    exec::confirm_late_desktop(ledger, attempt, now, turn, &start, fact)
                        .ok()
                        .flatten()
                }
                (true, _) => None,
                (false, _) => confirm_desktop_start(ledger, attempt, now, turn, &start, input),
            };
            if let Some(current) = confirmed {
                if input == Some(true)
                    && attempt.successor().is_none()
                    && current.successor() == Some(turn)
                {
                    crate::switch_timing::SwitchTiming::target_started(
                        store.data_dir(),
                        &fact.operation_id,
                        start.started_at,
                    );
                }
                return if current.state() == State::Started {
                    now.saturating_add(60)
                } else {
                    0
                };
            }
        }
    }
    if attempt.state() == State::Started {
        now.saturating_add(60)
    } else if (attempt.state() == State::AwaitingStart || late)
        && now < until.saturating_add(WINDOW)
    {
        // Keep a bounded read-only observation period after dispatch closes.
        until.saturating_add(WINDOW)
    } else {
        0
    }
}
#[cfg(not(windows))]
pub(crate) fn poll(_: &Store, _: &OrcaRead, _: &Json, _: &AtomicBool) -> i64 {
    0
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(windows)]
    pub(crate) mod idle_windows {
        use super::super::windows;
        thread_local! {
            static DESKTOP: std::cell::Cell<Option<(u32, i64)>> = const { std::cell::Cell::new(None) };
        }

        pub(crate) fn with_desktop(pid: u32, since: i64, run: impl FnOnce()) {
            struct Reset;
            impl Drop for Reset {
                fn drop(&mut self) {
                    DESKTOP.set(None);
                }
            }
            assert!(DESKTOP.get().is_none());
            let _reset = Reset;
            DESKTOP.set(Some((pid, since)));
            run();
        }

        pub(crate) fn desktop_since() -> Option<i64> {
            DESKTOP
                .get()
                .map(|(_, since)| since)
                .or_else(windows::desktop_since)
        }

        pub(crate) fn desktop_runtime(pid: u32, start: i64) -> bool {
            DESKTOP.get().map_or_else(
                || windows::desktop_runtime(pid, start),
                |(owner, since)| pid == owner && start >= since,
            )
        }

        pub(crate) fn independent_cli(pid: u32, start: i64) -> bool {
            DESKTOP.get().is_none() && windows::independent_cli(pid, start)
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_bot_may_switch_when_desktop_is_confirmed_absent() {
        use crate::ports::{FakeProcess, UnavailableProcess};
        let bot = Json::object([("orca_proof", "live_system_v1".into())]);
        let absent = FakeProcess::new(false);
        let home = Path::new("missing-test-home");
        assert!(switch_idle(home, 1, &absent, &bot));
        assert!(!switch_idle(home, 1, &UnavailableProcess, &bot));
        assert!(!switch_idle(home, 1, &absent, &Json::Null));
        assert!(!switch_idle(home, 1, &FakeProcess::new(true), &bot));
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "read-only probe of the running desktop on an authorized host"]
    fn inspect_running_desktop() {
        use crate::ports::{Clock, NativeProcess, SystemClock};
        let store = Store::new(
            std::env::var("NX_INSPECT_ROOT").unwrap(),
            PathBuf::from(std::env::var("USERPROFILE").unwrap()).join(".codex"),
        )
        .unwrap();
        let auth = credential_facts(store.auth_path()).unwrap();
        let rows = capture_for_switch(
            true,
            &store,
            &NativeProcess,
            SystemClock.now_unix(),
            &auth.digest,
        );
        let running = rows
            .iter()
            .filter(|r| r.str_at("failure_kind") == Some(INTERRUPTED))
            .count();
        println!("running={running} quota={}", rows.len() - running);
        assert!(running > 0);
        if let Ok(id) = std::env::var("NX_INSPECT_ATTACHED") {
            let home = store.codex_home();
            let parent = attached_parent(home, &id).expect("attached user chat required");
            let (turn, status, _, _, _) = latest(home, &id).unwrap();
            let mut row = Json::object([("desktop_parent", Json::from(parent.as_str()))]);
            assert!(same_target(home, &id, &row));
            assert!(!same_target(home, &parent, &row));
            row.set("desktop_parent", Json::from(id.as_str()));
            assert!(!same_target(home, &id, &row));
            if status == "inProgress" && active(&id, &turn) {
                assert!(rows.iter().any(|r| r.str_at("thread_id") == Some(&id)
                    && r.str_at("turn_id") == Some(&turn)
                    && r.str_at("desktop_parent") == Some(&parent)));
                println!("active attached submission verified");
            }
            println!("attached identity verified");
        }
    }

    #[cfg(windows)]
    pub(crate) fn sql(home: &Path, name: &str, sql: &str) {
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

    #[cfg(windows)]
    #[test]
    fn goal_handoff_requires_the_same_active_root_and_honors_deferral() {
        let home = std::env::temp_dir().join(format!("nx-goal-{}", nx_vault::random_hex(8)));
        std::fs::create_dir_all(&home).unwrap();
        let id = "aaaaaaaa-1111-2222-3333-444444444444";
        let key = "bbbbbbbb-1111-2222-3333-444444444444";
        let state = |q: &str| sql(&home, "state_5.sqlite", q);
        let goal = |q: &str| sql(&home, "goals_1.sqlite", q);
        state(&format!("CREATE TABLE threads(id, source, thread_source, archived, agent_role, agent_nickname, agent_path, attached_thread_parent_id);
             INSERT INTO threads VALUES('{id}','vscode','agent_created_thread',0,NULL,NULL,'/root',NULL)"));
        let mut row = Json::object([("thread_id", Json::from(id))]);
        assert!(!same_target(&home, id, &row));
        goal(&format!(
            "CREATE TABLE thread_goals(thread_id,goal_id,status);
            CREATE TABLE thread_goal_continuation_deferrals(thread_id);
            INSERT INTO thread_goals VALUES('{id}','{key}','active')"
        ));
        assert!(!user_thread(&home, id));
        assert!(!same_target(&home, id, &row));
        row.set("desktop_goal", Json::from(key));
        assert!(same_target(&home, id, &row));
        assert!(resume_text(&row, "继续").contains("目标"));
        assert_eq!(resume_text(&row, "继续校验"), "继续校验");
        state("UPDATE threads SET agent_path='/root/worker'");
        assert!(!same_target(&home, id, &row));
        state("UPDATE threads SET agent_path=NULL");
        goal(&format!(
            "INSERT INTO thread_goal_continuation_deferrals VALUES('{id}')"
        ));
        assert!(!same_target(&home, id, &row));
        goal("DELETE FROM thread_goal_continuation_deferrals;UPDATE thread_goals SET status='paused'");
        assert!(!same_target(&home, id, &row));
        goal("UPDATE thread_goals SET status='active',goal_id='cccccccc-1111-2222-3333-444444444444'");
        assert!(!same_target(&home, id, &row));
        goal("DELETE FROM thread_goals");
        assert!(!same_target(&home, id, &row));
        state("UPDATE threads SET thread_source='user'");
        assert!(same_target(&home, id, &Json::Null));
        let turn = "dddddddd-1111-2222-3333-444444444444";
        sql(
            &home,
            "thread_history_1.sqlite",
            &format!(
                r#"
           CREATE TABLE thread_turns(thread_id,turn_id,status,started_at,completed_at,error_json,root_turn_id,rollout_ordinal);
           INSERT INTO thread_turns VALUES('{id}','{turn}','failed',10,12,'{{"codexErrorInfo":"usageLimitExceeded"}}',NULL,1)"#
            ),
        );
        let mut rows = vec![Json::object([
            ("thread_id", id.into()),
            ("turn_id", turn.into()),
            ("started_at", Json::Int(10)),
            ("completed_at", Json::Int(0)),
            ("failure_kind", INTERRUPTED.into()),
        ])];
        before_stop(&home, &mut rows, 13);
        assert_eq!(rows[0].str_at("failure_kind"), Some("usage_limit"));
        assert!(eligible(&rows[0], &latest(&home, id).unwrap()));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn balance_keeps_only_the_verified_desktop_handoff_queued() {
        let fixture = exec::tests::Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        let mut fact = SwitchFact::from_switches(&ledger.data).remove(0);
        fact.source = "auto".into();
        fact.balance = true;
        let mut row = ledger.work_rows().remove(0);
        row.set("route", "desktop".into());
        row.set("desktop_proof", "submission_process_v1".into());
        row.set("failure_kind", INTERRUPTED.into());
        row.set("origin_auth_sha", fact.origin_auth_sha.as_str().into());
        row.set("detected_at", Json::Int(8));
        row.set("stop_at", Json::Int(9));
        let mut data = ledger.data.clone();
        data.set("switches", Json::Array(vec![fact.to_json()]));
        data.get_mut("work")
            .unwrap()
            .remove(&fixture.cut.target.provider_thread);
        assert_eq!(
            bind_one(&mut data, &row, &fact, 11., &ledger),
            skip("switch_ineligible")
        );
        row.set("zero_handoff", true.into());
        assert_eq!(
            bind_one(&mut data, &row, &fact, 11., &ledger),
            ("queued", "bound")
        );
        ledger
            .transaction(11., |l| {
                l.data = data.clone();
                Ok(())
            })
            .unwrap();
        let bound = ledger.work_rows().remove(0);
        assert_eq!(bound.str_at("state"), Some("queued"));
        assert!(matches_switch(&bound, &fact));
        assert_eq!(
            exec::expire_local(&fixture.folder.join("_data"), 12).unwrap(),
            10 + exec::LOCAL_WINDOW
        );
        assert_eq!(
            fixture.open().work_rows()[0].str_at("state"),
            Some("queued")
        );
    }

    #[test]
    fn active_zero_never_covers_a_different_desktop_turn() {
        let old = Json::object([
            ("thread_id", Json::from("one")),
            ("turn_id", Json::from("old")),
            ("started_at", Json::Int(2)),
            ("completed_at", Json::Int(0)),
            ("failure_kind", Json::from(INTERRUPTED)),
            ("desktop_proof", Json::from("submission_process_v1")),
        ]);
        let mut current = old.clone();
        assert!(captured(&current, "one", "old", 2));
        assert!(!captured(&current, "one", "new", 2));
        assert!(same_handoff(&[current.clone()], std::slice::from_ref(&old)));
        current.set("turn_id", Json::from("new"));
        assert!(!same_handoff(&[current], &[old]));
    }

    pub(super) struct Reply(pub(super) Option<Json>);
    impl Bridge for Reply {
        fn request(&mut self, _: &str, _: Json) -> Option<Json> {
            let value = self.0.take()?;
            Some(Json::object([
                ("success", Json::Bool(true)),
                (
                    "contentItems",
                    Json::Array(vec![Json::object([
                        ("type", Json::from("inputText")),
                        ("text", Json::from(value.to_compact().unwrap())),
                    ])]),
                ),
            ]))
        }
    }
    #[test]
    fn only_the_original_turn_interrupted_during_shutdown_is_eligible() {
        let row = Json::object([
            ("failure_kind", Json::from(INTERRUPTED)),
            ("started_at", Json::Int(1)),
            ("completed_at", Json::Int(0)),
            ("stop_at", Json::Int(10)),
            ("commit_fence", Json::Int(11000)),
            ("turn_id", Json::from("old")),
        ]);
        for (id, state, end, accept) in [
            ("old", "inProgress", 0, true),
            ("old", "completed", 10, false),
            ("old", "interrupted", 9, false),
            ("old", "interrupted", 10, true),
            ("old", "interrupted", 42, false),
            ("new", "inProgress", 0, false),
        ] {
            assert_eq!(
                eligible(&row, &(id.to_owned(), state.to_owned(), 1, end, false)),
                accept
            );
        }
    }

    #[test]
    fn approvals_input_requests_and_remote_hosts_are_not_live_handoffs() {
        for (host, flags) in [
            ("local", r#"["waitingOnApproval"]"#),
            ("local", r#"["waitingOnUserInput"]"#),
            ("remote", "[]"),
        ] {
            let doc = Json::parse(&format!(r#"{{"thread":{{"id":"target","kind":"codex","hostId":"{host}","status":{{"type":"active","activeFlags":{flags}}}}},"turns":[{{"id":"original","status":"inProgress"}}]}}"#)).unwrap();
            assert!(!verify_state(
                &mut Reply(Some(doc)),
                "target",
                "target",
                "original",
                Check::Running
            ));
        }
    }

    #[test]
    fn restart_needs_an_active_turn_before_and_inactive_same_turn_after() {
        for (state, status, before, after) in [
            ("active", "inProgress", true, false),
            ("notLoaded", "inProgress", false, true),
            ("idle", "interrupted", false, true),
            ("idle", "completed", false, false),
            ("idle", "failed", false, false),
            ("active", "interrupted", false, false),
        ] {
            let doc=Json::parse(r#"{"thread":{"id":"target","kind":"codex","status":{"type":"STATE"}},"turns":[{"id":"original","status":"STATUS"}]}"#.replace("STATE",state).replace("STATUS",status).as_str()).unwrap();
            assert_eq!(
                verify_state(
                    &mut Reply(Some(doc.clone())),
                    "target",
                    "target",
                    "original",
                    Check::Running
                ),
                before
            );
            assert_eq!(
                verify_state(
                    &mut Reply(Some(doc.clone())),
                    "source",
                    "target",
                    "original",
                    Check::Restart
                ),
                after
            );
            assert!(!verify_state(
                &mut Reply(Some(doc)),
                "source",
                "target",
                "new",
                Check::Restart
            ));
        }
    }

    #[test]
    fn desktop_read_requires_exact_idle_failed_turn() {
        let verify = |pipe: &mut dyn Bridge, source: &str, id: &str, turn: &str| {
            verify_state(pipe, source, id, turn, Check::Quota)
        };
        let doc=Json::parse(r#"{"thread":{"id":"target","kind":"codex","status":{"type":"idle"}},"turns":[{"id":"failed","status":"failed"}]}"#).unwrap();
        assert!(verify(
            &mut Reply(Some(doc.clone())),
            "source",
            "target",
            "failed"
        ));
        assert!(!verify(
            &mut Reply(Some(doc.clone())),
            "source",
            "target",
            "older"
        ));
        assert!(!verify(
            &mut Reply(Some(doc.clone())),
            "source",
            "other",
            "failed"
        ));
        let mut active = doc;
        active
            .get_mut("thread")
            .unwrap()
            .set("status", Json::object([("type", Json::from("active"))]));
        assert!(!verify(
            &mut Reply(Some(active)),
            "source",
            "target",
            "failed"
        ));
    }
    #[test]
    fn lost_or_wrong_ack_is_not_success() {
        let new = "cccccccc-1111-2222-3333-444444444444";
        for (target, turn, ok) in [
            ("other", new, false),
            ("target", "old", false),
            ("target", new, true),
        ] {
            let mut reply = Reply(Some(Json::object([
                ("threadId", Json::from(target)),
                ("turnId", Json::from(turn)),
            ])));
            assert_eq!(
                send(
                    &mut reply,
                    "source",
                    "target",
                    "old",
                    "continue",
                    "request",
                    SendMode::ExpectedTurn
                )
                .is_some(),
                ok
            );
        }
        assert!(send(
            &mut Reply(None),
            "source",
            "target",
            "old",
            "continue",
            "request",
            SendMode::LocalChecks,
        )
        .is_none());
        assert_eq!(uncertain().bool_at("unresolved"), Some(true));
    }

    #[test]
    fn desktop_fixture_sends_once_and_persists_the_operation_across_restart() {
        use crate::continuation_exec::tests::Fixture;
        for lost in [false, true] {
            let fixture = Fixture::new(Host::ChatGptDesktop);
            let mut ledger = fixture.open();
            let reserved = fixture.reserve(&mut ledger).unwrap();
            let target = &reserved.action().cut.target.provider_thread;
            let next = "cccccccc-1111-2222-3333-444444444444";
            let mut bridge = Reply(
                (!lost)
                    .then(|| Json::object([("threadId", target.into()), ("turnId", next.into())])),
            );
            let receipt = dispatch_reserved(
                &mut ledger,
                &reserved,
                &mut bridge,
                "source",
                "continue",
                12,
            )
            .unwrap();
            assert_eq!(
                receipt.state(),
                if lost {
                    State::Reconciling
                } else {
                    State::AwaitingStart
                }
            );
            let mut restarted = fixture.open();
            assert!(fixture.reserve(&mut restarted).is_none());
            assert!(dispatch_reserved(
                &mut restarted,
                &reserved,
                &mut Reply(None),
                "source",
                "continue",
                13
            )
            .is_none());
            let saved = restarted.attempt(&fixture.cut).unwrap().clone();
            let old_row = Json::object([
                ("thread_id", target.into()),
                ("turn_id", fixture.cut.old_turn.as_str().into()),
                ("state", "queued".into()),
            ]);
            let mut old_row = old_row;
            old_row.set("route", "desktop".into());
            old_row.set("operation_id", "switch-1".into());
            let next_row = Json::object([
                ("thread_id", target.into()),
                ("turn_id", next.into()),
                ("route", "desktop".into()),
            ]);
            assert!(!replaceable(&old_row, &next_row, restarted.attempts()));
            let start = exec::StartedTurn {
                started_at: 13,
                ordinal: 2,
                finished: None,
            };
            assert!(
                exec::confirm(&mut restarted, &saved, 13, "human-turn", &start)
                    .unwrap()
                    .is_none()
            );
            let observed =
                confirm_desktop_start(&mut restarted, &saved, 13, next, &start, Some(true));
            assert_eq!(
                observed.map(|a| a.state()),
                (!lost).then_some(State::Started)
            );
            assert_eq!(
                replaceable(&old_row, &next_row, restarted.attempts()),
                !lost
            );
        }
    }

    fn delegated(turn: &str, source: &str, input: &str) -> String {
        let output=format!("<codex_delegation>\n  <source_thread_id>{source}</source_thread_id>\n  <input>{input}</input>\n</codex_delegation>");
        let payload = Json::object([
            ("type", "function_call_output".into()),
            ("output", output.into()),
            (
                "internal_chat_message_metadata_passthrough",
                Json::object([("turn_id", turn.into())]),
            ),
        ]);
        Json::object([("type", "response_item".into()), ("payload", payload)])
            .to_compact()
            .unwrap()
            + "\n"
    }

    #[cfg(windows)]
    #[test]
    fn interleaved_desktop_receipts_wait_for_exact_writers_across_reopen() {
        interleaved(None, false);
    }

    #[cfg(windows)]
    #[test]
    fn lineage_late_pair() {
        interleaved(Some(windows::lineage_tests::Tree::new()), true);
    }

    #[cfg(windows)]
    #[test]
    fn lineage_accepted_pair() {
        interleaved(Some(windows::lineage_tests::Tree::new()), false);
    }

    #[cfg(windows)]
    fn interleaved(tree: Option<windows::lineage_tests::Tree>, late: bool) {
        use crate::continuation_exec::tests::Fixture;
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let home = fixture.folder.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::new(&fixture.folder, &home).unwrap();
        store.ensure_layout().unwrap();
        let claims = nx_vault::base64::encode_url_nopad(
            br#"{"email":"test@example.invalid","sub":"fixture"}"#,
        );
        store.write_live_raw(format!(r#"{{"tokens":{{"id_token":"e30.{claims}.fixture","account_id":"fixture","access_token":"fixture"}}}}"#).as_bytes()).unwrap();
        let runtime = tree.as_ref().map_or("runtime", |t| t.runtime.as_str());
        let writer = tree.as_ref().map_or(42, |t| t.writer);
        if let Some(t) = &tree {
            File::options()
                .write(true)
                .open(store.auth_path())
                .unwrap()
                .set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_millis(t.birth as u64),
                )
                .unwrap();
        }
        let auth = credential_facts(store.auth_path()).unwrap();
        let base = tree
            .as_ref()
            .map_or(auth.mtime_ms() / 1000, |t| t.writer_started());
        let reader = OrcaRead::with_root(fixture.folder.join("orca"));
        let mut ledger = fixture.open();
        let mut fact = SwitchFact::from_switches(&ledger.data).remove(0);
        fact.commit_fence = auth.mtime_ms();
        fact.target_auth_sha = auth.digest.clone();
        fact.target = auth.email.clone().unwrap();
        fact.expected_account_key = auth.account_key.clone().unwrap();
        fact.switch_at = base as f64;
        let source = "dddddddd-1111-2222-3333-444444444444";
        let threads = [
            "aabbccdd-1111-2222-3333-444444444444",
            "eeeeeeee-1111-2222-3333-444444444444",
        ];
        let turns = [
            "cccccccc-1111-2222-3333-444444444444",
            "ffffffff-1111-2222-3333-444444444444",
        ];
        sql(
            &home,
            "state_5.sqlite",
            "CREATE TABLE threads(id,cwd,rollout_path,archived)",
        );
        sql(
            &home,
            "logs_2.sqlite",
            "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
        );
        sql(&home,"thread_history_1.sqlite","CREATE TABLE thread_turns(thread_id,turn_id,rollout_ordinal,started_at,completed_at,root_turn_id,status)");
        let mut cuts = vec![];
        let mut sends = [0; 2];
        for i in 0..2 {
            let id = threads[i];
            let turn = turns[i];
            let mut cut = fixture.cut.clone();
            cut.target.provider_thread = id.into();
            cut.target.session = id.into();
            cut.target.profile = home.canonicalize().unwrap().to_str().unwrap().into();
            cut.target.workspace = home.to_str().unwrap().into();
            let path = home.join(format!("{i}.jsonl"));
            cut.target.epoch = path.to_str().unwrap().into();
            let mut row = ledger.work_rows().remove(0);
            row.set("thread_id", id.into());
            row.set("route", "desktop".into());
            row.set("desktop_proof", "submission_process_v1".into());
            ledger
                .transaction(base as f64, |l| {
                    l.data.set("switches", Json::Array(vec![fact.to_json()]));
                    l.data.get_mut("work").unwrap().set(id, row.clone());
                    Ok(())
                })
                .unwrap();
            let (old, new) = [(2730, 3983), (3956, 3988)][i];
            let key = format!("v2:{old}:1:{}:{}", message_sha("继续"), message_sha(source));
            let reserved = exec::reserve(
                &mut ledger,
                &row,
                cut.clone(),
                TurnCondition::UsageLimit,
                runtime,
                &key,
                &fact.expected_account_key,
                runtime,
                base + 5,
            )
            .unwrap()
            .unwrap();
            let ack = Json::object([("threadId", id.into()), ("turnId", turn.into())]);
            let at = base + [6, 9][i];
            if let Some(tree) = &tree {
                sends[i] += tree.dispatch(&mut ledger, &reserved, ack, source, at);
            } else {
                dispatch_reserved(
                    &mut ledger,
                    &reserved,
                    &mut Reply(Some(ack)),
                    source,
                    "继续",
                    at,
                )
                .unwrap();
            }
            sql(
                &home,
                "state_5.sqlite",
                &format!(
                    "INSERT INTO threads VALUES('{id}','{}','{}',0)",
                    cut.target.workspace, cut.target.epoch
                ),
            );
            sql(&home,"thread_history_1.sqlite",&format!("INSERT INTO thread_turns VALUES('{id}','{}',{old},0,1,NULL,'failed'),('{id}','{turn}',{new},{},NULL,NULL,'inProgress')",cut.old_turn,base+[8,12][i]));
            cuts.push(cut);
        }
        for i in [1, 0] {
            let turn = turns[i];
            let rollout = format!(
                concat!(
                    "\n",
                    r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied"}}}}"#,
                    "\n",
                    r#"{{"type":"event_msg","payload":{{"type":"task_started","turn_id":"{}"}}}}"#,
                    "\n",
                    r#"{{"type":"response_item","payload":{{"role":"user","internal_chat_message_metadata_passthrough":{{"content_item_kinds":["agents_md.instructions"]}}}}}}"#,
                    "\n"
                ),
                turn
            ) + &delegated(turn, source, "继续");
            std::fs::write(&cuts[i].target.epoch, rollout).unwrap();
        }
        let review = |i: usize, at: i64, allow: bool, facts: &[SwitchFact]| {
            let mut l = fixture.open();
            let attempt = l.attempt(&cuts[i]).unwrap().clone();
            review_attempt(
                &mut l,
                &attempt,
                &store,
                &reader,
                facts,
                base + at,
                |pid, start, fence, runtime| {
                    if tree.is_some() {
                        return windows::bridge_writer(pid, start, fence, runtime);
                    }
                    (allow && pid == 42 && fence == auth.mtime_ms() && runtime == "runtime")
                        .then_some(())
                        .ok_or("writer_process_mismatch")
                },
            );
            let mut reopened = fixture.open();
            let a = reopened.attempt(&cuts[i]).unwrap().clone();
            let row = reopened
                .work_rows()
                .into_iter()
                .find(|r| r.str_at("thread_id") == Some(threads[i]))
                .unwrap();
            assert!(exec::reserve(
                &mut reopened,
                &row,
                cuts[i].clone(),
                TurnCondition::UsageLimit,
                "owner",
                "1",
                "account",
                runtime,
                base + at
            )
            .unwrap()
            .is_none());
            a
        };
        let facts = std::slice::from_ref(&fact);
        let poll_receipts = |at| {
            poll_with(
                &store,
                &reader,
                &Json::Null,
                &AtomicBool::new(false),
                &crate::ports::FakeClock::new(base + at),
                windows::bridge_writer,
                |_, _, _, _| panic!("an admitted cut must not be dispatched twice"),
            );
        };
        if tree.is_some() && !late {
            // Both admissions are outstanding in the same desktop generation.
            // Publish both writers before the first review and reopen twice.
            for i in 0..2 {
                sql(
                    &home,
                    "logs_2.sqlite",
                    &format!(
                        r#"INSERT INTO logs VALUES('{}',{},'codex_core::session::turn','submission.id="{}"','pid:{writer}:{source}')"#,
                        threads[i],
                        base + [8, 12][i],
                        turns[i]
                    ),
                );
            }
            for at in [12, 13] {
                poll_receipts(at);
                let reopened = fixture.open();
                for i in 0..2 {
                    let a = reopened.attempt(&cuts[i]).unwrap();
                    assert_eq!(a.state(), State::Started);
                    assert_eq!(a.successor(), Some(turns[i]));
                }
            }
            assert_eq!(sends, [1, 1]);
            return;
        }
        for i in 0..2 {
            assert_eq!(review(i, 20, true, facts).state(), State::AwaitingStart);
        }
        if late {
            let data = fixture.open().data;
            let decisions = data.get("local_decisions").unwrap().as_array().unwrap();
            assert_eq!(
                decisions
                    .iter()
                    .filter(|d| {
                        d.str_at("phase") == Some("review")
                            && d.str_at("reason") == Some("writer_missing")
                    })
                    .count(),
                2
            );
            for i in 0..2 {
                let pending = review(i, 301, true, facts);
                assert_eq!(pending.state(), State::Reconciling);
                let shown = nx_continuation::presenter::attempt_row(&pending);
                assert_eq!(shown.bool_at("unresolved"), Some(true));
                assert!(shown.str_at("note").unwrap().contains("已受理"));
            }
        }
        for i in 0..2 {
            let at = if late { 320 + i as i64 } else { [33, 40][i] };
            sql(
                &home,
                "logs_2.sqlite",
                &format!(
                    r#"INSERT INTO logs VALUES('{}',{},'codex_core::session::turn','submission.id="{}"','pid:{writer}:{source}')"#,
                    threads[i],
                    base + at,
                    turns[i]
                ),
            );
            if late {
                let set_writer = |pid| {
                    sql(&home, "logs_2.sqlite", &format!(
                    "UPDATE logs SET process_uuid='pid:{pid}:{source}' WHERE thread_id='{}'", threads[i]
                ))
                };
                // The pipe server itself isn't the app-server writer.
                set_writer(std::process::id());
                assert_eq!(review(i, at, true, facts).state(), State::Reconciling);
                set_writer(writer);
                let mut changed = fact.clone();
                changed.commit_fence += 1;
                assert_eq!(review(i, at, true, &[changed]).state(), State::Reconciling);
                let path = &cuts[i].target.epoch;
                let receipt = std::fs::read_to_string(path).unwrap();
                std::fs::write(path, receipt.replace(source, threads[i])).unwrap();
                assert_eq!(review(i, at, true, facts).state(), State::Reconciling);
                let manual = format!(
                    r#"{{"type":"response_item","payload":{{"role":"user","content":[{{"type":"input_text","text":"继续"}}],"internal_chat_message_metadata_passthrough":{{"turn_id":"{}","content_item_kinds":["user.text"]}}}}}}"#,
                    turns[i]
                ) + "\n";
                std::fs::write(
                    path,
                    receipt.replace(&delegated(turns[i], source, "继续"), &manual),
                )
                .unwrap();
                assert_eq!(review(i, at, true, facts).state(), State::Reconciling);
                std::fs::write(path, receipt).unwrap();
                let other = turns[1 - i];
                let id = threads[i];
                sql(
                    &home,
                    "logs_2.sqlite",
                    &format!(
                        r#"INSERT INTO logs VALUES('{id}',{},'codex_core::session::turn','submission.id="{other}"','pid:{writer}:{source}')"#,
                        base + at
                    ),
                );
                assert_eq!(review(i, at, true, facts).state(), State::Reconciling);
                sql(
                    &home,
                    "logs_2.sqlite",
                    &format!(
                        r#"DELETE FROM logs WHERE thread_id='{id}' AND feedback_log_body='submission.id="{other}"'"#
                    ),
                );
                if i == 1 {
                    sql(&home,"thread_history_1.sqlite",&format!("UPDATE thread_turns SET status='completed',completed_at={} WHERE turn_id='{}'",base+100,turns[i]));
                }
                // Review this pair only after both have been durably expired.
                if i == 1 {
                    poll_receipts(at);
                }
            } else {
                assert_eq!(review(i, at, false, facts).state(), State::AwaitingStart);
            }
            let observed = review(i, at, true, facts);
            assert_eq!(
                observed.state(),
                if late && i == 1 {
                    State::Finished
                } else {
                    State::Started
                }
            );
            assert_eq!(observed.successor(), Some(turns[i]));
            if i == 0 && !late {
                assert_eq!(review(1, 33, true, facts).state(), State::AwaitingStart);
            }
        }
        sql(
            &home,
            "thread_history_1.sqlite",
            &format!(
                "UPDATE thread_turns SET status='completed',completed_at={} WHERE turn_id='{}'",
                base + 420,
                turns[1]
            ),
        );
        assert_eq!(review(1, 420, true, facts).state(), State::Finished);
        assert_eq!(fixture.open().attempts().count(), 2);
        if tree.is_some() {
            assert_eq!(sends, [1, 1]);
        }
    }

    #[test]
    fn large_stream_requires_stable_newline_and_scans_past_eight_mib() {
        use crate::continuation_exec::tests::Fixture;
        let f = Fixture::new(Host::ChatGptDesktop);
        let path = f.folder.join("rollout");
        let source = &f.cut.target.provider_thread;
        let turn = "cccccccc-1111-2222-3333-444444444444";
        let expanded = resume_text(&Json::object([("desktop_goal", "goal".into())]), "继续");
        let key = format!("v2:1:1:{}:{}", message_sha(expanded), message_sha(source));
        let cursor = DesktopCursor::parse(&key).unwrap();
        let start=format!("\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{turn}\"}}}}\n");
        let mut bytes = start + &delegated(turn, source, expanded);
        bytes += &format!(
            "{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{}\"}}}}\n",
            "x".repeat(8 * 1024 * 1024)
        );
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(cursor.input(&path, turn), Some(true));
        std::fs::write(&path, bytes.trim_end()).unwrap();
        assert_eq!(cursor.input(&path, turn), None);
        std::fs::write(&path, bytes + &delegated(turn, source, expanded)).unwrap();
        assert_ne!(cursor.input(&path, turn), Some(true));
    }
    #[test]
    fn delegation_requires_a_bound_source_and_one_exact_input() {
        let source = "dddddddd-1111-2222-3333-444444444444";
        let turn = "cccccccc-1111-2222-3333-444444444444";
        let start=format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{turn}\"}}}}\n");
        let encoded = "继续\n&amp;&lt;ok&gt;&quot;&apos;";
        let message = message_sha("继续\n&<ok>\"'");
        let key = format!("v2:2730:1:{message}:{}", message_sha(source));
        let cursor = DesktopCursor::parse(&key).unwrap();
        let output = delegated(turn, source, encoded);
        let valid = start.clone() + &output;
        assert_eq!(cursor.exclusive_input(valid.as_bytes(), turn), Some(true));
        assert_eq!(
            DesktopCursor::parse(&format!("2730:1:{message}"))
                .unwrap()
                .exclusive_input(valid.as_bytes(), turn),
            None
        );
        for invalid in [
            output.clone(), valid.trim_end().into(), valid.clone()+&output,start.clone()+&valid,
            valid.replace("task_started","turn_started"),
            start.clone()+&delegated(source,source,encoded),start.clone()+&delegated(turn,turn,encoded),
            start.clone()+&delegated(turn,source,"继续"),
            valid.replace("\"output\":","\"output\":\"other\",\"output\":"),
            valid.replace("\"turn_id\":","\"turn_id\":\"bad\",\"turn_id\":"),
            valid.replace("<input>","<input>x</input><input>"),
            valid.replace("<source_thread_id>","<source_thread_id>x</source_thread_id><source_thread_id>"),
            valid.replace("<input>","<input><input>"),
            valid.replace("<codex_delegation>","tool <codex_delegation>"),
            valid.replace("</codex_delegation>","</codex_delegation> text"),
            valid.replace("codex_delegation","example"),
            valid.clone()+&format!("{{\"type\":\"response_item\",\"payload\":{{\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"manual\"}}],\"internal_chat_message_metadata_passthrough\":{{\"turn_id\":\"{turn}\",\"content_item_kinds\":[\"user.text\"]}}}}}}\n"),
        ] {assert_ne!(cursor.exclusive_input(invalid.as_bytes(),turn),Some(true));}
    }

    fn check_delegated_receipt(before: &str, fields: &str, after: &str, expected: State) {
        use crate::continuation_exec::tests::Fixture;
        let fixture = Fixture::new(Host::ChatGptDesktop);
        let mut ledger = fixture.open();
        let reserved = fixture.reserve(&mut ledger).unwrap();
        let source = "dddddddd-1111-2222-3333-444444444444";
        let next = "cccccccc-1111-2222-3333-444444444444";
        let mut bridge = Reply(Some(Json::object([
            (
                "threadId",
                fixture.cut.target.provider_thread.as_str().into(),
            ),
            ("turnId", next.into()),
        ])));
        let receipt =
            dispatch_reserved(&mut ledger, &reserved, &mut bridge, source, "continue", 12).unwrap();
        let key = format!("v2:1:1:{}:{}", message_sha("continue"), message_sha(source));
        let cursor = DesktopCursor::parse(&key).unwrap();
        let output = delegated(next, source, "continue")
            .replace("\"output\":", &format!("{fields}\"output\":"));
        let rollout = format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"{next}\"}}}}\n{before}{output}{after}"
        );
        let input = cursor.exclusive_input(rollout.as_bytes(), next);
        let start = exec::StartedTurn {
            started_at: 13,
            ordinal: 3983,
            finished: None,
        };
        confirm_desktop_start(&mut ledger, &receipt, 13, next, &start, input);
        let mut reopened = fixture.open();
        let saved = reopened.attempt(&fixture.cut).unwrap();
        assert_eq!(saved.state(), expected);
        assert_eq!(
            saved.successor(),
            (expected == State::Started).then_some(next)
        );
        assert!(fixture.reserve(&mut reopened).is_none());
    }

    #[test]
    fn receipt_rejects_ordinary_function_output_even_with_exact_envelope() {
        let call = "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"call_id\":\"tool-1\"}}\n";
        let fields = "\"call_id\":\"tool-1\",";
        check_delegated_receipt(call, fields, "", State::AwaitingStart);
        check_delegated_receipt("", fields, call, State::AwaitingStart);
        check_delegated_receipt(call, "\"call_id\":\"other\",", "", State::AwaitingStart);
    }

    #[test]
    fn receipt_rejects_contradictory_output_role() {
        check_delegated_receipt("", "\"role\":\"assistant\",", "", State::AwaitingStart);
    }

    #[test]
    fn receipt_rejects_manual_event_alongside_delegation() {
        let manual = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"manual\"}}\n";
        check_delegated_receipt("", "", manual, State::Superseded);
        check_delegated_receipt(manual, "", "", State::Superseded);
        check_delegated_receipt(
            "",
            "",
            &manual.replace("manual", "continue"),
            State::Superseded,
        );
    }

    #[test]
    fn desktop_manual_input_racing_bridge_ack_never_confirms_start() {
        use crate::continuation_exec::tests::Fixture;
        let next = "cccccccc-1111-2222-3333-444444444444";
        let human = "dddddddd-1111-2222-3333-444444444444";
        let start_line = |turn: &str| {
            format!(
                r#"{{"type":"event_msg","payload":{{"type":"task_started","turn_id":"{turn}"}}}}"#
            ) + "\n"
        };
        let input_line = |turn: &str, message: &str| {
            format!(
                r#"{{"type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{message}"}}],"internal_chat_message_metadata_passthrough":{{"turn_id":"{turn}","content_item_kinds":["user.text"]}}}}}}"#
            ) + "\n"
        };
        let expected_sha = message_sha("continue");
        let cursor = DesktopCursor {
            ordinal: 1,
            offset: 1,
            message_sha: &expected_sha,
            source_sha: None,
        };
        let automatic = start_line(next) + &input_line(next, "continue");
        for (rollout, expected) in [
            (
                start_line(human) + &input_line(human, "manual") + &automatic,
                State::Superseded,
            ),
            (
                start_line(next) + &input_line(next, "manual") + &input_line(next, "continue"),
                State::Superseded,
            ),
            (start_line(next), State::AwaitingStart),
            (automatic.clone(), State::Started),
            (automatic.clone() + "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"continue\"}}\n", State::Started),
            (automatic + "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"manual\"}}\n", State::Superseded),
        ] {
            let fixture = Fixture::new(Host::ChatGptDesktop);
            let mut ledger = fixture.open();
            let reserved = fixture.reserve(&mut ledger).unwrap();
            let target = &reserved.action().cut.target.provider_thread;
            let mut bridge = Reply(Some(Json::object([
                ("threadId", target.into()),
                ("turnId", next.into()),
            ])));
            let receipt = dispatch_reserved(
                &mut ledger,
                &reserved,
                &mut bridge,
                "source",
                "continue",
                12,
            )
            .unwrap();
            let start = exec::StartedTurn {
                started_at: 13,
                ordinal: 2,
                finished: None,
            };
            let input = cursor.exclusive_input(rollout.as_bytes(), next);
            let observed = confirm_desktop_start(&mut ledger, &receipt, 13, next, &start, input);
            assert_eq!(observed.as_ref().unwrap_or(&receipt).state(), expected);
            assert_eq!(
                observed.as_ref().and_then(Attempt::successor),
                (expected == State::Started).then_some(next)
            );
            assert!(fixture.reserve(&mut fixture.open()).is_none());
        }
    }
    #[test]
    #[cfg(windows)]
    fn ultra_cut1_late_log_uses_pre_stop_generation_even_when_last_host_probe_is_missing() {
        use crate::ports::{FakeClock, PortError};
        struct Desktop(std::cell::Cell<usize>);
        impl ProcessPort for Desktop {
            fn running_names(&self) -> Result<Vec<String>, PortError> {
                Ok(vec![])
            }
            fn chatgpt_running(&self) -> Result<bool, PortError> {
                Ok(true)
            }
            fn desktop_turn_owner(&self, _: u32, _: i64, _: &str, _: &str) -> bool {
                panic!("original PID has exited")
            }
            fn orca_submission(&self, _: &str, _: &str) -> Option<bool> {
                self.0.set(self.0.get() + 1);
                (self.0.get() < 5).then_some(false)
            }
            fn desktop_writer_generations(
                &self,
                _: &str,
                _: &str,
                _: i64,
                _: bool,
                _: Instant,
            ) -> Vec<(u32, i64)> {
                vec![(42, 980_000)]
            }
        }
        let f = crate::continuation_exec::tests::Fixture::new(Host::ChatGptDesktop);
        let home = f.folder.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::new(&f.folder, &home).unwrap();
        store.ensure_layout().unwrap();
        let claims =
            nx_vault::base64::encode_url_nopad(br#"{"email":"new@example.invalid","sub":"new"}"#);
        store.write_live_raw(format!(r#"{{"tokens":{{"id_token":"e30.{claims}.fixture","account_id":"two","access_token":"new"}}}}"#).as_bytes()).unwrap();
        let login = |at| {
            File::options()
                .write(true)
                .open(store.auth_path())
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(at))
                .unwrap()
        };
        login(990_000);
        let origin = credential_facts(store.auth_path()).unwrap();
        // The external login precedes the delayed writer's turn.
        assert!(capture(
            &store,
            &Desktop(std::cell::Cell::new(0)),
            995,
            &origin.digest
        )
        .is_empty());
        let id = "aaaaaaaa-1111-2222-3333-444444444444";
        let turn = "bbbbbbbb-1111-2222-3333-444444444444";
        sql(&home,"state_5.sqlite",&format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source); INSERT INTO threads VALUES('{id}','Codex Desktop',0,NULL,NULL,NULL,'user','vscode')"));
        sql(&home,"thread_history_1.sqlite",&format!("CREATE TABLE thread_turns(thread_id,turn_id,started_at,completed_at,error_json,status,rollout_ordinal,root_turn_id); INSERT INTO thread_turns VALUES('{id}','{turn}',1000,NULL,NULL,'inProgress',1,'{turn}')"));
        sql(
            &home,
            "logs_2.sqlite",
            "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
        );
        let desktop = Desktop(std::cell::Cell::new(0));
        let mut audit = CaptureAudit::default();
        assert!(manual_capture(
            &store,
            &desktop,
            &FakeClock::new(1010),
            &origin.digest,
            true,
            &mut audit
        )
        .unwrap()
        .is_empty());
        assert!(desktop.0.get() >= 5);
        let mut pending = audit.pending(&desktop, 1012).unwrap();
        assert_eq!(pending.len(), 1);
        let row = pending.pop().unwrap();
        // The original process is gone before its submission log is flushed.
        sql(
            &home,
            "logs_2.sqlite",
            &format!(
                r#"INSERT INTO logs VALUES('{id}',1001,'codex_core::session::turn','submission.id="{turn}"','pid:42:{id}')"#
            ),
        );
        desktop.0.set(0);
        let proof = retry_owner(&home, &row, &desktop).unwrap();
        assert_eq!(proof.str_at("desktop_proof"), Some("submission_process_v1"));
        let mut reused = row.clone();
        reused.set(
            "desktop_generations",
            Json::Array(vec![Json::object([
                ("pid", Json::Int(42)),
                ("birth_ms", Json::Int(1_005_000)),
            ])]),
        );
        assert_eq!(
            retry_owner(&home, &reused, &desktop),
            Err("owner_unverified")
        );
        // External login into this same desktop cannot inherit a recent
        // failure from the previous target, even within the boundary second.
        sql(
            &home,
            "thread_history_1.sqlite",
            r#"UPDATE thread_turns SET completed_at=1004,status='failed',error_json='{"codexErrorInfo":"usageLimitExceeded"}'"#,
        );
        for stamp in [1_000_500, 1_005_000] {
            login(stamp);
            let mut audit = CaptureAudit::default();
            desktop.0.set(0);
            assert!(
                capture_audited(false, &store, &desktop, 1010, &origin.digest, &mut audit)
                    .is_empty()
            );
            assert!(audit.events.iter().any(|(_, r)| *r == "origin_changed"));
            assert!(audit.pending.is_empty());
        }
    }

    #[test]
    #[cfg(windows)]
    fn ultra_cut1_capture_retries_missing_writer_and_checks_stable_identity() {
        use crate::ports::{FakeClock, PortError};
        struct Desktop;
        impl ProcessPort for Desktop {
            fn desktop_turn_owner(&self, pid: u32, _: i64, _: &str, _: &str) -> bool {
                pid == 42
            }
            fn running_names(&self) -> Result<Vec<String>, PortError> {
                Ok(vec![])
            }
            fn chatgpt_running(&self) -> Result<bool, PortError> {
                Ok(true)
            }
        }
        let f = crate::continuation_exec::tests::Fixture::new(Host::ChatGptDesktop);
        let home = f.folder.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::new(&f.folder, &home).unwrap();
        store.ensure_layout().unwrap();
        let claims = nx_vault::base64::encode_url_nopad(
            br#"{"email":"test@example.invalid","sub":"fixture"}"#,
        );
        let write = |token: &str, ws: &str| {
            store.write_live_raw(format!(r#"{{"tokens":{{"id_token":"e30.{claims}.fixture","account_id":"{ws}","access_token":"{token}"}}}}"#).as_bytes()).unwrap();
            File::options()
                .write(true)
                .open(store.auth_path())
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(990))
                .unwrap();
        };
        write("old", "one");
        let origin = credential_facts(store.auth_path()).unwrap();
        // This fixture exercises a refresh of the published identity. An
        // unrelated switch plus an old file timestamp cannot establish that.
        let mut ledger = f.open();
        let mut fact = SwitchFact::from_switches(&ledger.data).remove(0);
        fact.target = origin.email.clone().unwrap();
        fact.expected_account_key = origin.account_key.clone().unwrap();
        fact.target_auth_sha = origin.digest.clone();
        ledger
            .transaction(10., |l| {
                l.data.set("switches", Json::Array(vec![fact.to_json()]));
                Ok(())
            })
            .unwrap();
        drop(ledger);
        let id = "aaaaaaaa-1111-2222-3333-444444444444";
        let turn = "bbbbbbbb-1111-2222-3333-444444444444";
        sql(&home,"state_5.sqlite",&format!("CREATE TABLE threads(id,originator,archived,attached_thread_parent_id,agent_role,agent_nickname,thread_source,source); INSERT INTO threads VALUES('{id}','Codex Desktop',0,NULL,NULL,NULL,'user','vscode')"));
        sql(
            &home,
            "thread_history_1.sqlite",
            &format!(
                r#"CREATE TABLE thread_turns(thread_id,turn_id,started_at,completed_at,error_json,status,rollout_ordinal,root_turn_id);
         INSERT INTO thread_turns VALUES('{id}','{turn}',1000,4600,'{{"codexErrorInfo":"usageLimitExceeded"}}','failed',1,'{turn}')"#
            ),
        );
        sql(
            &home,
            "logs_2.sqlite",
            "CREATE TABLE logs(thread_id,ts,target,feedback_log_body,process_uuid)",
        );
        let mut audit = CaptureAudit::default();
        assert!(
            capture_audited(false, &store, &Desktop, 4601, &origin.digest, &mut audit).is_empty()
        );
        assert!(audit.retry);
        let mut data = f.open().data.clone();
        audit.commit(&mut data, &[], &fact, 4601., true);
        let event = &data.get("local_decisions").unwrap().as_array().unwrap()[0];
        assert_eq!(event.str_at("reason"), Some("writer_missing"));
        assert_eq!(event.str_at("result"), Some("pending_verify"));
        sql(
            &home,
            "logs_2.sqlite",
            &format!(
                r#"INSERT INTO logs VALUES('{id}',1001,'codex_core::session::turn','submission.id="{turn}"','pid:42:{id}')"#
            ),
        );
        write("rotated", "one");
        let rows = manual_capture(
            &store,
            &Desktop,
            &FakeClock::new(4603),
            &origin.digest,
            true,
            &mut audit,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].str_at("turn_id"), Some(turn));
        write("other", "two");
        assert!(
            capture_audited(false, &store, &Desktop, 4604, &origin.digest, &mut audit).is_empty()
        );
    }

    #[test]
    fn ultra_cut1_guard_rechecks_identity_and_latest_operation() {
        let f = crate::continuation_exec::tests::Fixture::new(Host::ChatGptDesktop);
        let home = f.folder.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::new(&f.folder, &home).unwrap();
        store.ensure_layout().unwrap();
        std::fs::write(
            store.state_path(),
            br#"{"settings":{"task_continuation":true}}"#,
        )
        .unwrap();
        let settings = crate::service::bot_resume::read_settings(&store).unwrap();
        let claims = nx_vault::base64::encode_url_nopad(
            br#"{"email":"test@example.invalid","sub":"fixture"}"#,
        );
        let write = |token: &str, ws: &str| {
            store.write_live_raw(format!(r#"{{"tokens":{{"id_token":"e30.{claims}.fixture","account_id":"{ws}","access_token":"{token}"}}}}"#).as_bytes()).unwrap()
        };
        write("old", "one");
        let auth = credential_facts(store.auth_path()).unwrap();
        let mut fact = SwitchFact::from_switches(&f.open().data).remove(0);
        fact.expected_account_key = auth.account_key.unwrap();
        fact.target = auth.email.unwrap();
        fact.target_auth_sha = auth.digest;
        fact.enabled = true;
        let mut ledger = ContinuationStore::open(store.data_dir(), 10.).unwrap();
        ledger
            .transaction(10., |l| {
                l.data.set("switches", Json::Array(vec![fact.to_json()]));
                Ok(())
            })
            .unwrap();
        let allowed = |f| guard(&store, f, &settings, &AtomicBool::new(false));
        write("new", "one");
        assert!(allowed(&fact));
        let mut stale = fact.clone();
        stale.operation_id.push('x');
        assert!(!allowed(&stale));
        write("new", "two");
        assert!(!allowed(&fact));
        let changed = nx_vault::base64::encode_url_nopad(
            br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"two"}}"#,
        );
        write(&format!("e30.{changed}.fixture"), "one");
        assert!(!allowed(&fact));
    }

    #[test]
    fn writer_diagnostics_distinguish_unavailable_missing_invalid_and_conflicting() {
        assert_eq!(writer_pid(None), Err("writer_unavailable"));
        assert_eq!(writer_pid(Some(&[])), Err("writer_missing"));
        assert_eq!(writer_pid(Some(&["invalid".into()])), Err("writer_invalid"));
        assert_eq!(
            writer_pid(Some(&["a".into(), "b".into()])),
            Err("writer_conflict")
        );
    }

    #[test]
    fn only_one_verified_process_can_own_the_turn() {
        let id = "pid:26044:083e292d-8cde-48b7-a6f0-9dfee24b851c".to_string();
        let proof = |pid, start| pid == 26044 && start == 100;
        assert!(owner(std::slice::from_ref(&id), 100, proof));
        assert!(!owner(&[], 100, proof));
        assert!(!owner(&[id.clone(), id.clone()], 100, proof));
        assert!(!owner(&[id], 99, proof));
        assert!(!owner(&["pid:26044:bad".into()], 100, proof));
    }
    #[test]
    fn plus_pro_plus_binds_exact_successor_or_independently_captured_legacy_turn() {
        use crate::continuation_exec::tests::Fixture;
        for host in [Host::ChatGptDesktop, Host::CodexCli] {
            for orphan in [false, true] {
                let fixture = Fixture::new(host);
                let mut ledger = fixture.open();
                let first = fixture.reserve(&mut ledger).unwrap();
                let pending = exec::change(&mut ledger, &first, 12, Attempt::begin)
                    .unwrap()
                    .unwrap();
                let next = "cccccccc-1111-2222-3333-444444444444";
                let accepted = exec::admission(&mut ledger, &pending, 12, Some(next), None, false)
                    .unwrap()
                    .unwrap();
                let id = fixture.cut.target.provider_thread.as_str();
                let route = if host == Host::CodexCli {
                    "cli"
                } else {
                    "desktop"
                };
                let mut old = ledger.work_rows().remove(0);
                old.set("route", route.into());
                let mut row = Json::object([
                    ("thread_id", id.into()),
                    ("turn_id", next.into()),
                    ("route", route.into()),
                    ("channel", route.into()),
                    ("failure_kind", "usage_limit".into()),
                    ("started_at", Json::Int(13)),
                    ("completed_at", Json::Int(20)),
                    ("origin_auth_sha", "b".repeat(64).into()),
                ]);
                if orphan {
                    exec::change(&mut ledger, &accepted, 14, |a| a.close_shared(next))
                        .unwrap()
                        .unwrap();
                } else {
                    exec::confirm(
                        &mut ledger,
                        &accepted,
                        20,
                        next,
                        &exec::StartedTurn {
                            started_at: 13,
                            ordinal: 3983,
                            finished: Some(true),
                        },
                    )
                    .unwrap()
                    .unwrap();
                }
                if orphan {
                    assert!(!replaceable(&old, &row, ledger.attempts()));
                }
                if host == Host::CodexCli {
                    row.set("cli_proof", "standalone_submission_v2".into());
                    row.set(
                        "cli_owner",
                        "42:12000000000:aaaaaaaa-1111-2222-3333-444444444444".into(),
                    );
                    row.set("cli_program", r"D:\fixture\codex.exe".into());
                    row.set("submission_ns", Json::Int(13000000000));
                    row.set("origin_auth_mtime_ns", Json::Int(10000000000));
                } else {
                    row.set("desktop_proof", "submission_process_v1".into());
                    row.set("detected_at", Json::Int(21));
                }
                row.set(&format!("{route}_cwd"), r"D:\fixture".into());
                row.set(&format!("{route}_rollout"), r"D:\fixture\rollout".into());
                assert!(replaceable(&old, &row, ledger.attempts()));
                for key in ["hidden", "paused", "unresolved"] {
                    let mut marked = old.clone();
                    marked.set(key, true.into());
                    assert!(!replaceable(&marked, &row, ledger.attempts()));
                }
                let mut wrong = row.clone();
                wrong.set(
                    "route",
                    if route == "cli" { "desktop" } else { "cli" }.into(),
                );
                assert!(!replaceable(&old, &wrong, ledger.attempts()));
                let mut back = SwitchFact::from_switches(&ledger.data).remove(0);
                std::mem::swap(&mut back.origin, &mut back.target);
                std::mem::swap(&mut back.origin_auth_sha, &mut back.target_auth_sha);
                back.operation_id = "switch-2".into();
                back.commit_fence = 22000;
                back.switch_at = 22.;
                ledger
                    .transaction(22., |l| {
                        let mut data = l.data.clone();
                        data.get_mut("work").unwrap().set(id, old.clone());
                        data.get_mut("switches")
                            .unwrap()
                            .as_array_mut()
                            .unwrap()
                            .push(back.to_json());
                        bind(&mut data, &[row.clone(), row.clone()], &back, 22., l);
                        l.data = data;
                        Ok(())
                    })
                    .unwrap();
                let bound = ledger.data.get_path(&["work", id]).unwrap().clone();
                assert_eq!(bound.str_at("operation_id"), Some("switch-2"));
                let mut second = fixture.cut.clone();
                second.old_turn = next.into();
                for expected in [true, false] {
                    assert_eq!(
                        exec::reserve(
                            &mut ledger,
                            &bound,
                            second.clone(),
                            TurnCondition::UsageLimit,
                            "new",
                            "3983",
                            "account",
                            "runtime2",
                            23
                        )
                        .unwrap()
                        .is_some(),
                        expected
                    );
                }
                let second_reserved = ledger.attempt(&second).unwrap().clone();
                let dispatch = exec::change(&mut ledger, &second_reserved, 24, Attempt::begin)
                    .unwrap()
                    .unwrap();
                let last = "ffffffff-1111-2222-3333-444444444444";
                let receipt = exec::admission(&mut ledger, &dispatch, 24, Some(last), None, false)
                    .unwrap()
                    .unwrap();
                let finished = exec::confirm(
                    &mut ledger,
                    &receipt,
                    26,
                    last,
                    &exec::StartedTurn {
                        started_at: 25,
                        ordinal: 4021,
                        finished: Some(false),
                    },
                )
                .unwrap()
                .unwrap();
                assert_eq!(finished.state(), State::Finished);
                assert_eq!(finished.request().attempt, 1);
                assert_eq!(fixture.open().attempts().count(), 2);
                assert!(ledger.consumed(&old));
                assert_eq!(
                    ledger.attempt(&fixture.cut).unwrap().successor(),
                    (!orphan).then_some(next)
                );
            }
        }
    }
    #[test]
    fn rescue_only_unclaimed_missing_binding() {
        let mut old = Json::object([
            ("state", Json::from("blocked")),
            ("reason", Json::from("orca_no_binding")),
            ("turn_id", Json::from("t")),
        ]);
        let row = old.clone();
        assert!(replaceable(&old, &row, std::iter::empty()));
        for key in [
            "hidden",
            "paused",
            "unresolved",
            "claim",
            "receipt",
            "request_id",
        ] {
            old.set(key, Json::Bool(true));
            assert!(!replaceable(&old, &row, std::iter::empty()));
            old.remove(key);
        }
        old.set("reason", Json::from("orca_dispatch_unknown"));
        assert!(!replaceable(&old, &row, std::iter::empty()));
    }
}

#[cfg(all(test, windows))]
mod replay;
