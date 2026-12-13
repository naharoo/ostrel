//! The call context of a log line: the fields a node attaches to everything it logs while it works on a call.

use ostrel_proto::identifiers::{AttemptNumber, CallId, GroupName, OpId};
use ostrel_proto::ostrel::gateway::v1::{OutcomeCode, TraceContext};
use tracing::Span;
use tracing::field::{Empty, display};

use crate::admission::caller::Caller;
use crate::trace_context::TraceId;

/// The name of the span that carries the call context. Only the fields of spans of this name reach a log
/// line, so no other span can put a field there by accident.
pub const SPAN_NAME: &str = "call";

/// The field a log line drops where the config leaves the tenant out.
pub const TENANT: &str = "tenant";

/// Every field of the call context, which is all a call may add to a log line. A payload, a token and a
/// user attribute are not among them, so none can be logged through a call span.
pub const FIELDS: [&str; 8] = [
    "trace_id",
    "call_id",
    "op",
    "group",
    "attempt",
    "client_id",
    TENANT,
    "outcome",
];

/// The words a field name ends in when its value is never logged: a payload, or what authenticates.
/// A name matches whole, or as its last `_`-separated words, so that `client_secret` is redacted and
/// `payload_bytes` or `idempotency_key` is not.
const NEVER_LOGGED: [&str; 9] = [
    "payload",
    "token",
    "secret",
    "password",
    "authorization",
    "bearer",
    "credentials",
    "api_key",
    "private_key",
];

pub fn is_never_logged(name: &str) -> bool {
    NEVER_LOGGED.iter().any(|word| {
        name.strip_suffix(word)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('_'))
    })
}

pub const REDACTED: &str = "[redacted]";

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
    pub fn of(call_id: CallId) -> Self {
        Self {
            call_id,
            op: None,
            client_id: None,
            tenant: None,
            trace_id: None,
            group: None,
            attempt: None,
        }
    }

    #[must_use]
    pub fn op(mut self, op: &OpId) -> Self {
        self.op = Some(op.clone());
        self
    }

    #[must_use]
    pub fn caller(mut self, caller: &Caller) -> Self {
        self.client_id = Some(caller.client.id.clone());
        self.tenant = Some(caller.tenant.clone());
        self
    }

    /// The attributes of the user that `named` names, which a log line of the call carries.
    #[must_use]
    pub fn user_attributes(self, _user: &ostrel_auth::cel::Attributes, _named: &[String]) -> Self {
        self
    }

    /// The trace the caller put the call in. A `traceparent` that is not valid leaves the trace id out.
    #[must_use]
    pub fn trace(mut self, trace: &TraceContext) -> Self {
        self.trace_id = TraceId::from_traceparent(&trace.traceparent).ok();
        self
    }

    #[must_use]
    pub fn group(mut self, group: &GroupName) -> Self {
        self.group = Some(group.clone());
        self
    }

    #[must_use]
    pub fn attempt(mut self, attempt: AttemptNumber) -> Self {
        self.attempt = Some(attempt);
        self
    }

    /// The span a node enters, or instruments a future with, while it works on the call. The outcome is
    /// recorded on it later, once there is one.
    pub fn span(&self) -> Span {
        let span = tracing::info_span!(
            "call",
            call_id = %self.call_id,
            trace_id = Empty,
            op = Empty,
            group = Empty,
            attempt = Empty,
            client_id = Empty,
            tenant = Empty,
            outcome = Empty,
        );
        if let Some(trace_id) = &self.trace_id {
            span.record("trace_id", display(trace_id));
        }
        if let Some(op) = &self.op {
            span.record("op", display(op));
        }
        if let Some(group) = &self.group {
            span.record("group", display(group));
        }
        if let Some(attempt) = self.attempt {
            span.record("attempt", u64::from(attempt.get()));
        }
        if let Some(client_id) = &self.client_id {
            span.record("client_id", client_id.as_str());
        }
        if let Some(tenant) = &self.tenant {
            span.record("tenant", tenant.as_str());
        }
        span
    }
}

pub fn record_outcome(span: &Span, outcome: OutcomeCode) {
    span.record("outcome", outcome.as_str_name());
}

#[cfg(test)]
#[path = "call_log_test.rs"]
mod call_log_test;
