//! The W3C trace context a caller sends with a call, as far as a node's logs need it.

use std::fmt;

use ostrel_backend::Backend;
use ostrel_backend::types::{CallRecord, SpanId};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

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

/// The version a `traceparent` has exactly four fields in; later versions may append fields.
const VERSION_ZERO: &str = "00";

/// The version no `traceparent` may carry.
const VERSION_FF: &str = "ff";

/// The fields of a valid `traceparent`: the trace, the span of the caller and the trace flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TraceParent {
    pub trace_id: TraceId,
    pub parent_id: SpanId,
    pub flags: u8,
}

/// The id of the trace of call `call_id` and the id of the call's span, as text, which an audit record of a cancel
/// carries: empty for a call the Backend does not hold or cannot read, and for one whose caller sent no usable
/// trace. The read never decides anything; a Backend that fails it is said on the log.
pub async fn read_trace(backend: &dyn Backend, call_id: &CallId) -> (String, String) {
    match backend.call(call_id).await {
        Ok(Some(record)) => TraceId::of_call(&record).map_or_else(
            || (String::new(), String::new()),
            |id| (id.to_string(), record.span_id.to_string()),
        ),
        Ok(None) => (String::new(), String::new()),
        Err(error) => {
            tracing::warn!(%error, %call_id, "the trace of a call could not be read; its audit record carries none");
            (String::new(), String::new())
        }
    }
}

/// The flag that says the caller's trace is sampled.
pub const SAMPLED: u8 = 0x01;

/// The context a Responder starts its handler span under: the call's trace with `attempt_span` as the parent,
/// and the caller's flags, `tracestate` and `baggage` as they came. A context nobody can read is returned as it is.
pub fn attempt_context(trace: &TraceContext, attempt_span: SpanId) -> TraceContext {
    match TraceParent::parse(&trace.traceparent) {
        Ok(parsed) => TraceContext {
            traceparent: TraceParent::format(parsed.trace_id, attempt_span, parsed.flags),
            ..trace.clone()
        },
        Err(_unusable) => trace.clone(),
    }
}

impl TraceId {
    /// The trace id of a `traceparent` header value, as the W3C trace context validates it.
    pub fn from_traceparent(traceparent: &str) -> Result<Self, TraceParentError> {
        TraceParent::parse(traceparent).map(|parsed| parsed.trace_id)
    }

    /// The trace the call of `record` belongs to: none where its caller sent no usable trace context.
    pub fn of_call(record: &CallRecord) -> Option<Self> {
        record
            .init
            .trace
            .as_ref()
            .and_then(|trace| Self::from_traceparent(&trace.traceparent).ok())
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// The trace whose 16 bytes are `high` then `low`, which are not both zero.
    pub(crate) fn from_halves(high: std::num::NonZeroU64, low: u64) -> Self {
        let mut bytes = [0_u8; 16];
        bytes[..8].copy_from_slice(&high.get().to_be_bytes());
        bytes[8..].copy_from_slice(&low.to_be_bytes());
        Self(bytes)
    }
}

impl TraceParent {
    /// A `traceparent` of version 00 that names `span_id` as the parent in `trace_id`.
    pub(crate) fn format(trace_id: TraceId, span_id: SpanId, flags: u8) -> String {
        format!("{VERSION_ZERO}-{trace_id}-{span_id}-{flags:02x}")
    }

    /// The fields of a `traceparent` header value, as the W3C trace context validates it.
    pub(crate) fn parse(traceparent: &str) -> Result<Self, TraceParentError> {
        let fields: Vec<&str> = traceparent.split('-').collect();
        let [version, trace_id, parent_id, flags, appended @ ..] = fields.as_slice() else {
            return Err(TraceParentError::Shape);
        };
        if !lowercase_hex(version, 2) || *version == VERSION_FF {
            return Err(TraceParentError::Version);
        }
        if *version == VERSION_ZERO && !appended.is_empty() {
            return Err(TraceParentError::Shape);
        }
        let trace_id = non_zero_id::<16>(trace_id).ok_or(TraceParentError::TraceId)?;
        let parent_id = non_zero_id::<8>(parent_id)
            .and_then(|bytes| SpanId::try_from(bytes).ok())
            .ok_or(TraceParentError::ParentId)?;
        if !lowercase_hex(flags, 2) {
            return Err(TraceParentError::Flags);
        }
        let flags = u8::from_str_radix(flags, 16).map_err(|_not_hex| TraceParentError::Flags)?;
        Ok(Self {
            trace_id: TraceId(trace_id),
            parent_id,
            flags,
        })
    }
}

impl fmt::Display for TraceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

fn lowercase_hex(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|digit| nibble(digit).is_some())
}

/// The `N` bytes `text` spells in `2 * N` lowercase hex digits, unless they are all zero.
fn non_zero_id<const N: usize>(text: &str) -> Option<[u8; N]> {
    if !lowercase_hex(text, 2 * N) {
        return None;
    }
    let mut bytes = [0_u8; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = (nibble(*high)? << 4) | nibble(*low)?;
    }
    (bytes != [0_u8; N]).then_some(bytes)
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "trace_context_test.rs"]
mod trace_context_test;
