//! Where a call stands, as a listener tells the party that asked.

use crate::attachments::{CallLookup, CallRefused, CallState, CancelAnswer, Finished, InProgress};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{CallState as WireState, CallStatus, Outcome};

use crate::wire_time::timestamp;

/// Why a question about a call has no status to answer with.
#[derive(Debug, Clone, PartialEq)]
pub enum CallStatusRefused {
    /// The question is refused with this outcome, which a party the call is not visible to gets as well.
    Rejected(Box<Outcome>),
    /// The node could not answer, and the party is told no more than that.
    Internal,
}

/// Where the call a party asked about stands, or why its question is refused.
///
/// A call whose result the node no longer keeps still has a status: `RESULT_EXPIRED`, with the code the call
/// ended with. Every other refusal is answered with a refusal, and the one a call no party may have gets says
/// no more than that it is unknown.
pub fn call_status(
    call_id: CallId,
    lookup: Result<CallLookup, CallRefused>,
    include_result: bool,
) -> Result<CallStatus, CallStatusRefused> {
    match lookup {
        Ok(CallLookup::InProgress { op, progress }) => {
            let mut status = in_progress(call_id, &op, progress);
            if !include_result {
                status.branches.clear();
            }
            Ok(status)
        }
        Ok(CallLookup::Finished {
            op,
            finished,
            cancel_requested,
        }) => Ok(completed(
            call_id,
            &op,
            finished,
            cancel_requested,
            include_result,
        )),
        Err(refused) => refused_status(call_id, &refused),
    }
}

/// Where the call a party just cancelled stands: the call's status for a party the attach rule admits, and
/// its state alone for one it refuses.
pub fn cancel_status(
    call_id: CallId,
    answer: Result<CancelAnswer, CallRefused>,
) -> Result<CallStatus, CallStatusRefused> {
    match answer {
        Ok(CancelAnswer::Status(lookup)) => call_status(call_id, Ok(lookup), true),
        Ok(CancelAnswer::Standing(standing)) => Ok(CallStatus {
            call_id: call_id.to_string(),
            state: wire_state(standing.state).into(),
            cancel_requested: standing.cancel_requested,
            outcome: standing.ended.map(|code| Outcome {
                code: code.into(),
                call_id: call_id.to_string(),
                ..Outcome::default()
            }),
            ..CallStatus::default()
        }),
        Err(refused) => call_status(call_id, Err(refused), true),
    }
}

fn in_progress(call_id: CallId, op: &OpId, progress: InProgress) -> CallStatus {
    CallStatus {
        call_id: call_id.to_string(),
        op: op.to_string(),
        state: wire_state(progress.state).into(),
        cancel_requested: progress.cancel_requested,
        deadline: Some(timestamp(progress.deadline)),
        progress: progress.progress,
        outcome: progress.pending_outcome,
        branches: progress.pending_branches,
        ..CallStatus::default()
    }
}

fn completed(
    call_id: CallId,
    op: &OpId,
    finished: Finished,
    cancel_requested: bool,
    include_result: bool,
) -> CallStatus {
    CallStatus {
        call_id: call_id.to_string(),
        op: op.to_string(),
        state: WireState::Completed.into(),
        cancel_requested,
        outcome: Some(finished.outcome),
        payload: if include_result {
            finished.response.to_vec()
        } else {
            Vec::new()
        },
        branches: if include_result {
            finished.branches
        } else {
            Vec::new()
        },
        ..CallStatus::default()
    }
}

fn refused_status(call_id: CallId, refused: &CallRefused) -> Result<CallStatus, CallStatusRefused> {
    match refused {
        CallRefused::ResultExpired { .. } => Ok(CallStatus {
            call_id: call_id.to_string(),
            state: WireState::Completed.into(),
            outcome: Some(refused.outcome()),
            ..CallStatus::default()
        }),
        CallRefused::NotFound { .. }
        | CallRefused::NotAttachable { .. }
        | CallRefused::Deadline { .. } => {
            Err(CallStatusRefused::Rejected(Box::new(refused.outcome())))
        }
        CallRefused::OtherOp { .. }
        | CallRefused::OpNotAnOpId { .. }
        | CallRefused::NoPolicySnapshot { .. }
        | CallRefused::ZeroTimeout { .. }
        | CallRefused::UnknownDispatch { .. }
        | CallRefused::NoUnicastBranch { .. }
        | CallRefused::NoFinalOutcome { .. }
        | CallRefused::NoStoredOutcome { .. }
        | CallRefused::BackendTimeOutOfRange { .. }
        | CallRefused::Backend(_) => {
            tracing::warn!(%call_id, reason = %refused, "a question about a call could not be answered");
            Err(CallStatusRefused::Internal)
        }
    }
}

fn wire_state(state: CallState) -> WireState {
    match state {
        CallState::Admitted => WireState::Admitted,
        CallState::Waiting => WireState::Waiting,
        CallState::Queued => WireState::Queued,
        CallState::Running => WireState::Running,
        CallState::Backoff => WireState::Backoff,
        CallState::Completed => WireState::Completed,
    }
}

#[cfg(test)]
#[path = "call_status_test.rs"]
mod call_status_test;
