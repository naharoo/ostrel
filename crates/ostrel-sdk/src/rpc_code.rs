//! The status an rpc of the gateway ended with when it carried no outcome of a call.

use std::fmt;

/// The status of an rpc that ended without a `Final` frame: what a node writes (`UNAUTHENTICATED`,
/// `UNAVAILABLE`, `RESOURCE_EXHAUSTED`, `INVALID_ARGUMENT`, `NOT_FOUND`) and every other status a proxy
/// between the caller and the node may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RpcCode {
    Ok,
    Cancelled,
    Unknown,
    InvalidArgument,
    DeadlineExceeded,
    NotFound,
    AlreadyExists,
    PermissionDenied,
    ResourceExhausted,
    FailedPrecondition,
    Aborted,
    OutOfRange,
    Unimplemented,
    Internal,
    Unavailable,
    DataLoss,
    Unauthenticated,
}

impl RpcCode {
    /// The status a wire value stands for; a value no status has is `UNKNOWN`.
    pub fn from_wire(_value: i32) -> Self {
        Self::Unknown
    }

    pub fn to_wire(self) -> i32 {
        0
    }

    pub fn as_str_name(self) -> &'static str {
        ""
    }

    /// Whether an rpc the gateway refused with this status is worth another attempt.
    pub(crate) fn is_transient(self) -> bool {
        false
    }

    pub(crate) fn of(code: tonic::Code) -> Self {
        let _ = code;
        Self::Unknown
    }
}

impl fmt::Display for RpcCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str_name())
    }
}

#[cfg(test)]
#[path = "rpc_code_test.rs"]
mod rpc_code_test;
