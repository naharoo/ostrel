//! The streaming calls of a caller: a request-stream read as a stream of items, a stream-request and a channel
//! written through a sender. Items are bytes here, as the runtime holds no codec; a generated client types them.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::invoke_client_frame::Frame;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CancelCall, Credits, HalfClose, InvokeClientFrame, Item,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};

use crate::call::{Call, CancelReason};
use crate::client::Client;
use crate::conversation::{AcceptedCall, Conversation, Ended, StreamRead};
use crate::gateway::{Gateway, RpcFailed};
use crate::outcome::{
    Completion, DeclaredError, Failure, Interruption, ProtocolViolation, ServerFrameKind,
    StreamBroken,
};
use crate::propagation::CallSpan;
use crate::snapshot::CallSnapshot;
use crate::stream_credit::Credit;

/// Why the sender of a streaming call was dropped before it was closed, as the call's cancel carries it.
const DROPPED_SENDER: &str = "the sender was dropped before it was closed";

/// What a streaming call ended with when it did not end in an item or a response.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamEnded {
    /// An error the op declares.
    Declared(DeclaredError),
    /// Any other outcome, or what the sdk stood in for Ostrel with.
    Failed(Failure),
}

impl StreamEnded {
    /// The completion the call ended with, which is how a generated stub reads it as the op's error.
    pub fn into_completion(self) -> Completion {
        match self {
            Self::Declared(error) => Completion::Declared(error),
            Self::Failed(failure) => Completion::Failed(failure),
        }
    }
}

/// Why an item was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    #[error(
        "an item of {length} bytes is larger than the window of {window} bytes, so no grant can cover it"
    )]
    LargerThanTheWindow { length: u64, window: u64 },
    #[error("the call has ended")]
    Ended,
    #[error("the sender was closed")]
    Closed,
}

/// The exchange pattern of a streaming call, which says what its stream may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pattern {
    RequestStream,
    StreamRequest,
    Channel,
}

impl Pattern {
    /// Whether the Responder sends items.
    fn receives_items(self) -> bool {
        !matches!(self, Self::StreamRequest)
    }

    /// Whether the caller sends items, and the node tells it what it may send.
    fn sends_items(self) -> bool {
        !matches!(self, Self::RequestStream)
    }
}

/// What a caller's calls share with the task that reads the stream of the call.
struct Up {
    frames: UnboundedSender<InvokeClientFrame>,
    credit: Mutex<Credit>,
    changed: Notify,
    ended: AtomicBool,
    window_bytes: u64,
}

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Up {
    fn write(&self, frame: Frame) {
        if self
            .frames
            .send(InvokeClientFrame { frame: Some(frame) })
            .is_err()
        {
            tracing::debug!("a frame was written to a call stream that is already closed");
        }
    }

    /// Tells the node the caller took one item of `length` bytes. The writer is unbounded: what it holds is
    /// bounded by the window, since a grant is written only for an item the node was allowed to send.
    fn grant(&self, length: u64) {
        self.write(Frame::Credits(Credits {
            items: 1,
            bytes: length,
        }));
    }

    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Waits until the grant covers one item of `length` bytes and uses it, or until the call ends. The wait
    /// is registered before the credit is read, so a grant that lands in between is never missed.
    async fn take_credit(&self, length: u64) -> Result<(), SendError> {
        loop {
            let changed = self.changed.notified();
            let mut changed = pin!(changed);
            changed.as_mut().enable();
            if self.has_ended() {
                return Err(SendError::Ended);
            }
            if locked(&self.credit).try_take(length) {
                return Ok(());
            }
            changed.await;
        }
    }
}

/// What a handle of a streaming call needs to cancel it.
struct Control {
    gateway: Arc<Gateway>,
    call: AcceptedCall,
}

impl Control {
    async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        crate::handle::cancel(&self.gateway, &self.call, reason).await
    }
}

/// Where the task that reads the stream puts what the stream carries.
enum Delivery {
    Items(UnboundedSender<Result<Vec<u8>, StreamEnded>>),
    Response(oneshot::Sender<Completion>),
}

/// The items of a request-stream or a channel, in order. A consumer grants the Responder credit by taking an
/// item, and no sooner.
pub struct ItemStream {
    items: UnboundedReceiver<Result<Vec<u8>, StreamEnded>>,
    up: Arc<Up>,
    control: Arc<Control>,
}

macro_rules! debug_by_name {
    ($($type:ty),*) => {$(
        impl std::fmt::Debug for $type {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($type))
                    .field("call", &self.control.call)
                    .finish_non_exhaustive()
            }
        }
    )*};
}

debug_by_name!(ItemStream, ResponseWait, ItemSender);

impl ItemStream {
    pub fn call_id(&self) -> CallId {
        self.control.call.call_id()
    }

    /// Asks Ostrel to stop the call.
    pub async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        self.control.cancel(reason).await
    }

    /// The next item, or how the call ended, once; `None` after the end.
    pub async fn next(&mut self) -> Option<Result<Vec<u8>, StreamEnded>> {
        poll_fn(|context| Pin::new(&mut *self).poll_next(context)).await
    }
}

impl Stream for ItemStream {
    type Item = Result<Vec<u8>, StreamEnded>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = self.items.poll_recv(context);
        if let Poll::Ready(Some(Ok(item))) = &polled {
            self.up.grant(u64::try_from(item.len()).unwrap_or(u64::MAX));
        }
        polled
    }
}

/// The response of a stream-request, once the caller half-closed and the Responder completed.
pub struct ResponseWait {
    response: oneshot::Receiver<Completion>,
    control: Arc<Control>,
}

impl ResponseWait {
    pub fn call_id(&self) -> CallId {
        self.control.call.call_id()
    }

    /// Asks Ostrel to stop the call.
    pub async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        self.control.cancel(reason).await
    }
}

impl Future for ResponseWait {
    type Output = Completion;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.response).poll(context) {
            Poll::Ready(Ok(completion)) => Poll::Ready(completion),
            Poll::Ready(Err(_dropped)) => Poll::Ready(Completion::Failed(Failure::interrupted(
                Interruption::StreamLost {
                    cause: StreamBroken::Closed,
                },
            ))),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Where a caller writes the items of a stream-request or a channel. `send` waits for credit.
pub struct ItemSender {
    up: Arc<Up>,
    control: Arc<Control>,
    next_seq: u64,
    closed: bool,
}

impl ItemSender {
    pub fn call_id(&self) -> CallId {
        self.control.call.call_id()
    }

    /// Writes one item once the grant of `up` covers it, waiting for credit while it does not.
    pub async fn send(&mut self, item: Vec<u8>) -> Result<(), SendError> {
        if self.closed {
            return Err(SendError::Closed);
        }
        let length = u64::try_from(item.len()).unwrap_or(u64::MAX);
        if self.up.window_bytes > 0 && length > self.up.window_bytes {
            return Err(SendError::LargerThanTheWindow {
                length,
                window: self.up.window_bytes,
            });
        }
        self.up.take_credit(length).await?;
        self.up.write(Frame::Item(Item {
            seq: self.next_seq,
            payload: item,
        }));
        self.next_seq += 1;
        Ok(())
    }

    /// Half-closes `up`: the caller sends nothing more. It needs no credit.
    pub fn close(&mut self) -> Result<(), SendError> {
        if self.closed {
            return Err(SendError::Closed);
        }
        if self.up.has_ended() {
            return Err(SendError::Ended);
        }
        self.closed = true;
        self.up
            .write(Frame::HalfClose(HalfClose { seq: self.next_seq }));
        Ok(())
    }
}

impl Drop for ItemSender {
    fn drop(&mut self) {
        if !self.closed && !self.up.has_ended() {
            self.up.write(Frame::Cancel(CancelCall {
                reason: DROPPED_SENDER.to_owned(),
            }));
        }
    }
}

impl Delivery {
    /// Resolves once nothing reads what this delivers any more.
    async fn abandoned(&mut self) {
        match self {
            Self::Items(items) => items.closed().await,
            Self::Response(response) => response.closed().await,
        }
    }

    /// Hands on one item; `false` when nothing reads items any more.
    fn item(&self, payload: Vec<u8>) -> bool {
        match self {
            Self::Items(items) => items.send(Ok(payload)).is_ok(),
            Self::Response(_response) => false,
        }
    }

    /// Hands on how the call ended. A call that answers in items ends with nothing after its last one when it
    /// ended `OK` with no payload, and with the end as an error in any other case.
    fn end(self, completion: Completion) {
        match self {
            Self::Response(response) => {
                if response.send(completion).is_err() {
                    tracing::debug!("the response of a stream-request was dropped before it came");
                }
            }
            Self::Items(items) => {
                let ended = match completion {
                    Completion::Response(payload) if payload.is_empty() => return,
                    Completion::Response(_payload) => StreamEnded::Failed(Failure::interrupted(
                        Interruption::Protocol(ProtocolViolation::PayloadOnAStreamEnd),
                    )),
                    Completion::Declared(error) => StreamEnded::Declared(error),
                    Completion::Failed(failure) => StreamEnded::Failed(failure),
                };
                if items.send(Err(ended)).is_err() {
                    tracing::debug!("the items of a streaming call were dropped before its end");
                }
            }
        }
    }
}

/// What the stream of an accepted call carried that ends it.
fn broke(ended: Ended) -> Completion {
    Completion::Failed(Failure::interrupted(match ended {
        Ended::Broken(cause) => Interruption::StreamLost { cause },
        Ended::Violated(violation) => Interruption::Protocol(violation),
    }))
}

fn out_of_place(frame: ServerFrameKind) -> Completion {
    broke(Ended::Violated(ProtocolViolation::UnexpectedFrame {
        frame,
    }))
}

/// Reads the stream of an accepted call until it ends, handing on what it carries. It runs whether or not
/// anyone polls the handles, so credit that arrives is counted while a caller waits for something else; it
/// stops, closing the stream, when nothing reads the call any more.
async fn pump(
    mut conversation: Conversation,
    pattern: Pattern,
    up: Arc<Up>,
    mut delivery: Delivery,
    span: Option<CallSpan>,
) {
    let ended = loop {
        let read = tokio::select! {
            biased;
            () = delivery.abandoned() => break None,
            read = conversation.read_streaming() => read,
        };
        match read {
            Ok(StreamRead::Item(item)) if pattern.receives_items() => {
                if !delivery.item(item.payload) {
                    break None;
                }
            }
            Ok(StreamRead::Credits(granted)) if pattern.sends_items() => {
                locked(&up.credit).add(granted.items, granted.bytes);
                up.changed.notify_waiters();
            }
            Ok(StreamRead::Final(completion)) => break Some(completion),
            Ok(StreamRead::Accepted(_call)) => {
                break Some(broke(Ended::Violated(ProtocolViolation::AcceptedTwice)));
            }
            Ok(StreamRead::Item(_item)) => break Some(out_of_place(ServerFrameKind::Item)),
            Ok(StreamRead::Credits(_granted)) => {
                break Some(out_of_place(ServerFrameKind::Credits));
            }
            Err(ended) => break Some(broke(ended)),
        }
    };
    up.ended.store(true, Ordering::Release);
    up.changed.notify_waiters();
    if let Some(completion) = ended {
        if let Some(span) = span {
            span.completed(&completion);
        }
        delivery.end(completion);
    }
}

fn start(
    opened: crate::client::Opened,
    pattern: Pattern,
    delivery: Delivery,
) -> (Arc<Up>, Arc<Control>) {
    let crate::client::Opened {
        gateway,
        conversation,
        up,
        call,
        first_item,
        span,
    } = opened;
    let mut credit = Credit::new(call.up_credits(), call.up_credit_bytes());
    if let Some(length) = first_item {
        credit.try_take(length);
    }
    let up = Arc::new(Up {
        frames: up,
        credit: Mutex::new(credit),
        changed: Notify::new(),
        ended: AtomicBool::new(false),
        window_bytes: call.up_credit_bytes(),
    });
    tokio::spawn(pump(conversation, pattern, Arc::clone(&up), delivery, span));
    (up, Arc::new(Control { gateway, call }))
}

impl Client {
    /// Starts a request-stream: the request is the call's payload, and the answer is its items.
    pub async fn request_stream(&self, call: Call) -> Result<ItemStream, Failure> {
        let opened = self.open_streaming(call).await?;
        let (items, received) = unbounded_channel();
        let (up, control) = start(opened, Pattern::RequestStream, Delivery::Items(items));
        Ok(ItemStream {
            items: received,
            up,
            control,
        })
    }

    /// Starts a stream-request: the caller sends items and half-closes, and the Responder answers once.
    pub async fn stream_request(&self, call: Call) -> Result<(ItemSender, ResponseWait), Failure> {
        let opened = self.open_streaming(call).await?;
        let next_seq = opened.next_seq();
        let (answer, response) = oneshot::channel();
        let (up, control) = start(opened, Pattern::StreamRequest, Delivery::Response(answer));
        Ok((
            ItemSender {
                up,
                control: Arc::clone(&control),
                next_seq,
                closed: false,
            },
            ResponseWait { response, control },
        ))
    }

    /// Starts a channel: items go both ways, and the call ends when the Responder completes.
    pub async fn channel(&self, call: Call) -> Result<(ItemSender, ItemStream), Failure> {
        let opened = self.open_streaming(call).await?;
        let next_seq = opened.next_seq();
        let (items, received) = unbounded_channel();
        let (up, control) = start(opened, Pattern::Channel, Delivery::Items(items));
        Ok((
            ItemSender {
                up: Arc::clone(&up),
                control: Arc::clone(&control),
                next_seq,
                closed: false,
            },
            ItemStream {
                items: received,
                up,
                control,
            },
        ))
    }
}

#[cfg(test)]
#[path = "streaming_test.rs"]
mod streaming_test;
