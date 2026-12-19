//! The call span and the attempt spans a transition ended, read from the move the Backend answered it with and
//! the record of the call.
//!
//! The move says what this transition made and which attempts and call it ended; the record says what the spans
//! need, which no move names: the span ids drawn at admission and dispatch, the caller's trace context, the
//! times the attempts were claimed and ended. A replay made nothing and describes nothing.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_crypto::Purpose;
use ostrel_proto::ostrel::internal::v1::TraceUserAttributes;
use prost::Message as _;

use ostrel_backend::types::{
    AttemptMove, CallRecord, DispatchedAttempt, Made, Moved, UnclaimedEnd,
};
use ostrel_gateway_proto::identifiers::{Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::pending::{InFlight, PendingEnds};
use super::{
    ClientName, FinishedSpan, SpanAttribute, SpanDetail, SpanEvent, SpanEventKind, SpanKind,
    SpanSink, TenantName, TraceIdentity, fixed_attributes, span_name, status_of,
};
use crate::call_log::cut_text;
use crate::node_clock::BackendTimeOutOfRange;
use crate::payload_seal::{LateSeal, Place};
use crate::trace_context::TraceParent;

/// The spans of the ends a node made: for a transition that ended something it reserves room, and once the
/// record of the call is read it describes the spans of that end to its sink.
#[derive(Clone)]
pub struct EndedSpans {
    sink: Arc<dyn SpanSink>,
    detail: SpanDetail,
    pending: PendingEnds,
    seal: LateSeal,
}

impl EndedSpans {
    pub fn new(sink: Arc<dyn SpanSink>, detail: SpanDetail, pending: PendingEnds) -> Self {
        Self {
            sink,
            detail,
            pending,
            seal: LateSeal::default(),
        }
    }

    /// The user attributes a record keeps sealed are opened by `seal` for the spans that show them.
    #[must_use]
    pub fn opening_by(self, seal: LateSeal) -> Self {
        Self { seal, ..self }
    }

    /// `record` with the user attributes it keeps sealed opened, where this node has the key. Attributes that
    /// cannot be opened are left out of the spans, which a span never fails for.
    pub async fn opened(&self, mut record: CallRecord) -> CallRecord {
        if record.init.sealed_trace_user_attributes.is_empty() {
            return record;
        }
        let sealed = std::mem::take(&mut record.init.sealed_trace_user_attributes);
        let Some(seal) = self.seal.get() else {
            return record;
        };
        let encrypt = record
            .init
            .policy
            .as_ref()
            .is_some_and(|policy| policy.encrypt_payloads);
        let place = Place {
            call_id: &record.init.call_id,
            op_id: &record.init.op_id,
            tenant: &record.init.tenant,
            purpose: Purpose::UserAttributes,
            seq: 0,
        };
        match seal.open(encrypt, &place, Bytes::from(sealed)).await {
            Ok(plain) => match TraceUserAttributes::decode(plain) {
                Ok(attributes) => record.init.trace_user_attributes = Some(attributes),
                Err(error) => {
                    tracing::warn!(%error, call_id = %record.init.call_id, "the user attributes of a call are not decodable; its spans show none");
                }
            },
            Err(failure) => {
                tracing::warn!(%failure, call_id = %record.init.call_id, "the user attributes of a call cannot be opened; its spans show none");
            }
        }
        record
    }

    /// Room to describe the end `moved` made, which there is none of for a replay, for a move that ended no
    /// attempt and not the call, and for a call whose trace is not sampled, which no span is exported for. While the limit of descriptions in flight is reached the end is lost: the sink
    /// counts it and there is no room.
    pub fn start(&self, moved: &Moved) -> Option<InFlight> {
        if !ends_something(moved) {
            return None;
        }
        let room = self.pending.reserve();
        if room.is_none() {
            self.sink.lost();
        }
        room
    }

    /// Hands the sink the spans `moved` ended, which are none for a call whose trace context is unusable: a span
    /// never fails the transition it describes. `finished_at` is this node's estimate of Backend time as it read
    /// the answer.
    pub fn describe(
        &self,
        call_id: &CallId,
        record: &CallRecord,
        moved: &Moved,
        finished_at: Result<Ts, BackendTimeOutOfRange>,
    ) {
        let finished_at = match finished_at {
            Ok(at) => Some(at),
            Err(error) => {
                tracing::warn!(%error, %call_id, "the end of a call is not described: Backend time is out of range");
                None
            }
        };
        for span in ended_spans(*call_id, record, moved, finished_at, &self.detail) {
            self.sink.finished(span);
        }
    }
}

fn ends_something(moved: &Moved) -> bool {
    moved.made == Made::New
        && moved.call.sampled
        && (moved.call.completed_it() || moved.attempts.iter().any(AttemptMove::ended_it))
}

/// The spans `moved` ended: the attempts first, then the call.
pub(crate) fn ended_spans(
    call_id: CallId,
    record: &CallRecord,
    moved: &Moved,
    finished_at: Option<Ts>,
    detail: &SpanDetail,
) -> Vec<FinishedSpan> {
    if moved.made != Made::New {
        return Vec::new();
    }
    let Some(trace) = record.init.trace.as_ref().and_then(|trace| {
        TraceParent::parse(&trace.traceparent)
            .ok()
            .map(|parent| (trace, parent))
    }) else {
        return Vec::new();
    };
    let (context, parent) = trace;
    let identity = TraceIdentity {
        trace_id: parent.trace_id,
        flags: parent.flags,
        state: context.tracestate.clone(),
    };
    let mut spans = if moved.call.completed_it() {
        unclaimed_attempt_spans(call_id, &moved.call.op, record, &identity, detail)
    } else {
        Vec::new()
    };
    spans.extend(
        moved
            .attempts
            .iter()
            .filter(|attempt| attempt.ended_it())
            .filter_map(|attempt| attempt_span(record, attempt, &identity, finished_at, detail)),
    );
    if moved.call.completed_it()
        && let Some(end) = finished_at
    {
        spans.push(call_span(
            &CallSpanOf {
                call_id,
                op: &moved.call.op,
                record,
            },
            &identity,
            parent.parent_id,
            end,
            detail,
        ));
    }
    spans
}

fn attempt_span(
    record: &CallRecord,
    moved: &AttemptMove,
    identity: &TraceIdentity,
    finished_at: Option<Ts>,
    detail: &SpanDetail,
) -> Option<FinishedSpan> {
    let attempt = record
        .branches
        .iter()
        .find(|branch| branch.branch == moved.attempt.branch)?
        .attempts
        .iter()
        .find(|attempt| attempt.attempt == moved.attempt.attempt)?;
    let outcome = attempt.outcome.as_ref().or(moved.outcome.as_ref())?;
    let end = attempt.ended_at.or(finished_at)?;
    let mut attributes = fixed_attributes(&moved.op);
    attributes.push(SpanAttribute::CallId(moved.attempt.call_id));
    attributes.push(SpanAttribute::Attempt(moved.attempt.attempt.get()));
    attributes.push(SpanAttribute::Group(moved.group.clone()));
    attributes.extend(shared_attributes(record, outcome, detail));
    Some(FinishedSpan {
        trace_id: identity.trace_id,
        span_id: attempt.span_id,
        parent_span_id: Some(record.span_id),
        trace_flags: identity.flags,
        trace_state: identity.state.clone(),
        name: span_name("ostrel.attempt", &moved.op),
        kind: SpanKind::Producer,
        start: attempt.claimed_at,
        end,
        attributes,
        events: Vec::new(),
        links: Vec::new(),
        status: status_of(outcome.code()),
    })
}

/// The spans of the attempts that left the queue with nobody having claimed them, each from the time its
/// invocation was queued to the time it ended, in the order they were queued. A move lists only claimed attempts,
/// so these are described when the call ends, with the group of the queue they waited in, if it had one.
fn unclaimed_attempt_spans(
    call_id: CallId,
    op: &OpId,
    record: &CallRecord,
    identity: &TraceIdentity,
    detail: &SpanDetail,
) -> Vec<FinishedSpan> {
    let mut unclaimed: Vec<(&Branch, &DispatchedAttempt, &UnclaimedEnd)> = record
        .branches
        .iter()
        .flat_map(|branch| {
            branch.dispatched.iter().filter_map(move |dispatched| {
                dispatched
                    .unclaimed_end
                    .as_ref()
                    .map(|end| (&branch.branch, dispatched, end))
            })
        })
        .collect();
    unclaimed.sort_by_key(|(_, dispatched, _)| (dispatched.queued_at, dispatched.attempt));
    unclaimed
        .into_iter()
        .map(|(branch, dispatched, end)| {
            let mut attributes = fixed_attributes(op);
            attributes.push(SpanAttribute::CallId(call_id));
            attributes.push(SpanAttribute::Attempt(dispatched.attempt.get()));
            let group = match branch {
                Branch::Group(group) => Some(group),
                Branch::Unicast => end.group.as_ref(),
            };
            if let Some(group) = group {
                attributes.push(SpanAttribute::Group(group.clone()));
            }
            attributes.extend(shared_attributes(record, &end.outcome, detail));
            FinishedSpan {
                trace_id: identity.trace_id,
                span_id: dispatched.span_id,
                parent_span_id: Some(record.span_id),
                trace_flags: identity.flags,
                trace_state: identity.state.clone(),
                name: span_name("ostrel.attempt", op),
                kind: SpanKind::Producer,
                start: dispatched.queued_at,
                end: end.at,
                attributes,
                events: Vec::new(),
                links: Vec::new(),
                status: status_of(end.outcome.code()),
            }
        })
        .collect()
}

struct CallSpanOf<'a> {
    call_id: CallId,
    op: &'a OpId,
    record: &'a CallRecord,
}

fn call_span(
    of: &CallSpanOf<'_>,
    identity: &TraceIdentity,
    caller_span: ostrel_backend::types::SpanId,
    end: Ts,
    detail: &SpanDetail,
) -> FinishedSpan {
    let CallSpanOf {
        call_id,
        op,
        record,
    } = of;
    let outcome = record.outcome.clone().unwrap_or_default();
    let mut attributes = fixed_attributes(op);
    attributes.push(SpanAttribute::CallId(*call_id));
    attributes.extend(shared_attributes(record, &outcome, detail));
    FinishedSpan {
        trace_id: identity.trace_id,
        span_id: record.span_id,
        parent_span_id: Some(caller_span),
        trace_flags: identity.flags,
        trace_state: identity.state.clone(),
        name: span_name("ostrel.call", op),
        kind: SpanKind::Internal,
        start: record.admitted_at,
        end,
        attributes,
        events: call_events(record, &outcome),
        links: Vec::new(),
        status: status_of(outcome.code()),
    }
}

/// The attributes a call span and an attempt span share: what the call was and how it ended.
fn shared_attributes(
    record: &CallRecord,
    outcome: &Outcome,
    detail: &SpanDetail,
) -> Vec<SpanAttribute> {
    let mut attributes = vec![
        SpanAttribute::ExchangePattern(
            ExchangePattern::try_from(record.init.exchange_pattern).unwrap_or_default(),
        ),
        SpanAttribute::Outcome(outcome.code()),
        SpanAttribute::Executed(outcome.executed()),
        SpanAttribute::ClientId(ClientName::new(record.init.client_id.clone())),
    ];
    if detail.include_tenant && !record.init.tenant.is_empty() {
        attributes.push(SpanAttribute::Tenant(TenantName::new(
            record.init.tenant.clone(),
        )));
    }
    attributes.extend(super::shown_user_attributes(
        record.init.trace_user_attributes.as_ref(),
        &detail.user_attributes,
    ));
    attributes
}

/// The events of the call span the record holds what to say for, in the order they happened: the cancel, the
/// deadline, each retry scheduled with its delay and the end of each attempt that led to a redelivery.
fn call_events(record: &CallRecord, outcome: &Outcome) -> Vec<SpanEvent> {
    let mut events = Vec::new();
    if let Some(cancel) = &record.cancel {
        events.push(SpanEvent {
            at: cancel.requested_at,
            kind: SpanEventKind::CancelRequested {
                reason: cut_text(&cancel.reason),
            },
        });
    }
    if outcome.code() == OutcomeCode::DeadlineExceeded {
        events.push(SpanEvent {
            at: record.deadline,
            kind: SpanEventKind::DeadlineReached,
        });
    }
    events.extend(
        record
            .branches
            .iter()
            .flat_map(|branch| &branch.attempts)
            .filter(|attempt| attempt.redelivered)
            .filter_map(|attempt| attempt.ended_at)
            .map(|at| SpanEvent {
                at,
                kind: SpanEventKind::Redelivered,
            }),
    );
    events.extend(
        record
            .branches
            .iter()
            .flat_map(|branch| &branch.scheduled_retries)
            .map(|retry| SpanEvent {
                at: retry.scheduled_at,
                kind: SpanEventKind::RetryScheduled {
                    delay: Duration::from_micros(
                        u64::try_from(
                            retry.due_at.unix_micros() - retry.scheduled_at.unix_micros(),
                        )
                        .unwrap_or(0),
                    ),
                },
            }),
    );
    events.sort_by_key(|event| event.at);
    events
}

#[cfg(test)]
#[path = "ended_test.rs"]
mod ended_test;
