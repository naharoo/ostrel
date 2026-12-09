//! The enums of the outcome and status of a call, as the sdk names them. The wire carries each as a number;
//! the conversion is in this module and nowhere else.

use std::fmt;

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
    pub(crate) fn from_wire(_value: i32) -> Option<Self> {
        None
    }

    /// The name the spec gives the code, such as `DEADLINE_EXCEEDED`.
    pub fn name(self) -> &'static str {
        ""
    }
}

impl Executed {
    pub(crate) fn from_wire(_value: i32) -> Self {
        Self::Unspecified
    }

    /// The name the spec gives the value, such as `UNKNOWN`.
    pub fn name(self) -> &'static str {
        ""
    }
}

impl RejectReason {
    pub(crate) fn from_wire(_value: i32) -> Self {
        Self::Unspecified
    }

    /// The name the spec gives the reason, such as `PAYLOAD_TOO_LARGE`.
    pub fn name(self) -> &'static str {
        ""
    }
}

impl CallState {
    /// Nothing for a number that names no state, `CALL_STATE_UNSPECIFIED` included.
    pub(crate) fn from_wire(_value: i32) -> Option<Self> {
        None
    }

    /// The name the spec gives the state, such as `RUNNING`.
    pub fn name(self) -> &'static str {
        ""
    }
}

macro_rules! display_by_name {
    ($($enum:ty),*) => {
        $(impl fmt::Display for $enum {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        })*
    };
}

display_by_name!(OutcomeCode, Executed, RejectReason, CallState);

#[cfg(test)]
#[path = "codes_test.rs"]
mod codes_test;
