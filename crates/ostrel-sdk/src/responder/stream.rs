//! The streaming attempts of a responder: what an invocation of a stream says about its channels, and the
//! ends a handler reads its caller's items from and writes its own to.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use futures_core::Stream;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use tokio::sync::{Notify, watch};

use crate::responder::ctx::Cancelled;
use crate::stream_credit::Credit;

/// The exchange pattern of a streaming op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    RequestStream,
    StreamRequest,
    Channel,
}

impl StreamKind {
    /// The kind a node names with `pattern`, and none for a pattern that is no stream.
    pub(crate) fn of(pattern: ExchangePattern) -> Option<Self> {
        match pattern {
            ExchangePattern::RequestStream => Some(Self::RequestStream),
            ExchangePattern::StreamRequest => Some(Self::StreamRequest),
            ExchangePattern::Channel => Some(Self::Channel),
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => None,
        }
    }

    /// Whether the caller sends items, on the channel `up`.
    fn has_up(self) -> bool {
        !matches!(self, Self::RequestStream)
    }

    /// Whether the responder sends items, on the channel `down`.
    fn has_down(self) -> bool {
        !matches!(self, Self::StreamRequest)
    }
}

/// What an invocation of a streaming op tells the responder about its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamStart {
    pub(crate) kind: StreamKind,
    /// Whether the call's first item travelled in the invocation, which is then item 1 of `up`.
    pub(crate) first_item_carried: bool,
    /// The grant of `down` in items and in bytes.
    pub(crate) credits: u32,
    pub(crate) credit_bytes: u64,
}

/// Why the caller's items cannot be read on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IncomingError {
    #[error("an item of the caller does not decode: {0}")]
    Undecodable(String),
    #[error("the caller's item {got} came where item {expected} was due")]
    OutOfOrder { expected: u64, got: u64 },
    #[error("the caller sent an item after it half-closed")]
    ItemAfterHalfClose,
    #[error(transparent)]
    Stopped(Cancelled),
}

/// Why an item was not sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    #[error(transparent)]
    Stopped(Cancelled),
}

/// A frame the Session owes the node for a streaming attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outbound {
    Item { seq: u64, payload: Vec<u8> },
    Credits { items: u32, bytes: u64 },
}

struct State {
    credit: Credit,
    next_seq: u64,
    outbox: VecDeque<(u64, Vec<u8>)>,
    pending_grant: (u32, u64),
    incoming: VecDeque<Vec<u8>>,
    next_in: u64,
    half_closed: Option<u64>,
    violation: Option<IncomingError>,
    finished: bool,
}

/// What the handler of a streaming attempt and the Session share: the items each side owes the other and the
/// credit that lets them go.
pub(crate) struct Port {
    kind: StreamKind,
    state: Mutex<State>,
    changed: Notify,
    wake: Arc<Notify>,
    stopped: watch::Receiver<Option<Cancelled>>,
}

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Port {
    /// The port of an attempt that `start` describes. `first_item` is the item the invocation carried; `wake`
    /// is what tells the Session something is due to be written.
    pub(crate) fn open(
        start: StreamStart,
        first_item: Option<Vec<u8>>,
        stopped: watch::Receiver<Option<Cancelled>>,
        wake: Arc<Notify>,
    ) -> Arc<Self> {
        let carried = first_item.is_some();
        Arc::new(Self {
            kind: start.kind,
            state: Mutex::new(State {
                credit: Credit::new(start.credits, start.credit_bytes),
                next_seq: 1,
                outbox: VecDeque::new(),
                pending_grant: (0, 0),
                incoming: first_item.into_iter().collect(),
                next_in: if carried { 2 } else { 1 },
                half_closed: None,
                violation: None,
                finished: false,
            }),
            changed: Notify::new(),
            wake,
            stopped,
        })
    }

    /// An item the caller sent on `up`.
    pub(crate) fn item(&self, seq: u64, payload: Vec<u8>) {
        let _ = (seq, payload);
    }

    /// What the caller added to the grant of `down`.
    pub(crate) fn credits(&self, items: u32, bytes: u64) {
        let _ = (items, bytes);
    }

    /// The caller sent nothing more on `up`.
    pub(crate) fn half_close(&self, seq: u64) {
        let _ = seq;
    }

    /// At most `room` frames the Session owes the node, in the order they are due.
    pub(crate) fn take_outbound(&self, room: usize) -> Vec<Outbound> {
        let _ = room;
        Vec::new()
    }

    /// Whether frames wait to be written.
    pub(crate) fn has_outbound(&self) -> bool {
        false
    }

    /// Drops what waits to be written, for a Session that is lost.
    pub(crate) fn discard_outbound(&self) {}

    async fn send(&self, payload: Vec<u8>) -> Result<(), SendError> {
        let _ = payload;
        Ok(())
    }

    async fn next(&self) -> Option<Result<Vec<u8>, IncomingError>> {
        None
    }
}

/// The caller's items of a streaming call, as bytes.
pub struct RawIncoming {
    port: Arc<Port>,
    waiting: Option<Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, IncomingError>>> + Send>>>,
}

impl RawIncoming {
    pub(crate) fn of(port: Arc<Port>) -> Self {
        Self {
            port,
            waiting: None,
        }
    }

    /// The same items, decoded by `decode`.
    #[must_use]
    pub fn decoding<T>(self, decode: fn(&[u8]) -> Result<T, String>) -> Incoming<T> {
        Incoming { raw: self, decode }
    }

    /// The next item, the error that ends them, or none once the caller half-closed and every item was read.
    pub async fn next(&mut self) -> Option<Result<Vec<u8>, IncomingError>> {
        std::future::poll_fn(|context| Pin::new(&mut *self).poll_next(context)).await
    }
}

impl Stream for RawIncoming {
    type Item = Result<Vec<u8>, IncomingError>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.waiting.is_none() {
            let port = Arc::clone(&self.port);
            self.waiting = Some(Box::pin(async move { port.next().await }));
        }
        let Some(waiting) = self.waiting.as_mut() else {
            return Poll::Ready(None);
        };
        let polled = waiting.as_mut().poll(context);
        if polled.is_ready() {
            self.waiting = None;
        }
        polled
    }
}

/// The caller's items of a streaming call. Taking an item grants the caller credit for one more.
pub struct Incoming<T> {
    raw: RawIncoming,
    decode: fn(&[u8]) -> Result<T, String>,
}

impl<T> Incoming<T> {
    /// The next item, the error that ends them, or none once the caller half-closed and every item was read.
    pub async fn next(&mut self) -> Option<Result<T, IncomingError>> {
        std::future::poll_fn(|context| Pin::new(&mut *self).poll_next(context)).await
    }
}

impl<T> Unpin for Incoming<T> {}

impl<T> Stream for Incoming<T> {
    type Item = Result<T, IncomingError>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let decode = self.decode;
        Pin::new(&mut self.raw).poll_next(context).map(|item| {
            item.map(|read| {
                read.and_then(|bytes| decode(&bytes).map_err(IncomingError::Undecodable))
            })
        })
    }
}

/// Where a handler writes the items of its call, as bytes.
pub struct RawSender {
    port: Arc<Port>,
}

impl RawSender {
    pub(crate) fn of(port: Arc<Port>) -> Self {
        Self { port }
    }

    /// The same sender, encoding what it is given with `encode`.
    #[must_use]
    pub fn encoding<T>(self, encode: fn(&T) -> Vec<u8>) -> Sender<T> {
        Sender { raw: self, encode }
    }

    /// Writes one item once the grant covers it, waiting for credit while it does not.
    pub async fn send(&self, payload: Vec<u8>) -> Result<(), SendError> {
        self.port.send(payload).await
    }
}

/// Where a handler writes the items of its call. `send` waits for the credit the caller grants.
pub struct Sender<T> {
    raw: RawSender,
    encode: fn(&T) -> Vec<u8>,
}

impl<T> Sender<T> {
    /// Writes one item once the grant covers it, waiting for credit while it does not.
    pub async fn send(&self, item: T) -> Result<(), SendError> {
        self.raw.send((self.encode)(&item)).await
    }
}

#[cfg(test)]
#[path = "stream_test.rs"]
mod stream_test;
