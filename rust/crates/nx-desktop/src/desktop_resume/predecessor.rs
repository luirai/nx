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
    let operation = match old.admission() {
        Some(Admission::Accepted { operation, .. }) => Some(operation.as_str()),
        Some(Admission::Unknown { .. }) | None => None,
        _ => return Err(skip("predecessor_mismatch")),
    };
    let later = operation != Some(turn.as_str());
    let eligible = if later {
        // The second arm is the post-reservation recheck of this same cut.
        old.successor().is_none()
            && (old.state() == State::Reconciling
                || (old.state() == State::Superseded && ledger.consumed(row)))
    } else {
        old.successor() == Some(turn)
            || (old.successor().is_none()
                && matches!(
                    old.state(),
                    State::AwaitingStart | State::Reconciling | State::Superseded
                )
                && matches!(
                    old.presentation_state(),
                    State::Reconciling | State::AwaitingStart
                ))
    };
    if !eligible
        || old_cut.target != cut.target
        || old_cut.old_turn == *turn
        || row.str_at("failure_kind") != Some("usage_limit")
        || independently_captured(row, "desktop", old.dispatched_at()).is_none()
    {
        return Err(skip("predecessor_mismatch"));
    }
    let facts = SwitchFact::from_switches(&ledger.data);
    let [.., prior, current] = facts.as_slice() else {
        return Err(skip("generation_missing"));
    };
    // Only an exact successor must belong to the immediately preceding switch.
    let origin = if later {
        facts[..facts.len() - 1]
            .iter()
            .find(|f| old.action().expected.switch_operation.as_deref() == Some(&f.operation_id))
            .ok_or(skip("generation_missing"))?
    } else {
        prior
    };
    if old.action().expected.switch_operation.as_deref() != Some(&origin.operation_id)
        || prior.operation_id == current.operation_id
        || Some(current.operation_id.as_str()) != row.str_at("operation_id")
        || prior.target_auth_sha != current.origin_auth_sha
        || prior.target != current.origin
        || row.int_at("desktop_origin_fence") != Some(prior.commit_fence)
        || old.account_route() != origin.expected_account_key
        || !matches_switch(row, current)
    {
        return Err(skip("generation_changed"));
    }
    let mut cursor =
        DesktopCursor::parse(&old.action().expected.cursor).ok_or(skip("cursor_invalid"))?;
    if !later
        && exec::single_successor(home, old_cut, cursor.ordinal)
            != Some(exec::Successor::Only(turn.clone()))
    {
        return Err(skip("successor_conflict"));
    }
    let start =
        exec::history_start(home, id, turn, old.dispatched_at()).ok_or(wait("history_missing"))?;
    if start.finished != Some(true) || Some(start.started_at) != row.int_at("started_at") {
        return Err(skip("failure_changed"));
    }
    if later {
        // Prove chronology only. A separate user submission cannot credit an earlier start.
        if start.started_at <= old.dispatched_at()
            || exec::turn_ordinal(home, id, &old_cut.old_turn) != Some(cursor.ordinal)
        {
            return Err(skip("predecessor_mismatch"));
        }
        // With a lost receipt require an intervening, finished submission.
        // Never assume that the new turn itself was an unacknowledged send.
        let rows = Winsqlite3::system()
            .query(
                &database(home, "thread_history_").ok_or(wait("history_missing"))?,
                "SELECT COUNT(*) AS total, COUNT(DISTINCT rollout_ordinal) AS ordinals,
                    SUM(turn_id=?4) AS admitted,
                    MIN(CASE WHEN turn_id IS NOT NULL AND COALESCE(root_turn_id,turn_id)=turn_id
                        AND status IN ('completed','failed','interrupted')
                        AND started_at>=?5 AND completed_at>=started_at AND completed_at<?6
                        THEN 1 ELSE 0 END) AS finished
                 FROM thread_turns WHERE thread_id=?1 AND rollout_ordinal>?2 AND rollout_ordinal<?3",
                &[
                    text(id),
                    SqlValue::Integer(cursor.ordinal),
                    SqlValue::Integer(start.ordinal),
                    text(operation.unwrap_or_default()),
                    SqlValue::Integer(old.dispatched_at()),
                    SqlValue::Integer(start.started_at),
                ],
            )
            .map_err(|_| wait("history_missing"))?;
        let [history] = rows.as_slice() else {
            return Err(wait("history_missing"));
        };
        if history.int("finished") != Some(1)
            || history.int("total") != history.int("ordinals")
            || (operation.is_some() && history.int("admitted") != Some(1))
        {
            return Err(skip("predecessor_unfinished"));
        }
        return Ok(Some(old.clone()));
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
