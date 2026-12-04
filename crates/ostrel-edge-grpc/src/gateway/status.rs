//! The refusals of the gateway protocol: the statuses an RPC answers with when no frame of a call can carry
//! the answer, and the frame fields a conversation parses before it has a call to answer about.

use std::fmt;

use ostrel_core::admission::rejection::Rejection;
use ostrel_core::cancellation::{CancelReason, CancelReasonError};
use ostrel_proto::identifiers::{CallId, IdError};
use ostrel_proto::ostrel::gateway::v1::RejectReason;
use tonic::{Code, Status};

/// A client frame the gateway protocol does not allow. It is the client's own mistake, never a call's
/// outcome, so it fails the RPC instead of ending it with a `Final` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolViolation {
    FirstFrameNotHeader,
    NoHeader,
    FrameAfterAccepted,
    NotACallId(IdError),
    ReasonNotAReason(CancelReasonError),
    NoSelector,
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
            Self::NotACallId(error) => write!(f, "the frame names no call: {error}"),
            Self::NoSelector => f.write_str("the cancel request names no call"),
            Self::ReasonNotAReason(error) => {
                write!(f, "the cancel reason is not one a call keeps: {error}")
            }
        }
    }
}

/// The call a frame names.
pub fn parse_call_id(call_id: &str) -> Result<CallId, ProtocolViolation> {
    call_id.parse().map_err(ProtocolViolation::NotACallId)
}

/// The reason a cancel frame gives.
pub fn parse_cancel_reason(reason: &str) -> Result<CancelReason, ProtocolViolation> {
    CancelReason::try_from(reason).map_err(ProtocolViolation::ReasonNotAReason)
}

/// The status of a refusal an RPC answers before, or instead of, the frames of a call. `Invoke` and `Attach`
/// carry a refusal of an admitted op in a `Final` frame and complete `OK` instead.
pub fn rejection_status(rejection: &Rejection) -> Status {
    Status::new(code_of(rejection.reason()), rejection.detail())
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
