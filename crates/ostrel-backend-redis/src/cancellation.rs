use ostrel_backend::Result;
use ostrel_backend::types::{
    CallSelector, CancelReason, CancelReasonError, CancelRequest, CancelResult,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use redis::Value;

use crate::dedup::DedupLookup;
use crate::moved::moved;
use crate::outcomes::call_outcome;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// What a cancel names: a call, or the Dedup Record of the call to cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Call(CallId),
    Record(String),
}

/// A cancel of a call selected by its id or by its Dedup Record, with a reason short enough to pass on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cancelling<'r> {
    target: Target,
    reason: CancelReason,
    by: &'r str,
}

impl<'r> Cancelling<'r> {
    pub(crate) fn new(
        selector: &CallSelector,
        request: &'r CancelRequest,
    ) -> Result<Self, CancelReasonError> {
        let reason = CancelReason::try_from(request.reason.as_str())?;
        let target = match selector {
            CallSelector::CallId(call_id) => Target::Call(*call_id),
            CallSelector::IdempotencyKey { op, scope, key } => {
                Target::Record(DedupLookup::new(op, scope, key).name().to_owned())
            }
        };
        Ok(Self {
            target,
            reason,
            by: &request.by,
        })
    }

    /// What the cancel names, the cancel's reason and requester, and the outcome a cancel brings.
    pub(crate) fn args(&self) -> ScriptArgs {
        let args = match &self.target {
            Target::Call(call_id) => ScriptArgs::new().text("call").text(call_id).traced(call_id),
            Target::Record(name) => ScriptArgs::new().text("record").text(name),
        };
        args.text(self.reason.as_str())
            .text(self.by)
            .text(OutcomeCode::Cancelled.as_str_name())
    }

    /// Reads `not_found`, or `stopping` or `finished` with the call, what the call's outcome is if it is
    /// finished, and what the cancel moved.
    pub(crate) fn result(reply: Value) -> Result<CancelResult> {
        let mut reply = Fields::new(ScriptName::Cancel, reply)?;
        let tag = reply.text()?;
        let result = match tag.as_str() {
            "not_found" => CancelResult::NotFound,
            "stopping" => {
                let call_id: CallId = reply.parse()?;
                CancelResult::Stopping {
                    call_id,
                    moved: moved(&mut reply, call_id)?,
                }
            }
            "finished" => {
                let call_id: CallId = reply.parse()?;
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
