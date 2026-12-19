//! The spans of a node, described as plain data when they finish.
//!
//! A span is handed to the [`SpanSink`] once, at its end, by the node that made the transition that ended it.
//! Nothing here exports anything or depends on a telemetry library: the exporter is a sink the composition root
//! fills. A span can only carry the attributes [`SpanAttribute`] names, so a payload, a token or an attribute
//! nobody listed cannot be put in one.

pub mod admit;
pub mod ended;
mod pending;
pub mod sampling;

use std::time::Duration;

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_backend::types::SpanId;
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::{
    TraceUserAttribute, TraceUserAttributes, trace_user_attribute as stored_value,
};
use ostrel_values::Ts;

use crate::call_log::{CUT_MARK, cut_list, cut_text};
use crate::trace_context::TraceId;

pub use admit::AdmitSpans;
pub use ended::EndedSpans;
pub use pending::{InFlight, PendingEnds};
pub use sampling::{SampleRatio, SampleRatioError};

/// Who receives the spans a node finishes. A sink answers at once and cannot fail: whatever it does with a span,
/// it never delays the call the span describes, and a span it cannot take is its own to drop.
pub trait SpanSink: Send + Sync {
    fn finished(&self, span: FinishedSpan);

    /// An end the node could not describe because too many were being described: its spans are lost, and counted
    /// as the sink counts the spans it drops.
    fn lost(&self);
}

/// A sink that drops every span, for a node that exports none.
#[derive(Debug, Clone, Copy, Default)]
pub struct DroppedSpans;

impl SpanSink for DroppedSpans {
    fn finished(&self, _span: FinishedSpan) {}

    fn lost(&self) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Server,
    Internal,
    Producer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanStatus {
    Unset,
    /// The call or attempt did not end `OK`; the outcome attribute says how.
    Error,
}

/// What a span's events are: the four event names of the specification's tracing section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanEventKind {
    CancelRequested { reason: String },
    DeadlineReached,
    RetryScheduled { delay: Duration },
    Redelivered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanEvent {
    pub at: Ts,
    pub kind: SpanEventKind,
}

/// A link to the span of another call, which an attached duplicate or a re-attach makes to the call it joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanLink {
    pub trace_id: TraceId,
    pub span_id: SpanId,
}

/// The name of a Client, as the node authenticated it or the record of a call stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientName(String);

impl ClientName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The tenant of a call, as the node resolved it or the record of a call stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantName(String);

impl TenantName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An attribute of a call's user as a span shows it: only [`SpanAttribute::user`] makes one, from a name the
/// node lists and a value the user has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAttribute {
    name: String,
    value: UserValue,
}

impl UserAttribute {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &UserValue {
        &self.value
    }

    /// The attribute `name` of `user`, cut, if `listed` names it and the user has it.
    fn listed(name: &str, user: &Attributes, listed: &[String]) -> Option<Self> {
        if !listed.iter().any(|listed| listed == name) {
            return None;
        }
        let value = match user.get(name)? {
            AttributeValue::String(text) => UserValue::Text(cut_text(text)),
            AttributeValue::StringList(texts) => UserValue::Texts(cut_list(
                texts.iter(),
                |text| cut_text(text),
                || CUT_MARK.to_owned(),
            )),
            AttributeValue::Bool(flag) => UserValue::Bool(*flag),
            AttributeValue::Int(number) => UserValue::Int(*number),
        };
        Some(Self {
            name: name.to_owned(),
            value,
        })
    }

    /// The attribute as the record of a call keeps it, already cut.
    fn stored(&self) -> TraceUserAttribute {
        let value = match &self.value {
            UserValue::Text(text) => stored_value::Value::Text(text.clone()),
            UserValue::Texts(items) => stored_value::Value::Texts(stored_value::Texts {
                items: items.clone(),
            }),
            UserValue::Bool(flag) => stored_value::Value::Flag(*flag),
            UserValue::Int(number) => stored_value::Value::Number(*number),
        };
        TraceUserAttribute {
            name: self.name.clone(),
            value: Some(value),
        }
    }

    /// The attribute a record kept, if it kept a value for it.
    fn from_stored(stored: &TraceUserAttribute) -> Option<Self> {
        let value = match stored.value.as_ref()? {
            stored_value::Value::Text(text) => UserValue::Text(text.clone()),
            stored_value::Value::Texts(texts) => UserValue::Texts(texts.items.clone()),
            stored_value::Value::Flag(flag) => UserValue::Bool(*flag),
            stored_value::Value::Number(number) => UserValue::Int(*number),
        };
        Some(Self {
            name: stored.name.clone(),
            value,
        })
    }
}

/// The attributes of a call's user a node lists, cut, as the record of a call keeps them: none for a user that has
/// none of them. A record that keeps nothing keeps no message.
pub(crate) fn stored_user_attributes(
    user: &Attributes,
    listed: &[String],
) -> Option<TraceUserAttributes> {
    let entries: Vec<TraceUserAttribute> = listed
        .iter()
        .filter_map(|name| UserAttribute::listed(name, user, listed))
        .map(|attribute| attribute.stored())
        .collect();
    (!entries.is_empty()).then_some(TraceUserAttributes { entries })
}

/// The attributes of a call's user a record kept that `listed` still names, in the order the record kept them.
pub(crate) fn shown_user_attributes(
    kept: Option<&TraceUserAttributes>,
    listed: &[String],
) -> Vec<SpanAttribute> {
    kept.into_iter()
        .flat_map(|attributes| &attributes.entries)
        .filter(|entry| listed.iter().any(|name| name == &entry.name))
        .filter_map(UserAttribute::from_stored)
        .map(SpanAttribute::User)
        .collect()
}

/// The attributes a span may carry, which are the ones the spec lists. Each takes the typed value it is made
/// from, so a payload or a free text cannot be passed in its place: the only free texts are a user's attribute,
/// which is cut, and the reason of a cancel, which its type bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanAttribute {
    RpcSystem,
    /// `rpc.service`, `rpc.method` and `ostrel.op`, which are all the parts of the op.
    Op(OpId),
    CallId(CallId),
    Attempt(u32),
    Group(GroupName),
    ExchangePattern(ExchangePattern),
    Outcome(OutcomeCode),
    Executed(Executed),
    ClientId(ClientName),
    Tenant(TenantName),
    User(UserAttribute),
}

/// The value of an attribute of a call's user, as a span shows it: texts are cut as a log line cuts them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserValue {
    Text(String),
    Texts(Vec<String>),
    Bool(bool),
    Int(i64),
}

impl SpanAttribute {
    /// The attributes every span of `op` carries: `rpc.system` and the parts of the op.
    fn of_op(op: &OpId) -> [Self; 2] {
        [Self::RpcSystem, Self::Op(op.clone())]
    }

    /// The attribute `ostrel.user.<name>` of `user`, if the node lists the name and the user has it. The config
    /// refuses a listed name that is never shown, so no list holds one.
    pub fn user(name: &str, user: &Attributes, listed: &[String]) -> Option<Self> {
        UserAttribute::listed(name, user, listed).map(Self::User)
    }
}

/// What a node's config says a span shows beyond the fixed attributes.
#[derive(Debug, Clone, Default)]
pub struct SpanDetail {
    /// `logs.include_tenant`.
    pub include_tenant: bool,
    /// `observability.trace_user_attributes`.
    pub user_attributes: Vec<String>,
}

/// A span at its end.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishedSpan {
    pub trace_id: TraceId,
    pub span_id: SpanId,
    /// The span this one is a child of; none for the root of a trace.
    pub parent_span_id: Option<SpanId>,
    /// The caller's trace flags, which include whether its trace is sampled.
    pub trace_flags: u8,
    /// The caller's `tracestate`, unchanged.
    pub trace_state: String,
    pub name: String,
    pub kind: SpanKind,
    /// Backend time.
    pub start: Ts,
    /// Backend time.
    pub end: Ts,
    pub attributes: Vec<SpanAttribute>,
    pub events: Vec<SpanEvent>,
    pub links: Vec<SpanLink>,
    pub status: SpanStatus,
}

/// The identity a span of a call has: the trace it is in, the caller's flags and `tracestate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TraceIdentity {
    pub trace_id: TraceId,
    pub flags: u8,
    pub state: String,
}

pub(crate) fn span_name(what: &str, op: &OpId) -> String {
    format!("{what} {op}")
}

pub(crate) fn fixed_attributes(op: &OpId) -> Vec<SpanAttribute> {
    SpanAttribute::of_op(op).into()
}

pub(crate) fn status_of(outcome: OutcomeCode) -> SpanStatus {
    if outcome == OutcomeCode::Ok {
        SpanStatus::Unset
    } else {
        SpanStatus::Error
    }
}

#[cfg(test)]
pub(crate) use test_sink::RecordingSpans;

#[cfg(test)]
mod test_sink {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{FinishedSpan, SpanSink};

    /// The spans a test's node handed to its sink, in the order it handed them.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct RecordingSpans(Arc<Mutex<Vec<FinishedSpan>>>, Arc<AtomicUsize>);

    impl RecordingSpans {
        pub(crate) fn lost(&self) -> usize {
            self.1.load(Ordering::SeqCst)
        }

        pub(crate) fn taken(&self) -> Vec<FinishedSpan> {
            std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
        }
    }

    impl SpanSink for RecordingSpans {
        fn finished(&self, span: FinishedSpan) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(span);
        }

        fn lost(&self) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
#[path = "spans_test.rs"]
mod spans_test;
