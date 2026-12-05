//! What a node can say about a call or an attempt that has just ended, read from the call's record.
//!
//! The Backend answers a transition with whether it applied, and nothing of what the call became. A node
//! that wants to measure the end of a call reads the record once the transition applied, and this module is
//! what it makes of the record.

use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::CallRecord;
use ostrel_proto::identifiers::{AttemptRef, GroupName, OpId, OpIdError, Ts};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};

use crate::node_clock::BackendTimeOutOfRange;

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

/// What a node measured of the end a transition made, and what it could not measure.
#[derive(Debug, Default)]
pub struct Measured {
    pub attempt: Option<AttemptEnded>,
    pub call: Option<CallFinished>,
    pub unmeasured: Vec<Unmeasured>,
}

/// Why part of an end was not measured. The transition itself is not affected: a measurement never fails
/// what it measures.
#[derive(Debug, thiserror::Error)]
pub enum Unmeasured {
    #[error("the call could not be read: {0}")]
    Read(BackendError),
    #[error("{0}")]
    Time(BackendTimeOutOfRange),
    #[error("{0}")]
    Record(Unobservable),
}

/// What there is to measure in `record`, the call as the node read it after a transition applied, given the
/// attempt that transition ended, if it ended one, and the node's estimate of Backend time. A call that is
/// no longer there was swept, and has nothing left to measure.
pub fn measure_end(
    record: Result<Option<CallRecord>, BackendError>,
    finished_at: Result<Ts, BackendTimeOutOfRange>,
    attempt: Option<&AttemptRef>,
) -> Measured {
    let record = match record {
        Ok(Some(record)) => record,
        Ok(None) => return Measured::default(),
        Err(error) => {
            return Measured {
                unmeasured: vec![Unmeasured::Read(error)],
                ..Measured::default()
            };
        }
    };
    let mut measured = Measured::default();
    if let Some(attempt) = attempt {
        match attempt_ended(&record, attempt) {
            Ok(ended) => measured.attempt = ended,
            Err(error) => measured.unmeasured.push(Unmeasured::Record(error)),
        }
    }
    if record.state.is_terminal() {
        match finished_at {
            Ok(finished_at) => match call_finished(&record, finished_at) {
                Ok(finished) => measured.call = finished,
                Err(error) => measured.unmeasured.push(Unmeasured::Record(error)),
            },
            Err(error) => measured.unmeasured.push(Unmeasured::Time(error)),
        }
    }
    measured
}

/// The end of the call, if its record is final. `finished_at` is the node's estimate of Backend time.
pub fn call_finished(
    record: &CallRecord,
    finished_at: Ts,
) -> Result<Option<CallFinished>, Unobservable> {
    if !record.state.is_terminal() {
        return Ok(None);
    }
    let call_id = &record.init.call_id;
    let outcome = record
        .outcome
        .as_ref()
        .ok_or_else(|| Unobservable::CompletedWithoutOutcome {
            call_id: call_id.clone(),
        })?;
    let pattern = record.init.exchange_pattern;
    let exchange_pattern = ExchangePattern::try_from(pattern)
        .ok()
        .filter(|known| *known != ExchangePattern::Unspecified)
        .ok_or_else(|| Unobservable::UnreadableExchangePattern {
            call_id: call_id.clone(),
            code: pattern,
        })?;
    Ok(Some(CallFinished {
        op: op_of(record)?,
        exchange_pattern,
        outcome: outcome_code(call_id, outcome.code)?,
        duration: u64::try_from(
            finished_at
                .unix_micros()
                .saturating_sub(record.admitted_at.unix_micros()),
        )
        .map_or(Duration::ZERO, Duration::from_micros),
    }))
}

/// The end of `attempt`, if the record says it ended.
pub fn attempt_ended(
    record: &CallRecord,
    attempt: &AttemptRef,
) -> Result<Option<AttemptEnded>, Unobservable> {
    let Some(made) = record
        .branches
        .iter()
        .filter(|branch| branch.branch == attempt.branch)
        .flat_map(|branch| &branch.attempts)
        .find(|made| made.attempt == attempt.attempt)
    else {
        return Ok(None);
    };
    if made.ended_at.is_none() {
        return Ok(None);
    }
    let outcome =
        made.outcome
            .as_ref()
            .ok_or_else(|| Unobservable::AttemptEndedWithoutOutcome {
                call_id: record.init.call_id.clone(),
                attempt: attempt.attempt.get(),
            })?;
    Ok(Some(AttemptEnded {
        op: op_of(record)?,
        group: made.group.clone(),
        outcome: outcome_code(&record.init.call_id, outcome.code)?,
    }))
}

fn op_of(record: &CallRecord) -> Result<OpId, Unobservable> {
    record
        .init
        .op_id
        .parse()
        .map_err(|error| Unobservable::OpNotAnOpId {
            call_id: record.init.call_id.clone(),
            named: record.init.op_id.clone(),
            error,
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
