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

/// The version a `traceparent` has exactly four fields in; later versions may append fields.
const VERSION_ZERO: &str = "00";

/// The version no `traceparent` may carry.
const VERSION_FF: &str = "ff";

impl TraceId {
    /// The trace id of a `traceparent` header value, as the W3C trace context validates it.
    pub fn from_traceparent(traceparent: &str) -> Result<Self, TraceParentError> {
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
        non_zero_id::<8>(parent_id).ok_or(TraceParentError::ParentId)?;
        if !lowercase_hex(flags, 2) {
            return Err(TraceParentError::Flags);
        }
        Ok(Self(trace_id))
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
