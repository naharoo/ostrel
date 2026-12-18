//! The bounds of the fields a call's frame carries beside its payload, each of which a node refuses a call over.
//! A listener's `max_message_bytes` must hold the largest payload, the framing and all of these at once, so that a
//! payload at its cap is never refused by the transport for the size of what travels with it.

/// The longest a user token may be, in bytes.
pub const MAX_USER_TOKEN_BYTES: usize = 8192;

/// The longest the tenant of a caller may be, in bytes.
pub const MAX_TENANT_BYTES: usize = 256;

/// The most the identity of a user may take in a message, in bytes: its id and each attribute with its name, its
/// value and the tags and lengths that frame them.
pub const MAX_IDENTITY_BYTES: usize = 8192;

/// The longest an idempotency key may be, in bytes.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;

/// The longest a `traceparent` may be, in bytes: the W3C form of version, trace id, parent id and flags.
pub const MAX_TRACEPARENT_BYTES: usize = 55;

/// The longest a `tracestate` may be, in bytes.
pub const MAX_TRACESTATE_BYTES: usize = 512;

/// The longest the baggage of a trace context may be, in bytes.
pub const MAX_BAGGAGE_BYTES: usize = 4096;

/// The most a trace context may take: each of its three parts at its own bound.
pub const MAX_TRACE_CONTEXT_BYTES: usize =
    MAX_TRACEPARENT_BYTES + MAX_TRACESTATE_BYTES + MAX_BAGGAGE_BYTES;

/// What the tags and the lengths of the bounded fields add to a message: a one-byte tag and a length of at most 2
/// bytes for each of the user token, the tenant, the idempotency key, the trace context and the identity of a user,
/// and for each of the three parts of the trace context.
pub const BOUNDED_FIELDS_FRAMING_BYTES: u64 = 8 * 3;

/// What the fields of an invocation that no caller sets and that are bounded by their type take, at most: the
/// attempt, the registration and the call ids, the numbers and the timestamps, and the tags and lengths of the
/// names of an op.
pub const INVOCATION_FIXED_FIELDS_BYTES: u64 = 512;

/// Every bound above at once, with what frames them, which a message may carry beside its payload.
pub const BOUNDED_FIELDS_BYTES: u64 = (MAX_USER_TOKEN_BYTES
    + MAX_TENANT_BYTES
    + MAX_IDENTITY_BYTES
    + MAX_IDEMPOTENCY_KEY_BYTES
    + MAX_TRACE_CONTEXT_BYTES) as u64
    + BOUNDED_FIELDS_FRAMING_BYTES;

#[cfg(test)]
#[path = "frame_bounds_test.rs"]
mod frame_bounds_test;
