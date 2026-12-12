//! What the reapers do about a stream that must end: idle, or held by a node that is lost.

use ostrel_backend::types::{ClaimId, ExpiryId};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{CallId, NodeId};

/// What the end of an idle stream did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEnded {
    /// The Backend ended the stream: it completed, or it is ending while its attempt stops.
    Applied,
    /// The stream has ended, is ending, or an item moved its idle entry after the claim. Nothing changed.
    Stale,
}

/// How many of the streaming calls of a lost node were ended, and how many had ended already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interrupted {
    pub applied: usize,
    pub stale: usize,
}

/// The `StreamIdle` reaper's handler.
pub async fn stream_idle_due(
    _backend: &dyn Backend,
    _entry: &ExpiryId,
    _claim_id: &ClaimId,
    _call_id: CallId,
) -> Result<StreamEnded, BackendError> {
    Ok(StreamEnded::Stale)
}

/// Ends every streaming call a lost node held.
pub async fn interrupt_streams_of(
    _backend: &dyn Backend,
    _node_id: &NodeId,
) -> Result<Interrupted, BackendError> {
    Ok(Interrupted {
        applied: 0,
        stale: 0,
    })
}

#[cfg(test)]
#[path = "stream_end_test.rs"]
mod stream_end_test;
