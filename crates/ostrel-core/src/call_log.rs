//! The call context of a log line: the fields a node attaches to everything it logs while it works on a call.

use ostrel_proto::identifiers::{AttemptNumber, CallId, GroupName, OpId};
use ostrel_proto::ostrel::gateway::v1::{OutcomeCode, TraceContext};
use tracing::Span;

use crate::trace_context::TraceId;

/// The name of the span that carries the call context. Only the fields of spans of this name reach a log
/// line, so no other span can put a field there by accident.
pub const SPAN_NAME: &str = "call";

/// Every field of the call context, which is all a call may add to a log line. A payload, a token and a
/// user attribute are not among them, so none can be logged through a call span.
pub const FIELDS: [&str; 8] = [
    "trace_id",
    "call_id",
    "op",
    "group",
    "attempt",
    "client_id",
    "tenant",
    "outcome",
];

/// What a node knows of a call where it works on it. Everything but the call id is optional, because a
/// node works on a call from places that know no more than the id of what they were handed.
#[derive(Debug, Clone)]
pub struct CallLogContext {
    call_id: CallId,
    op: Option<OpId>,
    client_id: Option<String>,
    tenant: Option<String>,
    trace_id: Option<TraceId>,
    group: Option<GroupName>,
    attempt: Option<AttemptNumber>,
}

impl CallLogContext {
    pub fn of(_call_id: CallId) -> Self {
        unimplemented!()
    }

    #[must_use]
    pub fn op(self, _op: &OpId) -> Self {
        unimplemented!()
    }

    #[must_use]
    pub fn caller(self, _client_id: &str, _tenant: &str) -> Self {
        unimplemented!()
    }

    /// The trace the caller put the call in. A `traceparent` that is not valid leaves the trace id out.
    #[must_use]
    pub fn trace(self, _trace: &TraceContext) -> Self {
        unimplemented!()
    }

    #[must_use]
    pub fn group(self, _group: &GroupName) -> Self {
        unimplemented!()
    }

    #[must_use]
    pub fn attempt(self, _attempt: AttemptNumber) -> Self {
        unimplemented!()
    }

    /// The span a node enters, or instruments a future with, while it works on the call. The outcome is
    /// recorded on it later, once there is one.
    pub fn span(&self) -> Span {
        unimplemented!()
    }
}

/// Records the outcome a call, or one of its attempts, ended with on a call span.
pub fn record_outcome(_span: &Span, _outcome: OutcomeCode) {
    unimplemented!()
}

#[cfg(test)]
#[path = "call_log_test.rs"]
mod call_log_test;
