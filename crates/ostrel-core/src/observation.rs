//! What a node can say about a call or an attempt that has just ended, read from the call's record.
//!
//! The Backend answers a transition with whether it applied, and nothing of what the call became. A node
//! that wants to measure the end of a call reads the record once the transition applied, and this module is
//! what it makes of the record.

use std::time::Duration;

use ostrel_backend::types::CallRecord;
use ostrel_proto::identifiers::{AttemptRef, GroupName, OpId, OpIdError, Ts};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};

/// A call that reached its final outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFinished {
    pub op: OpId,
    pub exchange_pattern: ExchangePattern,
    pub outcome: OutcomeCode,
    /// From admission to the instant the call finished, both in Backend time; zero where the finishing
    /// node's estimate of Backend time is behind the admission.
    pub duration: Duration,
}

/// An attempt that ended, with the outcome it ended with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptEnded {
    pub op: OpId,
    pub group: GroupName,
    pub outcome: OutcomeCode,
}

/// Why a record cannot be measured. Each is a record no node of this release wrote, so the measurement is
/// skipped and the cause logged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unobservable {
    #[error("the record of call {call_id} names op {named:?}, which is not an op id: {error}")]
    OpNotAnOpId {
        call_id: String,
        named: String,
        error: OpIdError,
    },
    #[error("the record of call {call_id} names exchange pattern {code}, which a call never has")]
    UnreadableExchangePattern { call_id: String, code: i32 },
    #[error("the record of call {call_id} has outcome code {code}, which no outcome carries")]
    UnreadableOutcome { call_id: String, code: i32 },
    #[error("call {call_id} is completed and has no outcome")]
    CompletedWithoutOutcome { call_id: String },
    #[error("attempt {attempt} of call {call_id} ended and has no outcome")]
    AttemptEndedWithoutOutcome { call_id: String, attempt: u32 },
}

/// The end of the call, if its record is final. `finished_at` is the node's estimate of Backend time.
pub fn call_finished(
    _record: &CallRecord,
    _finished_at: Ts,
) -> Result<Option<CallFinished>, Unobservable> {
    unimplemented!()
}

/// The end of `attempt`, if the record says it ended.
pub fn attempt_ended(
    _record: &CallRecord,
    _attempt: &AttemptRef,
) -> Result<Option<AttemptEnded>, Unobservable> {
    unimplemented!()
}

#[cfg(test)]
#[path = "observation_test.rs"]
mod observation_test;
