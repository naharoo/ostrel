//! What a node reads out of a stream channel for the client that receives on it, and the credits it tells the
//! client that sends on the other channel.

use std::time::Duration;

pub use ostrel_backend::types::StreamItem;
use ostrel_backend::types::{StreamDirection, StreamRef};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

/// How long a node that forwards a stream waits for a notification before it reads the channel again, which is
/// what makes a stream converge when a notification is lost.
pub const STREAM_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// How many entries one read of a channel asks for.
pub const STREAM_READ_BATCH: u32 = 16;

/// A read or a state the Backend did not answer.
#[derive(Debug, thiserror::Error)]
#[error("the Backend did not answer a read of a stream: {0}")]
pub struct ReadFailed(#[from] BackendError);

/// What one read of a channel found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// The entries to forward, in `seq` order, the first one the one the reader was at.
    pub entries: Vec<StreamItem>,
    /// Whether the read filled the batch, so that another read may find more at once.
    pub more: bool,
    /// Whether the entries stop before an entry that does not follow the last one: nothing is forwarded past it.
    pub gap: bool,
}

/// The reading of one channel by the node that forwards it, which keeps its position and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelReader {
    stream: StreamRef,
    next: u64,
    ended: bool,
}

impl ChannelReader {
    pub fn new(call_id: CallId, direction: StreamDirection, from_seq: u64) -> Self {
        Self {
            stream: StreamRef { call_id, direction },
            next: from_seq,
            ended: false,
        }
    }

    /// The reader of what the caller sends to the Responder, from `from_seq`.
    pub fn up(call_id: CallId, from_seq: u64) -> Self {
        Self::new(call_id, StreamDirection::Up, from_seq)
    }

    /// The reader of what the Responder sends to the caller, from the first entry.
    pub fn down(call_id: CallId) -> Self {
        Self::new(call_id, StreamDirection::Down, 1)
    }

    /// Whether the end marker was forwarded, after which nothing is read.
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    /// Reads the next batch and moves past the entries it returns. An entry that is not the one the reader is at
    /// ends the batch before it, whatever follows it: the entries between were taken by another reader.
    pub async fn read(&mut self, backend: &dyn Backend) -> Result<Batch, ReadFailed> {
        if self.ended {
            return Ok(Batch {
                entries: Vec::new(),
                more: false,
                gap: false,
            });
        }
        let found = backend
            .read(&self.stream, self.next, STREAM_READ_BATCH)
            .await?;
        let filled = found.len() >= usize::try_from(STREAM_READ_BATCH).unwrap_or(usize::MAX);
        let mut entries = Vec::with_capacity(found.len());
        let mut gap = false;
        for entry in found {
            let seq = match &entry {
                StreamItem::Item { seq, .. } | StreamItem::End { seq } => *seq,
            };
            if seq != self.next {
                gap = true;
                break;
            }
            self.next = self.next.saturating_add(1);
            let is_end = matches!(entry, StreamItem::End { .. });
            entries.push(entry);
            if is_end {
                self.ended = true;
                break;
            }
        }
        Ok(Batch {
            entries,
            more: filled && !gap && !self.ended,
            gap,
        })
    }
}

/// The credits a client is told of: what the channel it writes was granted since it was last told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credits {
    pub items: u32,
    pub bytes: u64,
}

/// What reading the grant of a channel found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forward {
    /// What to tell the client, none when the grant did not grow.
    pub credits: Option<Credits>,
    /// Whether the client has used all it was told, so that its next entry would be refused and the node polls.
    pub blocked: bool,
}

/// The grant of the channel a client writes, as far as the client was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditForwarder {
    stream: StreamRef,
    told_items: u64,
    told_bytes: u64,
}

impl CreditForwarder {
    /// The forwarder of a channel the client was told `items` and `bytes` of to begin with.
    pub fn new(call_id: CallId, direction: StreamDirection, items: u64, bytes: u64) -> Self {
        Self {
            stream: StreamRef { call_id, direction },
            told_items: items,
            told_bytes: bytes,
        }
    }

    /// The credits the Responder grants the caller, on what the caller sends.
    pub fn up(call_id: CallId, items: u64, bytes: u64) -> Self {
        Self::new(call_id, StreamDirection::Up, items, bytes)
    }

    /// The credits the caller grants the Responder, on what the Responder sends.
    pub fn down(call_id: CallId, items: u64, bytes: u64) -> Self {
        Self::new(call_id, StreamDirection::Down, items, bytes)
    }

    /// Reads the grant and moves the total told up to what it returns. A grant that grew by more than a frame can
    /// say is told in as many frames as it takes, one for each call.
    pub async fn forward(&mut self, backend: &dyn Backend) -> Result<Forward, ReadFailed> {
        let state = backend.stream_state(&self.stream).await?;
        let items = state.granted_seq.saturating_sub(self.told_items);
        let bytes = state.granted_bytes.saturating_sub(self.told_bytes);
        let items = u32::try_from(items).unwrap_or(u32::MAX);
        self.told_items = self.told_items.saturating_add(u64::from(items));
        self.told_bytes = self.told_bytes.saturating_add(bytes);
        let used_all = state.last_seq >= self.told_items || state.cum_bytes >= self.told_bytes;
        Ok(Forward {
            credits: (items > 0 || bytes > 0).then_some(Credits { items, bytes }),
            blocked: used_all && !state.closed && !state.call_terminal,
        })
    }
}

#[cfg(test)]
#[path = "stream_reader_test.rs"]
mod stream_reader_test;
