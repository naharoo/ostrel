//! What a node writes into a stream channel for the client that sends on it: its items, its end marker, and the
//! grant of the channel the client receives on.

use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;

use crate::payload_seal::SealFailure;
use crate::stream_seal::{ChannelPlace, StreamSealer};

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
    #[error("the item could not be sealed: {0}")]
    Sealing(Box<SealFailure>),
}

impl From<SealFailure> for WriteRefused {
    fn from(failure: SealFailure) -> Self {
        Self::Sealing(Box::new(failure))
    }
}

/// The entries one client sends on one channel. Its clones write the same channel and remember the same last item.
#[derive(Debug, Clone)]
pub struct ChannelWriter {
    stream: StreamRef,
    place: Arc<ChannelPlace>,
    last_item: Arc<Mutex<Option<SealedItem>>>,
}

/// The item of the highest seq the writer sealed: what a resend of the same seq and plaintext is appended as. An
/// item below it can only be refused, and leaves it be.
#[derive(Debug)]
struct SealedItem {
    seq: u64,
    plaintext: Bytes,
    envelope: Bytes,
}

impl PartialEq for ChannelWriter {
    fn eq(&self, other: &Self) -> bool {
        self.stream == other.stream && self.place == other.place
    }
}

impl Eq for ChannelWriter {}

impl ChannelWriter {
    pub fn new(place: ChannelPlace, direction: StreamDirection) -> Self {
        Self {
            stream: StreamRef {
                call_id: place.call_id,
                direction,
            },
            place: Arc::new(place),
            last_item: Arc::default(),
        }
    }

    /// Whether `other` is a clone of this writer, so that a resend through either finds what the other sealed.
    pub fn shares_item_memory(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.last_item, &other.last_item)
    }

    /// The items and the end marker the caller sends to the Responder.
    pub fn up(place: ChannelPlace) -> Self {
        Self::new(place, StreamDirection::Up)
    }

    /// The items and the end marker the Responder sends to the caller.
    pub fn down(place: ChannelPlace) -> Self {
        Self::new(place, StreamDirection::Down)
    }

    /// Appends the item the client numbered `seq`, sealed as the op says and charged the bytes of `payload` as the
    /// client sent it. An item sent again with the same seq and the same payload is appended as the bytes it was
    /// first sealed as: sealing draws a fresh nonce, and the Backend only knows a duplicate by its bytes.
    pub async fn item(
        &self,
        backend: &dyn Backend,
        sealer: &StreamSealer<'_>,
        seq: u64,
        payload: Bytes,
    ) -> Result<(), WriteRefused> {
        let charged = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let payload = self.sealed(sealer, seq, payload).await?;
        self.append(
            backend,
            StreamItem::Item {
                seq,
                payload,
                charged,
            },
        )
        .await
    }

    async fn sealed(
        &self,
        sealer: &StreamSealer<'_>,
        seq: u64,
        plaintext: Bytes,
    ) -> Result<Bytes, SealFailure> {
        if !self.place.encrypt_payloads {
            return sealer
                .seal_item(&self.place, self.stream.direction, seq, plaintext)
                .await;
        }
        if let Some(envelope) = self.remembered(seq, &plaintext) {
            return Ok(envelope);
        }
        let envelope = sealer
            .seal_item(&self.place, self.stream.direction, seq, plaintext.clone())
            .await?;
        let mut last = self
            .last_item
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.as_ref().is_none_or(|sealed| sealed.seq <= seq) {
            *last = Some(SealedItem {
                seq,
                plaintext,
                envelope: envelope.clone(),
            });
        }
        Ok(envelope)
    }

    fn remembered(&self, seq: u64, plaintext: &Bytes) -> Option<Bytes> {
        self.last_item
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|sealed| sealed.seq == seq && sealed.plaintext == *plaintext)
            .map(|sealed| sealed.envelope.clone())
    }

    /// Appends the end marker the client numbered `seq`, which needs no credit.
    pub async fn half_close(&self, backend: &dyn Backend, seq: u64) -> Result<(), WriteRefused> {
        self.append(backend, StreamItem::End { seq }).await
    }

    async fn append(&self, backend: &dyn Backend, entry: StreamItem) -> Result<(), WriteRefused> {
        match backend.append(&self.stream, entry).await? {
            AppendResult::Ok | AppendResult::Duplicate => Ok(()),
            AppendResult::NoCredit => Err(WriteRefused::NoCredit),
            AppendResult::SeqConflict => Err(WriteRefused::OutOfOrder),
            AppendResult::Closed => Err(WriteRefused::Closed),
        }
    }
}

/// The items and the bytes a channel is granted in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GrantTotal {
    items: u64,
    bytes: u64,
}

/// The cumulative grant of one channel, kept by the node that grants it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelGrants {
    stream: StreamRef,
    total: Option<GrantTotal>,
    /// Credits asked for that no grant carries yet, because the Backend's total could not be read.
    pending: GrantTotal,
    /// The last grant of the total was not taken: it is granted again by the next call, even one that adds nothing.
    unconfirmed: bool,
}

impl ChannelGrants {
    pub fn new(call_id: CallId, direction: StreamDirection) -> Self {
        Self {
            stream: StreamRef { call_id, direction },
            total: None,
            pending: GrantTotal { items: 0, bytes: 0 },
            unconfirmed: false,
        }
    }

    /// The grant of what the caller sends to the Responder, which the Responder's Session keeps.
    pub fn up(call_id: CallId) -> Self {
        Self::new(call_id, StreamDirection::Up)
    }

    /// The grant of what the Responder sends to the caller, which the caller's conversation keeps.
    pub fn down(call_id: CallId) -> Self {
        Self::new(call_id, StreamDirection::Down)
    }

    /// Whether the last grant of the total was not taken, so that the receiver may wait for credit the Backend does
    /// not yet hold: the next [`ChannelGrants::add`], of nothing too, grants the total again.
    pub fn is_unconfirmed(&self) -> bool {
        self.unconfirmed
    }

    /// Adds `items` and `bytes` to the total and grants the whole total. The total is the Backend's grant at the
    /// first frame that adds something, and the node's own after, so a grant that failed is part of the total
    /// the next one grants. Credits whose total could not be read stay pending and are in the next grant, which
    /// a frame of nothing makes too.
    pub async fn add(
        &mut self,
        backend: &dyn Backend,
        items: u32,
        bytes: u64,
    ) -> Result<(), BackendError> {
        self.pending = GrantTotal {
            items: self.pending.items.saturating_add(u64::from(items)),
            bytes: self.pending.bytes.saturating_add(bytes),
        };
        if self.pending.items == 0 && self.pending.bytes == 0 && !self.unconfirmed {
            return Ok(());
        }
        let held = if let Some(total) = self.total {
            total
        } else {
            let state = backend.stream_state(&self.stream).await?;
            GrantTotal {
                items: state.granted_seq,
                bytes: state.granted_bytes,
            }
        };
        let total = GrantTotal {
            items: held.items.saturating_add(self.pending.items),
            bytes: held.bytes.saturating_add(self.pending.bytes),
        };
        self.total = Some(total);
        self.pending = GrantTotal { items: 0, bytes: 0 };
        self.unconfirmed = true;
        backend
            .grant(&self.stream, total.items, total.bytes)
            .await?;
        self.unconfirmed = false;
        Ok(())
    }
}

#[cfg(test)]
#[path = "stream_writer_test.rs"]
mod stream_writer_test;
