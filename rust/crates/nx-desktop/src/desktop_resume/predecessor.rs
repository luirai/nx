//! Proof needed to retire only the session hold of an older desktop dispatch.
use super::*;

// Never use an inferred v1 source to credit a successful start. Here the
// independently captured, failed submission is the authority for a NEW cut.
pub(super) fn verify(
    ledger: &ContinuationStore,
    home: &Path,
    row: &Json,
    cut: &Cut,
    source: &str,
    now: i64,
) -> Result<Option<Attempt>, Outcome> {
    let Some(key) = row.get("desktop_predecessor") else {
        return Ok(None);
    };
    let old = ledger
        .visible_attempts()
        .find(|a| Some(a.request().operation.as_str()) == key.as_str())
        .ok_or(skip("predecessor_unavailable"))?;
    let old_cut = &old.action().cut;
    let turn = &cut.old_turn;
    let id = &cut.target.provider_thread;
    if old_cut.target != cut.target
        || old_cut.old_turn == *turn
        || row.str_at("failure_kind") != Some("usage_limit")
        || independently_captured(row, "desktop", old.dispatched_at()).is_none()
        || !matches!(old.admission(),Some(Admission::Accepted{operation,..}) if operation==turn)
        || !(old.successor() == Some(turn)
            || (old.successor().is_none()
                && matches!(
                    old.state(),
                    State::AwaitingStart | State::Reconciling | State::Superseded
                )
                && matches!(
                    old.presentation_state(),
                    State::Reconciling | State::AwaitingStart
                )))
    {
        return Err(skip("predecessor_mismatch"));
    }
    let facts = SwitchFact::from_switches(&ledger.data);
    let [.., prior, current] = facts.as_slice() else {
        return Err(skip("generation_missing"));
    };
    if old.action().expected.switch_operation.as_deref() != Some(&prior.operation_id)
        || prior.operation_id == current.operation_id
        || Some(current.operation_id.as_str()) != row.str_at("operation_id")
        || prior.target_auth_sha != current.origin_auth_sha
        || prior.target != current.origin
        || row.int_at("desktop_origin_fence") != Some(prior.commit_fence)
        || old.account_route() != prior.expected_account_key
        || !matches_switch(row, current)
    {
        return Err(skip("generation_changed"));
    }
    let mut cursor =
        DesktopCursor::parse(&old.action().expected.cursor).ok_or(skip("cursor_invalid"))?;
    if exec::single_successor(home, old_cut, cursor.ordinal)
        != Some(exec::Successor::Only(turn.clone()))
    {
        return Err(skip("successor_conflict"));
    }
    let start =
        exec::history_start(home, id, turn, old.dispatched_at()).ok_or(wait("history_missing"))?;
    if start.finished != Some(true) || Some(start.started_at) != row.int_at("started_at") {
        return Err(skip("failure_changed"));
    }
    if exec::competing_submission(home, old_cut, turn, old.dispatched_at(), now) != Some(false) {
        return Err(skip("submission_conflict"));
    }
    let fallback = message_sha(source);
    cursor.source_sha.get_or_insert(&fallback);
    let mut reason = wait("input_unverified");
    match cursor.inspect(Path::new(&cut.target.epoch), turn, &mut reason) {
        Some(true) => Ok(Some(old.clone())),
        Some(false) => Err(skip("competing_input")),
        None => Err(reason),
    }
}
