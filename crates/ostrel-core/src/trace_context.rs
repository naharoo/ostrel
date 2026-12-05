//! The W3C trace context a caller sends with a call, as far as a node's logs need it.

use std::fmt;

/// The id of the trace a call belongs to: 16 bytes that are not all zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TraceId([u8; 16]);

/// Why a `traceparent` is not one a node may use. A node that cannot use it starts no trace of its own
/// from it: the call simply has no trace id in its logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TraceParentError {
    #[error("a traceparent has the four fields version, trace id, parent id and flags")]
    Shape,
    #[error("the traceparent version is not two lowercase hex digits below ff")]
    Version,
    #[error("the trace id is not 32 lowercase hex digits that are not all zero")]
    TraceId,
    #[error("the parent id is not 16 lowercase hex digits that are not all zero")]
    ParentId,
    #[error("the trace flags are not two lowercase hex digits")]
    Flags,
}

impl TraceId {
    /// The trace id of a `traceparent` header value, as the W3C trace context validates it.
    pub fn from_traceparent(_traceparent: &str) -> Result<Self, TraceParentError> {
        unimplemented!()
    }
}

impl fmt::Display for TraceId {
    fn fmt(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        unimplemented!()
    }
}

#[cfg(test)]
#[path = "trace_context_test.rs"]
mod trace_context_test;
