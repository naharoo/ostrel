use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_backend::Result;
use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CallRecord, CallState, CancelMark, CollectRule, DecidedOutcome,
    DedupRef, DispatchedAttempt, ForwardedToken, ScheduledRetry, SessionId, StoppingMark,
    UnclaimedEnd,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Progress};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use postgres_types::Type;
use prost::Message as _;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, field, parse_stored, unexpected, within};
use crate::outcomes::outcome_named;
use crate::ttl::instant;

/// The group the unassigned queue of an op is stored under.
pub(crate) const UNASSIGNED_QUEUE: &str = "*";

fn attempt_number(value: i32, function: &'static str) -> Result<AttemptNumber> {
    AttemptNumber::try_from(within::<u32>(i64::from(value), function)?)
        .map_err(|_zero| unexpected(function, "an attempt number above zero"))
}

fn dispatched(row: &Row, call_id: &str) -> Result<(Branch, DispatchedAttempt)> {
    let function = "call_record";
    let unclaimed_end = field::<Option<i64>>(row, "r_unc_at")?
        .map(|at| {
            Ok::<_, ostrel_backend::BackendError>(UnclaimedEnd {
                at: instant(at)?,
                outcome: outcome_named(row, "r_unc", call_id, function)?
                    .ok_or_else(|| unexpected(function, "the outcome of an unclaimed attempt"))?,
                group: field::<Option<String>>(row, "r_unc_group")?
                    .map(|group| parse_stored::<GroupName>(&group, function))
                    .transpose()?,
            })
        })
        .transpose()?;
    Ok((
        parse_stored(&column::<String>(row, 8)?, function)?,
        DispatchedAttempt {
            attempt: attempt_number(column(row, 17)?, function)?,
            span_id: parse_stored(&column::<String>(row, 26)?, function)?,
            queued_at: instant(column(row, 24)?)?,
            unclaimed_end,
        },
    ))
}

fn attempt(row: &Row) -> Result<(Branch, AttemptRecord)> {
    let function = "call_record";
    let session: String = column(row, 21)?;
    let label_names: Vec<String> = column(row, 23)?;
    let label_values: Vec<String> = column(row, 28)?;
    let ended: Option<i64> = column(row, 27)?;
    Ok((
        parse_stored(&column::<String>(row, 8)?, function)?,
        AttemptRecord {
            attempt: attempt_number(column(row, 17)?, function)?,
            group: parse_stored::<GroupName>(&column::<String>(row, 18)?, function)?,
            reg_id: parse_stored(&column::<String>(row, 19)?, function)?,
            client_id: column(row, 20)?,
            session_id: SessionId::try_from(session)
                .map_err(|_empty| unexpected(function, "a session id that is not empty"))?,
            node_id: parse_stored(&column::<String>(row, 22)?, function)?,
            labels: label_names
                .into_iter()
                .zip(label_values)
                .collect::<BTreeMap<_, _>>(),
            claimed_at: instant(column(row, 24)?)?,
            lease_expires_at: instant(column(row, 25)?)?,
            stopping: field::<Option<i64>>(row, "r_stop_since")?
                .map(|since| {
                    Ok::<_, ostrel_backend::BackendError>(StoppingMark {
                        reason: field::<Option<String>>(row, "r_stop_reason")?.unwrap_or_default(),
                        since: instant(since)?,
                    })
                })
                .transpose()?,
            outcome: outcome_named(row, "r_aout", "", function)?,
            ended_at: ended.map(instant).transpose()?,
            span_id: parse_stored(&column::<String>(row, 26)?, function)?,
            redelivered: field(row, "r_redelivered")?,
        },
    ))
}

pub(crate) const CALL_STATES: [CallState; 6] = [
    CallState::Admitted,
    CallState::Waiting,
    CallState::Queued,
    CallState::Running,
    CallState::Backoff,
    CallState::Completed,
];

/// The stored name of a call state.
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

pub(crate) fn call_state(name: &str, function: &'static str) -> Result<CallState> {
    CALL_STATES
        .into_iter()
        .find(|state| state_name(*state) == name)
        .ok_or_else(|| unexpected(function, "a call state"))
}

/// The text a Collect Policy is stored as: `ALL`, `FIRST_OK` or `QUORUM:<votes>`.
pub(crate) fn collect_text(rule: CollectRule) -> String {
    match rule {
        CollectRule::All => "ALL".to_owned(),
        CollectRule::FirstOk => "FIRST_OK".to_owned(),
        CollectRule::Quorum(quorum) => format!("QUORUM:{}", quorum.get()),
    }
}

/// The Collect Policy a stored text names.
pub(crate) fn collect_rule(stored: &str) -> Result<CollectRule> {
    let refused = || unexpected("call_record", "a Collect Policy");
    match stored {
        "ALL" => Ok(CollectRule::All),
        "FIRST_OK" => Ok(CollectRule::FirstOk),
        _ => {
            let votes = stored.strip_prefix("QUORUM:").ok_or_else(refused)?;
            let votes: u32 = votes.parse().map_err(|_unreadable| refused())?;
            NonZeroU32::new(votes)
                .map(CollectRule::Quorum)
                .ok_or_else(refused)
        }
    }
}

/// The scope and key hashes a Dedup Record's name ends with: `<op>:<scope hex>:<key hex>`.
fn dedup_ref(name: &str) -> Result<DedupRef> {
    let mut parts = name.rsplitn(3, ':');
    let (Some(key), Some(scope)) = (parts.next(), parts.next()) else {
        return Err(unexpected("call_record", "a dedup record name"));
    };
    Ok(DedupRef {
        scope_hash: parse_hash(scope)?,
        key_hash: parse_hash(key)?,
    })
}

pub(crate) fn parse_hash(text: &str) -> Result<[u8; 32]> {
    let invalid = || unexpected("call_record", "a hash of 64 hex digits");
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let mut hash = [0_u8; 32];
    let (pairs, _whole) = text.as_bytes().as_chunks::<2>();
    for (slot, pair) in hash.iter_mut().zip(pairs) {
        let digits = std::str::from_utf8(pair).map_err(|_utf8| invalid())?;
        *slot = u8::from_str_radix(digits, 16).map_err(|_digit| invalid())?;
    }
    Ok(hash)
}

fn branch(row: &Row, call_id: &str) -> Result<BranchRecord> {
    let function = "call_record";
    let current_attempt: i32 = column(row, 10)?;
    Ok(BranchRecord {
        branch: parse_stored(&column::<String>(row, 8)?, function)?,
        state: call_state(&column::<String>(row, 9)?, function)?,
        current_attempt: AttemptNumber::try_from(within::<u32>(
            i64::from(current_attempt),
            function,
        )?)
        .map_err(|_zero| unexpected(function, "an attempt number above zero"))?,
        retries: within(i64::from(column::<i32>(row, 11)?), function)?,
        redeliveries: within(i64::from(column::<i32>(row, 12)?), function)?,
        pending_outcome: outcome_named(row, "r_pend", call_id, function)?,
        outcome: outcome_named(row, "r_bout", call_id, function)?,
        attempts: Vec::new(),
        queued_group: column::<Option<String>>(row, 15)?
            .filter(|group| group != UNASSIGNED_QUEUE)
            .map(|group| parse_stored::<GroupName>(&group, function))
            .transpose()?,
        passed_over: column::<Vec<String>>(row, 16)?
            .iter()
            .map(|group| parse_stored::<GroupName>(group, function))
            .collect::<Result<_>>()?,
        dispatched: Vec::new(),
        scheduled_retries: scheduled_retries(row, function)?,
    })
}

fn scheduled_retries(row: &Row, function: &'static str) -> Result<Vec<ScheduledRetry>> {
    let attempts: Vec<i32> = field(row, "r_retry_attempts")?;
    let scheduled: Vec<i64> = field(row, "r_retry_scheduled")?;
    let due: Vec<i64> = field(row, "r_retry_due")?;
    attempts
        .into_iter()
        .zip(scheduled)
        .zip(due)
        .map(|((attempt, scheduled_at), due_at)| {
            Ok(ScheduledRetry {
                attempt: attempt_number(attempt, function)?,
                scheduled_at: instant(scheduled_at)?,
                due_at: instant(due_at)?,
            })
        })
        .collect()
}

fn progress(first: &Row) -> Result<Option<Progress>> {
    let Some(at) = field::<Option<i64>>(first, "r_progress_at")? else {
        return Ok(None);
    };
    let percent: Option<i32> = field(first, "r_progress_percent")?;
    Ok(Some(Progress {
        percent: percent
            .map(|percent| within::<u32>(i64::from(percent), "call_record"))
            .transpose()?,
        message: field::<Option<String>>(first, "r_progress_message")?.unwrap_or_default(),
        at: Some(instant(at)?.into()),
    }))
}

fn cancel_mark(first: &Row) -> Result<Option<CancelMark>> {
    field::<Option<i64>>(first, "r_cancel_at")?
        .map(|at| {
            Ok(CancelMark {
                requested_at: instant(at)?,
                reason: field::<Option<String>>(first, "r_cancel_reason")?.unwrap_or_default(),
                by: field::<Option<String>>(first, "r_cancel_by")?.unwrap_or_default(),
            })
        })
        .transpose()
}

fn decided_outcome(rows: &[Row], first: &Row, call_id: &str) -> Result<Option<DecidedOutcome>> {
    let function = "call_record";
    let Some(outcome) = outcome_named(first, "r_dec", call_id, function)? else {
        return Ok(None);
    };
    let branches = rows
        .iter()
        .filter(|row| matches!(column::<String>(row, 14).as_deref(), Ok("branch")))
        .filter(|row| matches!(column::<String>(row, 8).as_deref(), Ok(name) if !name.is_empty()))
        .map(|row| {
            Ok(BranchResult {
                group: column(row, 8)?,
                outcome: outcome_named(row, "r_bdec", call_id, function)?,
                payload: field::<Option<Vec<u8>>>(row, "r_bdec_payload")?.unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(DecidedOutcome { outcome, branches }))
}

impl PostgresBackend {
    pub(crate) async fn stored_call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        let function = "call_record";
        let rows = self
            .read(function, &[(&id.to_string(), Type::TEXT)])
            .await?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let mut branches = Vec::new();
        for row in &rows {
            if column::<String>(row, 14)? == "branch" {
                branches.push(branch(row, &id.to_string())?);
            }
        }
        for row in &rows {
            let (owner, kind) = match column::<String>(row, 14)?.as_str() {
                "dispatched" => (dispatched(row, &id.to_string())?.0, Some(true)),
                "attempt" => (attempt(row)?.0, Some(false)),
                _ => (Branch::Unicast, None),
            };
            let Some(target) = branches.iter_mut().find(|branch| branch.branch == owner) else {
                if kind.is_some() {
                    return Err(unexpected(function, "an attempt of a branch the call has"));
                }
                continue;
            };
            match kind {
                Some(true) => target.dispatched.push(dispatched(row, &id.to_string())?.1),
                Some(false) => target.attempts.push(attempt(row)?.1),
                None => {}
            }
        }
        let init: Vec<u8> = column(first, 0)?;
        let init = CallRecordInit::decode(init.as_slice())
            .map_err(|_undecodable| unexpected(function, "an encoded call record"))?;
        let dedup: Option<String> = column(first, 4)?;
        let expires_at: Option<i64> = column(first, 5)?;
        let token: Option<Vec<u8>> = column(first, 7)?;
        Ok(Some(CallRecord {
            init,
            forwarded_token: token.map(|token| ForwardedToken::new(token.into())),
            dedup: dedup.as_deref().map(dedup_ref).transpose()?,
            admitted_at: instant(column(first, 1)?)?,
            deadline: instant(column(first, 2)?)?,
            wait_until: column::<Option<i64>>(first, 13)?.map(instant).transpose()?,
            state: call_state(&column::<String>(first, 3)?, function)?,
            cancel: cancel_mark(first)?,
            collect: column::<Option<String>>(first, 29)?
                .as_deref()
                .map(collect_rule)
                .transpose()?,
            branches,
            decided_outcome: decided_outcome(&rows, first, &id.to_string())?,
            progress: progress(first)?,
            outcome: outcome_named(first, "r_out", &id.to_string(), function)?,
            expires_at: expires_at.map(instant).transpose()?,
            span_id: parse_stored(&column::<String>(first, 6)?, function)?,
        }))
    }
}

#[cfg(test)]
#[path = "call_record_test.rs"]
mod call_record_test;
