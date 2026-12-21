//! What the invocation of a streaming call tells its Responder beyond a unary one: the limits of its streams,
//! the initial grant of the channel it writes, and the first item of the one it reads.

use bytes::Bytes;
use ostrel_backend::types::{Invocation, StreamDirection, StreamItem, StreamRef, StreamState};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::Stream as StreamPolicy;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, OpValidity};

use super::attempt_live::attempt_is_live;
use crate::call_log::CallLogContext;
use crate::stream_items::{ItemJudge, ItemRules, Sender};
use crate::stream_seal::{ChannelPlace, StreamSealer};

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
    /// The judge of the items the Responder sends, none where the call has no such channel.
    pub down_judge: Option<ItemJudge>,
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
    #[error(
        "the header of the streaming call {call_id} carried a first item that its channel does not hold"
    )]
    FirstItemMissing { call_id: CallId },
    #[error("the first item of the streaming call {call_id} cannot be opened: {failure}")]
    FirstItemUnopenable {
        call_id: CallId,
        failure: crate::payload_seal::SealFailure,
    },
    #[error(
        "the attempt of the streaming call {call_id} is no longer live: the Backend may have given the call to another"
    )]
    AttemptGone { call_id: CallId },
    #[error("the {direction:?} channel of the streaming call {call_id} was never granted")]
    ChannelNotOpen {
        call_id: CallId,
        direction: StreamDirection,
    },
    #[error(
        "the node cannot read the response type of the streaming call {call_id}, so it cannot judge its items"
    )]
    SchemaMissing { call_id: CallId },
}

/// The streaming part of `claimed`, or none where its call is not a streaming one.
///
/// The limits come from the policy the call was admitted under, the grant of `down` and the opening of `up`
/// from the Backend's own channels: a channel nobody granted was never opened by the node that admitted the
/// call, and a Responder is not told how to serve a call whose channel is not there.
pub async fn invocation_stream(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    sealer: &StreamSealer<'_>,
    claimed: &Invocation,
) -> Result<Option<InvocationStream>, StreamUnreadable> {
    let (reads_up, writes_down) = match claimed.exchange_pattern {
        ExchangePattern::RequestStream => (false, true),
        ExchangePattern::StreamRequest => (true, false),
        ExchangePattern::Channel => (true, true),
        ExchangePattern::Unspecified | ExchangePattern::RequestResponse => return Ok(None),
    };
    let call_id = claimed.attempt_ref.call_id;
    let place = place_of(claimed);
    let record = backend
        .call(&call_id)
        .await?
        .ok_or(StreamUnreadable::CallMissing { call_id })?;
    let logs_payloads = record
        .init
        .policy
        .as_ref()
        .is_some_and(|policy| policy.log_payloads);
    let policy = record
        .init
        .policy
        .clone()
        .and_then(|policy| policy.stream)
        .ok_or(StreamUnreadable::PolicyMissing { call_id })?;
    if reads_up {
        open_grant(backend, call_id, StreamDirection::Up).await?;
    }
    let (initial_credits, initial_credit_bytes) = if writes_down {
        let down = open_grant(backend, call_id, StreamDirection::Down).await?;
        (
            u32::try_from(down.granted_seq).unwrap_or(u32::MAX),
            down.granted_bytes,
        )
    } else {
        (0, 0)
    };
    let first_item = if record.init.first_item_carried {
        let item = first_item_of_up(backend, sealer, &place)
            .await?
            .ok_or(StreamUnreadable::FirstItemMissing { call_id })?;
        if claimed.encrypt_payloads && !attempt_is_live(backend, &claimed.attempt_ref).await {
            return Err(StreamUnreadable::AttemptGone { call_id });
        }
        Some(item)
    } else {
        None
    };
    Ok(Some(InvocationStream {
        window_items: policy.window_items,
        window_bytes: policy.window_bytes,
        max_item_bytes: policy.max_item_bytes,
        max_items: policy.max_items,
        initial_credits,
        initial_credit_bytes,
        first_item,
        down_judge: down_judge_of(backend, latest, claimed, &policy, writes_down)
            .await?
            .map(|judge| {
                if logs_payloads {
                    judge.logging_its_first_item(CallLogContext::of_attempt(
                        &record,
                        &claimed.attempt_ref,
                    ))
                } else {
                    judge
                }
            }),
    }))
}

/// What the items of the channels of the call `claimed` belongs to are bound to.
pub fn place_of(claimed: &Invocation) -> ChannelPlace {
    ChannelPlace {
        call_id: claimed.attempt_ref.call_id,
        op: claimed.op.clone(),
        tenant: claimed.tenant.clone(),
        encrypt_payloads: claimed.encrypt_payloads,
        deadline: claimed.deadline,
    }
}

/// The judge of the Responder's items, which the stream's policy and the op's response type set up. Where the
/// node cannot read the response type the call is not delivered: the Responder is promised items that were judged.
async fn down_judge_of(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    claimed: &Invocation,
    policy: &StreamPolicy,
    writes_down: bool,
) -> Result<Option<ItemJudge>, StreamUnreadable> {
    if !writes_down {
        return Ok(None);
    }
    let call_id = claimed.attempt_ref.call_id;
    let missing = StreamUnreadable::SchemaMissing { call_id };
    let revision = latest
        .admitted_revision(backend, claimed.op.package(), claimed.revision)
        .await
        .map_err(|error| {
            tracing::warn!(%error, %call_id, "the revision of a streaming call could not be read");
            StreamUnreadable::SchemaMissing { call_id }
        })?
        .ok_or_else(|| StreamUnreadable::SchemaMissing { call_id })?;
    let Some(OpValidity::Valid(valid)) = revision.op(&claimed.op).map(LoadedOp::validity) else {
        return Err(missing);
    };
    Ok(Some(ItemJudge::new(
        ItemRules {
            max_item_bytes: policy.max_item_bytes,
            max_items: policy.max_items.filter(|limit| *limit > 0),
            validate: policy.validate_items,
            schema: valid.response_schema().clone(),
        },
        Sender::Responder,
        0,
    )))
}

/// The state of a channel of the call, which must have been granted.
async fn open_grant(
    backend: &dyn Backend,
    call_id: CallId,
    direction: StreamDirection,
) -> Result<StreamState, StreamUnreadable> {
    let state = backend
        .stream_state(&StreamRef { call_id, direction })
        .await?;
    if state.granted_seq == 0 {
        return Err(StreamUnreadable::ChannelNotOpen { call_id, direction });
    }
    Ok(state)
}

/// Item 1 of `up`, which nothing has read or trimmed before the Responder is told of the call.
async fn first_item_of_up(
    backend: &dyn Backend,
    sealer: &StreamSealer<'_>,
    place: &ChannelPlace,
) -> Result<Option<Bytes>, StreamUnreadable> {
    let call_id = place.call_id;
    let stream = StreamRef {
        call_id,
        direction: StreamDirection::Up,
    };
    let entries = backend.read(&stream, 1, 1).await?;
    let stored = entries.into_iter().find_map(|entry| match entry {
        StreamItem::Item {
            seq: 1, payload, ..
        } => Some(payload),
        StreamItem::Item { .. } | StreamItem::End { .. } => None,
    });
    match stored {
        Some(stored) => sealer
            .open_item(place, StreamDirection::Up, 1, stored)
            .await
            .map(Some)
            .map_err(|failure| StreamUnreadable::FirstItemUnopenable { call_id, failure }),
        None => Ok(None),
    }
}

#[cfg(test)]
#[path = "invocation_stream_test.rs"]
mod invocation_stream_test;
