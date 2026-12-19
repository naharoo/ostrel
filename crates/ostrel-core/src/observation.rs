//! What a node can say about the calls and attempts a transition ended, read from the move the Backend answered it
//! with.
//!
//! A transition answers what it made, in the same atomic step: the call and attempts it moved, whose they were,
//! and the outcomes they ended with. A node counts from that answer alone and never reads the call back, so a
//! replayed transition, which made nothing, counts nothing, and a node that dies after a transition lost only
//! the count of that one answer.

use std::time::Duration;

use ostrel_backend::types::{
    AttemptMove, CallMove, CancelResult, Completion, LedTo, Made, Moved, Transition,
};
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};
use ostrel_values::Ts;

use crate::node_clock::BackendTimeOutOfRange;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFinished {
    pub op: OpId,
    pub exchange_pattern: ExchangePattern,
    pub outcome: OutcomeCode,
    /// From admission to the instant the call finished, both in Backend time; zero where the finishing
    /// node's estimate of Backend time is behind the admission.
    pub duration: Duration,
    /// The trace id of the call when its trace is sampled: what its duration's exemplar names.
    pub trace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptEnded {
    pub op: OpId,
    pub group: GroupName,
    pub outcome: OutcomeCode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retried {
    pub op: OpId,
    /// The outcome of the attempt that is retried.
    pub outcome: OutcomeCode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redelivered {
    pub op: OpId,
    /// The group the redelivered attempt was claimed in.
    pub group: GroupName,
}

/// Why a move cannot be measured. Each is an answer no Backend of this release gives, so the measurement is
/// skipped and the cause logged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unobservable {
    #[error("call {call_id} has outcome code {code}, which no outcome carries")]
    UnreadableOutcome { call_id: String, code: i32 },
    #[error("a call completed and its move names no outcome")]
    CompletedWithoutOutcome,
    #[error("attempt {attempt} ended and its move names no outcome")]
    AttemptEndedWithoutOutcome { attempt: u32 },
    #[error(
        "the retry of the attempt is not counted: its outcome has the code {code}, which no outcome code names"
    )]
    UnreadableRetriedOutcome { code: i32 },
}

/// What a node measured of the ends a transition made, and what it could not measure.
#[derive(Debug, Default)]
pub struct Measured {
    pub attempts: Vec<AttemptEnded>,
    pub call: Option<CallFinished>,
    pub retried: Option<Retried>,
    pub redelivered: Option<Redelivered>,
    pub unmeasured: Vec<Unmeasured>,
}

/// Why part of an end was not measured. The transition itself is not affected: a measurement never fails
/// what it measures.
#[derive(Debug, thiserror::Error)]
pub enum Unmeasured {
    #[error("{0}")]
    Time(BackendTimeOutOfRange),
    #[error("{0}")]
    Record(Unobservable),
}

/// The move a completion made; none for a result that was already completed or whose attempt is gone.
pub fn moved_by_completion(completion: &Completion) -> Option<&Moved> {
    match completion {
        Completion::Accepted { moved, .. } => Some(moved),
        Completion::AlreadyCompleted | Completion::Gone => None,
    }
}

/// The move a transition made; none for one that found its precondition gone.
pub fn moved_by_transition(transition: &Transition) -> Option<&Moved> {
    match transition {
        Transition::Applied(moved) => Some(moved),
        Transition::Stale => None,
    }
}

/// The call a cancel found and the move it made or found made; none for a call the cancel did not find.
pub fn moved_by_cancel(cancelled: &CancelResult) -> Option<(&CallId, &Moved)> {
    match cancelled {
        CancelResult::Stopping { call_id, moved }
        | CancelResult::Finished { call_id, moved, .. } => Some((call_id, moved)),
        CancelResult::NotFound => None,
    }
}

/// What there is to measure in `moved`, given the node's estimate of Backend time at the instant it read the
/// answer. A replay made nothing and has nothing to measure; of a move that made something, each attempt that
/// entered `Ended` from another phase and the call, if it entered `Completed` from another state, are measured.
pub fn measure_moved(moved: &Moved, finished_at: Result<Ts, BackendTimeOutOfRange>) -> Measured {
    let mut measured = Measured::default();
    if moved.made == Made::Replay {
        return measured;
    }
    match &moved.call.led_to {
        LedTo::Nothing => {}
        LedTo::Retry { outcome, .. } => match retried_outcome(outcome.code) {
            Ok(code) => {
                measured.retried = Some(Retried {
                    op: moved.call.op.clone(),
                    outcome: code,
                });
            }
            Err(error) => measured.unmeasured.push(Unmeasured::Record(error)),
        },
        LedTo::Redelivery { group } => {
            measured.redelivered = Some(Redelivered {
                op: moved.call.op.clone(),
                group: group.clone(),
            });
        }
    }
    for attempt in &moved.attempts {
        if !attempt.ended_it() {
            continue;
        }
        match attempt_ended(attempt) {
            Ok(ended) => measured.attempts.push(ended),
            Err(error) => measured.unmeasured.push(Unmeasured::Record(error)),
        }
    }
    if moved.call.completed_it() {
        match finished_at {
            Ok(finished_at) => match call_finished(&moved.call, finished_at) {
                Ok(finished) => measured.call = Some(finished),
                Err(error) => measured.unmeasured.push(Unmeasured::Record(error)),
            },
            Err(error) => measured.unmeasured.push(Unmeasured::Time(error)),
        }
    }
    measured
}

fn call_finished(call: &CallMove, finished_at: Ts) -> Result<CallFinished, Unobservable> {
    let outcome = call
        .outcome
        .as_ref()
        .ok_or(Unobservable::CompletedWithoutOutcome)?;
    Ok(CallFinished {
        op: call.op.clone(),
        exchange_pattern: call.exchange_pattern,
        outcome: outcome_code(&outcome.call_id, outcome.code)?,
        duration: u64::try_from(
            finished_at
                .unix_micros()
                .saturating_sub(call.admitted_at.unix_micros()),
        )
        .map_or(Duration::ZERO, Duration::from_micros),
        trace_id: call.trace_id.clone(),
    })
}

fn retried_outcome(code: i32) -> Result<OutcomeCode, Unobservable> {
    OutcomeCode::try_from(code)
        .ok()
        .filter(|known| *known != OutcomeCode::Unspecified)
        .ok_or(Unobservable::UnreadableRetriedOutcome { code })
}

fn attempt_ended(attempt: &AttemptMove) -> Result<AttemptEnded, Unobservable> {
    let outcome = attempt
        .outcome
        .as_ref()
        .ok_or(Unobservable::AttemptEndedWithoutOutcome {
            attempt: attempt.attempt.attempt.get(),
        })?;
    Ok(AttemptEnded {
        op: attempt.op.clone(),
        group: attempt.group.clone(),
        outcome: outcome_code(&attempt.attempt.call_id.to_string(), outcome.code)?,
    })
}

fn outcome_code(call_id: &str, code: i32) -> Result<OutcomeCode, Unobservable> {
    OutcomeCode::try_from(code)
        .ok()
        .filter(|known| *known != OutcomeCode::Unspecified)
        .ok_or_else(|| Unobservable::UnreadableOutcome {
            call_id: call_id.to_owned(),
            code,
        })
}

#[cfg(test)]
#[path = "observation_test.rs"]
mod observation_test;
