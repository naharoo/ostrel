//! The enums of the outcome and status of a call, as the sdk names them. The wire carries each as a number;
//! the conversion is in this module and nowhere else.

use std::fmt;

use ostrel_gateway_proto::ostrel::gateway::v1 as wire;

/// What a call ended with, by the names of the spec's outcome catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OutcomeCode {
    Ok,
    AppError,
    Rejected,
    Throttled,
    Overloaded,
    NoResponders,
    Unavailable,
    ResponderLost,
    ResponderFailed,
    DeadlineExceeded,
    Cancelled,
    StreamInterrupted,
    Incomplete,
    IdempotencyConflict,
    ResultExpired,
    Internal,
}

/// Whether the op's handler ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Executed {
    /// The node said nothing readable about it, which a caller reads as it reads `Unknown`.
    Unspecified,
    No,
    Yes,
    Unknown,
}

/// Why a call was `REJECTED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RejectReason {
    /// The call was not rejected, or the node named a reason this sdk does not know.
    Unspecified,
    Unauthenticated,
    PermissionDenied,
    InvalidArgument,
    NotFound,
    PayloadTooLarge,
    Unsupported,
    PolicyInvalid,
    IncompatibleContract,
    SdkUnsupported,
}

/// Where a call stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CallState {
    Admitted,
    Waiting,
    Queued,
    Running,
    Backoff,
    Completed,
}

impl OutcomeCode {
    /// Nothing for a number that names no outcome, `OUTCOME_CODE_UNSPECIFIED` included.
    pub(crate) fn from_wire(value: i32) -> Option<Self> {
        Some(match wire::OutcomeCode::try_from(value).ok()? {
            wire::OutcomeCode::Unspecified => return None,
            wire::OutcomeCode::Ok => Self::Ok,
            wire::OutcomeCode::AppError => Self::AppError,
            wire::OutcomeCode::Rejected => Self::Rejected,
            wire::OutcomeCode::Throttled => Self::Throttled,
            wire::OutcomeCode::Overloaded => Self::Overloaded,
            wire::OutcomeCode::NoResponders => Self::NoResponders,
            wire::OutcomeCode::Unavailable => Self::Unavailable,
            wire::OutcomeCode::ResponderLost => Self::ResponderLost,
            wire::OutcomeCode::ResponderFailed => Self::ResponderFailed,
            wire::OutcomeCode::DeadlineExceeded => Self::DeadlineExceeded,
            wire::OutcomeCode::Cancelled => Self::Cancelled,
            wire::OutcomeCode::StreamInterrupted => Self::StreamInterrupted,
            wire::OutcomeCode::Incomplete => Self::Incomplete,
            wire::OutcomeCode::IdempotencyConflict => Self::IdempotencyConflict,
            wire::OutcomeCode::ResultExpired => Self::ResultExpired,
            wire::OutcomeCode::Internal => Self::Internal,
        })
    }

    /// The name the spec gives the code, such as `DEADLINE_EXCEEDED`.
    pub fn as_str_name(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::AppError => "APP_ERROR",
            Self::Rejected => "REJECTED",
            Self::Throttled => "THROTTLED",
            Self::Overloaded => "OVERLOADED",
            Self::NoResponders => "NO_RESPONDERS",
            Self::Unavailable => "UNAVAILABLE",
            Self::ResponderLost => "RESPONDER_LOST",
            Self::ResponderFailed => "RESPONDER_FAILED",
            Self::DeadlineExceeded => "DEADLINE_EXCEEDED",
            Self::Cancelled => "CANCELLED",
            Self::StreamInterrupted => "STREAM_INTERRUPTED",
            Self::Incomplete => "INCOMPLETE",
            Self::IdempotencyConflict => "IDEMPOTENCY_CONFLICT",
            Self::ResultExpired => "RESULT_EXPIRED",
            Self::Internal => "INTERNAL",
        }
    }
}

impl Executed {
    /// `Unspecified` for a number that names no value.
    pub(crate) fn from_wire(value: i32) -> Self {
        match wire::Executed::try_from(value) {
            Ok(wire::Executed::No) => Self::No,
            Ok(wire::Executed::Yes) => Self::Yes,
            Ok(wire::Executed::Unknown) => Self::Unknown,
            Ok(wire::Executed::Unspecified) | Err(_) => Self::Unspecified,
        }
    }

    /// The name the spec gives the value, such as `UNKNOWN`.
    pub fn as_str_name(self) -> &'static str {
        match self {
            Self::Unspecified => "EXECUTED_UNSPECIFIED",
            Self::No => "NO",
            Self::Yes => "YES",
            Self::Unknown => "UNKNOWN",
        }
    }
}

impl RejectReason {
    /// `Unspecified` for a number that names no reason.
    pub(crate) fn from_wire(value: i32) -> Self {
        match wire::RejectReason::try_from(value) {
            Ok(wire::RejectReason::Unauthenticated) => Self::Unauthenticated,
            Ok(wire::RejectReason::PermissionDenied) => Self::PermissionDenied,
            Ok(wire::RejectReason::InvalidArgument) => Self::InvalidArgument,
            Ok(wire::RejectReason::NotFound) => Self::NotFound,
            Ok(wire::RejectReason::PayloadTooLarge) => Self::PayloadTooLarge,
            Ok(wire::RejectReason::Unsupported) => Self::Unsupported,
            Ok(wire::RejectReason::PolicyInvalid) => Self::PolicyInvalid,
            Ok(wire::RejectReason::IncompatibleContract) => Self::IncompatibleContract,
            Ok(wire::RejectReason::SdkUnsupported) => Self::SdkUnsupported,
            Ok(wire::RejectReason::Unspecified) | Err(_) => Self::Unspecified,
        }
    }

    /// The name the spec gives the reason, such as `PAYLOAD_TOO_LARGE`.
    pub fn as_str_name(self) -> &'static str {
        match self {
            Self::Unspecified => "REJECT_REASON_UNSPECIFIED",
            Self::Unauthenticated => "UNAUTHENTICATED",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::NotFound => "NOT_FOUND",
            Self::PayloadTooLarge => "PAYLOAD_TOO_LARGE",
            Self::Unsupported => "UNSUPPORTED",
            Self::PolicyInvalid => "POLICY_INVALID",
            Self::IncompatibleContract => "INCOMPATIBLE_CONTRACT",
            Self::SdkUnsupported => "SDK_UNSUPPORTED",
        }
    }
}

impl CallState {
    /// Nothing for a number that names no state, `CALL_STATE_UNSPECIFIED` included.
    pub(crate) fn from_wire(value: i32) -> Option<Self> {
        Some(match wire::CallState::try_from(value).ok()? {
            wire::CallState::Unspecified => return None,
            wire::CallState::Admitted => Self::Admitted,
            wire::CallState::Waiting => Self::Waiting,
            wire::CallState::Queued => Self::Queued,
            wire::CallState::Running => Self::Running,
            wire::CallState::Backoff => Self::Backoff,
            wire::CallState::Completed => Self::Completed,
        })
    }

    /// The name the spec gives the state, such as `RUNNING`.
    pub fn as_str_name(self) -> &'static str {
        match self {
            Self::Admitted => "ADMITTED",
            Self::Waiting => "WAITING",
            Self::Queued => "QUEUED",
            Self::Running => "RUNNING",
            Self::Backoff => "BACKOFF",
            Self::Completed => "COMPLETED",
        }
    }
}

macro_rules! display_by_name {
    ($($enum:ty),*) => {
        $(impl fmt::Display for $enum {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str_name())
            }
        })*
    };
}

display_by_name!(OutcomeCode, Executed, RejectReason, CallState);

#[cfg(test)]
mod to_wire {
    use ostrel_gateway_proto::ostrel::gateway::v1 as wire;

    use super::{CallState, Executed, OutcomeCode, RejectReason};

    impl From<OutcomeCode> for i32 {
        fn from(code: OutcomeCode) -> Self {
            (match code {
                OutcomeCode::Ok => wire::OutcomeCode::Ok,
                OutcomeCode::AppError => wire::OutcomeCode::AppError,
                OutcomeCode::Rejected => wire::OutcomeCode::Rejected,
                OutcomeCode::Throttled => wire::OutcomeCode::Throttled,
                OutcomeCode::Overloaded => wire::OutcomeCode::Overloaded,
                OutcomeCode::NoResponders => wire::OutcomeCode::NoResponders,
                OutcomeCode::Unavailable => wire::OutcomeCode::Unavailable,
                OutcomeCode::ResponderLost => wire::OutcomeCode::ResponderLost,
                OutcomeCode::ResponderFailed => wire::OutcomeCode::ResponderFailed,
                OutcomeCode::DeadlineExceeded => wire::OutcomeCode::DeadlineExceeded,
                OutcomeCode::Cancelled => wire::OutcomeCode::Cancelled,
                OutcomeCode::StreamInterrupted => wire::OutcomeCode::StreamInterrupted,
                OutcomeCode::Incomplete => wire::OutcomeCode::Incomplete,
                OutcomeCode::IdempotencyConflict => wire::OutcomeCode::IdempotencyConflict,
                OutcomeCode::ResultExpired => wire::OutcomeCode::ResultExpired,
                OutcomeCode::Internal => wire::OutcomeCode::Internal,
            })
            .into()
        }
    }

    impl From<Executed> for i32 {
        fn from(executed: Executed) -> Self {
            (match executed {
                Executed::Unspecified => wire::Executed::Unspecified,
                Executed::No => wire::Executed::No,
                Executed::Yes => wire::Executed::Yes,
                Executed::Unknown => wire::Executed::Unknown,
            })
            .into()
        }
    }

    impl From<RejectReason> for i32 {
        fn from(reason: RejectReason) -> Self {
            (match reason {
                RejectReason::Unspecified => wire::RejectReason::Unspecified,
                RejectReason::Unauthenticated => wire::RejectReason::Unauthenticated,
                RejectReason::PermissionDenied => wire::RejectReason::PermissionDenied,
                RejectReason::InvalidArgument => wire::RejectReason::InvalidArgument,
                RejectReason::NotFound => wire::RejectReason::NotFound,
                RejectReason::PayloadTooLarge => wire::RejectReason::PayloadTooLarge,
                RejectReason::Unsupported => wire::RejectReason::Unsupported,
                RejectReason::PolicyInvalid => wire::RejectReason::PolicyInvalid,
                RejectReason::IncompatibleContract => wire::RejectReason::IncompatibleContract,
                RejectReason::SdkUnsupported => wire::RejectReason::SdkUnsupported,
            })
            .into()
        }
    }

    impl From<CallState> for i32 {
        fn from(state: CallState) -> Self {
            (match state {
                CallState::Admitted => wire::CallState::Admitted,
                CallState::Waiting => wire::CallState::Waiting,
                CallState::Queued => wire::CallState::Queued,
                CallState::Running => wire::CallState::Running,
                CallState::Backoff => wire::CallState::Backoff,
                CallState::Completed => wire::CallState::Completed,
            })
            .into()
        }
    }
}

#[cfg(test)]
#[path = "codes_test.rs"]
mod codes_test;
