//! The W3C trace context of a call, between the OpenTelemetry context of the application and the wire.
//!
//! A caller injects the current context into the header of its call and runs the call under an `ostrel.call`
//! span; a Responder runs its handler under an `ostrel.handle` span that is a child of the attempt span the node
//! names in the invocation. With no tracer provider installed the spans are no-ops: the context the
//! application already has is passed on as it is, and nothing is sent where it has none.

use std::fmt::Write as _;
use std::future::Future;
use std::str::FromStr;

use opentelemetry::baggage::{Baggage, BaggageExt};
use opentelemetry::trace::FutureExt as _;
use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, Status, TraceContextExt, TraceFlags, TraceId, TraceState, Tracer,
};
use opentelemetry::{Context, KeyValue, global};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

use crate::client::Attachment;
use crate::outcome::{Completion, Failure};

const TRACER: &str = "ostrel-sdk";

/// The attributes both SDK spans of a call carry from the start.
fn attributes_of(op: &OpId) -> Vec<KeyValue> {
    vec![
        KeyValue::new("rpc.system", "ostrel"),
        KeyValue::new("ostrel.op", op.to_string()),
    ]
}

/// The `ostrel.call` span of a call, which ends when it is dropped.
pub(crate) struct CallSpan {
    context: Context,
}

impl CallSpan {
    /// Starts the span of a call of `op` as a child of the current span.
    pub(crate) fn begin(op: &OpId) -> Self {
        let tracer = global::tracer(TRACER);
        let parent = Context::current();
        let span = tracer
            .span_builder(format!("ostrel.call {op}"))
            .with_kind(SpanKind::Client)
            .with_attributes(attributes_of(op))
            .start_with_context(&tracer, &parent);
        Self {
            context: parent.with_span(span),
        }
    }

    /// Names the call the node accepted.
    pub(crate) fn accepted(&self, call_id: CallId) {
        self.context
            .span()
            .set_attribute(KeyValue::new("ostrel.call_id", call_id.to_string()));
    }

    fn failed(&self, description: String) {
        self.context.span().set_status(Status::error(description));
    }

    /// Records how a call ended: an error status unless it was answered.
    pub(crate) fn completed(&self, completion: &Completion) {
        match completion {
            Completion::Response(_) => {}
            Completion::Declared(_) => {
                self.failed("the op answered with a declared error".to_owned());
            }
            Completion::Failed(failure) => self.failed_with(failure),
        }
    }

    fn failed_with(&self, failure: &Failure) {
        self.failed(format!("the call failed with {:?}", failure.code()));
    }

    /// Records how the node answered a submission: the call it accepted, or how it ended.
    pub(crate) fn started(&self, started: &Result<Attachment, Failure>) {
        match started {
            Ok(Attachment::Running(handle)) => self.accepted(handle.call_id()),
            Ok(Attachment::Ended(completion)) => self.completed(completion),
            Err(failure) => self.failed_with(failure),
        }
    }

    /// Records the answer to the opening of a streaming call.
    pub(crate) fn opened<T>(
        &self,
        call_id: impl FnOnce(&T) -> CallId,
        opened: &Result<T, Failure>,
    ) {
        match opened {
            Ok(opened) => self.accepted(call_id(opened)),
            Err(failure) => self.failed_with(failure),
        }
    }

    /// The context the call's header carries: this span's ids and the baggage of the current context, or none
    /// where the application has neither.
    pub(crate) fn trace(&self) -> Option<TraceContext> {
        trace_of(&self.context)
    }
}

/// The context of the current span and baggage, or none where the application has neither.
pub(crate) fn current_trace() -> Option<TraceContext> {
    trace_of(&Context::current())
}

fn trace_of(context: &Context) -> Option<TraceContext> {
    let span = context.span();
    let span_context = span.span_context();
    let baggage = encode_baggage(context);
    if !span_context.is_valid() && baggage.is_empty() {
        return None;
    }
    let traceparent = if span_context.is_valid() {
        format!(
            "00-{}-{}-{:02x}",
            span_context.trace_id(),
            span_context.span_id(),
            span_context.trace_flags().to_u8()
        )
    } else {
        String::new()
    };
    Some(TraceContext {
        traceparent,
        tracestate: span_context.trace_state().header(),
        baggage,
    })
}

/// The baggage a handler received, kept with the text it came in, so that a call the handler makes without
/// changing the baggage sends that text as it is.
struct Received {
    header: String,
    members: Vec<Member>,
}

type Member = (String, String, String);

fn members_of(baggage: &Baggage) -> Vec<Member> {
    let mut members: Vec<Member> = baggage
        .iter()
        .map(|(key, (value, metadata))| {
            (
                key.to_string(),
                value.to_string(),
                metadata.as_str().to_owned(),
            )
        })
        .collect();
    members.sort();
    members
}

/// The context a handler of `op`, serving `call_id`, runs in: a consumer span that is a child of the span
/// `trace` names, with the baggage `trace` carries. A trace that names no usable span starts one.
pub(crate) fn handling(op: &OpId, call_id: CallId, trace: Option<&TraceContext>) -> Context {
    let mut parent = Context::new();
    if let Some(trace) = trace {
        match remote_span_context(trace) {
            Some(remote) => parent = parent.with_remote_span_context(remote),
            None if !trace.traceparent.is_empty() => {
                tracing::debug!(%call_id, "the invocation's traceparent is not a valid one, so the handler starts a trace");
            }
            None => {}
        }
        let baggage = decode_baggage(&trace.baggage);
        parent = parent.with_value(Received {
            header: trace.baggage.clone(),
            members: members_of(&baggage),
        });
        parent = parent.with_baggage(baggage);
    }
    let tracer = global::tracer(TRACER);
    let mut attributes = attributes_of(op);
    attributes.push(KeyValue::new("ostrel.call_id", call_id.to_string()));
    let span = tracer
        .span_builder(format!("ostrel.handle {op}"))
        .with_kind(SpanKind::Consumer)
        .with_attributes(attributes)
        .start_with_context(&tracer, &parent);
    parent.with_span(span)
}

/// Marks the handler span an error unless the handler completes with an answer: a handler that panics or is
/// dropped is one.
struct Unfinished {
    context: Context,
    finished: bool,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if !self.finished {
            self.context
                .span()
                .set_status(Status::error("the handler did not finish"));
        }
    }
}

/// Builds the handler's future with `context` current, so that what the handler does before its first await is
/// in the span, and runs it there. `failure` says whether an output is a failure, and how. Work the handler
/// spawns does not inherit the context.
pub(crate) fn in_handling<F, T>(
    context: Context,
    build: impl FnOnce() -> F,
    failure: impl FnOnce(&T) -> Option<&'static str>,
) -> impl Future<Output = T>
where
    F: Future<Output = T>,
{
    let building = context.clone().attach();
    let future = build();
    drop(building);
    async move {
        let mut unfinished = Unfinished {
            context: context.clone(),
            finished: false,
        };
        let output = future.with_context(context.clone()).await;
        unfinished.finished = true;
        if let Some(description) = failure(&output) {
            context.span().set_status(Status::error(description));
        }
        output
    }
}

/// A traceparent of the one version the node writes: four fields, lower-case hex of the exact lengths, and
/// neither id all zero.
fn remote_span_context(trace: &TraceContext) -> Option<SpanContext> {
    let mut fields = trace.traceparent.split('-');
    let (version, trace_id, span_id, flags) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if fields.next().is_some() || version != "00" {
        return None;
    }
    let lower_hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    if !(lower_hex(trace_id, 32) && lower_hex(span_id, 16) && lower_hex(flags, 2)) {
        return None;
    }
    let trace_id = TraceId::from_hex(trace_id)
        .ok()
        .filter(|id| *id != TraceId::INVALID)?;
    let span_id = SpanId::from_hex(span_id)
        .ok()
        .filter(|id| *id != SpanId::INVALID)?;
    let flags = u8::from_str_radix(flags, 16).ok()?;
    Some(SpanContext::new(
        trace_id,
        span_id,
        TraceFlags::new(flags),
        true,
        TraceState::from_str(&trace.tracestate).unwrap_or_default(),
    ))
}

/// The baggage header of `context`: the text its handler received, if the baggage is as it came, and else its
/// members, keys as they are (the baggage refuses a key that is not a token) and values percent-encoded, each with its properties.
fn encode_baggage(context: &Context) -> String {
    let members = members_of(context.baggage());
    if let Some(received) = context.get::<Received>()
        && received.members == members
    {
        return received.header.clone();
    }
    members
        .iter()
        .map(|(key, value, properties)| {
            let mut member = format!("{key}={}", percent_encoded(value));
            if !properties.is_empty() {
                member.push(';');
                member.push_str(properties);
            }
            member
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn decode_baggage(text: &str) -> Baggage {
    text.split(',')
        .filter_map(|member| {
            let (pair, properties) = member.split_once(';').unwrap_or((member, ""));
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            let value = percent_decoded(value.trim())?;
            is_token(key).then(|| {
                opentelemetry::baggage::KeyValueMetadata::new(
                    key.to_owned(),
                    value,
                    properties.trim().to_owned(),
                )
            })
        })
        .collect()
}

fn percent_encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _written = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut input = text.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
#[path = "propagation_test.rs"]
mod propagation_test;
