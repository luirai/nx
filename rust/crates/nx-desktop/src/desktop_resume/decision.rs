//! Local decisions live with the switch transaction. Never serialize a raw row.
use super::*;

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

pub(super) fn dispatch(ledger: &mut ContinuationStore, row: &Json, now: i64, outcome: Outcome) {
    let item = event(
        row,
        row.str_at("operation_id").unwrap_or(""),
        now,
        "dispatch",
        state(row),
        outcome,
    );
    if !repeated(&ledger.data, &item) {
        let _ = ledger.transaction(now as f64, |l| {
            append(&mut l.data, item);
            Ok(())
        });
    }
}
