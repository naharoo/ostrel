//! What a node writes into a stream channel for the client that sends on it: its items, its end marker, and the
//! grant of the channel the client receives on.

use bytes::Bytes;
use ostrel_backend::types::{StreamDirection, StreamRef};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

/// Why a client's entry was not taken into its channel.
#[derive(Debug, thiserror::Error)]
pub enum WriteRefused {
    #[error("an item was sent beyond the credit granted")]
    NoCredit,
    #[error("the entry does not follow the last entry of the stream")]
    OutOfOrder,
    #[error("the stream is closed")]
    Closed,
    #[error("the Backend did not take the entry: {0}")]
    Backend(#[from] BackendError),
}

/// The entries one client sends on one channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelWriter {
    stream: StreamRef,
}

impl ChannelWriter {
    pub fn new(call_id: CallId, direction: StreamDirection) -> Self {
        Self {
            stream: StreamRef { call_id, direction },
        }
    }

    /// Appends the item the client numbered `seq`.
    pub async fn item(
        &self,
        _backend: &dyn Backend,
        _seq: u64,
        _payload: Bytes,
    ) -> Result<(), WriteRefused> {
        let _ = self.stream.call_id;
        Err(WriteRefused::Closed)
    }

    /// Appends the end marker the client numbered `seq`, which needs no credit.
    pub async fn half_close(&self, _backend: &dyn Backend, _seq: u64) -> Result<(), WriteRefused> {
        let _ = self.stream.call_id;
        Err(WriteRefused::Closed)
    }
}

/// The cumulative grant of one channel, kept by the node that grants it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelGrants {
    stream: StreamRef,
}

impl ChannelGrants {
    pub fn new(call_id: CallId, direction: StreamDirection) -> Self {
        Self {
            stream: StreamRef { call_id, direction },
        }
    }

    /// Adds `items` and `bytes` to the total and grants the whole total.
    pub async fn add(
        &mut self,
        _backend: &dyn Backend,
        _items: u32,
        _bytes: u64,
    ) -> Result<(), BackendError> {
        let _ = self.stream.call_id;
        Ok(())
    }
}

#[cfg(test)]
#[path = "stream_writer_test.rs"]
mod stream_writer_test;
