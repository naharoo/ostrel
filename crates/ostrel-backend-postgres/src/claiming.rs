use std::time::Duration;

use ostrel_backend::types::{
    ClaimContinuation, ClaimId, ClaimRequest, Claimed, ForwardedToken, Invocation, RevisionNumber,
    expires_at,
};
use ostrel_backend::{BackendError, CLAIM_PASS_BOUND, CLAIM_REPLAY_WINDOW, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::Ts;
use postgres_types::Type;
use prost::Message as _;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::functions::{column, parse_stored, unexpected, within};
use crate::time::ts_from_micros;
use crate::ttl::{beyond_range, ttl_micros};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaimError {
    #[error("a claim needs a max of at least one invocation")]
    NoInvocations,
    #[error("claim {claim_id} was made as another claim")]
    Reused { claim_id: ClaimId },
    #[error("{text:?} is not a continuation handed out by a claim of registration {reg_id}")]
    NotThisRegistrations { text: String, reg_id: RegId },
}

impl From<ClaimError> for BackendError {
    fn from(error: ClaimError) -> Self {
        match error {
            ClaimError::NoInvocations | ClaimError::NotThisRegistrations { .. } => Self::Invalid {
                detail: error.to_string(),
            },
            ClaimError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
        }
    }
}

/// The lease of a claim ends one ttl after the claim; the attempt's own deadline one attempt timeout after it.
fn claimed_at(lease_expires_at: Ts, lease_ttl: Duration) -> Option<Ts> {
    let ttl_micros = i64::try_from(lease_ttl.as_micros()).ok()?;
    Ts::try_from(lease_expires_at.unix_micros().checked_sub(ttl_micros)?).ok()
}

/// Reads the invocation a function answered at the columns from `first` on: `call_id, branch, attempt, deadline,
/// init, span, token`. The record was checked when the call was admitted, so a record that does not describe a
/// deliverable call means the stored state is not what the adapter wrote.
pub(crate) fn invocation(
    row: &Row,
    first: usize,
    lease_expires_at: Ts,
    lease_ttl: Duration,
    function: &'static str,
) -> Result<Invocation> {
    let attempt: i32 = column(row, first + 2)?;
    let attempt_ref = AttemptRef {
        call_id: parse_stored(&column::<String>(row, first)?, function)?,
        branch: parse_stored(&column::<String>(row, first + 1)?, function)?,
        attempt: AttemptNumber::try_from(within::<u32>(i64::from(attempt), function)?)
            .map_err(|_zero| unexpected(function, "an attempt number above zero"))?,
    };
    let init: Vec<u8> = column(row, first + 4)?;
    let record = CallRecordInit::decode(init.as_slice())
        .map_err(|_undecodable| unexpected(function, "an encoded call record"))?;
    let token: Option<Vec<u8>> = column(row, first + 6)?;
    let op: OpId = parse_stored(&record.op_id, function)?;
    let revision = RevisionNumber::try_from(record.revision)
        .map_err(|_zero| unexpected(function, "a revision number"))?;
    let exchange_pattern = match ExchangePattern::try_from(record.exchange_pattern) {
        Ok(ExchangePattern::Unspecified) | Err(_) => {
            return Err(unexpected(function, "an exchange pattern"));
        }
        Ok(pattern) => pattern,
    };
    let policy = record.policy.as_ref();
    let attempt_deadline = policy
        .and_then(|policy| policy.attempt_timeout_ms)
        .map(Duration::from_millis)
        .and_then(|timeout| expires_at(claimed_at(lease_expires_at, lease_ttl)?, timeout).ok());
    Ok(Invocation {
        attempt_ref,
        op,
        revision,
        exchange_pattern,
        deadline: ts_from_micros(column(row, first + 3)?)?,
        idempotency_key: Some(record.idempotency_key.clone()).filter(|key| !key.is_empty()),
        payload: record.request.clone().into(),
        metadata: record.metadata.clone().into(),
        forward: record.forward.clone().into(),
        forwarded_token: token.map(|token| ForwardedToken::new(token.into())),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at,
        tenant: record.tenant.clone(),
        declared_errors: policy.map_or_else(Vec::new, |policy| policy.errors.clone()),
        progress_interval: policy
            .and_then(|policy| policy.progress_interval_ms)
            .map(Duration::from_millis),
        attempt_deadline,
        attempt_span_id: parse_stored(&column::<String>(row, first + 5)?, function)?,
        encrypt_payloads: policy.is_some_and(|policy| policy.encrypt_payloads),
    })
}

impl PostgresBackend {
    pub(crate) async fn claim_queued(&self, request: &ClaimRequest) -> Result<Claimed> {
        let function = "claim_invocations";
        if request.max == 0 {
            return Err(ClaimError::NoInvocations.into());
        }
        let lease_ttl = ttl_micros(request.lease_ttl, function)?;
        let replay_window = i64::try_from(CLAIM_REPLAY_WINDOW.as_micros())
            .map_err(|_beyond| unexpected(function, "a replay window in range"))?;
        let max = i32::try_from(request.max).unwrap_or(i32::MAX);
        let pass_bound = i32::try_from(CLAIM_PASS_BOUND).unwrap_or(i32::MAX);
        let continuation = request
            .continuation
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        let rows = self
            .mutate(
                function,
                &[
                    (&request.claim_id.to_string(), Type::TEXT),
                    (&request.reg_id.to_string(), Type::TEXT),
                    (&request.session_id.to_string(), Type::TEXT),
                    (&request.node_id.to_string(), Type::TEXT),
                    (&max, Type::INT4),
                    (&lease_ttl, Type::INT8),
                    (&replay_window, Type::INT8),
                    (&pass_bound, Type::INT4),
                    (&continuation, Type::TEXT),
                ],
            )
            .await?;
        let Some(first) = rows.first() else {
            return Err(unexpected(function, "at least one row"));
        };
        match column::<String>(first, 0)?.as_str() {
            "claimed" => {
                let lease_expires_at = ts_from_micros(column(first, 1)?)?;
                let continuation: String = column(first, 2)?;
                let invocations = rows
                    .iter()
                    .filter(|row| matches!(column::<Option<String>>(row, 4), Ok(Some(_))))
                    .map(|row| invocation(row, 4, lease_expires_at, request.lease_ttl, function))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Claimed {
                    invocations,
                    continuation: ClaimContinuation::try_from(continuation).ok(),
                    passed_over: column(first, 3)?,
                })
            }
            "not_served" => Err(ClaimError::NotThisRegistrations {
                text: request
                    .continuation
                    .as_ref()
                    .map_or_else(String::new, ToString::to_string),
                reg_id: request.reg_id,
            }
            .into()),
            "reused" => Err(ClaimError::Reused {
                claim_id: request.claim_id.clone(),
            }
            .into()),
            "beyond_time_range" => Err(beyond_range(column(first, 1)?, request.lease_ttl)?),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "claiming_test.rs"]
mod claiming_test;
