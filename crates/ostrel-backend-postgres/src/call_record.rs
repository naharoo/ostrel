use bytes::Bytes;
use ostrel_backend::Result;
use ostrel_backend::types::{BranchRecord, CallRecord, CallState, DedupRef, ForwardedToken};
use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use postgres_types::Type;
use prost::Message as _;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, parse_stored, unexpected, within};
use crate::ttl::instant;

const CALL_STATES: [CallState; 6] = [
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

fn parse_hash(text: &str) -> Result<[u8; 32]> {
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

fn branch(row: &Row) -> Result<BranchRecord> {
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
        pending_outcome: None,
        outcome: None,
        attempts: Vec::new(),
        queued_group: None,
        passed_over: Vec::new(),
        dispatched: Vec::new(),
        scheduled_retries: Vec::new(),
    })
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
        let init: Vec<u8> = column(first, 0)?;
        let init = CallRecordInit::decode(init.as_slice())
            .map_err(|_undecodable| unexpected(function, "an encoded call record"))?;
        let dedup: Option<String> = column(first, 4)?;
        let expires_at: Option<i64> = column(first, 5)?;
        let token: Option<Vec<u8>> = column(first, 7)?;
        Ok(Some(CallRecord {
            init,
            forwarded_token: token.map(|token| ForwardedToken::new(Bytes::from(token))),
            dedup: dedup.as_deref().map(dedup_ref).transpose()?,
            admitted_at: instant(column(first, 1)?)?,
            deadline: instant(column(first, 2)?)?,
            wait_until: column::<Option<i64>>(first, 13)?.map(instant).transpose()?,
            state: call_state(&column::<String>(first, 3)?, function)?,
            cancel: None,
            collect: None,
            branches: rows.iter().map(branch).collect::<Result<_>>()?,
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: expires_at.map(instant).transpose()?,
            span_id: parse_stored(&column::<String>(first, 6)?, function)?,
        }))
    }
}

#[cfg(test)]
#[path = "call_record_test.rs"]
mod call_record_test;
