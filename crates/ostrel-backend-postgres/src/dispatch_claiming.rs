use ostrel_backend::types::{
    ClaimId, DispatchSpec, DispatchedClaim, LocalClaim, NotClaimed, Transition,
};
use ostrel_backend::{BackendError, CLAIM_PASS_BOUND, CLAIM_REPLAY_WINDOW, Result};
use ostrel_gateway_proto::identifiers::CallId;
use postgres_types::Type;
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::call_record::call_state;
use crate::claiming::invocation;
use crate::dispatching::Dispatching;
use crate::functions::{column, only_row, unexpected};
use crate::time::ts_from_micros;
use crate::ttl::{beyond_range, ttl_micros};
use crate::waiting::{call_move, made};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DispatchClaimError {
    #[error(
        "a dispatch-and-claim of call {call_id} is to the queue of one group of a unicast call: the target is not"
    )]
    NotAUnicastGroup { call_id: CallId },
    #[error("claim {claim_id} was made as another claim")]
    Reused { claim_id: ClaimId },
}

impl From<DispatchClaimError> for BackendError {
    fn from(error: DispatchClaimError) -> Self {
        match error {
            DispatchClaimError::NotAUnicastGroup { .. } => Self::Invalid {
                detail: error.to_string(),
            },
            DispatchClaimError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
        }
    }
}

fn not_claimed(why: &str) -> Result<NotClaimed> {
    match why {
        "call_not_admitted" => Ok(NotClaimed::CallNotAdmitted),
        "registration_not_live" => Ok(NotClaimed::RegistrationNotLive),
        "no_credits" => Ok(NotClaimed::NoCredits),
        "group_at_limit" => Ok(NotClaimed::GroupAtLimit),
        "queue_expired" => Ok(NotClaimed::QueueExpired),
        "kept_from_the_registration" => Ok(NotClaimed::KeptFromTheRegistration),
        "older_invocation_waits" => Ok(NotClaimed::OlderInvocationWaits),
        _ => Err(unexpected("dispatch_and_claim", "a known reason")),
    }
}

/// The columns of an answer that move a call: `kind, made, left, entered, op, pattern, ...`.
fn moved_call(row: &Row) -> Result<ostrel_backend::types::Moved> {
    let function = "dispatch_and_claim";
    let left = call_state(&column::<String>(row, 4)?, function)?;
    let entered = call_state(&column::<String>(row, 5)?, function)?;
    Ok(ostrel_backend::types::Moved {
        made: made(&column::<String>(row, 3)?, function)?,
        call: call_move(row, 6, left, entered, function)?,
        attempts: Vec::new(),
    })
}

impl PostgresBackend {
    pub(crate) async fn dispatch_then_claim(
        &self,
        call_id: &CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
    ) -> Result<DispatchedClaim> {
        let function = "dispatch_and_claim";
        let dispatching = Dispatching::new(*call_id, spec)?;
        if !dispatching.is_to_one_group() {
            return Err(DispatchClaimError::NotAUnicastGroup { call_id: *call_id }.into());
        }
        let lease_ttl = ttl_micros(claim.lease_ttl, function)?;
        let replay_window = i64::try_from(CLAIM_REPLAY_WINDOW.as_micros())
            .map_err(|_beyond| unexpected(function, "a replay window in range"))?;
        let pass_bound = i32::try_from(CLAIM_PASS_BOUND).unwrap_or(i32::MAX);
        let group = dispatching.group().to_string();
        let rows = self
            .mutate(
                function,
                &[
                    (&call_id.to_string(), Type::TEXT),
                    (&group, Type::TEXT),
                    (&dispatching.attempt(), Type::INT4),
                    (&dispatching.queue_expires_at(), Type::INT8),
                    (&dispatching.avoid_session(), Type::TEXT),
                    (&dispatching.span_id(), Type::TEXT),
                    (&dispatching.prefer_labels(), Type::TEXT_ARRAY),
                    (&dispatching.prefer_wait(), Type::INT8),
                    (&claim.claim_id.to_string(), Type::TEXT),
                    (&claim.reg_id.to_string(), Type::TEXT),
                    (&claim.session_id.to_string(), Type::TEXT),
                    (&claim.node_id.to_string(), Type::TEXT),
                    (&lease_ttl, Type::INT8),
                    (&replay_window, Type::INT8),
                    (&pass_bound, Type::INT4),
                ],
            )
            .await?;
        let row = only_row(&rows, function)?;
        match column::<String>(row, 0)?.as_str() {
            "claimed" => {
                let lease_expires_at = ts_from_micros(column(row, 11)?)?;
                Ok(DispatchedClaim::Claimed {
                    moved: moved_call(row)?,
                    invocation: invocation(row, 13, lease_expires_at, claim.lease_ttl, function)?,
                })
            }
            "dispatched" => {
                let because = not_claimed(&column::<String>(row, 1)?)?;
                let transition = match column::<String>(row, 2)?.as_str() {
                    "applied" => Transition::Applied(moved_call(row)?),
                    "stale" => Transition::Stale,
                    _ => return Err(unexpected(function, "applied or stale")),
                };
                Ok(DispatchedClaim::Dispatched {
                    transition,
                    because,
                })
            }
            "invalid" => Err(BackendError::Invalid {
                detail: column(row, 12)?,
            }),
            "reused" => Err(DispatchClaimError::Reused {
                claim_id: claim.claim_id.clone(),
            }
            .into()),
            "beyond_time_range" => Err(beyond_range(column(row, 8)?, claim.lease_ttl)?),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "dispatch_claiming_test.rs"]
mod dispatch_claiming_test;
