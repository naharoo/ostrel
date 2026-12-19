//! A claimed invocation as its responder reads it.

use ostrel_core::responders::{Invocation, InvocationStream, InvocationTypes};
use ostrel_core::trace_context::attempt_context;
use ostrel_gateway_proto::identifiers::RegId;
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame::Frame;
use ostrel_proto::ostrel::internal::v1::{CallMetadata, ForwardBlob};
use prost::Message as _;

use crate::gateway::frames::{timestamp, wire_duration};
use crate::gateway::session::frames::wire_attempt;

/// Why a node can deliver nothing of a call it claimed an attempt of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnreadableInvocation {
    #[error("the call's custom metadata does not decode")]
    Metadata,
    #[error("the call's forwarded identities do not decode")]
    Identities,
    #[error("the token the call forwards is not text")]
    ForwardedToken,
}

/// The invocation of one claimed attempt, as its responder reads it, naming the registration it was claimed
/// through.
///
/// The message types come from the node, which holds the revision the call was admitted under; `stream` is
/// what the node read of the call's streams, and is none for a call that does not stream.
pub fn invocation(
    claimed: &Invocation,
    reg_id: RegId,
    types: &InvocationTypes,
    stream: Option<&InvocationStream>,
    time_left: Option<std::time::Duration>,
) -> Result<wire::SessionServerFrame, UnreadableInvocation> {
    let metadata = CallMetadata::decode(claimed.metadata.clone())
        .map_err(|_undecodable| UnreadableInvocation::Metadata)?;
    let forward = ForwardBlob::decode(claimed.forward.clone())
        .map_err(|_undecodable| UnreadableInvocation::Identities)?;
    let forwarded_token = claimed
        .forwarded_token
        .as_ref()
        .map_or_else(
            || Ok(String::new()),
            |token| String::from_utf8(token.expose().to_vec()),
        )
        .map_err(|_not_text| UnreadableInvocation::ForwardedToken)?;
    Ok(wire::SessionServerFrame {
        frame: Some(Frame::Invocation(wire::Invocation {
            r#ref: Some(wire_attempt(&claimed.attempt_ref)),
            op: claimed.op.to_string(),
            revision: claimed.revision.get(),
            exchange_pattern: claimed.exchange_pattern.into(),
            deadline: Some(timestamp(claimed.deadline)),
            attempt: claimed.attempt_ref.attempt.get(),
            idempotency_key: claimed.idempotency_key.clone().unwrap_or_default(),
            payload: payload(claimed, stream),
            metadata: metadata.entries,
            trace: Some(attempt_context(&claimed.trace, claimed.attempt_span_id)),
            client: forward.client,
            user: forward.user,
            lease_expires_at: Some(timestamp(claimed.lease_expires_at)),
            forwarded_token,
            tenant: claimed.tenant.clone(),
            declared_errors: claimed.declared_errors.clone(),
            initial_credits: stream.map_or(0, |stream| stream.initial_credits),
            initial_credit_bytes: stream.map_or(0, |stream| stream.initial_credit_bytes),
            stream: stream.map(stream_limits),
            progress_interval: claimed
                .progress_interval
                .and_then(|interval| prost_types::Duration::try_from(interval).ok()),
            attempt_deadline: claimed.attempt_deadline.map(timestamp),
            reg_id: reg_id.to_string(),
            time_left: time_left.map(wire_duration),
            request_type: types.request.clone(),
            response_type: types.response.clone(),
        })),
    })
}

/// The payload of the invocation: the request of a call whose caller sends no items, and item 1 of what it
/// sends where the node read one, which the call keeps in its channel and not in its record.
fn payload(claimed: &Invocation, stream: Option<&InvocationStream>) -> Option<Vec<u8>> {
    match claimed.exchange_pattern {
        ExchangePattern::StreamRequest | ExchangePattern::Channel => stream
            .and_then(|stream| stream.first_item.as_ref())
            .map(|item| item.to_vec()),
        ExchangePattern::Unspecified
        | ExchangePattern::RequestResponse
        | ExchangePattern::RequestStream => Some(claimed.payload.to_vec()),
    }
}

/// The limits of a stream as the wire states them, where no limit on the number of items is zero.
fn stream_limits(stream: &InvocationStream) -> wire::StreamLimits {
    wire::StreamLimits {
        window_items: stream.window_items,
        window_bytes: stream.window_bytes,
        max_item_bytes: stream.max_item_bytes,
        max_items: stream.max_items.unwrap_or(0),
    }
}

#[cfg(test)]
#[path = "invocations_test.rs"]
mod invocations_test;
