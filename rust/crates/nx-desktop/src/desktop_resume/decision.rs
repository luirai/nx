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

pub(crate) fn skipped_reason<'a>(
    data: &'a Json,
    operation: &str,
) -> Option<(&'a str, Option<u32>)> {
    let key = message_sha(operation);
    data.get(KEY)?.as_array()?.iter().rev().find_map(|item| {
        let reason = item.str_at("reason")?;
        (item.str_at("switch") == Some(&key[..12])
            && (item.str_at("result") == Some("skipped")
                || item.str_at("phase") == Some("bind") && reason == "turn_claimed")
            && !matches!(
                reason,
                "inactive_work" | "not_limit_failure" | "not_user_thread"
            ))
        .then(|| {
            let thread = item
                .str_at("thread")
                .and_then(|s| s.get(..8))
                .and_then(|s| u32::from_str_radix(s, 16).ok());
            (reason, thread)
        })
    })
}

fn event(
    row: &Json,
    operation: &str,
    now: i64,
    phase: &'static str,
    old: &'static str,
    (result, reason): Outcome,
) -> Json {
    Json::object([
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
    item.str_at("phase") == Some("dispatch")
        && data
            .get(KEY)
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .rev()
            .find(|e| {
                ["thread", "turn", "switch", "phase"]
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
        format!("{}/{}/{}", field("thread"), field("turn"), field("switch")),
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
