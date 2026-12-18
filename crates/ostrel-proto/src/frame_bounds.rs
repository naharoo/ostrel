//! The bounds of the fields a call's frame carries beside its payload, each of which a node refuses a call over.
//! A listener's `max_message_bytes` must hold the largest payload, the framing and all of these at once, so that a
//! payload at its cap is never refused by the transport for the size of what travels with it.

/// The longest a user token may be, in bytes.
pub const MAX_USER_TOKEN_BYTES: usize = 4096;

/// The longest the tenant of a caller may be, in bytes.
pub const MAX_TENANT_BYTES: usize = 256;

/// The most the identity of a user may take, counting the name and the value of each attribute, in bytes.
pub const MAX_IDENTITY_BYTES: usize = 4096;

/// The longest an idempotency key may be, in bytes.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;

/// The most a trace context may take: a `traceparent` (55 bytes), a `tracestate` of at most 512 and the baggage,
/// in bytes.
pub const MAX_TRACE_CONTEXT_BYTES: usize = 55 + 512 + 4096;

/// Every bound above at once, which a frame may carry beside its payload.
pub const BOUNDED_FIELDS_BYTES: u64 = (MAX_USER_TOKEN_BYTES
    + MAX_TENANT_BYTES
    + MAX_IDENTITY_BYTES
    + MAX_IDEMPOTENCY_KEY_BYTES
    + MAX_TRACE_CONTEXT_BYTES) as u64;

#[cfg(test)]
#[path = "frame_bounds_test.rs"]
mod frame_bounds_test;
