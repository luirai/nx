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
        rows.push(Json::object([
            ("operation_id", fact.operation_id.as_str().into()),
            ("origin", fact.origin.as_str().into()),
            ("target", fact.target.as_str().into()),
            ("audit_cut", cut.into()),
            ("route", "desktop".into()),
            ("state", "skipped".into()),
            ("updated_at", at.into()),
            ("reason", reason.into()),
        ]));
    }
}

pub(crate) fn skipped_reasons<'a>(
    data: &'a Json,
    operation: &str,
    tracked: &std::collections::HashSet<(&str, &str)>,
) -> Vec<&'a str> {
    let switch = message_sha(operation);
    let seen = tracked
        .iter()
        .map(|(thread, turn)| cut_key(thread, turn))
        .collect::<std::collections::HashSet<_>>();
    let mut targets = HashMap::new();
    for item in data.get(KEY).and_then(Json::as_array).unwrap_or_default() {
        if item.str_at("switch") != Some(&switch[..12]) || item.str_at("host") != Some("desktop") {
            continue;
        }
        let Some(key) = item.str_at("cut") else {
            continue;
        };
        if seen.contains(key) {
            continue;
        }
        if !matches!(item.str_at("target"), Some("candidate" | "verified"))
            || !matches!(item.str_at("phase"), Some("capture" | "bind" | "dispatch"))
        {
            continue;
        }
        let reason = item.str_at("reason").unwrap_or("");
        if !(item.str_at("result") == Some("skipped")
            || item.str_at("phase") == Some("bind") && reason == "turn_claimed")
        {
            targets.remove(key);
            continue;
        }
        targets.insert(key, reason);
    }
    targets
        .into_values()
        .filter(|r| *r != "origin_changed")
        .collect()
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
