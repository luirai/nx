//! Local decisions live with the switch transaction. Never serialize a raw row.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};

const LIMIT: usize = 256;
pub(super) type Outcome = (&'static str, &'static str);
pub(super) fn skip(reason: &'static str) -> Outcome {
    ("skipped", reason)
}
pub(super) fn wait(reason: &'static str) -> Outcome {
    ("pending_verify", reason)
}
pub(super) fn state(row: &Json) -> &'static str {
    match row.str_at("state") {
        Some("queued") => "queued",
        Some("sent") => "sent",
        Some("sending") => "sending",
        Some("done") => "done",
        Some("blocked") => "blocked",
        Some("retired") => "retired",
        _ => "unknown",
    }
}
fn short(id: Option<&str>) -> &str {
    id.filter(|s| valid_thread_id(s)).map_or("-", |s| &s[..13])
}
const KEY: &str = "local_decisions";

fn cut_key(thread: &str, turn: &str) -> String {
    message_sha(&format!("{thread}/{turn}"))[..16].to_owned()
}

/// Project only into details. An audit digest must never become a task ID.
pub(crate) fn append_skipped_details(
    ledger: &ContinuationStore,
    switches: &[SwitchFact],
    rows: &mut Vec<Json>,
) {
    let Some(events) = ledger.data.get(KEY).and_then(Json::as_array) else {
        return;
    };
    let mut represented = std::collections::HashSet::new();
    let mut cuts = std::collections::HashSet::new();
    for row in rows.iter().chain(&ledger.work_rows()) {
        if let (Some(thread), Some(turn)) = (row.str_at("thread_id"), row.str_at("turn_id")) {
            let cut = cut_key(thread, turn);
            cuts.insert(cut.clone());
            for field in ["operation_id", "review_operation"] {
                if let Some(op) = row.str_at(field) {
                    represented.insert((op.to_owned(), cut.clone()));
                }
            }
        }
    }
    for a in ledger.attempts() {
        let old = &a.action().cut;
        let cut = cut_key(&old.target.provider_thread, &old.old_turn);
        cuts.insert(cut.clone());
        if let Some(op) = &a.action().expected.switch_operation {
            represented.insert((op.clone(), cut));
        }
    }
    let operations = switches
        .iter()
        .map(|f| (message_sha(&f.operation_id)[..12].to_owned(), f))
        .collect::<HashMap<_, _>>();
    let mut latest = std::collections::HashSet::new();
    let mut missing = Vec::new();
    for event in events.iter().rev() {
        if event.str_at("host") != Some("desktop")
            || !matches!(event.str_at("target"), Some("verified" | "candidate"))
            || !matches!(event.str_at("phase"), Some("capture" | "bind" | "dispatch"))
            || event.bool_at("hidden") == Some(true)
        {
            continue;
        }
        let (Some(switch), Some(cut), Some(at)) = (
            event.str_at("switch"),
            event.str_at("cut"),
            event.int_at("at"),
        ) else {
            continue;
        };
        let Some(fact) = operations.get(switch) else {
            continue;
        };
        if cut.len() != 16
            || !cut.bytes().all(|c| c.is_ascii_hexdigit())
            || !latest.insert((switch, cut))
            || event.str_at("result") != Some("skipped")
            || represented.contains(&(fact.operation_id.clone(), cut.to_owned()))
        {
            continue;
        }
        missing.push((*fact, cut, event, at));
    }
    // Link repeated observations of an earlier account's cut to its first row.
    for (fact, cut, event, at) in missing.into_iter().rev() {
        let reason = event.str_at("reason").unwrap_or("");
        if reason == "origin_changed" && cuts.contains(cut) {
            continue;
        }
        cuts.insert(cut.to_owned());
        let note = match reason {
            "origin_changed" => "原任务属于上次切换，未重复接续",
            "work_conflict" | "ambiguous_predecessor" => "同一线程已有接续记录，未发送",
            "writer_conflict" | "writer_changed" => "写入进程冲突，未接续",
            "owner_unverified" | "writer_missing" | "writer_unavailable" => {
                "任务归属未确认，未接续"
            }
            "desktop_not_restarted" => "桌面端未重启，未接续",
            "expired" => "原任务接续已超时",
            "changed_before_stop" | "turn_changed" => "原轮次已变化，未接续",
            _ => "原任务未通过接续检查，未发送",
        };
        rows.push(Json::object([
            ("operation_id", fact.operation_id.as_str().into()),
            ("origin", fact.origin.as_str().into()),
            ("target", fact.target.as_str().into()),
            ("audit_cut", cut.into()),
            ("route", "desktop".into()),
            ("state", "skipped".into()),
            ("updated_at", at.into()),
            ("note", note.into()),
        ]));
    }
}

pub(crate) fn skipped_reason<'a>(
    data: &'a Json,
    operation: &str,
    tracked: &std::collections::HashSet<(&str, &str)>,
) -> Option<(&'a str, Option<u32>, usize)> {
    let switch = message_sha(operation);
    let seen = tracked
        .iter()
        .map(|(thread, turn)| cut_key(thread, turn))
        .collect::<std::collections::HashSet<_>>();
    let mut targets = HashMap::new();
    for item in data.get(KEY)?.as_array()? {
        if item.str_at("switch") != Some(&switch[..12]) || item.str_at("host") != Some("desktop") {
            continue;
        }
        let Some(key) = item.str_at("cut") else {
            continue;
        };
        if seen.contains(key) {
            continue;
        }
        let rank = match item.str_at("target") {
            Some("verified") => 2,
            Some("candidate") => 1,
            _ => continue,
        };
        let phase = match item.str_at("phase") {
            Some("dispatch") => 3,
            Some("bind") => 2,
            Some("capture") => 1,
            _ => continue,
        };
        let reason = item.str_at("reason").unwrap_or("");
        if !(item.str_at("result") == Some("skipped") || phase == 2 && reason == "turn_claimed") {
            targets.remove(key);
            continue;
        }
        let thread = item
            .str_at("thread")
            .and_then(|s| s.get(..8))
            .and_then(|s| u32::from_str_radix(s, 16).ok());
        targets.insert(key, (rank, phase, thread, reason));
    }
    // Do not inflate or mask real failures with a rescan of an older account.
    if targets
        .values()
        .any(|(_, _, _, reason)| *reason != "origin_changed")
    {
        targets.retain(|_, (_, _, _, reason)| *reason != "origin_changed");
    }
    let (_, _, thread, reason) = targets.values().max()?;
    Some((*reason, *thread, targets.len()))
}

fn event(
    row: &Json,
    operation: &str,
    now: i64,
    phase: &'static str,
    old: &'static str,
    (result, reason): Outcome,
) -> Json {
    let host = match row.str_at("route") {
        Some("orca") => "orca",
        Some("cli") => "cli",
        _ if reason == "orca_owner" => "orca",
        _ => "desktop",
    };
    let target = match reason {
        "inactive_work" | "not_limit_failure" | "not_user_thread" | "latest_unavailable"
        | "host_unavailable" => "unrelated",
        "turn_changed" if phase == "capture" => "unrelated",
        "writer_missing"
        | "writer_unavailable"
        | "owner_unverified"
        | "writer_conflict"
        | "writer_invalid"
        | "writer_process_mismatch"
        | "writer_generation_mismatch"
            if phase == "capture" =>
        {
            "candidate"
        }
        _ => "verified",
    };
    Json::object([
        ("host", host.into()),
        ("target", target.into()),
        (
            "cut",
            cut_key(
                row.str_at("thread_id").unwrap_or(""),
                row.str_at("turn_id").unwrap_or(""),
            )
            .into(),
        ),
        ("thread", short(row.str_at("thread_id")).into()),
        ("turn", short(row.str_at("turn_id")).into()),
        ("switch", (&message_sha(operation)[..12]).into()),
        ("phase", phase.into()),
        ("old_state", old.into()),
        ("result", result.into()),
        ("reason", reason.into()),
        ("at", Json::Int(now)),
    ])
}

fn repeated(data: &Json, item: &Json) -> bool {
    matches!(item.str_at("phase"), Some("dispatch" | "review"))
        && data
            .get(KEY)
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .rev()
            .find(|e| {
                ["cut", "switch", "phase"]
                    .iter()
                    .all(|k| e.get(k) == item.get(k))
            })
            .is_some_and(|e| {
                ["result", "reason", "old_state"]
                    .iter()
                    .all(|k| e.get(k) == item.get(k))
            })
}

fn append(data: &mut Json, item: Json) {
    if repeated(data, &item) {
        return;
    }
    if data.get(KEY).and_then(Json::as_array).is_none() {
        data.set(KEY, Json::Array(vec![]));
    }
    let events = data.get_mut(KEY).unwrap().as_array_mut().unwrap();
    events.push(item);
    events.drain(..events.len().saturating_sub(LIMIT));
}

pub(super) fn review(
    ledger: &mut ContinuationStore,
    attempt: &Attempt,
    now: i64,
    reason: &'static str,
) {
    let cut = &attempt.action().cut;
    let row = Json::object([
        ("thread_id", Json::from(&cut.target.provider_thread)),
        ("turn_id", Json::from(&cut.old_turn)),
    ]);
    let operation = attempt
        .action()
        .expected
        .switch_operation
        .as_deref()
        .unwrap_or("");
    let item = event(
        &row,
        operation,
        now,
        "review",
        attempt.state().name(),
        wait(reason),
    );
    if !repeated(&ledger.data, &item) {
        let _ = ledger.transaction(now as f64, |l| {
            append(&mut l.data, item);
            Ok(())
        });
    }
}

pub(crate) fn record(
    data: &mut Json,
    row: &Json,
    operation: &str,
    now: i64,
    phase: &'static str,
    old: &'static str,
    outcome: Outcome,
) {
    append(data, event(row, operation, now, phase, old, outcome));
}

// Remember the last scan independently of the bounded event history. An
// evicted event is not evidence that the corresponding outcome changed.
const SCAN: &str = "local_dispatch_scan";
pub(super) struct Batch {
    previous: HashMap<String, String>,
    pending: VecDeque<Json>,
    scan: Sha256,
}
fn signature(item: &Json) -> (String, String) {
    let field = |k| item.str_at(k).unwrap_or("-");
    (
        format!("{}/{}", field("cut"), field("switch")),
        format!(
            "{}/{}/{}",
            field("old_state"),
            field("result"),
            field("reason")
        ),
    )
}
impl Batch {
    pub(super) fn new(data: &Json) -> Self {
        let previous = data
            .get(KEY)
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter(|e| e.str_at("phase") == Some("dispatch"))
            .map(signature)
            .collect();
        Self {
            previous,
            pending: VecDeque::new(),
            scan: Sha256::new(),
        }
    }
    pub(super) fn push(&mut self, row: &Json, now: i64, outcome: Outcome) {
        let item = event(
            row,
            row.str_at("operation_id").unwrap_or(""),
            now,
            "dispatch",
            state(row),
            outcome,
        );
        let (key, value) = signature(&item);
        // Only short identifiers and fixed codes enter the scan digest. Timestamps
        // would turn every idle retry into a new scan.
        self.scan.update(key.as_bytes());
        self.scan.update([0]);
        self.scan.update(value.as_bytes());
        self.scan.update([0]);
        if self.previous.get(&key) == Some(&value) {
            return;
        }
        if self.pending.len() == LIMIT {
            self.pending.pop_front();
        }
        self.pending.push_back(item);
    }
    pub(super) fn flush(self, ledger: &mut ContinuationStore, now: i64) {
        if self.pending.is_empty() {
            return;
        }
        let digest = nx_vault::sha256::hex(&self.scan.finalize());
        if ledger.data.str_at(SCAN) == Some(&digest) {
            return;
        }
        let _ = ledger.transaction(now as f64, |l| {
            if l.data.str_at(SCAN) != Some(&digest) {
                for item in self.pending {
                    append(&mut l.data, item);
                }
                l.data.set(SCAN, digest.into());
            }
            Ok(())
        });
    }
}
