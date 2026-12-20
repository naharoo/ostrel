//! The stream channels of the fake Backend, judged as the adapters judge them (ostrel-backend-memory is the
//! reference), so that the tests of the core and the edge can append, grant and read without a real Backend.

use std::collections::HashMap;
use std::time::Duration;

use ostrel_backend::types::{
    AppendResult, CallState, Channel, Event, ExpiryKind, ExpirySubject, Next, Resolve,
    ResolveReason, ResolveTarget, StreamDirection, StreamItem, StreamRef, StreamState, Transition,
    expires_at,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::{
    FakeState, forget_completed, moved, publish_call_changed, schedule_call_entry,
    stop_live_attempt,
};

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
        .filter(|idle_timeout| !idle_timeout.is_zero())
        .filter(|_idle_timeout| stored.state == CallState::Running);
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
    if let StreamItem::Item { seq, charged, .. } = &item {
        let bytes = *charged;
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

/// Which of the two ends the Backend gives a stream by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Idle,
    Interrupted,
    /// An item broke the policy: the outcome is the core's, and the attempts stop for the name of its code.
    Violated,
}

impl End {
    fn reason(self) -> &'static str {
        match self {
            Self::Idle => "IDLE_TIMEOUT",
            Self::Interrupted => "STREAM_INTERRUPTED",
            Self::Violated => "VIOLATED",
        }
    }

    fn outcome(self) -> Outcome {
        match self {
            Self::Idle => Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                detail_code: "IDLE_TIMEOUT".to_owned(),
                ..Outcome::default()
            },
            Self::Interrupted => Outcome {
                code: OutcomeCode::StreamInterrupted.into(),
                ..Outcome::default()
            },
            Self::Violated => Outcome::default(),
        }
    }
}

/// The answer to a `resolve` that ends a stream, none for any other.
pub(super) fn resolve_end_of(
    state: &mut FakeState,
    resolve: &Resolve,
    now: Ts,
) -> Option<Result<Transition>> {
    let end = if matches!(resolve.reason, ResolveReason::StreamIdle) {
        End::Idle
    } else if matches!(resolve.reason, ResolveReason::StreamInterrupted { .. }) {
        End::Interrupted
    } else if matches!(resolve.reason, ResolveReason::StreamViolated { .. }) {
        End::Violated
    } else {
        return None;
    };
    let (ResolveTarget::Call(call_id), Next::Final) = (&resolve.target, &resolve.next) else {
        return None;
    };
    let violation = if let ResolveReason::StreamViolated { outcome } = &resolve.reason {
        Some(outcome)
    } else {
        None
    };
    Some(
        resolve_end(state, *call_id, end, violation, now)
            .map_err(|detail| BackendError::Invalid { detail }),
    )
}

/// `resolve(StreamIdle)` and `resolve(StreamInterrupted)` of a streaming call as the memory adapter does: a call
/// with no live attempt completes, a running one keeps running with the outcome pending while its attempt is told
/// to stop; stale for a call that ended or is ending, and, for an idle end, unless the call's idle entry is due or
/// held by a claim. The error is the detail of an `Invalid` answer.
pub(super) fn resolve_end(
    state: &mut FakeState,
    call_id: CallId,
    end: End,
    violation: Option<&Outcome>,
    now: Ts,
) -> std::result::Result<Transition, String> {
    let key = (ExpiryKind::StreamIdle, ExpirySubject::Call(call_id));
    let entry = state.expiry.get(&key).map(|(_id, due)| *due);
    let held = state
        .holds
        .get(&key)
        .is_some_and(|(was_due, _until, _claim)| Some(*was_due) == entry);
    let entry_is_due_or_held = held || entry.is_some_and(|due| due <= now);
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return Ok(Transition::Stale);
    };
    if stored.state.is_terminal() || stored.pending_outcome.is_some() {
        return Ok(Transition::Stale);
    }
    if !matches!(
        ExchangePattern::try_from(stored.call.record.exchange_pattern),
        Ok(ExchangePattern::RequestStream
            | ExchangePattern::StreamRequest
            | ExchangePattern::Channel)
    ) {
        return Err(format!("call {call_id} is not a streaming call"));
    }
    if end == End::Idle && !entry_is_due_or_held {
        return Ok(Transition::Stale);
    }
    let (source, reason) = match violation {
        Some(outcome) => {
            let code = outcome.code();
            if !matches!(code, OutcomeCode::Rejected | OutcomeCode::ResponderFailed) {
                return Err(format!(
                    "a violated stream ends REJECTED or RESPONDER_FAILED, not {}",
                    code.as_str_name()
                ));
            }
            (outcome.clone(), code.as_str_name())
        }
        None => (end.outcome(), end.reason()),
    };
    let decided = stored.decided_outcome(&source);
    if stored.state != CallState::Running && stored.live_attempt().is_none() {
        let attempt = super::attempt_ref(call_id, stored.current_attempt);
        let left = stored.state;
        stored.complete(decided, &bytes::Bytes::new(), now);
        let ended = moved(left, CallState::Completed, stored.outcome.clone());
        forget_completed(state, call_id, attempt);
        return Ok(Transition::Applied(ended));
    }
    stored.pending_outcome = Some(decided);
    stored.state = CallState::Running;
    state.expiry.remove(&key);
    stop_live_attempt(state, call_id, reason, now);
    publish_call_changed(state, call_id, CallState::Running);
    Ok(Transition::Applied(moved(
        CallState::Running,
        CallState::Running,
        None,
    )))
}
