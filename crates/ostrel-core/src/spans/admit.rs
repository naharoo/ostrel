//! The `ostrel.admit` span: the admission of one request, which the node that received it describes when it
//! answers, whether it admitted a call, attached the request to a call that was there, or refused it.

use std::sync::Arc;

use ostrel_backend::types::{CallRecord, SpanId};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Outcome, OutcomeCode, TraceContext,
};
use ostrel_values::Ts;

use super::{
    ClientName, FinishedSpan, SampleRatio, SpanAttribute, SpanDetail, SpanKind, SpanLink, SpanSink,
    TenantName, TraceIdentity, fixed_attributes, span_name, status_of,
};
use crate::admission::caller::Caller;
use crate::span_id_draw::SpanIdDraw;
use crate::trace_context::{SAMPLED, TraceParent};

/// The admission spans of a node.
#[derive(Clone)]
pub struct AdmitSpans {
    sink: Arc<dyn SpanSink>,
    detail: SpanDetail,
    sampling: SampleRatio,
}

/// Where an admission sits in a trace: the trace, the id its span will have, and the caller's span it is a child
/// of, if the caller named one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdmitTrace {
    identity: TraceIdentity,
    span_id: SpanId,
    parent: Option<SpanId>,
}

/// What the admission answered.
pub(crate) struct AdmitEnd<'a> {
    /// The op, when the request named one the node registers: a name nobody registered is not put on a span.
    pub op: Option<(&'a OpId, ExchangePattern)>,
    pub call_id: Option<CallId>,
    /// The outcome of a refused admission; an admitted call has none yet.
    pub outcome: Option<&'a Outcome>,
    pub caller: Option<&'a Caller>,
    /// The call span of the call an attached request joined.
    pub link: Option<SpanLink>,
}

impl AdmitSpans {
    /// `sampling` is the share of the traces this node starts that are sampled.
    pub fn new(sink: Arc<dyn SpanSink>, detail: SpanDetail, sampling: SampleRatio) -> Self {
        Self {
            sink,
            detail,
            sampling,
        }
    }

    /// The attributes of `user` this node's spans show, cut, as the record of the admitted call keeps them.
    pub(crate) fn stored_user_attributes(
        &self,
        user: &ostrel_auth::cel::Attributes,
    ) -> Option<ostrel_proto::ostrel::internal::v1::TraceUserAttributes> {
        super::stored_user_attributes(user, &self.detail.user_attributes)
    }

    pub(crate) fn sampling(&self) -> SampleRatio {
        self.sampling
    }

    /// Hands the sink the span of a re-attach of `party` to the call of `record`, which started at `start` and
    /// answered at `finished`. The node does not read the context a re-attach names, so its span starts a trace of
    /// its own, sampled at the node's ratio, and links to the call span of the call it joined.
    pub(crate) fn reattached(
        &self,
        draw: &SpanIdDraw<'_>,
        party: &Caller,
        record: &CallRecord,
        times: (Ts, Ts),
    ) {
        let (trace, _stored) = begin(&TraceContext::default(), draw, self.sampling);
        let op = record.init.op_id.parse::<OpId>().ok();
        let pattern = ExchangePattern::try_from(record.init.exchange_pattern).unwrap_or_default();
        let call_id = record.init.call_id.parse::<CallId>().ok();
        self.finished(
            &trace,
            &AdmitEnd {
                op: op.as_ref().map(|op| (op, pattern)),
                call_id,
                outcome: None,
                caller: Some(party),
                link: call_link_of(record),
            },
            times.0,
            times.1,
        );
    }

    /// Hands the sink the span of an admission that started at `start` and answered at `end`.
    pub(crate) fn finished(&self, trace: &AdmitTrace, end: &AdmitEnd<'_>, start: Ts, finished: Ts) {
        let mut attributes = Vec::new();
        let mut name = "ostrel.admit".to_owned();
        if let Some((op, pattern)) = end.op {
            name = span_name("ostrel.admit", op);
            attributes.extend(fixed_attributes(op));
            attributes.push(SpanAttribute::ExchangePattern(pattern));
        }
        if let Some(call_id) = end.call_id {
            attributes.push(SpanAttribute::CallId(call_id));
        }
        if let Some(outcome) = end.outcome {
            attributes.push(SpanAttribute::Outcome(outcome.code()));
            attributes.push(SpanAttribute::Executed(outcome.executed()));
        }
        if let Some(caller) = end.caller {
            attributes.push(SpanAttribute::ClientId(ClientName::new(
                caller.client.id.clone(),
            )));
            if self.detail.include_tenant && !caller.tenant.is_empty() {
                attributes.push(SpanAttribute::Tenant(TenantName::new(
                    caller.tenant.clone(),
                )));
            }
            attributes.extend(self.detail.user_attributes.iter().filter_map(|listed| {
                SpanAttribute::user(listed, &caller.user, &self.detail.user_attributes)
            }));
        }
        self.sink.finished(FinishedSpan {
            trace_id: trace.identity.trace_id,
            span_id: trace.span_id,
            parent_span_id: trace.parent,
            trace_flags: trace.identity.flags,
            trace_state: trace.identity.state.clone(),
            name,
            kind: SpanKind::Server,
            start,
            end: finished,
            attributes,
            events: Vec::new(),
            links: end.link.into_iter().collect(),
            status: end.outcome.map_or(status_of(OutcomeCode::Ok), |outcome| {
                status_of(outcome.code())
            }),
        });
    }
}

/// The link an attached request makes to the call it joined: that call's span, in that call's trace.
pub(crate) fn call_link_of(record: &CallRecord) -> Option<SpanLink> {
    let parent = TraceParent::parse(&record.init.trace.as_ref()?.traceparent).ok()?;
    Some(SpanLink {
        trace_id: parent.trace_id,
        span_id: record.span_id,
    })
}

/// The place of an admission in a trace, and the trace context the call is stored with. A request whose
/// `traceparent` names a trace is a child of the span it names and is stored as it came; any other request
/// starts a trace, sampled at the node's ratio, and the call is stored as a child of the admission, since a call span needs a parent that
/// exists and the admission is the first span of the trace.
pub(crate) fn begin(
    trace: &TraceContext,
    draw: &SpanIdDraw<'_>,
    sampling: SampleRatio,
) -> (AdmitTrace, TraceContext) {
    let span_id = draw.draw();
    match TraceParent::parse(&trace.traceparent) {
        Ok(parent) => (
            AdmitTrace {
                identity: TraceIdentity {
                    trace_id: parent.trace_id,
                    flags: parent.flags,
                    state: trace.tracestate.clone(),
                },
                span_id,
                parent: Some(parent.parent_id),
            },
            trace.clone(),
        ),
        Err(_unusable) => {
            let trace_id = draw.draw_trace_id();
            let flags = if sampling.samples(trace_id) {
                SAMPLED
            } else {
                0
            };
            (
                AdmitTrace {
                    identity: TraceIdentity {
                        trace_id,
                        flags,
                        state: String::new(),
                    },
                    span_id,
                    parent: None,
                },
                TraceContext {
                    traceparent: TraceParent::format(trace_id, span_id, flags),
                    tracestate: String::new(),
                    baggage: trace.baggage.clone(),
                },
            )
        }
    }
}

#[cfg(test)]
#[path = "admit_test.rs"]
mod admit_test;
