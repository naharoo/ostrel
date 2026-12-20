//! The streaming attempts of a responder: what an invocation of a stream says about its channels, and the
//! ends a handler reads its caller's items from and writes its own to.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use futures_core::Stream;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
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
    /// The largest item the handler may send; the op's `max_item_bytes`.
    pub(crate) max_item_bytes: u64,
    /// How many items the handler may send in all, none for no limit.
    pub(crate) max_items: Option<u64>,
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
    /// The item is over the op's `max_item_bytes`: the node would end the call `RESPONDER_FAILED` for it, so it
    /// is refused before it waits for credit or is written, and the handler may send a smaller one.
    #[error("an item of {size} bytes is over the {limit} the op allows")]
    ItemTooLarge { size: u64, limit: u64 },
    /// The handler already sent the op's `max_items`.
    #[error("the op allows {limit} items and all were sent")]
    TooManyItems { limit: u64 },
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
    max_item_bytes: u64,
    max_items: Option<u64>,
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
                max_item_bytes: start.max_item_bytes,
                max_items: start.max_items,
            }),
            changed: Notify::new(),
            wake,
            stopped,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    /// An item the caller sent on `up`.
    pub(crate) fn item(&self, seq: u64, payload: Vec<u8>) {
        if !self.kind.has_up() {
            tracing::debug!("an item came for a call that has no channel up");
            return;
        }
        let mut state = self.state();
        if state.violation.is_some() || state.finished {
            return;
        }
        if state.half_closed.is_some() {
            state.violation = Some(IncomingError::ItemAfterHalfClose);
        } else if seq == state.next_in {
            state.incoming.push_back(payload);
            state.next_in += 1;
        } else {
            let expected = state.next_in;
            state.violation = Some(IncomingError::OutOfOrder { expected, got: seq });
        }
        drop(state);
        self.changed.notify_waiters();
    }

    /// What the caller added to the grant of `down`.
    pub(crate) fn credits(&self, items: u32, bytes: u64) {
        if !self.kind.has_down() {
            tracing::debug!("credits came for a call that has no channel down");
            return;
        }
        self.state().credit.add(items, bytes);
        self.changed.notify_waiters();
    }

    /// The caller sent nothing more on `up`.
    pub(crate) fn half_close(&self, seq: u64) {
        if !self.kind.has_up() {
            tracing::debug!("a half-close came for a call that has no channel up");
            return;
        }
        let mut state = self.state();
        if state.violation.is_some() || state.finished {
            return;
        }
        match state.half_closed {
            Some(marker) if marker == seq => return,
            Some(_) => {
                state.violation = Some(IncomingError::ItemAfterHalfClose);
            }
            None if seq == state.next_in => state.half_closed = Some(seq),
            None => {
                let expected = state.next_in;
                state.violation = Some(IncomingError::OutOfOrder { expected, got: seq });
            }
        }
        drop(state);
        self.changed.notify_waiters();
    }

    /// At most `room` frames the Session owes the node, in the order they are due: the items, then the grant.
    pub(crate) fn take_outbound(&self, room: usize) -> Vec<Outbound> {
        let mut state = self.state();
        let mut due = Vec::new();
        while due.len() < room {
            let Some((seq, payload)) = state.outbox.pop_front() else {
                break;
            };
            due.push(Outbound::Item { seq, payload });
        }
        if due.len() < room && state.pending_grant != (0, 0) {
            let (items, bytes) = std::mem::take(&mut state.pending_grant);
            due.push(Outbound::Credits { items, bytes });
        }
        due
    }

    /// Whether frames wait to be written.
    pub(crate) fn has_outbound(&self) -> bool {
        let state = self.state();
        !state.outbox.is_empty() || state.pending_grant != (0, 0)
    }

    fn stop(&self) -> Option<Cancelled> {
        self.stopped.borrow().clone()
    }

    /// Runs `decide` on the state until it answers, waiting between tries for something to change: a frame of
    /// the node, a grant, or the stop. A change that lands between a try and the wait is never missed, since
    /// the wait is registered before the state is read.
    async fn until<T>(
        &self,
        mut decide: impl FnMut(&mut State, Option<Cancelled>) -> Option<T>,
    ) -> T {
        loop {
            let changed = self.changed.notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            let stop = self.stop();
            if let Some(answer) = decide(&mut self.state(), stop) {
                return answer;
            }
            let mut stopped = self.stopped.clone();
            tokio::select! {
                () = &mut changed => {}
                _stopped = stopped.wait_for(Option::is_some) => {}
            }
        }
    }

    async fn send(&self, payload: Vec<u8>) -> Result<(), SendError> {
        let length = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let mut payload = Some(payload);
        let sent = self
            .until(|state, stop| {
                if let Some(why) = stop {
                    return Some(Err(SendError::Stopped(why)));
                }
                if length > state.max_item_bytes {
                    return Some(Err(SendError::ItemTooLarge {
                        size: length,
                        limit: state.max_item_bytes,
                    }));
                }
                if let Some(limit) = state.max_items
                    && state.next_seq > limit
                {
                    return Some(Err(SendError::TooManyItems { limit }));
                }
                if !state.credit.try_take(length) {
                    return None;
                }
                let seq = state.next_seq;
                state.next_seq += 1;
                state
                    .outbox
                    .push_back((seq, payload.take().unwrap_or_default()));
                Some(Ok(()))
            })
            .await;
        if sent.is_ok() {
            self.wake.notify_one();
        }
        sent
    }

    async fn next(&self) -> Option<Result<Vec<u8>, IncomingError>> {
        let read = self
            .until(|state, stop| {
                if state.finished {
                    return Some(None);
                }
                if let Some(why) = stop {
                    state.finished = true;
                    state.incoming.clear();
                    return Some(Some(Err(IncomingError::Stopped(why))));
                }
                if let Some(item) = state.incoming.pop_front() {
                    let length = u64::try_from(item.len()).unwrap_or(u64::MAX);
                    state.pending_grant.0 = state.pending_grant.0.saturating_add(1);
                    state.pending_grant.1 = state.pending_grant.1.saturating_add(length);
                    return Some(Some(Ok(item)));
                }
                if let Some(violation) = state.violation.take() {
                    state.finished = true;
                    return Some(Some(Err(violation)));
                }
                if state.half_closed.is_some() {
                    state.finished = true;
                    return Some(None);
                }
                None
            })
            .await;
        if matches!(read, Some(Ok(_))) {
            self.wake.notify_one();
        }
        read
    }
}

/// A read of the next item that has not completed.
type Waiting = Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, IncomingError>>> + Send>>;

/// The caller's items of a streaming call, as bytes.
pub struct RawIncoming {
    port: Arc<Port>,
    waiting: Option<Waiting>,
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
