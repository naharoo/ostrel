use std::collections::{BTreeSet, HashMap, VecDeque};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AppendResult, CallState, Channel, Event, ExpiryKind, StreamDirection, StreamItem, StreamRef,
    StreamState, TtlError, expires_at,
};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use super::State;
use super::expiry::call_entry;
use super::stored::Stored;
use super::sweep::{batch_size, count};
use super::time::due_after;

/// How long the channels of a call that ended are kept.
const RETENTION: Duration = Duration::from_secs(60);

/// The stream channels of the streaming calls: one ordered log per direction, with its grant and its counts.
#[derive(Debug, Default)]
pub(crate) struct StreamsState {
    channels: HashMap<StreamRef, StreamChannel>,
}

/// One channel. It exists once it was granted credit or took an entry.
#[derive(Debug, Default)]
struct StreamChannel {
    granted_seq: u64,
    granted_bytes: u64,
    last_seq: u64,
    cum_bytes: u64,
    closed: bool,
    /// The last entry taken, kept whole after it was trimmed: the one entry that can be sent again.
    last: Option<StreamItem>,
    log: VecDeque<StreamItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum StreamsError {
    #[error("call {call_id} is unknown")]
    UnknownCall { call_id: CallId },
    #[error("call {call_id} is not a streaming call")]
    NotStreaming { call_id: CallId },
    #[error("call {call_id} has no {direction:?} channel")]
    NoSuchChannel {
        call_id: CallId,
        direction: StreamDirection,
    },
    #[error("a read starts at seq 1 or later")]
    ReadFromZero,
    #[error("a read of no items reads nothing")]
    ReadOfNothing,
    #[error(transparent)]
    IdleTimeout(#[from] TtlError),
}

impl From<StreamsError> for BackendError {
    fn from(error: StreamsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// What a stream method learns from the call a channel belongs to.
struct Served {
    ended: bool,
    /// Whether a responder has claimed the call: only then is the stream's idle clock running.
    claimed: bool,
    idle_timeout: Option<Duration>,
}

/// What an `append` does with an entry, decided by the channel's state alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Take,
    Refuse(AppendResult),
}

impl StreamChannel {
    fn verdict(&self, item: &StreamItem) -> Verdict {
        if self.last.as_ref() == Some(item) {
            return Verdict::Refuse(AppendResult::Duplicate);
        }
        if self.closed {
            return Verdict::Refuse(AppendResult::Closed);
        }
        let seq = match item {
            StreamItem::Item { seq, .. } | StreamItem::End { seq } => *seq,
        };
        if self.last_seq.checked_add(1) != Some(seq) {
            return Verdict::Refuse(AppendResult::SeqConflict);
        }
        match item {
            StreamItem::End { .. } => Verdict::Take,
            StreamItem::Item { payload, .. } => {
                let bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
                let fits = seq <= self.granted_seq
                    && self
                        .cum_bytes
                        .checked_add(bytes)
                        .is_some_and(|total| total <= self.granted_bytes);
                if fits {
                    Verdict::Take
                } else {
                    Verdict::Refuse(AppendResult::NoCredit)
                }
            }
        }
    }

    fn take(&mut self, item: StreamItem) {
        match &item {
            StreamItem::Item { seq, payload } => {
                self.last_seq = *seq;
                self.cum_bytes = self
                    .cum_bytes
                    .saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX));
            }
            StreamItem::End { seq } => {
                self.last_seq = *seq;
                self.closed = true;
            }
        }
        self.last = Some(item.clone());
        self.log.push_back(item);
    }

    fn state(&self, call_terminal: bool) -> StreamState {
        StreamState {
            granted_seq: self.granted_seq,
            granted_bytes: self.granted_bytes,
            last_seq: self.last_seq,
            cum_bytes: self.cum_bytes,
            closed: self.closed,
            call_terminal,
        }
    }

    /// Drops the entries before `from_seq` and returns up to `max` of the rest.
    fn read(&mut self, from_seq: u64, max: NonZeroU32) -> Vec<StreamItem> {
        while self.log.front().is_some_and(|item| seq_of(item) < from_seq) {
            self.log.pop_front();
        }
        self.log.iter().take(batch_size(max)).cloned().collect()
    }
}

fn seq_of(item: &StreamItem) -> u64 {
    match item {
        StreamItem::Item { seq, .. } | StreamItem::End { seq } => *seq,
    }
}

impl State {
    pub(crate) fn grant_stream(
        &mut self,
        stream: &StreamRef,
        granted_seq: u64,
        granted_bytes: u64,
        now: Ts,
    ) -> Result<(), StreamsError> {
        if self.served(stream, now)?.ended {
            return Ok(());
        }
        let channel = self.streams.channels.entry(stream.clone()).or_default();
        channel.granted_seq = channel.granted_seq.max(granted_seq);
        channel.granted_bytes = channel.granted_bytes.max(granted_bytes);
        self.publish_stream_activity(stream);
        Ok(())
    }

    pub(crate) fn stream_state(
        &self,
        stream: &StreamRef,
        now: Ts,
    ) -> Result<StreamState, StreamsError> {
        let served = self.served(stream, now)?;
        Ok(self.streams.channels.get(stream).map_or_else(
            || StreamChannel::default().state(served.ended),
            |channel| channel.state(served.ended),
        ))
    }

    pub(crate) fn append_stream(
        &mut self,
        stream: &StreamRef,
        item: StreamItem,
        now: Ts,
    ) -> Result<AppendResult, StreamsError> {
        let served = self.served(stream, now)?;
        if served.ended {
            return Ok(AppendResult::Closed);
        }
        let verdict = self.streams.channels.get(stream).map_or_else(
            || StreamChannel::default().verdict(&item),
            |channel| channel.verdict(&item),
        );
        if let Verdict::Refuse(refused) = verdict {
            return Ok(refused);
        }
        let idle_due = served
            .idle_timeout
            .filter(|_idle_timeout| served.claimed)
            .map(|idle_timeout| expires_at(now, idle_timeout))
            .transpose()?;
        self.streams
            .channels
            .entry(stream.clone())
            .or_default()
            .take(item);
        if let Some(due) = idle_due {
            self.expiry
                .schedule(call_entry(ExpiryKind::StreamIdle, stream.call_id), due);
        }
        self.publish_stream_activity(stream);
        Ok(AppendResult::Ok)
    }

    pub(crate) fn read_stream(
        &mut self,
        stream: &StreamRef,
        from_seq: u64,
        max: u32,
        now: Ts,
    ) -> Result<Vec<StreamItem>, StreamsError> {
        self.served(stream, now)?;
        if from_seq == 0 {
            return Err(StreamsError::ReadFromZero);
        }
        let max = NonZeroU32::new(max).ok_or(StreamsError::ReadOfNothing)?;
        Ok(self
            .streams
            .channels
            .get_mut(stream)
            .map_or_else(Vec::new, |channel| channel.read(from_seq, max)))
    }

    /// Deletes the channels of up to `batch` calls that ended a retention ago or that nobody can read any more;
    /// how many channels it deleted.
    pub(crate) fn sweep_streams(&mut self, now: Ts, batch: NonZeroU32) -> u64 {
        let calls: BTreeSet<CallId> = self
            .streams
            .channels
            .keys()
            .map(|stream| stream.call_id)
            .collect();
        let due: Vec<CallId> = calls
            .into_iter()
            .filter(|call_id| self.channels_are_due(call_id, now))
            .take(batch_size(batch))
            .collect();
        let before = self.streams.channels.len();
        self.streams
            .channels
            .retain(|stream, _| !due.contains(&stream.call_id));
        count(before - self.streams.channels.len())
    }

    fn channels_are_due(&self, call_id: &CallId, now: Ts) -> bool {
        let Some(stored) = self.calls.live(call_id, now) else {
            return true;
        };
        stored
            .completed_at()
            .and_then(|completed_at| due_after(completed_at, RETENTION))
            .is_some_and(|due| due <= now)
    }

    /// The call a channel belongs to, which must be a streaming call that has that channel.
    fn served(&self, stream: &StreamRef, now: Ts) -> Result<Served, StreamsError> {
        let call_id = stream.call_id;
        let stored = self
            .calls
            .live(&call_id, now)
            .ok_or(StreamsError::UnknownCall { call_id })?;
        if matches!(stored, Stored::Broadcast(_)) {
            return Err(StreamsError::NotStreaming { call_id });
        }
        let snapshot = stored.snapshot();
        let has_channel = match (snapshot.exchange_pattern, stream.direction) {
            (ExchangePattern::RequestResponse | ExchangePattern::Unspecified, _) => {
                return Err(StreamsError::NotStreaming { call_id });
            }
            (ExchangePattern::Channel, _)
            | (ExchangePattern::RequestStream, StreamDirection::Down)
            | (ExchangePattern::StreamRequest, StreamDirection::Up) => true,
            (ExchangePattern::RequestStream, StreamDirection::Up)
            | (ExchangePattern::StreamRequest, StreamDirection::Down) => false,
        };
        if !has_channel {
            return Err(StreamsError::NoSuchChannel {
                call_id,
                direction: stream.direction,
            });
        }
        Ok(Served {
            ended: stored.state().is_terminal(),
            claimed: stored.state() == CallState::Running,
            idle_timeout: snapshot.stream_idle_timeout,
        })
    }

    fn publish_stream_activity(&mut self, stream: &StreamRef) {
        self.notifications.publish(
            &Channel::Call(stream.call_id),
            &Event::StreamActivity {
                stream: stream.clone(),
            },
        );
    }
}

#[cfg(test)]
#[path = "streams_test.rs"]
mod streams_test;
