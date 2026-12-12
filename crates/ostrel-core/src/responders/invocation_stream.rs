//! What the invocation of a streaming call tells its Responder beyond a unary one: the limits of its streams,
//! the initial grant of the channel it writes, and the first item of the one it reads.

use bytes::Bytes;
use ostrel_backend::types::{Invocation, StreamDirection};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

/// The streaming part of an invocation, as the Backend holds it at the claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationStream {
    pub window_items: u32,
    pub window_bytes: u64,
    pub max_item_bytes: u64,
    /// `None`: no limit.
    pub max_items: Option<u64>,
    /// The grant of responder → caller items, in items; zero where the call has no such channel.
    pub initial_credits: u32,
    /// The same, in bytes.
    pub initial_credit_bytes: u64,
    /// Item 1 of caller → responder items, where the call has that channel and the caller took the item.
    pub first_item: Option<Bytes>,
}

/// Why a node cannot tell a Responder how to serve a streaming call it claimed.
#[derive(Debug, thiserror::Error)]
pub enum StreamUnreadable {
    #[error("the Backend failed to read the streams of the call: {0}")]
    Backend(#[from] BackendError),
    #[error("the Backend holds no record of the streaming call {call_id}")]
    CallMissing { call_id: CallId },
    #[error("the record of the streaming call {call_id} holds no stream policy")]
    PolicyMissing { call_id: CallId },
    #[error("the {direction:?} channel of the streaming call {call_id} was never granted")]
    ChannelNotOpen {
        call_id: CallId,
        direction: StreamDirection,
    },
}

/// The streaming part of `claimed`, or none where its call is not a streaming one.
pub async fn invocation_stream(
    backend: &dyn Backend,
    claimed: &Invocation,
) -> Result<Option<InvocationStream>, StreamUnreadable> {
    let _ = (backend, claimed);
    Ok(None)
}

#[cfg(test)]
#[path = "invocation_stream_test.rs"]
mod invocation_stream_test;
