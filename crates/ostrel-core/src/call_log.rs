//! The call context of a log line: the fields a node attaches to everything it logs while it works on a call.

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_backend::types::{CallRecord, SpanId};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{OutcomeCode, TraceContext};
use tracing::Span;
use tracing::field::{Empty, display};

use crate::admission::AdmittedCall;
use crate::admission::caller::Caller;
use crate::trace_context::{TraceId, TraceParent};

/// The name of the span that carries the call context. Only the fields of spans of this name reach a log
/// line, so no other span can put a field there by accident.
pub const SPAN_NAME: &str = "call";

/// The field a log line drops where the config leaves the tenant out.
pub const TENANT: &str = "tenant";

/// The field that holds, as a JSON object, the attributes of the call's user that `log_user_attributes` names,
/// and nothing else of the user. A line of the log writes each as `user.<name>`.
pub const USER_ATTRIBUTES: &str = "user_attributes";

/// Every field of the call context, which is all a call may add to a log line. A payload and a token are not
/// among them, and the attributes of the user are only those `log_user_attributes` names, which the log writer
/// holds to the same never-logged rule and the same length limit as any value of a token.
pub const FIELDS: [&str; 10] = [
    "trace_id",
    "span_id",
    "call_id",
    "op",
    "group",
    "attempt",
    "client_id",
    TENANT,
    "outcome",
    USER_ATTRIBUTES,
];

pub use ostrel_config::is_never_logged;

pub const REDACTED: &str = "[redacted]";

/// What a line or a span shows where it left out the rest of a value.
pub const CUT_MARK: &str = "…";

/// The most entries of a list attribute of a user that a line or a span shows.
pub const MAX_LOGGED_LIST_ENTRIES: usize = 16;

/// A text of a user as a line or a span shows it: cut to the length of a value a token chose, with a mark where
/// something was left out.
pub fn cut_text(text: &str) -> String {
    let mut characters = text.chars();
    let mut shown: String = characters
        .by_ref()
        .take(ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS)
        .collect();
    if characters.next().is_some() {
        shown.push_str(CUT_MARK);
    }
    shown
}

/// A list of a user as a line or a span shows it: its first [`MAX_LOGGED_LIST_ENTRIES`] entries, each as
/// `cut_entry` shows it, and `mark()` after them where entries were left out.
pub fn cut_list<T, U>(
    entries: impl ExactSizeIterator<Item = T>,
    cut_entry: impl FnMut(T) -> U,
    mark: impl FnOnce() -> U,
) -> Vec<U> {
    let left_out = entries.len() > MAX_LOGGED_LIST_ENTRIES;
    let mut shown: Vec<U> = entries
        .take(MAX_LOGGED_LIST_ENTRIES)
        .map(cut_entry)
        .collect();
    if left_out {
        shown.push(mark());
    }
    shown
}

/// The trace of a call as its admission stored it, and the id of the call's own span in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogTrace {
    pub trace_id: TraceId,
    pub call_span: SpanId,
}

impl LogTrace {
    /// The trace a record keeps its call in, and the call's own span in it: none where the record keeps no
    /// usable trace.
    pub fn of_record(record: &CallRecord) -> Option<Self> {
        let stored = record.init.trace.as_ref()?;
        Some(Self {
            trace_id: TraceId::from_traceparent(&stored.traceparent).ok()?,
            call_span: record.span_id,
        })
    }
}

/// What a node knows of a call where it works on it. Everything but the call id is optional, because a
/// node works on a call from places that know no more than the id of what they were handed.
#[derive(Debug, Clone)]
pub struct CallLogContext {
    call_id: CallId,
    op: Option<OpId>,
    client_id: Option<String>,
    tenant: Option<String>,
    trace_id: Option<TraceId>,
    call_span: Option<SpanId>,
    attempt_span: Option<SpanId>,
    group: Option<GroupName>,
    attempt: Option<AttemptNumber>,
    user_attributes: Option<String>,
}

impl CallLogContext {
    /// The context of attempt `attempt` of the call `record` holds: its client, tenant and op, the trace of the
    /// call and the span of the attempt where the record has them.
    pub fn of_attempt(record: &CallRecord, attempt: &AttemptRef) -> Self {
        let mut context = Self::of(attempt.call_id)
            .attempt(attempt.attempt)
            .client(&record.init.client_id, &record.init.tenant);
        if let Ok(op) = record.init.op_id.parse::<OpId>() {
            context = context.op(&op);
        }
        if let Some(trace) = LogTrace::of_record(record) {
            context = context.in_call_trace(&trace);
            if let Some(span) = record
                .branches
                .iter()
                .find(|branch| branch.branch == attempt.branch)
                .and_then(|branch| branch.span_id_of(attempt.attempt))
            {
                context = context.attempt_span(span);
            }
        }
        context
    }

    pub fn of(call_id: CallId) -> Self {
        Self {
            call_id,
            op: None,
            client_id: None,
            tenant: None,
            trace_id: None,
            call_span: None,
            attempt_span: None,
            group: None,
            attempt: None,
            user_attributes: None,
        }
    }

    /// The context of a call an admission answered: the call, its op, and its trace where it has one.
    pub fn of_admitted(admitted: &AdmittedCall) -> Self {
        let context = Self::of(admitted.call_id).op(&admitted.op);
        match &admitted.log_trace {
            Some(trace) => context.in_call_trace(trace),
            None => context,
        }
    }

    #[must_use]
    pub fn op(mut self, op: &OpId) -> Self {
        self.op = Some(op.clone());
        self
    }

    #[must_use]
    pub fn caller(self, caller: &Caller) -> Self {
        self.client(&caller.client.id, &caller.tenant)
    }

    /// The client and the tenant of a call a record says made it.
    #[must_use]
    pub fn client(mut self, client_id: &str, tenant: &str) -> Self {
        self.client_id = Some(client_id.to_owned());
        self.tenant = Some(tenant.to_owned()).filter(|tenant| !tenant.is_empty());
        self
    }

    /// The attributes of the user that `named` names, which a log line of the call carries.
    #[must_use]
    pub fn user_attributes(mut self, user: &Attributes, named: &[String]) -> Self {
        let chosen: serde_json::Map<String, serde_json::Value> = named
            .iter()
            .filter_map(|name| Some((name.clone(), attribute_json(user.get(name)?))))
            .collect();
        self.user_attributes =
            (!chosen.is_empty()).then(|| serde_json::Value::Object(chosen).to_string());
        self
    }

    /// The trace the call is in and the span of the call itself, which the lines of the call carry.
    #[must_use]
    pub fn in_call_trace(mut self, trace: &LogTrace) -> Self {
        self.trace_id = Some(trace.trace_id);
        self.call_span = Some(trace.call_span);
        self
    }

    /// The trace an invocation carries and the attempt span it names as its parent, which the lines of that
    /// attempt carry. A context that is not valid leaves both out.
    #[must_use]
    pub fn attempt_trace(mut self, invocation: &TraceContext) -> Self {
        if let Ok(parsed) = TraceParent::parse(&invocation.traceparent) {
            self.trace_id = Some(parsed.trace_id);
            self.attempt_span = Some(parsed.parent_id);
        }
        self
    }

    /// The span of the attempt the lines belong to, in the trace the context already has.
    #[must_use]
    pub fn attempt_span(mut self, span: SpanId) -> Self {
        self.attempt_span = Some(span);
        self
    }

    /// The span a line belongs to: the attempt's where the line is of an attempt, else the call's, and none
    /// where the line carries no trace.
    fn logged_span(&self) -> Option<SpanId> {
        self.trace_id?;
        self.attempt_span.or(self.call_span)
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
            span_id = Empty,
            op = Empty,
            group = Empty,
            attempt = Empty,
            client_id = Empty,
            tenant = Empty,
            outcome = Empty,
            user_attributes = Empty,
        );
        if let Some(trace_id) = &self.trace_id {
            span.record("trace_id", display(trace_id));
        }
        if let Some(span_id) = self.logged_span() {
            span.record("span_id", display(span_id));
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
        if let Some(attributes) = &self.user_attributes {
            span.record(USER_ATTRIBUTES, attributes.as_str());
        }
        span
    }
}

fn attribute_json(value: &AttributeValue) -> serde_json::Value {
    match value {
        AttributeValue::String(text) => serde_json::Value::from(text.as_str()),
        AttributeValue::StringList(texts) => serde_json::Value::from(texts.as_slice()),
        AttributeValue::Bool(flag) => serde_json::Value::from(*flag),
        AttributeValue::Int(number) => serde_json::Value::from(*number),
    }
}

pub fn record_outcome(span: &Span, outcome: OutcomeCode) {
    span.record("outcome", outcome.as_str_name());
}

#[cfg(test)]
#[path = "call_log_test.rs"]
mod call_log_test;
