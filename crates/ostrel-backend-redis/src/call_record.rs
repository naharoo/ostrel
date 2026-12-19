use std::collections::BTreeMap;

use std::num::NonZeroU32;

use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CallRecord, CallState, CancelMark, CollectRule, DecidedOutcome,
    DedupRef, DispatchedAttempt, ScheduledRetry, SessionId, StoppingMark, UnclaimedEnd,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Progress};
use redis::Value;

use crate::outcomes::{call_outcome, read_outcome};
use crate::reply::Fields;
use crate::scripts::ScriptName;

/// Every call state.
pub(crate) const CALL_STATES: [CallState; 6] = [
    CallState::Admitted,
    CallState::Waiting,
    CallState::Queued,
    CallState::Running,
    CallState::Backoff,
    CallState::Completed,
];

/// The name scripts store a call or branch state under.
pub(crate) fn state_name(state: CallState) -> &'static str {
    match state {
        CallState::Admitted => "ADMITTED",
        CallState::Waiting => "WAITING",
        CallState::Queued => "QUEUED",
        CallState::Running => "RUNNING",
        CallState::Backoff => "BACKOFF",
        CallState::Completed => "COMPLETED",
    }
}

/// The call state stored under `name`.
pub(crate) fn call_state(name: &str) -> Option<CallState> {
    CALL_STATES
        .into_iter()
        .find(|state| state_name(*state) == name)
}

/// Reads the `call` script's reply: `absent`, or `call, record, admitted_at, deadline, state, [outcome],
/// [branch…], [cancel], [progress], [expires_at], [wait_until]`, where an empty array is an absent value.
pub(crate) fn stored_call(reply: Value) -> Result<Option<CallRecord>, BackendError> {
    let mut reply = Fields::new(ScriptName::Call, reply)?;
    let tag = reply.text()?;
    match tag.as_str() {
        "absent" => {
            reply.finish()?;
            Ok(None)
        }
        "call" => {
            let init = reply.call_record_init()?;
            let admitted_at = reply.ts()?;
            let deadline = reply.ts()?;
            let state = state(&mut reply)?;
            let outcome = call_outcome(reply.nested()?, &init.call_id)?;
            let branches = reply
                .nested()?
                .rows()?
                .into_iter()
                .map(|row| branch(row, &init.call_id))
                .collect::<Result<_>>()?;
            let cancel = cancel_mark(reply.nested()?)?;
            let progress = progress(reply.nested()?)?;
            let dedup = dedup_ref(reply.nested()?)?;
            let expires_at = optional_ts(reply.nested()?)?;
            let wait_until = optional_ts(reply.nested()?)?;
            let collect = collect_rule(reply.nested()?)?;
            let decided_outcome = decided_outcome(reply.nested()?, &init.call_id)?;
            let span_id = reply.span_id()?;
            let forwarded_token = reply.forwarded_token()?;
            reply.finish()?;
            Ok(Some(CallRecord {
                init,
                forwarded_token,
                dedup,
                admitted_at,
                deadline,
                wait_until,
                state,
                cancel,
                collect,
                branches,
                decided_outcome,
                progress,
                outcome,
                expires_at,
                span_id,
            }))
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

/// Reads nothing, for a call with no Collect Policy, or its kind and quorum.
fn collect_rule(mut fields: Fields) -> Result<Option<CollectRule>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let kind = fields.text()?;
    let quorum: u32 = fields.number()?;
    fields.finish()?;
    match kind.as_str() {
        "ALL" => Ok(Some(CollectRule::All)),
        "FIRST_OK" => Ok(Some(CollectRule::FirstOk)),
        "QUORUM" => NonZeroU32::new(quorum)
            .map(|quorum| Some(CollectRule::Quorum(quorum)))
            .ok_or_else(|| BackendError::Internal {
                source: format!("a stored quorum of {quorum} votes").into(),
            }),
        _ => Err(BackendError::Internal {
            source: format!("a stored Collect Policy named {kind}").into(),
        }),
    }
}

/// Reads nothing, for a call whose outcome is not decided, or the decided outcome and the result of each branch.
pub(crate) fn decided_outcome(mut fields: Fields, call_id: &str) -> Result<Option<DecidedOutcome>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let outcome =
        call_outcome(fields.nested()?, call_id)?.ok_or_else(|| BackendError::Internal {
            source: "a decided outcome without an outcome".into(),
        })?;
    let branches = branch_results(fields.nested()?, call_id)?;
    fields.finish()?;
    Ok(Some(DecidedOutcome { outcome, branches }))
}

/// Reads the results of the branches: each `group, [outcome], payload`.
pub(crate) fn branch_results(fields: Fields, call_id: &str) -> Result<Vec<BranchResult>> {
    fields
        .rows()?
        .into_iter()
        .map(|mut row| {
            let group = row.text()?;
            let outcome = call_outcome(row.nested()?, call_id)?;
            let payload = row.bytes()?.to_vec();
            row.finish()?;
            Ok(BranchResult {
                group,
                outcome,
                payload,
            })
        })
        .collect()
}

/// Reads `[scope_hash, key_hash]`, the hashes of the Dedup Record a call claimed, in hex.
fn dedup_ref(mut fields: Fields) -> Result<Option<DedupRef>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let scope_hash = crate::dedup::hash(&mut fields)?;
    let key_hash = crate::dedup::hash(&mut fields)?;
    fields.finish()?;
    Ok(Some(DedupRef {
        scope_hash,
        key_hash,
    }))
}

pub(crate) fn state(fields: &mut Fields) -> Result<CallState> {
    let name = fields.text()?;
    call_state(&name).ok_or_else(|| fields.unexpected_word("a call state", &name))
}

/// Reads `branch, state, current_attempt, retries, redeliveries, [outcome], [attempt…], [pending outcome],
/// [queued group], [dispatched attempt…]`.
fn branch(mut row: Fields, call_id: &str) -> Result<BranchRecord> {
    let branch = row.parse()?;
    let state = state(&mut row)?;
    let current_attempt = row.attempt_number()?;
    let retries = row.number()?;
    let redeliveries = row.number()?;
    let outcome = call_outcome(row.nested()?, call_id)?;
    let attempts = row
        .nested()?
        .rows()?
        .into_iter()
        .map(attempt)
        .collect::<Result<_>>()?;
    let pending_outcome = call_outcome(row.nested()?, call_id)?;
    let mut group_field = row.nested()?;
    let queued_group = if group_field.is_empty() {
        None
    } else {
        let group = group_field.parse()?;
        group_field.finish()?;
        Some(group)
    };
    let passed_over = row
        .nested()?
        .rows()?
        .into_iter()
        .map(|mut group| {
            let name = group.parse()?;
            group.finish()?;
            Ok(name)
        })
        .collect::<Result<_>>()?;
    let dispatched = row
        .nested()?
        .rows()?
        .into_iter()
        .map(dispatched_attempt)
        .collect::<Result<_>>()?;
    let scheduled_retries = row
        .nested()?
        .rows()?
        .into_iter()
        .map(scheduled_retry)
        .collect::<Result<_>>()?;
    row.finish()?;
    Ok(BranchRecord {
        scheduled_retries,
        dispatched,
        branch,
        state,
        current_attempt,
        retries,
        redeliveries,
        pending_outcome,
        outcome,
        attempts,
        queued_group,
        passed_over,
    })
}

/// Reads `attempt, scheduled_at, due_at` of a retry a transition scheduled.
fn scheduled_retry(mut row: Fields) -> Result<ScheduledRetry> {
    let retry = ScheduledRetry {
        attempt: row.attempt_number()?,
        scheduled_at: row.ts()?,
        due_at: row.ts()?,
    };
    row.finish()?;
    Ok(retry)
}

/// Reads `attempt, span id, queued at` and nothing or `ended at, outcome` of an attempt a dispatch or a
/// redelivery created.
fn dispatched_attempt(mut row: Fields) -> Result<DispatchedAttempt> {
    let attempt = row.attempt_number()?;
    let text = row.text()?;
    let span_id = text
        .parse()
        .map_err(|_malformed| row.unexpected_word("a span id", &text))?;
    let queued_at = row.ts()?;
    let unclaimed_end = unclaimed_end(row.nested()?)?;
    row.finish()?;
    Ok(DispatchedAttempt {
        attempt,
        span_id,
        queued_at,
        unclaimed_end,
    })
}

/// Reads nothing or `ended at, outcome`.
fn unclaimed_end(mut fields: Fields) -> Result<Option<UnclaimedEnd>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let at = fields.ts()?;
    let outcome = read_outcome(fields.nested()?)?
        .ok_or_else(|| fields.unexpected_word("an outcome", "nothing"))?;
    let named = fields.text()?;
    let group = if named.is_empty() {
        None
    } else {
        Some(
            named
                .parse()
                .map_err(|_malformed| fields.unexpected_word("a group name", &named))?,
        )
    };
    fields.finish()?;
    Ok(Some(UnclaimedEnd { at, outcome, group }))
}

/// Reads `1` or `0`, naming `what` when it is another number.
pub(crate) fn flag(row: &mut Fields, what: &'static str) -> Result<bool> {
    match row.int()? {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(row.unexpected(what, &Value::Int(other))),
    }
}

/// Reads `attempt, group, reg_id, session, node, [label, value, …], claimed_at, lease_expires_at, [stopping],
/// [outcome], [ended_at], client, span id, redelivered`.
fn attempt(mut row: Fields) -> Result<AttemptRecord> {
    let attempt = row.attempt_number()?;
    let group = row.parse()?;
    let reg_id = row.parse()?;
    let session = row.text()?;
    let session_id = SessionId::try_from(session.as_str())
        .map_err(|_empty| row.unexpected_word("a session id", &session))?;
    let node_id = row.parse()?;
    let mut label_fields = row.nested()?;
    let mut labels = BTreeMap::new();
    while !label_fields.is_empty() {
        labels.insert(label_fields.text()?, label_fields.text()?);
    }
    let claimed_at = row.ts()?;
    let lease_expires_at = row.ts()?;
    let stopping = stopping_mark(row.nested()?)?;
    let outcome = read_outcome(row.nested()?)?;
    let ended_at = optional_ts(row.nested()?)?;
    let client_id = row.text()?;
    let span_id = row.span_id()?;
    let redelivered = flag(&mut row, "whether the attempt led to a redelivery")?;
    row.finish()?;
    Ok(AttemptRecord {
        redelivered,
        attempt,
        group,
        reg_id,
        client_id,
        session_id,
        node_id,
        labels,
        claimed_at,
        lease_expires_at,
        stopping,
        outcome,
        ended_at,
        span_id,
    })
}

/// Reads nothing, for no cancel, or `requested_at, reason, by`.
fn cancel_mark(mut fields: Fields) -> Result<Option<CancelMark>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let mark = CancelMark {
        requested_at: fields.ts()?,
        reason: fields.text()?,
        by: fields.text()?,
    };
    fields.finish()?;
    Ok(Some(mark))
}

/// Reads nothing, for no progress report, or the latest report encoded and the Backend time it was recorded at,
/// which a report recorded before reports were stamped lacks.
pub(crate) fn progress(mut fields: Fields) -> Result<Option<Progress>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let encoded = fields.bytes()?;
    let report = <Progress as prost::Message>::decode(encoded.clone()).map_err(|_undecodable| {
        fields.unexpected(
            "an encoded ostrel.gateway.v1.Progress",
            &Value::BulkString(encoded.to_vec()),
        )
    })?;
    let recorded_at = if fields.is_empty() {
        None
    } else {
        Some(fields.ts()?.into())
    };
    fields.finish()?;
    Ok(Some(Progress {
        at: recorded_at,
        ..report
    }))
}

/// Reads nothing, for an attempt that is not stopping, or `reason, since`.
fn stopping_mark(mut fields: Fields) -> Result<Option<StoppingMark>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let mark = StoppingMark {
        reason: fields.text()?,
        since: fields.ts()?,
    };
    fields.finish()?;
    Ok(Some(mark))
}

/// Reads nothing or one time.
fn optional_ts(mut fields: Fields) -> Result<Option<Ts>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let at = fields.ts()?;
    fields.finish()?;
    Ok(Some(at))
}

#[cfg(test)]
#[path = "call_record_test.rs"]
mod call_record_test;
