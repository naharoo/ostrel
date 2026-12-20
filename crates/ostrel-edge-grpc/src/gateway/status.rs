//! The refusals of the gateway protocol: the statuses an RPC answers with when no frame of a call can carry
//! the answer, and the frame fields a conversation parses before it has a call to answer about.

use std::fmt;

use ostrel_core::admission::rejection::Rejection;
use ostrel_core::cancellation::{CancelReason, CancelReasonError};
use ostrel_core::responders::InvalidProgressReport;
use ostrel_core::sdk_support::SdkError;
use ostrel_core::stream_writer::WriteRefused;
use ostrel_gateway_proto::identifiers::{
    AttemptNumberError, CallId, GroupNameError, IdError, OpId, OpIdError,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, RejectReason};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::{Code, Status};

/// What a client gets instead of anything the node knows about a record or a write it could not read or
/// carry out; the node logs the rest with the call or the Session it was about.
pub const INTERNAL_DETAIL: &str = "internal error";

/// The metadata key a refusal of a unary RPC carries the detail code of its rejection in.
pub const DETAIL_CODE: &str = "ostrel-detail-code";

/// A client frame the gateway protocol does not allow. It is the client's own mistake, never a call's
/// outcome, so it fails the RPC instead of ending it with a `Final` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolViolation {
    FirstFrameNotHeader,
    NoHeader,
    FrameAfterAccepted,
    /// An item, a credit grant or a half-close for a direction the call's exchange pattern does not have.
    StreamFrameNotTaken,
    /// An item, a credit grant or a half-close of a Responder for an attempt that is no stream of its Session.
    NotAStreamOfTheSession,
    /// An item, a credit grant or a half-close of a Responder for a direction the call's exchange pattern does
    /// not have.
    StreamFrameNotServed,
    NotACallId(IdError),
    ReasonNotAReason(CancelReasonError),
    NoSelector,
    NotAnOpId(OpIdError),
    NotAnExpectedOpId(OpIdError),
    FirstFrameNotHello,
    NoHello,
    FrameBeforeWelcome,
    SecondHello,
    /// A `Register` after the Session's `Drain`.
    RegisterAfterDrain,
    NoSessionFrame,
    /// The `Hello` and the `ostrel-sdk` metadata of one Session name two SDKs.
    SdkDisagrees {
        hello: String,
        metadata: String,
    },
    MetadataNamesNoSdk {
        hello: String,
    },
    HelloNamesNoSdk(SdkError),
    /// The `Hello` names another protocol than the one the node serves, or none.
    UnservedProtocol {
        named: String,
    },
    NoAttempt,
    NotAnAttempt(AttemptRefError),
    NotARegistration(IdError),
    NoResult,
    NotAProgressReport(InvalidProgressReport),
}

/// The status a stream ends with when the entry its client sent was not taken into its channel. Only the
/// client's own mistakes say what they were: a Backend that failed is not the client's to know.
pub fn refused_write(refused: &WriteRefused) -> Status {
    match refused {
        WriteRefused::NoCredit => Status::resource_exhausted(refused.to_string()),
        WriteRefused::OutOfOrder => Status::invalid_argument(refused.to_string()),
        WriteRefused::Closed => Status::failed_precondition(refused.to_string()),
        WriteRefused::Backend(_) => Status::unavailable("the entry could not be stored"),
        WriteRefused::Sealing(_) => Status::unavailable("the item could not be sealed"),
    }
}

/// Why the attempt a Session frame names is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AttemptRefError {
    #[error(transparent)]
    NotACallId(IdError),
    #[error(transparent)]
    NotABranch(GroupNameError),
    #[error(transparent)]
    NotAnAttemptNumber(AttemptNumberError),
}

impl ProtocolViolation {
    pub fn status(&self) -> Status {
        Status::invalid_argument(self.to_string())
    }
}

impl fmt::Display for ProtocolViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FirstFrameNotHeader => {
                f.write_str("the first frame of a call stream must be its header")
            }
            Self::NoHeader => f.write_str("the call stream ended before its header frame"),
            Self::FrameAfterAccepted => f.write_str(
                "an accepted request-response call takes only a cancel or a detach frame",
            ),
            Self::StreamFrameNotTaken => f.write_str(
                "the exchange pattern of the call takes no such item, credit or half-close frame from its caller",
            ),
            Self::NotAStreamOfTheSession => {
                f.write_str("a stream frame names an attempt that is not a stream this Session holds")
            }
            Self::StreamFrameNotServed => f.write_str(
                "the exchange pattern of the call takes no such item, credit or half-close frame from its responder",
            ),
            Self::NotACallId(error) => write!(f, "the frame names no call: {error}"),
            Self::NoSelector => f.write_str("the cancel request names no call"),
            Self::NotAnOpId(error) => {
                write!(f, "the op of a key selector is not an op id: {error}")
            }
            Self::NotAnExpectedOpId(error) => {
                write!(f, "the op an attach expects is not an op id: {error}")
            }
            Self::ReasonNotAReason(error) => {
                write!(f, "the cancel reason is not one a call keeps: {error}")
            }
            Self::FirstFrameNotHello => {
                f.write_str("the first frame of a session must be its hello")
            }
            Self::NoHello => f.write_str("the session stream ended before its hello frame"),
            Self::FrameBeforeWelcome => f.write_str("a session sends no frame before its welcome"),
            Self::SecondHello => f.write_str("a session is opened by one hello"),
            Self::RegisterAfterDrain => {
                f.write_str("a session registers nothing once it has sent its drain")
            }
            Self::NoSessionFrame => f.write_str("the session frame carries no frame"),
            Self::SdkDisagrees { hello, metadata } => write!(
                f,
                "the hello names the sdk {hello} and the ostrel-sdk metadata names {metadata}"
            ),
            Self::MetadataNamesNoSdk { hello } => write!(
                f,
                "the hello names the sdk {hello} and the ostrel-sdk metadata names none"
            ),
            Self::HelloNamesNoSdk(error) => {
                write!(f, "the hello does not name an sdk: {error}")
            }
            Self::UnservedProtocol { named } => write!(
                f,
                "the hello names the protocol {named:?} and this node serves {:?}",
                crate::gateway::session::hello::PROTOCOL
            ),
            Self::NoAttempt => f.write_str("the frame names no attempt"),
            Self::NotAnAttempt(error) => write!(f, "the frame names no attempt: {error}"),
            Self::NotARegistration(error) => {
                write!(f, "the frame names no registration: {error}")
            }
            Self::NoResult => f.write_str("the result frame carries no result"),
            Self::NotAProgressReport(error) => {
                write!(
                    f,
                    "the progress report of the heartbeat is not one: {error}"
                )
            }
        }
    }
}

/// The call a frame names.
pub fn parse_call_id(call_id: &str) -> Result<CallId, ProtocolViolation> {
    call_id.parse().map_err(ProtocolViolation::NotACallId)
}

/// The op an attach expects its call to be of; none when the header names none.
pub fn parse_expected_op(op: &str) -> Result<Option<OpId>, ProtocolViolation> {
    if op.is_empty() {
        return Ok(None);
    }
    op.parse()
        .map(Some)
        .map_err(ProtocolViolation::NotAnExpectedOpId)
}

/// The reason a cancel frame gives.
pub fn parse_cancel_reason(reason: &str) -> Result<CancelReason, ProtocolViolation> {
    CancelReason::try_from(reason).map_err(ProtocolViolation::ReasonNotAReason)
}

/// The status of a refusal an RPC answers before, or instead of, the frames of a call. `Invoke` and `Attach`
/// carry a refusal of an admitted op in a `Final` frame and complete `OK` instead.
pub fn rejection_status(rejection: &Rejection) -> Status {
    refusal_status(
        rejection.reason(),
        rejection.detail(),
        rejection.detail_code(),
    )
}

/// The status of a refusal the core answered as an outcome, which carries the same detail code
/// [`rejection_status`] does.
pub fn outcome_status(outcome: &Outcome) -> Status {
    refusal_status(
        outcome.reject_reason(),
        outcome.detail.clone(),
        &outcome.detail_code,
    )
}

fn refusal_status(reason: RejectReason, detail: String, detail_code: &str) -> Status {
    let mut status = Status::new(code_of(reason), detail);
    if !detail_code.is_empty()
        && let Ok(value) = detail_code.parse::<MetadataValue<Ascii>>()
    {
        status.metadata_mut().insert(DETAIL_CODE, value);
    }
    status
}

/// The status code of a reject reason.
pub fn code_of(reason: RejectReason) -> Code {
    match reason {
        RejectReason::Unauthenticated => Code::Unauthenticated,
        RejectReason::PermissionDenied => Code::PermissionDenied,
        RejectReason::InvalidArgument => Code::InvalidArgument,
        RejectReason::NotFound => Code::NotFound,
        RejectReason::PayloadTooLarge => Code::ResourceExhausted,
        RejectReason::Unsupported => Code::Unimplemented,
        RejectReason::PolicyInvalid
        | RejectReason::IncompatibleContract
        | RejectReason::SdkUnsupported => Code::FailedPrecondition,
        // No refusal of this node carries it, and a node that answered one would say nothing a caller could
        // act on.
        RejectReason::Unspecified => Code::Internal,
    }
}

#[cfg(test)]
#[path = "status_test.rs"]
mod status_test;
