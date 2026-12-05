use ostrel_backend::types::{
    CallSelector, CancelReason, CancelReasonError, CancelRequest, CancelResult,
};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;
use redis::Value;

use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::moved::moved;
use crate::outcomes::call_outcome;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// Why the Redis Backend refuses a cancel before looking at its call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CancelError {
    #[error("cancelling needs {feature}, which the Redis backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error(transparent)]
    Reason(#[from] CancelReasonError),
}

impl From<CancelError> for BackendError {
    fn from(error: CancelError) -> Self {
        match error {
            CancelError::Unsupported { feature } => {
                RedisBackendError::Unsupported { feature }.into()
            }
            CancelError::Reason(reason) => reason.into(),
        }
    }
}

/// A cancel of a call selected by its id, with a reason short enough to pass on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cancelling<'r> {
    call_id: CallId,
    reason: CancelReason,
    by: &'r str,
}

impl<'r> Cancelling<'r> {
    /// Selecting a call by idempotency key needs its Dedup Record.
    pub(crate) fn new(
        selector: &CallSelector,
        request: &'r CancelRequest,
    ) -> Result<Self, CancelError> {
        let call_id = match selector {
            CallSelector::CallId(call_id) => *call_id,
            CallSelector::IdempotencyKey { .. } => {
                return Err(CancelError::Unsupported {
                    feature: UnsupportedFeature::Dedup,
                });
            }
        };
        let reason =
            CancelReason::try_from(request.reason.as_str()).map_err(CancelError::Reason)?;
        Ok(Self {
            call_id,
            reason,
            by: &request.by,
        })
    }

    /// The call, the cancel's reason and requester, and the outcome a cancel brings.
    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.call_id)
            .text(self.reason.as_str())
            .text(self.by)
            .text(OutcomeCode::Cancelled.as_str_name())
    }

    /// Reads `not_found`, `stopping` with what it moved, or `finished` with the call's outcome and what it moved.
    pub(crate) fn result(&self, reply: Value) -> Result<CancelResult> {
        let call_id = self.call_id;
        let mut reply = Fields::new(ScriptName::Cancel, reply)?;
        let tag = reply.text()?;
        let result = match tag.as_str() {
            "not_found" => CancelResult::NotFound,
            "stopping" => CancelResult::Stopping {
                call_id,
                moved: moved(&mut reply, call_id)?,
            },
            "finished" => {
                let outcome = reply.nested()?;
                let outcome = call_outcome(outcome, &call_id.to_string())?.ok_or_else(|| {
                    reply.unexpected("the outcome of a finished call", &Value::Array(Vec::new()))
                })?;
                CancelResult::Finished {
                    call_id,
                    outcome,
                    moved: moved(&mut reply, call_id)?,
                }
            }
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
