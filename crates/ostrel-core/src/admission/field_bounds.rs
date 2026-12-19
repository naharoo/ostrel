//! The fields of a call's frame that travel beside its payload, each held to a bound so that a payload at its cap
//! is always carried.

use std::fmt;

use ostrel_auth::cel::Attributes;
use ostrel_gateway_proto::frame_bounds::{
    MAX_BAGGAGE_BYTES, MAX_IDENTITY_BYTES, MAX_TENANT_BYTES, MAX_TRACEPARENT_BYTES,
    MAX_TRACESTATE_BYTES, MAX_USER_TOKEN_BYTES,
};
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;
use prost::Message as _;

use crate::admission::user_identity::identity_message;

/// A field a call's frame carries that has a bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedField {
    UserToken,
    Tenant,
    Identity,
    TraceParent,
    TraceState,
    Baggage,
}

impl BoundedField {
    fn name(self) -> &'static str {
        match self {
            Self::UserToken => "user token",
            Self::Tenant => "tenant",
            Self::Identity => "identity",
            Self::TraceParent => "traceparent",
            Self::TraceState => "tracestate",
            Self::Baggage => "baggage",
        }
    }
}

/// A field over its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldTooLarge {
    pub field: BoundedField,
    pub bytes: usize,
    pub max: usize,
}

impl fmt::Display for FieldTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the {} is {} bytes, over the limit of {} bytes",
            self.field.name(),
            self.bytes,
            self.max
        )
    }
}

fn within(field: BoundedField, bytes: usize, max: usize) -> Result<(), FieldTooLarge> {
    if bytes > max {
        return Err(FieldTooLarge { field, bytes, max });
    }
    Ok(())
}

pub fn user_token(token: &str) -> Result<(), FieldTooLarge> {
    within(BoundedField::UserToken, token.len(), MAX_USER_TOKEN_BYTES)
}

pub fn tenant(tenant: &str) -> Result<(), FieldTooLarge> {
    within(BoundedField::Tenant, tenant.len(), MAX_TENANT_BYTES)
}

pub fn identity(user: &Attributes) -> Result<(), FieldTooLarge> {
    within(
        BoundedField::Identity,
        identity_bytes(user),
        MAX_IDENTITY_BYTES,
    )
}

/// Each part of the trace context against its own bound, the first one over named.
pub fn trace_context(trace: &TraceContext) -> Result<(), FieldTooLarge> {
    within(
        BoundedField::TraceParent,
        trace.traceparent.len(),
        MAX_TRACEPARENT_BYTES,
    )?;
    within(
        BoundedField::TraceState,
        trace.tracestate.len(),
        MAX_TRACESTATE_BYTES,
    )?;
    within(
        BoundedField::Baggage,
        trace.baggage.len(),
        MAX_BAGGAGE_BYTES,
    )
}

/// What the identity message of `user` takes in a message: the subject as the id and every attribute, with the
/// tags and lengths that frame them.
fn identity_bytes(user: &Attributes) -> usize {
    identity_message(user).encoded_len()
}

#[cfg(test)]
#[path = "field_bounds_test.rs"]
mod field_bounds_test;
