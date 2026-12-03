use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{NewCall, RevisionNumber};
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;

use crate::error::{MemoryBackendError, UnsupportedFeature};

/// What the Backend reads from a call's record to deliver it, parsed once when the call is admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallSnapshot {
    pub(crate) revision: RevisionNumber,
    pub(crate) exchange_pattern: ExchangePattern,
    pub(crate) idempotency_key: Option<String>,
    pub(crate) attempt_timeout: Option<Duration>,
    pub(crate) progress_interval: Option<Duration>,
    /// How long a stopping attempt may run before it counts as gone (`housekeeping.stop_grace`); none when
    /// unset.
    pub(crate) stop_grace: Option<Duration>,
    /// How long the call keeps its result once completed (`result_retention`); zero keeps none.
    pub(crate) result_retention: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CallSnapshotError {
    #[error("the record of call {call_id} names call {named:?}")]
    OtherCall { call_id: CallId, named: String },
    #[error("the record of call {call_id} names op {named:?}, not {op}")]
    OtherOp {
        call_id: CallId,
        op: OpId,
        named: String,
    },
    #[error("the record of call {call_id} names revision 0")]
    RevisionZero { call_id: CallId },
    #[error("the record of call {call_id} has no known exchange pattern: {value}")]
    UnknownExchangePattern { call_id: CallId, value: i32 },
    #[error("the record of call {call_id} has no policy snapshot")]
    NoPolicy { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has no known dispatch: {value}")]
    UnknownDispatch { call_id: CallId, value: i32 },
    #[error("the policy snapshot of call {call_id} has a zero attempt timeout")]
    ZeroAttemptTimeout { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has a zero progress interval")]
    ZeroProgressInterval { call_id: CallId },
    #[error("call {call_id} needs {feature}, which the memory backend does not support yet")]
    Unsupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
}

impl From<CallSnapshotError> for BackendError {
    fn from(error: CallSnapshotError) -> Self {
        match error {
            CallSnapshotError::Unsupported { feature, .. } => {
                MemoryBackendError::Unsupported { feature }.into()
            }
            CallSnapshotError::OtherCall { .. }
            | CallSnapshotError::OtherOp { .. }
            | CallSnapshotError::RevisionZero { .. }
            | CallSnapshotError::UnknownExchangePattern { .. }
            | CallSnapshotError::NoPolicy { .. }
            | CallSnapshotError::UnknownDispatch { .. }
            | CallSnapshotError::ZeroAttemptTimeout { .. }
            | CallSnapshotError::ZeroProgressInterval { .. } => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl CallSnapshot {
    /// The record must describe the call it is admitted as, and ask for nothing the in-memory Backend cannot do.
    pub(crate) fn parse(call: &NewCall) -> Result<Self, CallSnapshotError> {
        let call_id = call.call_id;
        let record = &call.record;
        if record.call_id != call_id.to_string() {
            return Err(CallSnapshotError::OtherCall {
                call_id,
                named: record.call_id.clone(),
            });
        }
        if record.op_id != call.op.to_string() {
            return Err(CallSnapshotError::OtherOp {
                call_id,
                op: call.op.clone(),
                named: record.op_id.clone(),
            });
        }
        let revision = RevisionNumber::try_from(record.revision)
            .map_err(|_zero| CallSnapshotError::RevisionZero { call_id })?;
        let exchange_pattern = match ExchangePattern::try_from(record.exchange_pattern) {
            Ok(ExchangePattern::Unspecified) | Err(_) => {
                return Err(CallSnapshotError::UnknownExchangePattern {
                    call_id,
                    value: record.exchange_pattern,
                });
            }
            Ok(pattern) => pattern,
        };
        let policy = record
            .policy
            .as_ref()
            .ok_or(CallSnapshotError::NoPolicy { call_id })?;
        check_supported(call, policy)?;
        Ok(Self {
            revision,
            exchange_pattern,
            idempotency_key: Some(record.idempotency_key.clone()).filter(|key| !key.is_empty()),
            attempt_timeout: timer(policy.attempt_timeout_ms)
                .map_err(|ZeroTimer| CallSnapshotError::ZeroAttemptTimeout { call_id })?,
            progress_interval: timer(policy.progress_interval_ms)
                .map_err(|ZeroTimer| CallSnapshotError::ZeroProgressInterval { call_id })?,
            stop_grace: Some(Duration::from_millis(record.stop_grace_ms))
                .filter(|stop_grace| !stop_grace.is_zero()),
            result_retention: Duration::from_millis(policy.result_retention_ms),
        })
    }
}

fn check_supported(call: &NewCall, policy: &PolicySnapshot) -> Result<(), CallSnapshotError> {
    let call_id = call.call_id;
    let unsupported = |feature| CallSnapshotError::Unsupported { call_id, feature };
    match Dispatch::try_from(policy.dispatch) {
        Ok(Dispatch::Unicast) => {}
        Ok(Dispatch::Broadcast) => return Err(unsupported(UnsupportedFeature::Broadcast)),
        Ok(Dispatch::Unspecified) | Err(_) => {
            return Err(CallSnapshotError::UnknownDispatch {
                call_id,
                value: policy.dispatch,
            });
        }
    }
    if call.dedup.is_some() {
        return Err(unsupported(UnsupportedFeature::Dedup));
    }
    if !call.quotas.is_empty() {
        return Err(unsupported(UnsupportedFeature::ExactQuotas));
    }
    let limits_groups = policy
        .group_max_in_flight
        .as_ref()
        .is_some_and(|limits| limits.default_limit.is_some() || !limits.per_group.is_empty());
    if limits_groups {
        return Err(unsupported(UnsupportedFeature::GroupMaxInFlight));
    }
    Ok(())
}

struct ZeroTimer;

/// An optional policy timer in milliseconds; absent means none, and a present one must be longer than zero.
fn timer(milliseconds: Option<u64>) -> Result<Option<Duration>, ZeroTimer> {
    match milliseconds {
        None => Ok(None),
        Some(0) => Err(ZeroTimer),
        Some(milliseconds) => Ok(Some(Duration::from_millis(milliseconds))),
    }
}

#[cfg(test)]
#[path = "call_snapshot_test.rs"]
mod call_snapshot_test;
