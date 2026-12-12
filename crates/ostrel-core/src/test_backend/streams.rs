//! The stream channels of the fake Backend, judged as the adapters judge them (ostrel-backend-memory is the
//! reference), so that the tests of the core and the edge can append, grant and read without a real Backend.

use std::collections::HashMap;
use std::time::Duration;

use ostrel_backend::types::{
    AppendResult, Channel, Event, ExpiryKind, StreamDirection, StreamItem, StreamRef, StreamState,
    expires_at,
};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use super::{FakeState, schedule_call_entry};

/// How long the channels of a call that ended are kept.
const RETENTION: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct FakeChannel {
    granted_seq: u64,
    granted_bytes: u64,
    last_seq: u64,
    cum_bytes: u64,
    closed: bool,
    /// The last entry taken, kept after it was trimmed: the one entry that is a duplicate when sent again.
    last: Option<StreamItem>,
    log: Vec<StreamItem>,
}

/// What a stream method learns from the call a channel belongs to.
struct Served {
    ended: bool,
    idle_timeout: Option<Duration>,
}

fn invalid<T>(detail: String) -> Result<T> {
    Err(BackendError::Invalid { detail })
}

fn seq_of(item: &StreamItem) -> u64 {
    match item {
        StreamItem::Item { seq, .. } | StreamItem::End { seq } => *seq,
    }
}

fn served(state: &FakeState, stream: &StreamRef) -> Result<Served> {
    let call_id = stream.call_id;
    let Some(stored) = state.admitted.get(&call_id) else {
        return invalid(format!("call {call_id} is unknown"));
    };
    match (
        ExchangePattern::try_from(stored.call.record.exchange_pattern),
        stream.direction,
    ) {
        (Ok(ExchangePattern::Channel), StreamDirection::Up | StreamDirection::Down)
        | (Ok(ExchangePattern::RequestStream), StreamDirection::Down)
        | (Ok(ExchangePattern::StreamRequest), StreamDirection::Up) => {}
        (Ok(ExchangePattern::RequestStream), StreamDirection::Up)
        | (Ok(ExchangePattern::StreamRequest), StreamDirection::Down) => {
            return invalid(format!(
                "call {call_id} has no {:?} channel",
                stream.direction
            ));
        }
        (
            Ok(ExchangePattern::RequestResponse | ExchangePattern::Unspecified) | Err(_),
            StreamDirection::Up | StreamDirection::Down,
        ) => return invalid(format!("call {call_id} is not a streaming call")),
    }
    let idle_timeout = stored
        .call
        .record
        .policy
        .as_ref()
        .and_then(|policy| policy.stream.as_ref())
        .map(|stream| Duration::from_millis(stream.idle_timeout_ms))
        .filter(|idle_timeout| !idle_timeout.is_zero());
    Ok(Served {
        ended: stored.state.is_terminal(),
        idle_timeout,
    })
}

fn publish(state: &mut FakeState, stream: &StreamRef) {
    state.publish(
        Channel::Call(stream.call_id),
        Event::StreamActivity {
            stream: stream.clone(),
        },
    );
}

pub(super) fn grant(
    state: &mut FakeState,
    stream: &StreamRef,
    granted_seq: u64,
    granted_bytes: u64,
) -> Result<()> {
    if served(state, stream)?.ended {
        return Ok(());
    }
    let channel = state.channels.entry(stream.clone()).or_default();
    channel.granted_seq = channel.granted_seq.max(granted_seq);
    channel.granted_bytes = channel.granted_bytes.max(granted_bytes);
    publish(state, stream);
    Ok(())
}

pub(super) fn stream_state(state: &FakeState, stream: &StreamRef) -> Result<StreamState> {
    let ended = served(state, stream)?.ended;
    let channel = state.channels.get(stream);
    Ok(StreamState {
        granted_seq: channel.map_or(0, |channel| channel.granted_seq),
        granted_bytes: channel.map_or(0, |channel| channel.granted_bytes),
        last_seq: channel.map_or(0, |channel| channel.last_seq),
        cum_bytes: channel.map_or(0, |channel| channel.cum_bytes),
        closed: channel.is_some_and(|channel| channel.closed),
        call_terminal: ended,
    })
}

pub(super) fn append(
    state: &mut FakeState,
    stream: &StreamRef,
    item: StreamItem,
    now: Ts,
) -> Result<AppendResult> {
    let served = served(state, stream)?;
    if served.ended {
        return Ok(AppendResult::Closed);
    }
    let channel = state.channels.entry(stream.clone()).or_default();
    if channel.last.as_ref() == Some(&item) {
        return Ok(AppendResult::Duplicate);
    }
    if channel.closed {
        return Ok(AppendResult::Closed);
    }
    if channel.last_seq.checked_add(1) != Some(seq_of(&item)) {
        return Ok(AppendResult::SeqConflict);
    }
    if let StreamItem::Item { seq, payload } = &item {
        let bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let covered = *seq <= channel.granted_seq
            && channel
                .cum_bytes
                .checked_add(bytes)
                .is_some_and(|total| total <= channel.granted_bytes);
        if !covered {
            return Ok(AppendResult::NoCredit);
        }
        channel.cum_bytes += bytes;
    } else {
        channel.closed = true;
    }
    channel.last_seq = seq_of(&item);
    channel.last = Some(item.clone());
    channel.log.push(item);
    if let Some(idle_timeout) = served.idle_timeout {
        let due = expires_at(now, idle_timeout).map_err(|error| BackendError::Invalid {
            detail: error.to_string(),
        })?;
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::StreamIdle,
            stream.call_id,
            due,
        );
    }
    publish(state, stream);
    Ok(AppendResult::Ok)
}

pub(super) fn read(
    state: &mut FakeState,
    stream: &StreamRef,
    from_seq: u64,
    max: u32,
) -> Result<Vec<StreamItem>> {
    served(state, stream)?;
    if from_seq == 0 {
        return invalid("a read starts at seq 1 or later".to_owned());
    }
    if max == 0 {
        return invalid("a read of no items reads nothing".to_owned());
    }
    let Some(channel) = state.channels.get_mut(stream) else {
        return Ok(Vec::new());
    };
    channel.log.retain(|item| seq_of(item) >= from_seq);
    Ok(channel
        .log
        .iter()
        .take(usize::try_from(max).unwrap_or(usize::MAX))
        .cloned()
        .collect())
}

/// The streaming calls that have not ended with a party on `node`, by call id: the caller's node, or the node a
/// live attempt is leased to.
pub(super) fn streaming_calls_of(state: &FakeState, node: &str) -> Vec<CallId> {
    state
        .admitted
        .iter()
        .filter(|(_, stored)| !stored.state.is_terminal())
        .filter(|(_, stored)| {
            matches!(
                ExchangePattern::try_from(stored.call.record.exchange_pattern),
                Ok(ExchangePattern::RequestStream
                    | ExchangePattern::StreamRequest
                    | ExchangePattern::Channel)
            )
        })
        .filter(|(_, stored)| {
            stored.call.record.caller_node == node
                || stored.attempt.as_ref().is_some_and(|attempt| {
                    attempt.record.ended_at.is_none() && attempt.record.node_id.to_string() == node
                })
        })
        .map(|(call_id, _)| *call_id)
        .collect()
}

/// Deletes the channels of up to `limit` calls that ended a retention ago, or that the fake no longer holds;
/// how many channels it deleted.
pub(super) fn sweep(state: &mut FakeState, now: Ts, limit: usize) -> usize {
    let mut calls: Vec<CallId> = state.channels.keys().map(|stream| stream.call_id).collect();
    calls.sort();
    calls.dedup();
    let due: Vec<CallId> = calls
        .into_iter()
        .filter(|call_id| {
            state.admitted.get(call_id).is_none_or(|stored| {
                stored
                    .completed_at
                    .and_then(|completed_at| expires_at(completed_at, RETENTION).ok())
                    .is_some_and(|due| due <= now)
            })
        })
        .take(limit)
        .collect();
    let before = state.channels.len();
    state
        .channels
        .retain(|stream, _channel| !due.contains(&stream.call_id));
    before - state.channels.len()
}

/// The channels the fake holds, by stream.
pub(super) type FakeChannels = HashMap<StreamRef, FakeChannel>;
