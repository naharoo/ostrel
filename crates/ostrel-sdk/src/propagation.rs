//! The W3C trace context of a call, between the OpenTelemetry context of the application and the wire.
//!
//! A caller injects the current context into the header of its call and runs the call under an `ostrel.call`
//! span; a Responder runs its handler under an `ostrel.handle` span that is a child of the attempt span the node
//! names in the invocation. With no tracer provider installed the spans are no-ops: the context the
//! application already has is passed on as it is, and nothing is sent where it has none.

use std::fmt::Write as _;
use std::str::FromStr;

use opentelemetry::baggage::{Baggage, BaggageExt};
use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, TraceContextExt, TraceFlags, TraceId, TraceState, Tracer,
};
use opentelemetry::{Context, KeyValue, global};
use ostrel_proto::identifiers::OpId;
use ostrel_proto::ostrel::gateway::v1::TraceContext;

const TRACER: &str = "ostrel-sdk";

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
            .start_with_context(&tracer, &parent);
        Self {
            context: parent.with_span(span),
        }
    }

    /// The context the call's header carries: this span's ids and the baggage of the current context, or none
    /// where the application has neither.
    pub(crate) fn trace(&self) -> Option<TraceContext> {
        let span = self.context.span();
        let span_context = span.span_context();
        let baggage = encode_baggage(self.context.baggage());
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
}

/// The context a handler of `op` runs in: a consumer span that is a child of the span `trace` names, with the
/// baggage `trace` carries. A trace that names no usable span starts one.
pub(crate) fn handling(op: &OpId, trace: Option<&TraceContext>) -> Context {
    let mut parent = Context::new();
    if let Some(trace) = trace {
        if let Some(remote) = remote_span_context(trace) {
            parent = parent.with_remote_span_context(remote);
        }
        parent = parent.with_baggage(decode_baggage(&trace.baggage));
    }
    let tracer = global::tracer(TRACER);
    let span = tracer
        .span_builder(format!("ostrel.handle {op}"))
        .with_kind(SpanKind::Consumer)
        .start_with_context(&tracer, &parent);
    parent.with_span(span)
}

fn remote_span_context(trace: &TraceContext) -> Option<SpanContext> {
    let mut fields = trace.traceparent.split('-');
    let (_version, trace_id, span_id, flags) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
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

fn encode_baggage(baggage: &Baggage) -> String {
    baggage
        .iter()
        .map(|(key, (value, _metadata))| {
            format!(
                "{}={}",
                percent_encoded(key.as_str()),
                percent_encoded(value.as_str())
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn decode_baggage(text: &str) -> Vec<KeyValue> {
    text.split(',')
        .filter_map(|member| {
            let pair = member.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            let key = percent_decoded(key.trim())?;
            let value = percent_decoded(value.trim())?;
            (!key.is_empty()).then(|| KeyValue::new(key, value))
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
