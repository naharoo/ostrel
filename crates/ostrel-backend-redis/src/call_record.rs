use std::collections::BTreeMap;

use ostrel_backend::types::{AttemptRecord, BranchRecord, CallRecord, CallState, SessionId};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use redis::Value;

use crate::reply::Fields;
use crate::scripts::ScriptName;

/// The name scripts store a call or branch state under.
pub(crate) fn call_state(name: &str) -> Option<CallState> {
    match name {
        "ADMITTED" => Some(CallState::Admitted),
        "WAITING" => Some(CallState::Waiting),
        "QUEUED" => Some(CallState::Queued),
        "RUNNING" => Some(CallState::Running),
        "BACKOFF" => Some(CallState::Backoff),
        "COMPLETED" => Some(CallState::Completed),
        _ => None,
    }
}

/// Reads the `call` script's reply: `absent`, or `call, record, admitted_at, deadline, state, [outcome],
/// [branch…]`.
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
            let outcome = outcome(reply.nested()?, &init.call_id)?;
            let branches = reply
                .nested()?
                .rows()?
                .into_iter()
                .map(|row| branch(row, &init.call_id))
                .collect::<Result<_>>()?;
            reply.finish()?;
            Ok(Some(CallRecord {
                init,
                dedup: None,
                admitted_at,
                deadline,
                wait_until: None,
                state,
                cancel: None,
                collect: None,
                branches,
                decided_outcome: None,
                progress: None,
                outcome,
                expires_at: None,
            }))
        }
        _ => Err(reply.unknown_tag(&tag)),
    }
}

fn state(fields: &mut Fields) -> Result<CallState> {
    let name = fields.text()?;
    call_state(&name).ok_or_else(|| fields.unexpected("a call state", &text_value(&name)))
}

/// Reads `branch, state, current_attempt, retries, redeliveries, [outcome], [attempt…]`.
fn branch(mut row: Fields, call_id: &str) -> Result<BranchRecord> {
    let branch = row.parse()?;
    let state = state(&mut row)?;
    let current_attempt = row.attempt_number()?;
    let retries = row.number()?;
    let redeliveries = row.number()?;
    let outcome = outcome(row.nested()?, call_id)?;
    let attempts = row
        .nested()?
        .rows()?
        .into_iter()
        .map(attempt)
        .collect::<Result<_>>()?;
    row.finish()?;
    Ok(BranchRecord {
        branch,
        state,
        current_attempt,
        retries,
        redeliveries,
        pending_outcome: None,
        outcome,
        attempts,
    })
}

/// Reads nothing, for no outcome, or `code, executed, attempts`; the outcome names its call.
fn outcome(mut fields: Fields, call_id: &str) -> Result<Option<Outcome>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let code = fields.text()?;
    let code = OutcomeCode::from_str_name(&code)
        .ok_or_else(|| fields.unexpected("an outcome code", &text_value(&code)))?;
    let executed = fields.text()?;
    let executed = Executed::from_str_name(&executed)
        .ok_or_else(|| fields.unexpected("an execution", &text_value(&executed)))?;
    let attempts = fields.number()?;
    fields.finish()?;
    Ok(Some(Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_owned(),
        ..Outcome::default()
    }))
}

/// Reads `attempt, group, reg_id, session, node, [label, value, …], claimed_at, lease_expires_at`.
fn attempt(mut row: Fields) -> Result<AttemptRecord> {
    let attempt = row.attempt_number()?;
    let group = row.parse()?;
    let reg_id = row.parse()?;
    let session = row.text()?;
    let session_id = SessionId::try_from(session.as_str())
        .map_err(|_empty| row.unexpected("a session id", &text_value(&session)))?;
    let node_id = row.parse()?;
    let mut label_fields = row.nested()?;
    let mut labels = BTreeMap::new();
    while !label_fields.is_empty() {
        labels.insert(label_fields.text()?, label_fields.text()?);
    }
    let claimed_at = row.ts()?;
    let lease_expires_at = row.ts()?;
    row.finish()?;
    Ok(AttemptRecord {
        attempt,
        group,
        reg_id,
        session_id,
        node_id,
        labels,
        claimed_at,
        lease_expires_at,
        stopping: None,
        outcome: None,
        ended_at: None,
    })
}

fn text_value(text: &str) -> Value {
    Value::BulkString(text.as_bytes().to_vec())
}

#[cfg(test)]
#[path = "call_record_test.rs"]
mod call_record_test;
