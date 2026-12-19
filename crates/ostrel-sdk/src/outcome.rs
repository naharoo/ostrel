//! How a request-response call ends: the response, an error the op declares, or the outcome Ostrel decided —
//! which the sdk stands in for when no `Final` frame of the gateway ever reached the caller.

use std::fmt;
use std::time::Duration;

use ostrel_gateway_proto::detail_code::{INVALID_RESPONSE, UNDECLARED_ERROR};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Final, Outcome};

use crate::rpc_code::RpcCode;
use crate::token::TokenError;

pub use crate::codes::{Executed, OutcomeCode, RejectReason};

/// How a request-response call ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Completion {
    /// The op's response, as the responder encoded it.
    Response(Vec<u8>),
    /// An error the op declares, which a generated stub decodes into the op's own error type.
    Declared(DeclaredError),
    /// The call ended with no response.
    Failed(Failure),
}

impl Completion {
    /// What the `Final` frame of a call stream says the call ended with. The frame is the only place an
    /// outcome comes from, so this is the one home of the reading.
    pub(crate) fn of_final(frame: Final) -> Self {
        let Some(outcome) = frame.outcome else {
            return Self::violated(ProtocolViolation::FinalWithoutOutcome);
        };
        let Some(code) = OutcomeCode::from_wire(outcome.code) else {
            return Self::violated(ProtocolViolation::OutcomeUnreadable);
        };
        let executed = Executed::from_wire(outcome.executed);
        match code {
            OutcomeCode::Ok => Self::Response(frame.payload),
            OutcomeCode::AppError => match outcome.app_error {
                Some(declared) => Self::Declared(DeclaredError::of(declared, executed)),
                None => Self::violated(ProtocolViolation::AppErrorWithoutError),
            },
            OutcomeCode::Rejected
            | OutcomeCode::Throttled
            | OutcomeCode::Overloaded
            | OutcomeCode::NoResponders
            | OutcomeCode::Unavailable
            | OutcomeCode::ResponderLost
            | OutcomeCode::ResponderFailed
            | OutcomeCode::DeadlineExceeded
            | OutcomeCode::Cancelled
            | OutcomeCode::StreamInterrupted
            | OutcomeCode::Incomplete
            | OutcomeCode::IdempotencyConflict
            | OutcomeCode::ResultExpired
            | OutcomeCode::Internal => Self::Failed(Failure::of_outcome(code, &outcome)),
        }
    }

    fn violated(violation: ProtocolViolation) -> Self {
        Self::Failed(Failure::interrupted(Interruption::Protocol(violation)))
    }
}

/// An error an op declares, as the responder reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredError {
    type_name: String,
    payload: Vec<u8>,
    retryable: bool,
    message: String,
    executed: Executed,
}

impl DeclaredError {
    /// The fully-qualified protobuf type of the error, which a generated stub matches to decode the payload.
    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Whether the responder marked the error worth another attempt.
    pub fn is_retryable(&self) -> bool {
        self.retryable
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the op's handler ran, as the outcome of the call said: a retryable error the handler vouched
    /// committed nothing is not executed.
    pub fn executed(&self) -> Executed {
        self.executed
    }

    /// The op's own error type `error`, decoded from this one, with what the wire carried beside it.
    pub fn declared<E>(&self, error: E) -> Declared<E> {
        Declared::new(error, self.retryable, self.message.clone(), self.executed)
    }

    fn of(error: AppError, executed: Executed) -> Self {
        Self {
            type_name: error.r#type,
            payload: error.payload,
            retryable: error.retryable,
            message: error.message,
            executed,
        }
    }
}

/// An error an op declares, decoded into the op's own error type `E`, with what the wire carried beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared<E> {
    error: E,
    retryable: bool,
    message: String,
    executed: Executed,
}

impl<E> Declared<E> {
    pub fn new(error: E, retryable: bool, message: String, executed: Executed) -> Self {
        Self {
            error,
            retryable,
            message,
            executed,
        }
    }

    /// The op's own error, the union of the errors it declares.
    pub fn error(&self) -> &E {
        &self.error
    }

    pub fn into_error(self) -> E {
        self.error
    }

    /// Whether the responder marked the error worth another attempt.
    pub fn is_retryable(&self) -> bool {
        self.retryable
    }

    /// The message the responder gave the error, after the node sanitized it; empty when it gave none.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the op's handler ran, as the outcome of the call said.
    pub fn executed(&self) -> Executed {
        self.executed
    }
}

impl<E: fmt::Display> fmt::Display for Declared<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

/// How a call ended without a response: the outcome it carries, and what the sdk stood in for Ostrel with
/// when no `Final` frame decided it.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    code: OutcomeCode,
    executed: Executed,
    reject_reason: RejectReason,
    detail: String,
    detail_code: String,
    attempts: u32,
    retry_after: Option<Duration>,
    interruption: Option<Interruption>,
}

impl Failure {
    pub fn code(&self) -> OutcomeCode {
        self.code
    }

    /// Whether the op's handler ran, which decides whether the caller may repeat the call.
    pub fn executed(&self) -> Executed {
        self.executed
    }

    /// Why a `REJECTED` call was refused; `REJECT_REASON_UNSPECIFIED` for every other outcome.
    pub fn reject_reason(&self) -> RejectReason {
        self.reject_reason
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// The spec's stable name for what happened, such as `ATTEMPT_TIMEOUT`; empty when the outcome has none.
    pub fn detail_code(&self) -> &str {
        &self.detail_code
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// How long a `THROTTLED` caller should wait before calling again.
    pub fn retry_after(&self) -> Option<Duration> {
        self.retry_after
    }

    /// What the sdk stood in for Ostrel with; nothing when a `Final` frame of the gateway decided the call.
    pub fn interruption(&self) -> Option<&Interruption> {
        self.interruption.as_ref()
    }

    /// This failure when it claims that no sending of the call reached a node, as an earlier submission that
    /// may have been written to one does not allow: the same break, with the execution unknown.
    pub(crate) fn without_proof_of_nothing_written(self) -> Self {
        if let Some(Interruption::BeforeAccepted {
            cause: StreamBroken::NeverWritten { message },
        }) = &self.interruption
        {
            return Self::interrupted(Interruption::BeforeAccepted {
                cause: StreamBroken::Rpc {
                    code: RpcCode::Unavailable,
                    message: message.clone(),
                },
            });
        }
        self
    }

    fn of_outcome(code: OutcomeCode, outcome: &Outcome) -> Self {
        Self {
            code,
            executed: Executed::from_wire(outcome.executed),
            reject_reason: RejectReason::from_wire(outcome.reject_reason),
            detail: outcome.detail.clone(),
            detail_code: outcome.detail_code.clone(),
            attempts: outcome.attempts,
            retry_after: outcome
                .retry_after
                .and_then(|wait| Duration::try_from(wait).ok()),
            interruption: None,
        }
    }

    /// The failure the sdk reports when no `Final` frame of the gateway reached the caller, or when the sdk
    /// stands in for a call it never sent or a result it cannot read. This is the one home of what a caller
    /// may conclude from each interruption, the execution above all.
    pub fn interrupted(interruption: Interruption) -> Self {
        let (code, executed, reject_reason, detail_code) = match &interruption {
            Interruption::BeforeAccepted {
                cause: StreamBroken::NeverWritten { .. },
            } => (
                OutcomeCode::Unavailable,
                Executed::No,
                RejectReason::Unspecified,
                "",
            ),
            Interruption::BeforeAccepted { .. }
            | Interruption::Reattach { .. }
            | Interruption::AttachUnauthenticated { .. } => (
                OutcomeCode::Unavailable,
                Executed::Unknown,
                RejectReason::Unspecified,
                "",
            ),
            Interruption::StreamLost { .. } => (
                OutcomeCode::StreamInterrupted,
                Executed::Unknown,
                RejectReason::Unspecified,
                "",
            ),
            Interruption::DeadlinePassed => (
                OutcomeCode::DeadlineExceeded,
                Executed::Unknown,
                RejectReason::Unspecified,
                "",
            ),
            Interruption::Protocol(_) => (
                OutcomeCode::Internal,
                Executed::Unknown,
                RejectReason::Unspecified,
                "",
            ),
            Interruption::Unauthenticated { .. } => (
                OutcomeCode::Rejected,
                Executed::No,
                RejectReason::Unauthenticated,
                "",
            ),
            Interruption::InvalidRequest { .. } => (
                OutcomeCode::Rejected,
                Executed::No,
                RejectReason::InvalidArgument,
                "",
            ),
            Interruption::UnreadableResponse { executed, .. } => (
                OutcomeCode::Internal,
                *executed,
                RejectReason::Unspecified,
                INVALID_RESPONSE,
            ),
            Interruption::UndeclaredError { executed, .. } => (
                OutcomeCode::ResponderFailed,
                *executed,
                RejectReason::Unspecified,
                UNDECLARED_ERROR,
            ),
        };
        Self {
            code,
            executed,
            reject_reason,
            detail: flattened(&interruption),
            detail_code: detail_code.to_owned(),
            attempts: 0,
            retry_after: None,
            interruption: Some(interruption),
        }
    }
}

/// An error and its causes as one line, for the `detail` of a failure whose outcome no frame of the gateway
/// carried.
fn flattened(error: &(dyn std::error::Error + 'static)) -> String {
    std::iter::successors(Some(error), |level| level.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// A failure says its own level: the code and the execution, and the detail the gateway gave. What the sdk
/// stood in for is its source, which a chain prints after it.
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code.as_str_name();
        let executed = self.executed.as_str_name();
        if self.detail.is_empty() || self.interruption.is_some() {
            return write!(f, "the call ended {code}, executed {executed}");
        }
        write!(
            f,
            "the call ended {code}, executed {executed}: {}",
            self.detail
        )
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.interruption
            .as_ref()
            .map(|interruption| interruption as &(dyn std::error::Error + 'static))
    }
}

/// What the sdk stood in for: the `Final` frame the gateway never sent, or the call or result it could not
/// pass on. Each message says its own level; the cause of an interruption is its source.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Interruption {
    #[error(
        "the call's stream broke before Ostrel accepted the call, which may have admitted it already"
    )]
    BeforeAccepted {
        #[source]
        cause: StreamBroken,
    },
    #[error("the sdk could not re-attach to the accepted call")]
    Reattach {
        #[source]
        cause: StreamBroken,
    },
    #[error("the call's deadline passed while the sdk was re-attaching to it")]
    DeadlinePassed,
    #[error("the gateway broke the call protocol")]
    Protocol(#[source] ProtocolViolation),
    #[error("the caller has no access token")]
    Unauthenticated {
        #[source]
        cause: TokenError,
    },
    /// A caller that has no token cannot attach to a call Ostrel accepted, so what the call did stays unknown.
    #[error("the sdk could not attach to the accepted call: the caller has no access token")]
    AttachUnauthenticated {
        #[source]
        cause: TokenError,
    },
    #[error("the sdk refused the request before sending it: {detail}")]
    InvalidRequest { detail: String },
    /// The stream of a streaming call broke after Ostrel accepted it. A stream is never re-attached or
    /// resubmitted, so the call is over and what the handler did stays unknown.
    #[error("the call's stream broke, and a streaming call is never recovered")]
    StreamLost {
        #[source]
        cause: StreamBroken,
    },
    /// The responder's handler returned a result, a response or an error the op declares, whose payload the
    /// caller's revision of the contract cannot decode. `reason` is the decoder's own message: the sdk
    /// carries payloads as bytes and has no codec to take an error from. `executed` is the execution the
    /// outcome carried, which no reading of the payload changes.
    #[error("the result the responder sent cannot be read: {reason}")]
    UnreadableResponse { reason: String, executed: Executed },
    #[error("the responder reported `{type_name}`, which the op does not declare")]
    UndeclaredError {
        type_name: String,
        executed: Executed,
    },
}

/// Why a call's stream carries no more frames, with no outcome of the call on it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StreamBroken {
    #[error("the gateway ended the call's stream {code:?}: {message}")]
    Rpc { code: RpcCode, message: String },
    #[error("no node answered within the time an attempt is given")]
    NoNodeAnswered,
    /// Every sending of the call was proven never written: the connection could not be made, was closed, or
    /// the node reset the stream `REFUSED_STREAM`. No node can have run the call.
    #[error("no sending of the call reached a node: {message}")]
    NeverWritten { message: String },
    #[error("the gateway closed the call's stream without a final frame")]
    Closed,
    #[error(
        "the call's stream carried no frame for {}s, so the gateway serving it is gone",
        without_a_frame.as_secs()
    )]
    Silent { without_a_frame: Duration },
    #[error("the node serving the call moved it elsewhere: {reason}")]
    Moved { reason: String },
}

/// How the gateway's frames fail to form a request-response call a caller can follow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProtocolViolation {
    #[error("a server frame of the call's stream carries no frame")]
    EmptyFrame,
    #[error("the call's stream carried {frame}, which a call of its kind is never sent")]
    UnexpectedFrame { frame: ServerFrameKind },
    #[error("the call's stream carried {frame} before Ostrel accepted the call")]
    BeforeAccepted { frame: ServerFrameKind },
    #[error("the call reports progress of {percent} percent, which is more than a hundred")]
    ProgressOutOfRange { percent: u32 },
    #[error("the branch `{group}` of the call carries no outcome")]
    BranchWithoutOutcome { group: String },
    #[error("one stream of the call carried the branch `{group}` twice")]
    BranchRepeated { group: String },
    #[error("a stream of the call carried the branch `{group}` with another result than before")]
    BranchChanged { group: String },
    #[error("the call's stream carried the branch `{group}`, which its final frame does not list")]
    BranchNotInFinal { group: String },
    #[error("the call's final frame lists the branch `{group}` with another result than its frame")]
    BranchDiffersFromFinal { group: String },
    #[error("the final frame of a call that answers in items carries a payload")]
    PayloadOnAStreamEnd,
    #[error("the gateway accepted the call twice")]
    AcceptedTwice,
    #[error("the gateway accepted the call after it sent a branch of it")]
    AcceptedAfterBranch,
    #[error("the gateway attached the caller to `{call_id}`, which is another call")]
    AttachedAnotherCall { call_id: String },
    #[error("the call's stream completed the call before Ostrel accepted it")]
    CompletedBeforeAccepted,
    #[error("the call `{call_id}` the gateway accepted is no call id")]
    AcceptedNotACallId { call_id: String },
    #[error("the call the gateway accepted carries no deadline")]
    AcceptedWithoutDeadline,
    #[error("the deadline of the call the gateway accepted is no point in time")]
    AcceptedDeadlineNotATime,
    #[error("its final frame carries no outcome")]
    FinalWithoutOutcome,
    #[error("its final frame reports an error the op declares and no error")]
    AppErrorWithoutError,
    #[error("its final frame reports an outcome this sdk cannot read")]
    OutcomeUnreadable,
    #[error("the gateway reports the status of a call whose id `{call_id}` is no call id")]
    StatusCallNotACallId { call_id: String },
    #[error("the call `{op}` the gateway reports the status of is of no op id")]
    StatusOpNotAnOpId { op: String },
    #[error("the deadline of the call the gateway reports the status of is no point in time")]
    StatusDeadlineNotATime,
    #[error("the gateway reports a call in a state this sdk cannot read")]
    StatusStateUnreadable,
}

/// The kinds of server frame a call stream carries, so a frame out of place can be named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ServerFrameKind {
    Accepted,
    Item,
    Credits,
    Progress,
    Branch,
    Final,
    Moved,
    Keepalive,
}

impl ServerFrameKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "an accepted call",
            Self::Item => "an item",
            Self::Credits => "credits",
            Self::Progress => "progress",
            Self::Branch => "a branch result",
            Self::Final => "a final frame",
            Self::Moved => "a moved call",
            Self::Keepalive => "a keepalive",
        }
    }
}

impl fmt::Display for ServerFrameKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a call of a generated stub did not answer with its response: an error the op declares, decoded into
/// the op's own error type, or the outcome Ostrel ended the call with.
#[derive(Debug, thiserror::Error)]
pub enum CallError<E> {
    #[error("the op reported an error it declares: {0}")]
    App(Declared<E>),
    #[error(transparent)]
    Ostrel(Failure),
}

impl<E> CallError<E> {
    /// Whether the op's handler ran, as the outcome of the call said.
    pub fn executed(&self) -> Executed {
        match self {
            Self::App(declared) => declared.executed(),
            Self::Ostrel(failure) => failure.executed(),
        }
    }
}

#[cfg(test)]
#[path = "outcome_test.rs"]
mod outcome_test;
