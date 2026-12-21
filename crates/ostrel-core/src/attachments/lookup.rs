//! What a node finds when it looks a call up for a party that wants to wait on it, or to see where it stands.

use std::collections::BTreeSet;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{CallRecord, CallStatus, StoredResult, UnicastStatus};
use ostrel_gateway_proto::detail_code::PATTERN_UNSUPPORTED;
use ostrel_gateway_proto::identifiers::{CallId, OpId, OpIdError};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, ExchangePattern, Executed, Outcome, OutcomeCode, Progress, RejectReason,
};
use ostrel_values::Ts;

pub use ostrel_backend::types::{CallState, TtlError};

/// The detail code of the refusal of an attach that expected another op than the call's.
const ATTACH_OP_MISMATCH: &str = "ATTACH_OP_MISMATCH";

/// The detail a caller gets instead of anything the node knows about a record it cannot read, or about a
/// Backend that failed.
const INTERNAL: &str = "internal error";

/// The detail of every `NOT_FOUND` answered for a call the party may not have, which a cancel by key repeats
/// byte for byte: a refusal of a call id and of a key must not tell which of them named a real call.
pub const UNKNOWN_CALL: &str = "unknown call";

/// A call as a lookup finds it, with the op it is of.
#[derive(Debug, Clone, PartialEq)]
pub enum CallLookup {
    /// Terminal, with the outcome and the response it kept, and whether a cancel of it was requested.
    Finished {
        op: OpId,
        finished: Finished,
        cancel_requested: bool,
    },
    /// Not terminal, as a status read and a party waiting on it see it.
    InProgress { op: OpId, progress: InProgress },
}

/// What the answer to a cancel carries, which depends on whether the party that cancelled may also attach.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one value per cancel, which a status is the size of"
)]
pub enum CancelAnswer {
    /// The call as a status read finds it: the party the attach rule admits learns everything it could read.
    Status(CallLookup),
    /// The state of the call alone: what the party's own cancel could tell it.
    Standing(Standing),
}

/// Where a call stands, as far as a party allowed to cancel it but not to attach to it may be told: never an
/// outcome's detail, a response, a progress report, a branch or any metadata of the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub state: CallState,
    pub cancel_requested: bool,
    /// How a terminal call ended, by the name of its outcome code alone.
    pub ended: Option<OutcomeCode>,
}

impl Standing {
    pub(crate) fn of(found: &Found) -> Self {
        match found {
            Found::Completed {
                outcome,
                cancel_requested,
                ..
            } => Self {
                state: CallState::Completed,
                cancel_requested: *cancel_requested,
                ended: Some(outcome.code()),
            },
            Found::InProgress { progress, .. } => Self {
                state: progress.state,
                cancel_requested: progress.cancel_requested,
                ended: None,
            },
        }
    }
}

/// A call as its record alone describes it, before the result of a terminal one is read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Found {
    Completed {
        op: OpId,
        outcome: Outcome,
        cancel_requested: bool,
    },
    InProgress {
        op: OpId,
        progress: InProgress,
    },
}

/// A call that has not finished.
#[derive(Debug, Clone, PartialEq)]
pub struct InProgress {
    pub state: CallState,
    pub deadline: Ts,
    /// The call's own timeout, which tightens the timeout a new attachment asks for.
    pub timeout: Duration,
    pub cancel_requested: bool,
    pub progress: Option<Progress>,
    /// The outcome Ostrel decided while the call's attempts stop; a party waiting on the call gets it without
    /// waiting for them to end.
    pub pending_outcome: Option<Outcome>,
    /// The branches of a Broadcast whose outcome is decided while its branches stop, as they stand; none for
    /// a unicast call.
    pub pending_branches: Vec<BranchResult>,
    /// The attempts the call has made: the number of the last attempt dispatched or redelivered, which is what
    /// the outcome of the call reports as `attempts`; none for a Broadcast, whose branches each count their own.
    pub attempts: u32,
}

/// The outcome a party waiting on a finished call gets, with the response an `OK` kept, or the results of the
/// branches of a Broadcast.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub outcome: Outcome,
    pub response: Bytes,
    pub branches: Vec<BranchResult>,
}

/// Why no party can wait on a call, or see where it stands.
#[derive(Debug, thiserror::Error)]
pub enum CallRefused {
    /// Nothing the party may have: an unknown call id, a call whose record the Backend no longer keeps, or a
    /// call the rules do not let this party touch. One answer for all three, so no party learns from a
    /// refusal that a call id is real; the node logs which it was.
    #[error("call {call_id} is not one this party may have")]
    NotFound { call_id: CallId },
    /// The call finished, but it no longer keeps the result that would answer the attachment. What its
    /// outcome said survives: the code it ended with, whether it executed and how many attempts it made.
    #[error("call {call_id} no longer keeps the result of its {code:?} outcome")]
    ResultExpired {
        call_id: CallId,
        code: OutcomeCode,
        executed: Executed,
        attempts: u32,
    },
    /// The call is of an op that streams, which only the party that made it follows, on its own stream.
    #[error("call {call_id} is of an op that streams, so no party attaches to it")]
    NotAttachable { call_id: CallId },
    /// The timeout the party asked to wait is not one an attachment can have.
    #[error("the attachment to call {call_id} cannot have a deadline: {error}")]
    Deadline { call_id: CallId, error: TtlError },
    /// Backend time, as this node reads it, is beyond the largest instant it holds, so the node cannot say
    /// when any attachment of its own runs out.
    #[error("backend time is out of range, so no attachment to call {call_id} has a deadline")]
    BackendTimeOutOfRange { call_id: CallId },
    /// The party expected the call to be of another op than the one it is of.
    #[error("call {call_id} is of op {actual}, not of the expected op {expected}")]
    OtherOp {
        call_id: CallId,
        expected: Box<OpId>,
        actual: Box<OpId>,
    },
    #[error("the record of call {call_id} names no op id")]
    OpNotAnOpId { call_id: CallId },
    #[error("the record of call {call_id} has no policy snapshot")]
    NoPolicySnapshot { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has a zero timeout")]
    ZeroTimeout { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has no known dispatch: {value}")]
    UnknownDispatch { call_id: CallId, value: i32 },
    #[error("the record of call {call_id} has no unicast branch")]
    NoUnicastBranch { call_id: CallId },
    #[error("the record of call {call_id} is terminal without an outcome")]
    NoFinalOutcome { call_id: CallId },
    #[error("the stored result of call {call_id} has no outcome")]
    NoStoredOutcome { call_id: CallId },
    #[error("the backend could not be read: {0}")]
    Backend(BackendError),
}

impl CallRefused {
    /// The outcome the party gets. A refusal says what the spec allows and nothing more: what is wrong with a
    /// record stays on the node, which logs it with the call id.
    pub fn outcome(&self) -> Outcome {
        match self {
            Self::NotFound { .. } => rejected(RejectReason::NotFound, UNKNOWN_CALL.to_owned()),
            Self::OtherOp {
                call_id,
                expected,
                actual,
            } => other_op_outcome(*call_id, expected, actual),
            Self::NotAttachable { call_id } => not_attachable_outcome(*call_id),
            Self::Deadline { error, .. } => {
                rejected(RejectReason::InvalidArgument, error.to_string())
            }
            Self::ResultExpired {
                call_id,
                code,
                executed,
                attempts,
            } => result_expired_outcome(*call_id, *code, *executed, *attempts),
            Self::OpNotAnOpId { call_id }
            | Self::NoPolicySnapshot { call_id }
            | Self::ZeroTimeout { call_id }
            | Self::UnknownDispatch { call_id, .. }
            | Self::NoUnicastBranch { call_id }
            | Self::NoFinalOutcome { call_id }
            | Self::NoStoredOutcome { call_id }
            | Self::BackendTimeOutOfRange { call_id } => internal(call_id.to_string()),
            Self::Backend(_) => internal(String::new()),
        }
    }
}

/// What a party is told when the call it named streams: the attach rule has admitted it, so it may be told why.
fn not_attachable_outcome(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: RejectReason::Unsupported.into(),
        detail: "only a call of a request-response op can be attached to".to_owned(),
        detail_code: PATTERN_UNSUPPORTED.to_owned(),
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// Whether the call is of an op that streams: its items are told in its channels, never in its status.
pub(crate) fn streams(record: &CallRecord) -> bool {
    ExchangePattern::try_from(record.init.exchange_pattern).is_ok_and(|pattern| {
        matches!(
            pattern,
            ExchangePattern::RequestStream
                | ExchangePattern::StreamRequest
                | ExchangePattern::Channel
        )
    })
}

/// What a party reads of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reads {
    /// An attachment, which follows a call to its end: only a call that does not stream has one.
    Attachment,
    /// A status read, which a call that streams answers once it ended, with its outcome and no item.
    Status,
}

/// The call is of an op that does not stream, or has ended and is only read for its status, or the refusal that
/// says it streams.
pub(super) fn ensure_readable(
    call_id: CallId,
    record: &CallRecord,
    reads: Reads,
) -> Result<(), CallRefused> {
    let ended = record.state == CallState::Completed;
    if streams(record) && !(reads == Reads::Status && ended) {
        Err(CallRefused::NotAttachable { call_id })
    } else {
        Ok(())
    }
}

/// What a party is told when the call it named finished and no longer keeps the result: how the call ended,
/// and nothing of what it answered.
pub(crate) fn result_expired_outcome(
    call_id: CallId,
    code: OutcomeCode,
    executed: Executed,
    attempts: u32,
) -> Outcome {
    Outcome {
        code: OutcomeCode::ResultExpired.into(),
        executed: executed.into(),
        detail_code: code.as_str_name().to_owned(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// What a party is told when it expected another op than the call's: the attach rule has admitted it, so it
/// may be told which op the call is of. The call itself is untouched.
fn other_op_outcome(call_id: CallId, expected: &OpId, actual: &OpId) -> Outcome {
    Outcome {
        code: OutcomeCode::IdempotencyConflict.into(),
        executed: Executed::No.into(),
        detail: format!("the call is of {actual}, not of the expected {expected}"),
        detail_code: ATTACH_OP_MISMATCH.to_owned(),
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// The record's op is the one the party expected, or the refusal that says it is not.
pub(super) fn ensure_op(
    call_id: CallId,
    record: &CallRecord,
    expected: &OpId,
) -> Result<(), CallRefused> {
    let actual = op_of(call_id, &record.init.op_id)?;
    if &actual == expected {
        Ok(())
    } else {
        Err(CallRefused::OtherOp {
            call_id,
            expected: Box::new(expected.clone()),
            actual: Box::new(actual),
        })
    }
}

pub(crate) fn rejected(reason: RejectReason, detail: String) -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: reason.into(),
        detail,
        ..Outcome::default()
    }
}

pub(crate) fn internal(call_id: String) -> Outcome {
    Outcome {
        code: OutcomeCode::Internal.into(),
        executed: Executed::Unknown.into(),
        detail: INTERNAL.to_owned(),
        call_id,
        ..Outcome::default()
    }
}

impl PartialEq for CallRefused {
    /// A Backend error carries an adapter's own cause, which no two of them share, so no two of them are
    /// equal; every other refusal compares by what it holds.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::NotFound { call_id: ours }, Self::NotFound { call_id: theirs })
            | (Self::NotAttachable { call_id: ours }, Self::NotAttachable { call_id: theirs })
            | (Self::OpNotAnOpId { call_id: ours }, Self::OpNotAnOpId { call_id: theirs })
            | (
                Self::NoPolicySnapshot { call_id: ours },
                Self::NoPolicySnapshot { call_id: theirs },
            )
            | (Self::ZeroTimeout { call_id: ours }, Self::ZeroTimeout { call_id: theirs })
            | (
                Self::NoUnicastBranch { call_id: ours },
                Self::NoUnicastBranch { call_id: theirs },
            )
            | (Self::NoFinalOutcome { call_id: ours }, Self::NoFinalOutcome { call_id: theirs })
            | (
                Self::NoStoredOutcome { call_id: ours },
                Self::NoStoredOutcome { call_id: theirs },
            )
            | (
                Self::BackendTimeOutOfRange { call_id: ours },
                Self::BackendTimeOutOfRange { call_id: theirs },
            ) => ours == theirs,
            (
                Self::ResultExpired {
                    call_id: ours,
                    code: our_code,
                    executed: our_executed,
                    attempts: our_attempts,
                },
                Self::ResultExpired {
                    call_id: theirs,
                    code: their_code,
                    executed: their_executed,
                    attempts: their_attempts,
                },
            ) => {
                ours == theirs
                    && our_code == their_code
                    && our_executed == their_executed
                    && our_attempts == their_attempts
            }
            (
                Self::Deadline {
                    call_id: ours,
                    error: our_error,
                },
                Self::Deadline {
                    call_id: theirs,
                    error: their_error,
                },
            ) => ours == theirs && our_error == their_error,
            (
                Self::OtherOp {
                    call_id: ours,
                    expected: our_expected,
                    actual: our_actual,
                },
                Self::OtherOp {
                    call_id: theirs,
                    expected: their_expected,
                    actual: their_actual,
                },
            ) => ours == theirs && our_expected == their_expected && our_actual == their_actual,
            (
                Self::UnknownDispatch {
                    call_id: ours,
                    value: our_value,
                },
                Self::UnknownDispatch {
                    call_id: theirs,
                    value: their_value,
                },
            ) => ours == theirs && our_value == their_value,
            _ => false,
        }
    }
}

impl Found {
    /// The call as its record describes it, read once. A record that describes a call the core loop cannot
    /// wait on is refused by the name of what it needs rather than answered partly.
    pub(crate) fn of_record(
        call_id: CallId,
        record: Option<&CallRecord>,
    ) -> Result<Self, CallRefused> {
        let record = record.ok_or(CallRefused::NotFound { call_id })?;
        Self::of_status(call_id, &CallStatus::of_record(record))
    }

    /// The call as its status describes it, with the refusals [`Self::of_record`] makes.
    pub(crate) fn of_status(call_id: CallId, status: &CallStatus) -> Result<Self, CallRefused> {
        let op = op_of(call_id, &status.op_id)?;
        let policy = status
            .policy
            .ok_or(CallRefused::NoPolicySnapshot { call_id })?;
        let dispatch = match Dispatch::try_from(policy.dispatch) {
            Ok(dispatch @ (Dispatch::Unicast | Dispatch::Broadcast)) => dispatch,
            Ok(Dispatch::Unspecified) | Err(_) => {
                return Err(CallRefused::UnknownDispatch {
                    call_id,
                    value: policy.dispatch,
                });
            }
        };
        let unicast = match dispatch {
            Dispatch::Broadcast | Dispatch::Unspecified => None,
            Dispatch::Unicast => Some(
                status
                    .unicast
                    .as_ref()
                    .ok_or(CallRefused::NoUnicastBranch { call_id })?,
            ),
        };
        if status.state.is_terminal() {
            return status
                .outcome
                .clone()
                .map(|outcome| Self::Completed {
                    op,
                    outcome,
                    cancel_requested: status.cancel_requested,
                })
                .ok_or(CallRefused::NoFinalOutcome { call_id });
        }
        let timeout = Some(Duration::from_millis(policy.timeout_ms))
            .filter(|timeout| !timeout.is_zero())
            .ok_or(CallRefused::ZeroTimeout { call_id })?;
        let (state, pending_outcome, pending_branches) = pending_of(status, unicast);
        Ok(Self::InProgress {
            op,
            progress: InProgress {
                state,
                deadline: status.deadline,
                timeout,
                cancel_requested: status.cancel_requested,
                progress: status.progress.clone(),
                pending_outcome,
                pending_branches,
                attempts: status.attempts,
            },
        })
    }
}

/// The state a call in progress is reported in, and what it has decided: a unicast call decides with its one
/// branch, and a Broadcast with the call, which is finished for whoever asks as soon as it is decided.
fn pending_of(
    status: &CallStatus,
    unicast: Option<&UnicastStatus>,
) -> (CallState, Option<Outcome>, Vec<BranchResult>) {
    match (unicast, &status.decided_outcome) {
        (Some(branch), _) => (status.state, branch.pending_outcome.clone(), Vec::new()),
        (None, Some(decided)) => (
            CallState::Completed,
            Some(decided.outcome.clone()),
            decided.branches.clone(),
        ),
        (None, None) => (status.state, None, Vec::new()),
    }
}

/// Whether the record is of a Broadcast, as its policy snapshot says.
pub(super) fn is_broadcast(record: &CallRecord) -> bool {
    dispatches_to_every_group(
        record
            .init
            .policy
            .as_ref()
            .map(|snapshot| snapshot.dispatch),
    )
}

/// Whether the call is a Broadcast, as its status says.
pub(super) fn is_broadcast_status(status: &CallStatus) -> bool {
    dispatches_to_every_group(status.policy.map(|policy| policy.dispatch))
}

fn dispatches_to_every_group(dispatch: Option<i32>) -> bool {
    dispatch == Some(i32::from(Dispatch::Broadcast))
}

/// The op the record names. Every reader of a record parses it once, so nothing deeper reads it as text.
fn op_of(call_id: CallId, op_id: &str) -> Result<OpId, CallRefused> {
    op_id
        .parse()
        .map_err(|_not_an_op_id: OpIdError| CallRefused::OpNotAnOpId { call_id })
}

impl Finished {
    /// The same, telling no response when `streaming`: a call that streams has its outcome and no item.
    pub(crate) fn without_response_if(self, streaming: bool) -> Self {
        if streaming {
            Self {
                response: Bytes::new(),
                ..self
            }
        } else {
            self
        }
    }

    /// What the result a completed call kept delivers. A call that keeps none reports `RESULT_EXPIRED`,
    /// carrying the code and the execution of the outcome it ended with.
    pub fn of_stored(
        call_id: CallId,
        completed: &Outcome,
        result: Option<StoredResult>,
    ) -> Result<Self, CallRefused> {
        let result = result.ok_or_else(|| CallRefused::ResultExpired {
            call_id,
            code: completed.code(),
            executed: completed.executed(),
            attempts: completed.attempts,
        })?;
        let outcome = result
            .outcome
            .ok_or(CallRefused::NoStoredOutcome { call_id })?;
        Ok(Self {
            outcome,
            response: Bytes::from(result.payload),
            branches: result.branches,
        })
    }

    /// The branches the party was not yet given, in the order this answer carries them, which is the order of
    /// the dispatch.
    pub fn unsent_branches(&self, given: &BTreeSet<String>) -> Vec<BranchResult> {
        self.branches
            .iter()
            .filter(|branch| !given.contains(&branch.group))
            .cloned()
            .collect()
    }

    /// The outcome alone, as every end of a call other than a winning result delivers it.
    pub(super) fn of_outcome(outcome: Outcome) -> Self {
        Self::of_decision(outcome, Vec::new())
    }

    /// The outcome a Broadcast decided, with its branches as they stand.
    pub(super) fn of_decision(outcome: Outcome, branches: Vec<BranchResult>) -> Self {
        Self {
            outcome,
            response: Bytes::new(),
            branches,
        }
    }
}

#[cfg(test)]
#[path = "lookup_test.rs"]
mod lookup_test;
