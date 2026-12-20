//! What the reapers do about a stream that must end: idle, or held by a node that is lost.

use ostrel_backend::types::{
    ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;
use ostrel_values::NodeId;

use crate::armed_waits::{STREAM_DRAIN_GRACE_LABEL, announced};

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

/// The `StreamIdle` reaper's handler. The transition out of a non-terminal state removes the entry itself, so
/// the entry is only acknowledged when the stream had already ended, is ending, or an item moved the entry after
/// the claim: the Backend answers stale for each of them.
pub async fn stream_idle_due(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    call_id: CallId,
) -> Result<StreamEnded, BackendError> {
    let ended = end_stream(backend, ResolveReason::StreamIdle, call_id).await?;
    if ended == StreamEnded::Stale {
        backend
            .ack_expired(
                ExpiryKind::StreamIdle,
                claim_id,
                std::slice::from_ref(entry),
            )
            .await?;
    }
    Ok(ended)
}

/// Ends every streaming call a lost node held, one after the other. A resolve that fails ends the pass with
/// its failure: the calls left are resolved by the next pass, which the failure brings about, and a call that
/// was resolved is stale for it.
pub async fn interrupt_streams_of(
    backend: &dyn Backend,
    node_id: &NodeId,
) -> Result<Interrupted, BackendError> {
    let mut interrupted = Interrupted {
        applied: 0,
        stale: 0,
    };
    for call_id in backend.streaming_calls_of(node_id).await? {
        match end_stream(
            backend,
            ResolveReason::StreamInterrupted { detail_code: None },
            call_id,
        )
        .await?
        {
            StreamEnded::Applied => interrupted.applied += 1,
            StreamEnded::Stale => interrupted.stale += 1,
        }
    }
    Ok(interrupted)
}

/// What a draining node does about the streams it holds: it gives them `grace` on `clock`, which is what lets
/// the items in flight flush, and then ends every one with `STREAM_INTERRUPTED`. A failure is the Backend's to
/// repeat: the node's lease is given up when its drain ends, which makes the `NodeLease` entry due at once for
/// the other nodes, and their handler interrupts what this one could not.
pub async fn interrupt_streams_after(
    backend: &dyn Backend,
    clock: &dyn ostrel_backend::Clock,
    node_id: &NodeId,
    grace: std::time::Duration,
) -> Result<Interrupted, BackendError> {
    announced(
        &STREAM_DRAIN_GRACE_LABEL,
        crate::node_clock::wait_on(clock, grace),
    )
    .await;
    interrupt_streams_of(backend, node_id).await
}

/// Ends one streaming call `STREAM_INTERRUPTED`: the Session that carried its Responder's stream is gone, or the
/// channel of its stream holds a gap (`SEQ_GAP`).
/// Stale when the call has ended or is ending already, which is no failure.
pub async fn interrupt_stream(
    backend: &dyn Backend,
    call_id: CallId,
    detail_code: Option<&'static str>,
) -> Result<StreamEnded, BackendError> {
    end_stream(
        backend,
        ResolveReason::StreamInterrupted {
            detail_code: detail_code.map(str::to_owned),
        },
        call_id,
    )
    .await
}

/// Ends one streaming call with the outcome the core decided for an item that broke its stream's policy. Stale
/// when the call has ended or is ending already, which is no failure: the first end decided wins.
pub async fn end_stream_violating(
    backend: &dyn Backend,
    call_id: CallId,
    outcome: Outcome,
) -> Result<StreamEnded, BackendError> {
    end_stream(backend, ResolveReason::StreamViolated { outcome }, call_id).await
}

async fn end_stream(
    backend: &dyn Backend,
    reason: ResolveReason,
    call_id: CallId,
) -> Result<StreamEnded, BackendError> {
    let ended = Resolve {
        reason,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    };
    Ok(match backend.resolve(ended).await? {
        Transition::Applied(_) => StreamEnded::Applied,
        Transition::Stale => StreamEnded::Stale,
    })
}

#[cfg(test)]
#[path = "stream_end_test.rs"]
mod stream_end_test;
