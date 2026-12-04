//! Where a call stands, as a status read and a cancel report it.

use std::time::SystemTime;

use ostrel_proto::identifiers::OpId;
use ostrel_proto::ostrel::gateway::v1::{CallStatus, Final};

use crate::outcome::{Completion, ProtocolViolation};

pub use ostrel_proto::ostrel::gateway::v1::CallState;

/// Where one call stands, with the result a finished one kept if it was asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct CallSnapshot {
    op: OpId,
    state: CallState,
    cancel_requested: bool,
    deadline: Option<SystemTime>,
    completion: Option<Completion>,
}

impl CallSnapshot {
    pub fn op(&self) -> &OpId {
        &self.op
    }

    pub fn state(&self) -> CallState {
        self.state
    }

    /// Whether a cancel of the call was asked for, which a running call may still be finishing.
    pub fn cancel_requested(&self) -> bool {
        self.cancel_requested
    }

    /// When the call ends whatever happens; nothing once the call is finished and its deadline is moot.
    pub fn deadline(&self) -> Option<SystemTime> {
        self.deadline
    }

    /// How the call ended; nothing while it is still running.
    pub fn completion(&self) -> Option<&Completion> {
        self.completion.as_ref()
    }

    /// What the `CallStatus` of a status read or a cancel says.
    pub(crate) fn of(status: CallStatus) -> Result<Self, ProtocolViolation> {
        let state = match status.state() {
            CallState::Unspecified => return Err(ProtocolViolation::StatusStateUnreadable),
            readable @ (CallState::Admitted
            | CallState::Waiting
            | CallState::Queued
            | CallState::Running
            | CallState::Backoff
            | CallState::Completed) => readable,
        };
        let op = status
            .op
            .parse()
            .map_err(|_not_an_op| ProtocolViolation::StatusOpNotAnOpId {
                op: status.op.clone(),
            })?;
        let deadline = status
            .deadline
            .map(SystemTime::try_from)
            .transpose()
            .map_err(|_not_a_time| ProtocolViolation::StatusDeadlineNotATime)?;
        let completion = status.outcome.map(|outcome| {
            Completion::of_final(Final {
                outcome: Some(outcome),
                payload: status.payload,
                branches: status.branches,
            })
        });
        Ok(Self {
            op,
            state,
            cancel_requested: status.cancel_requested,
            deadline,
            completion,
        })
    }
}

#[cfg(test)]
#[path = "snapshot_test.rs"]
mod snapshot_test;
