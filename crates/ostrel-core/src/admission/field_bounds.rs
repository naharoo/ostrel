//! The fields of a call's frame that travel beside its payload, each held to a bound so that a payload at its cap
//! is always carried.

use std::fmt;

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_proto::frame_bounds::{
    MAX_IDENTITY_BYTES, MAX_TENANT_BYTES, MAX_TRACE_CONTEXT_BYTES, MAX_USER_TOKEN_BYTES,
};
use ostrel_proto::ostrel::gateway::v1::TraceContext;

/// The width a number or a flag of an identity counts as.
const NUMBER_BYTES: usize = 8;
const FLAG_BYTES: usize = 1;

/// A field a call's frame carries that has a bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedField {
    UserToken,
    Tenant,
    Identity,
    TraceContext,
}

impl BoundedField {
    fn name(self) -> &'static str {
        match self {
            Self::UserToken => "user token",
            Self::Tenant => "tenant",
            Self::Identity => "identity",
            Self::TraceContext => "trace context",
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

pub fn trace_context(trace: &TraceContext) -> Result<(), FieldTooLarge> {
    let bytes = trace.traceparent.len() + trace.tracestate.len() + trace.baggage.len();
    within(BoundedField::TraceContext, bytes, MAX_TRACE_CONTEXT_BYTES)
}

/// What the name and the value of each attribute of `user` take.
fn identity_bytes(user: &Attributes) -> usize {
    user.into_iter()
        .map(|(name, value)| {
            name.len()
                + match value {
                    AttributeValue::String(text) => text.len(),
                    AttributeValue::StringList(values) => values.iter().map(String::len).sum(),
                    AttributeValue::Int(_) => NUMBER_BYTES,
                    AttributeValue::Bool(_) => FLAG_BYTES,
                }
        })
        .sum()
}

#[cfg(test)]
#[path = "field_bounds_test.rs"]
mod field_bounds_test;
