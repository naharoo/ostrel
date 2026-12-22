//! The scripted node: an HTTP/2 server that speaks the gateway protocol and the token endpoint, and does what a
//! scenario says instead of what a node would. It decides nothing: every frame it writes is one a scenario
//! wrote, and every frame a client wrote is kept, in order, until a scenario reads it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use bytes::{Bytes, BytesMut};
use h2::server::{self, SendResponse};
use h2::{Reason, RecvStream, SendStream};
use http::{HeaderMap, HeaderValue, Request, Response};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::driver::CHILD_BEING_STARTED;
use crate::grpc::{self, Decoder};
use crate::names::reason_name;
use crate::rpc::Rpc;
use crate::scenario::ConnectionMode;

/// What a scenario asked of the node that it cannot do.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NodeError {
    #[error("the node has seen no connection {0}")]
    UnknownConnection(u64),
    #[error("the connection {0} is closed already")]
    ConnectionClosed(u64),
    #[error("the exchange cannot be answered so: {0}")]
    Over(String),
}

/// What a client sent on an exchange, in the order it sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Message(Bytes),
    Violation(String),
}

/// How the client ended its half of a stream. The end is one fact and not two, because a client that
/// half-closes and then resets does both, and whether the node reads them in one chunk or two is the
/// kernel's business: a verdict that followed the inbox would follow the segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientEnd {
    HalfClose,
    Reset {
        reason: Option<Reason>,
        after_half_close: bool,
    },
}

impl fmt::Display for ClientEnd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HalfClose => formatter.write_str("half-closed"),
            Self::Reset {
                reason,
                after_half_close,
            } => {
                if *after_half_close {
                    formatter.write_str("half-closed, then reset")?;
                } else {
                    formatter.write_str("reset")?;
                }
                match reason {
                    Some(reason) => write!(formatter, " ({})", reason_name(*reason)),
                    None => Ok(()),
                }
            }
        }
    }
}

/// The end a reader of an exchange waits for. A half-close is an end and so is a reset, so a wait for
/// whichever comes would be answered by the half-close of a client that goes on to reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndSought {
    HalfClose,
    Reset,
}

/// The reason a reset carried, which the peer does not always give.
type ResetReason = Option<Reason>;

/// What the reader has seen of the end of the client's half, and what of it a step has read.
#[derive(Default)]
struct EndState {
    half_closed: bool,
    reset: Option<ResetReason>,
    /// The end a step read, which is no longer the scenario's to read. A client that half-closes and then
    /// resets writes an end that is not the one a step read, and that one is unread again.
    taken: Option<ClientEnd>,
}

impl EndState {
    /// The end the client wrote that no step has read. A client that half-closes and then resets writes an
    /// end that is not the one a step read, and that one is unread.
    fn unread(&self) -> Option<ClientEnd> {
        self.read().filter(|end| self.taken != Some(*end))
    }

    fn read(&self) -> Option<ClientEnd> {
        match (self.reset, self.half_closed) {
            (Some(reason), after_half_close) => Some(ClientEnd::Reset {
                reason,
                after_half_close,
            }),
            (None, true) => Some(ClientEnd::HalfClose),
            (None, false) => None,
        }
    }
}

/// A gRPC status the node ends an exchange with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcStatus {
    code: u32,
    message: String,
}

impl GrpcStatus {
    pub fn new(code: u32, message: &str) -> Self {
        Self {
            code,
            message: message.to_owned(),
        }
    }

    fn headers(&self) -> Result<HeaderMap, NodeError> {
        let mut headers = HeaderMap::new();
        headers.insert("grpc-status", HeaderValue::from(self.code));
        if !self.message.is_empty() {
            let encoded = utf8_percent_encode(&self.message, GRPC_MESSAGE).to_string();
            headers.insert(
                "grpc-message",
                HeaderValue::from_str(&encoded).map_err(over)?,
            );
        }
        Ok(headers)
    }
}

const GRPC_MESSAGE: &AsciiSet = &CONTROLS.add(b'%');

/// How the node closes a connection with a `GOAWAY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoAway {
    Graceful,
    Abrupt(Reason),
}

/// What the node counts, which a scenario waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub connections: u64,
    pub refused: u64,
    pub live: u64,
    pub exchanges: u64,
}

impl Counters {
    /// The counts by name, as a scenario's `counted` step matches them.
    pub fn as_json(&self) -> serde_json::Value {
        serde_json::json!({
            "connections": self.connections,
            "refused": self.refused,
            "live": self.live,
            "exchanges": self.exchanges,
        })
    }
}

#[derive(Debug)]
struct HttpReply {
    status: u16,
    body: String,
}

enum Outbound {
    H2 {
        respond: Option<SendResponse<Bytes>>,
        stream: Option<SendStream<Bytes>>,
    },
    Http(Option<oneshot::Sender<HttpReply>>),
}

fn over(error: impl fmt::Display) -> NodeError {
    NodeError::Over(error.to_string())
}

/// One rpc a client opened.
pub struct Exchange {
    rpc: Rpc,
    connection: u64,
    headers: BTreeMap<String, String>,
    inbox: Mutex<VecDeque<Incoming>>,
    ended: Mutex<EndState>,
    arrived: Notify,
    outbound: Mutex<Outbound>,
    outbound_changed: Notify,
    finished: Mutex<bool>,
    closing: Arc<AtomicBool>,
    severed: Arc<AtomicBool>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Exchange {
    fn new(
        rpc: Rpc,
        connection: u64,
        headers: BTreeMap<String, String>,
        outbound: Outbound,
        closing: Arc<AtomicBool>,
        severed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            rpc,
            connection,
            headers,
            inbox: Mutex::new(VecDeque::new()),
            ended: Mutex::new(EndState::default()),
            arrived: Notify::new(),
            outbound: Mutex::new(outbound),
            outbound_changed: Notify::new(),
            finished: Mutex::new(false),
            closing,
            severed,
        }
    }

    pub fn rpc(&self) -> Rpc {
        self.rpc
    }

    pub fn connection(&self) -> u64 {
        self.connection
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn headers(&self) -> &BTreeMap<String, String> {
        &self.headers
    }

    /// What the client sent that nobody read yet. Once the node ended the stream, an end the client wrote is its
    /// teardown whether it arrived before or after the node's last frame, so it is not unread.
    pub fn unread(&self) -> Vec<Incoming> {
        locked(&self.inbox).iter().cloned().collect()
    }

    /// How the client ended its half, if the reader has seen an end.
    pub fn client_end(&self) -> Option<ClientEnd> {
        locked(&self.ended).read()
    }

    /// An end the client wrote that no step read, on a stream the node has not finished. Once the node has
    /// finished the stream, the end the client wrote is its teardown whichever came first, and is nobody's
    /// to read.
    pub fn unread_end(&self) -> Option<ClientEnd> {
        if *locked(&self.finished) {
            return None;
        }
        locked(&self.ended).unread()
    }

    /// Waits for `sought` and answers with the end as it stands then. A wait for a half-close is answered by
    /// a reset that came without one, because no half-close can follow a reset.
    pub async fn until_ended(&self, sought: EndSought) -> ClientEnd {
        loop {
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if let Some(end) = self.client_end()
                && (matches!(end, ClientEnd::Reset { .. }) || sought == EndSought::HalfClose)
            {
                locked(&self.ended).taken = Some(end);
                return end;
            }
            arrived.await;
        }
    }

    fn push(&self, incoming: Incoming) {
        locked(&self.inbox).push_back(incoming);
        self.arrived.notify_waiters();
    }

    /// Whether an end the reader saw is still the scenario's to read. An end that arrives once the node has
    /// finished the stream, or while the connection is closing or severed, is teardown and not the client's
    /// doing.
    fn takes_an_end(&self) -> bool {
        !(self.closing.load(Ordering::SeqCst)
            || self.severed.load(Ordering::SeqCst)
            || *locked(&self.finished))
    }

    fn record_half_close(&self) {
        if self.takes_an_end() {
            locked(&self.ended).half_closed = true;
            self.arrived.notify_waiters();
        }
    }

    fn record_reset(&self, reason: ResetReason) {
        if self.takes_an_end() {
            locked(&self.ended).reset = Some(reason);
            self.arrived.notify_waiters();
        }
    }

    /// The next thing the client sent, waiting for it.
    pub async fn next(&self) -> Incoming {
        loop {
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if let Some(incoming) = locked(&self.inbox).pop_front() {
                return incoming;
            }
            arrived.await;
        }
    }

    /// Completes once at least `count` things the client sent wait to be read.
    pub async fn until_unread(&self, count: usize) {
        loop {
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if locked(&self.inbox).len() >= count {
                return;
            }
            arrived.await;
        }
    }

    /// Writes one message of the answer, with the head before the first.
    pub async fn send(&self, message: &[u8]) -> Result<(), NodeError> {
        self.ensure_head()?;
        let mut remaining = grpc::frame(message);
        while !remaining.is_empty() {
            let granted = poll_fn(|cx| self.poll_capacity(cx, remaining.len())).await?;
            let chunk = remaining.split_to(granted.min(remaining.len()));
            self.with_stream(|stream| stream.send_data(chunk, false).map_err(over))?;
        }
        Ok(())
    }

    /// Ends the answer with `status`: trailers after the messages, or the whole answer in one head when nothing
    /// was written.
    pub fn finish(&self, status: &GrpcStatus) -> Result<(), NodeError> {
        let trailers = status.headers()?;
        let mut outbound = locked(&self.outbound);
        let Outbound::H2 { respond, stream } = &mut *outbound else {
            return Err(over("a token request is answered with an http status"));
        };
        if let Some(stream) = stream {
            if let Err(error) = stream.send_trailers(trailers) {
                let reset_by_client = matches!(
                    stream.poll_reset(&mut Context::from_waker(std::task::Waker::noop())),
                    Poll::Ready(Ok(_))
                );
                if !reset_by_client {
                    return Err(over(error));
                }
            }
        } else if let Some(mut respond) = respond.take() {
            let mut head = Response::builder()
                .status(200)
                .header("content-type", "application/grpc")
                .body(())
                .map_err(over)?;
            head.headers_mut().extend(trailers);
            respond.send_response(head, true).map_err(over)?;
        } else {
            return Err(over("the exchange was reset"));
        }
        drop(outbound);
        *locked(&self.finished) = true;
        Ok(())
    }

    /// Says that what the node wrote is the last frame of the answer, so what the client does to the stream from
    /// now on is its teardown and not conversation.
    pub fn last_frame_sent(&self) {
        *locked(&self.finished) = true;
        self.outbound_changed.notify_waiters();
    }

    /// Resets the stream with `reason`.
    pub fn reset(&self, reason: Reason) {
        *locked(&self.finished) = true;
        if let Outbound::H2 { respond, stream } = &mut *locked(&self.outbound) {
            if let Some(stream) = stream {
                stream.send_reset(reason);
            } else if let Some(respond) = respond {
                respond.send_reset(reason);
            }
        }
    }

    /// Answers a token request.
    pub fn reply_http(&self, status: u16, body: &str) -> Result<(), NodeError> {
        let Outbound::Http(reply) = &mut *locked(&self.outbound) else {
            return Err(over("a gateway rpc is answered with messages"));
        };
        let reply = reply
            .take()
            .ok_or_else(|| over("the request was answered already"))?;
        reply
            .send(HttpReply {
                status,
                body: body.to_owned(),
            })
            .map_err(|_unread| over("the client went away"))
    }

    fn ensure_head(&self) -> Result<(), NodeError> {
        let mut outbound = locked(&self.outbound);
        let Outbound::H2 { respond, stream } = &mut *outbound else {
            return Err(over("a token request is answered with an http status"));
        };
        if stream.is_some() {
            return Ok(());
        }
        let mut respond = respond
            .take()
            .ok_or_else(|| over("the exchange was reset"))?;
        let head = Response::builder()
            .status(200)
            .header("content-type", "application/grpc")
            .body(())
            .map_err(over)?;
        *stream = Some(respond.send_response(head, false).map_err(over)?);
        drop(outbound);
        self.outbound_changed.notify_one();
        Ok(())
    }

    fn with_stream<T>(
        &self,
        act: impl FnOnce(&mut SendStream<Bytes>) -> Result<T, NodeError>,
    ) -> Result<T, NodeError> {
        match &mut *locked(&self.outbound) {
            Outbound::H2 {
                stream: Some(stream),
                ..
            } => act(stream),
            Outbound::H2 { stream: None, .. } | Outbound::Http(_) => Err(over("no answer is open")),
        }
    }

    fn poll_capacity(&self, cx: &mut Context<'_>, wanted: usize) -> Poll<Result<usize, NodeError>> {
        let mut outbound = locked(&self.outbound);
        let Outbound::H2 {
            stream: Some(stream),
            ..
        } = &mut *outbound
        else {
            return Poll::Ready(Err(over("no answer is open")));
        };
        stream.reserve_capacity(wanted);
        if stream.capacity() > 0 {
            return Poll::Ready(Ok(stream.capacity()));
        }
        match stream.poll_capacity(cx) {
            Poll::Ready(Some(Ok(granted))) => Poll::Ready(Ok(granted)),
            Poll::Ready(Some(Err(error))) => Poll::Ready(Err(over(error))),
            Poll::Ready(None) => Poll::Ready(Err(over("the stream is closed"))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_reset(&self, cx: &mut Context<'_>) -> Poll<Result<Reason, h2::Error>> {
        match &mut *locked(&self.outbound) {
            Outbound::H2 {
                stream: Some(stream),
                ..
            } => stream.poll_reset(cx),
            Outbound::H2 {
                respond: Some(respond),
                ..
            } => respond.poll_reset(cx),
            Outbound::H2 { .. } | Outbound::Http(_) => Poll::Pending,
        }
    }
}

enum Control {
    GoAway(GoAway),
    HangUp,
}

struct State {
    mode: ConnectionMode,
    counters: Counters,
    next_connection: u64,
    next_token_connection: u64,
    gateway_closed: bool,
    control: HashMap<u64, mpsc::UnboundedSender<Control>>,
    pending: BTreeMap<Rpc, VecDeque<Arc<Exchange>>>,
    strays: Vec<String>,
    readers: u64,
}

struct Shared {
    closing: Arc<AtomicBool>,
    state: Mutex<State>,
    changed: Notify,
    tasks: Mutex<Vec<AbortHandle>>,
}

impl Shared {
    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let changed = change(&mut locked(&self.state));
        self.changed.notify_waiters();
        changed
    }

    async fn wait<T>(&self, mut take: impl FnMut(&mut State) -> Option<T>) -> T {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(found) = take(&mut locked(&self.state)) {
                return found;
            }
            changed.await;
        }
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        locked(&self.tasks).push(tokio::spawn(work).abort_handle());
    }

    fn register(&self, exchange: &Arc<Exchange>) {
        self.update(|state| {
            state.counters.exchanges += 1;
            state
                .pending
                .entry(exchange.rpc)
                .or_default()
                .push_back(Arc::clone(exchange));
        });
    }
}

/// The scripted node.
pub struct Node {
    shared: Arc<Shared>,
    grpc: SocketAddr,
    token: SocketAddr,
}

impl Drop for Node {
    fn drop(&mut self) {
        for task in locked(&self.shared.tasks).drain(..) {
            task.abort();
        }
    }
}

impl Node {
    /// Starts a node on two ports of its own, one for the gateway and one for the token endpoint.
    pub async fn start() -> io::Result<Self> {
        let grpc = TcpListener::bind("127.0.0.1:0").await?;
        let token = TcpListener::bind("127.0.0.1:0").await?;
        let node = Self {
            grpc: grpc.local_addr()?,
            token: token.local_addr()?,
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    mode: ConnectionMode::Accept,
                    counters: Counters {
                        connections: 0,
                        refused: 0,
                        live: 0,
                        exchanges: 0,
                    },
                    next_connection: 0,
                    next_token_connection: 0,
                    gateway_closed: false,
                    control: HashMap::new(),
                    pending: BTreeMap::new(),
                    strays: Vec::new(),
                    readers: 0,
                }),
                closing: Arc::new(AtomicBool::new(false)),
                changed: Notify::new(),
                tasks: Mutex::new(Vec::new()),
            }),
        };
        node.shared
            .spawn(accepting_gateway(Arc::clone(&node.shared), grpc));
        node.shared
            .spawn(accepting_tokens(Arc::clone(&node.shared), token));
        Ok(node)
    }

    /// `host:port` of the gateway.
    pub fn grpc_address(&self) -> String {
        self.grpc.to_string()
    }

    /// `host:port` of the token endpoint.
    pub fn token_address(&self) -> String {
        self.token.to_string()
    }

    /// The next rpc of the kind a scenario did not accept yet, waiting for it.
    pub async fn accept(&self, rpc: Rpc) -> Arc<Exchange> {
        self.shared
            .wait(|state| state.pending.get_mut(&rpc).and_then(VecDeque::pop_front))
            .await
    }

    /// Whether the node takes the connections it is offered from now on. `Closed` stops listening, and
    /// [`Node::until_gateway_closed`] says when it has.
    pub fn connections(&self, mode: ConnectionMode) {
        self.shared.update(|state| state.mode = mode);
    }

    /// Completes once the node no longer listens: from then on the operating system refuses a connection.
    pub async fn until_gateway_closed(&self) {
        self.shared
            .wait(|state| state.gateway_closed.then_some(()))
            .await;
    }

    pub fn counters(&self) -> Counters {
        locked(&self.shared.state).counters
    }

    /// Completes once `condition` holds of the counters.
    pub async fn until(&self, condition: impl Fn(&Counters) -> bool) {
        self.shared
            .wait(|state| condition(&state.counters).then_some(()))
            .await;
    }

    /// Sends a `GOAWAY` on a connection.
    pub fn go_away(&self, connection: u64, how: GoAway) -> Result<(), NodeError> {
        self.control(connection, Control::GoAway(how))
    }

    /// Drops a connection without a word.
    pub fn hang_up(&self, connection: u64) -> Result<(), NodeError> {
        self.control(connection, Control::HangUp)
    }

    fn control(&self, connection: u64, command: Control) -> Result<(), NodeError> {
        let state = locked(&self.shared.state);
        let sender = state
            .control
            .get(&connection)
            .ok_or(NodeError::UnknownConnection(connection))?;
        sender
            .send(command)
            .map_err(|_closed| NodeError::ConnectionClosed(connection))
    }

    /// The exchanges no scenario accepted.
    pub fn unclaimed(&self) -> Vec<Arc<Exchange>> {
        locked(&self.shared.state)
            .pending
            .values()
            .flatten()
            .cloned()
            .collect()
    }

    /// From now on a client's half-close or reset is not recorded: the run is over and its clients are closing.
    pub fn closing(&self) {
        self.shared.closing.store(true, Ordering::SeqCst);
    }

    /// Completes once every connection is closed and everything its clients wrote is in the exchanges.
    pub async fn until_quiet(&self) {
        self.shared
            .wait(|state| (state.counters.live == 0 && state.readers == 0).then_some(()))
            .await;
    }

    /// The paths a client opened that the node does not serve.
    pub fn strays(&self) -> Vec<String> {
        locked(&self.shared.state).strays.clone()
    }
}

async fn accepting_gateway(shared: Arc<Shared>, listener: TcpListener) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = shared.wait(|state| matches!(state.mode, ConnectionMode::Closed).then_some(())) => {
                {
                    let _no_child_in_between = locked(&CHILD_BEING_STARTED);
                    drop(listener);
                }
                shared.update(|state| state.gateway_closed = true);
                return;
            }
        };
        let Ok((tcp, _peer)) = accepted else {
            return;
        };
        drop(tcp.set_nodelay(true));
        let admitted = shared.update(|state| match state.mode {
            ConnectionMode::Refuse | ConnectionMode::Closed => {
                state.counters.refused += 1;
                None
            }
            ConnectionMode::Accept => {
                state.next_connection += 1;
                let id = state.next_connection;
                state.counters.connections += 1;
                state.counters.live += 1;
                let (sender, receiver) = mpsc::unbounded_channel();
                state.control.insert(id, sender);
                Some((id, receiver))
            }
        });
        let Some((id, control)) = admitted else {
            continue;
        };
        let served = Arc::clone(&shared);
        let (gone_signal, gone) = watch::channel(false);
        shared.spawn(async move {
            serving_connection(&served, tcp, id, control, gone).await;
            gone_signal.send_modify(|gone| *gone = true);
            served.update(|state| state.counters.live -= 1);
        });
    }
}

async fn serving_connection(
    shared: &Arc<Shared>,
    tcp: TcpStream,
    id: u64,
    mut control: mpsc::UnboundedReceiver<Control>,
    gone: watch::Receiver<bool>,
) {
    let severed = Arc::new(AtomicBool::new(false));
    let Ok(mut connection) = server::handshake(tcp).await else {
        return;
    };
    loop {
        tokio::select! {
            accepted = connection.accept() => match accepted {
                Some(Ok((request, respond))) => open_exchange(shared, id, &severed, &gone, request, respond),
                Some(Err(_)) | None => return,
            },
            command = control.recv() => match command {
                Some(Control::GoAway(GoAway::Graceful)) => connection.graceful_shutdown(),
                Some(Control::GoAway(GoAway::Abrupt(reason))) => {
                    severed.store(true, Ordering::SeqCst);
                    connection.abrupt_shutdown(reason);
                }
                Some(Control::HangUp) | None => {
                    severed.store(true, Ordering::SeqCst);
                    return;
                }
            },
        }
    }
}

fn flatten(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut flat: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        let text = String::from_utf8_lossy(value.as_bytes()).into_owned();
        flat.entry(name.as_str().to_owned())
            .and_modify(|joined| {
                joined.push_str(", ");
                joined.push_str(&text);
            })
            .or_insert(text);
    }
    flat
}

fn open_exchange(
    shared: &Arc<Shared>,
    connection: u64,
    severed: &Arc<AtomicBool>,
    gone: &watch::Receiver<bool>,
    request: Request<RecvStream>,
    mut respond: SendResponse<Bytes>,
) {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let Some(rpc) = Rpc::from_path(&path) else {
        shared.update(|state| state.strays.push(path));
        respond.send_reset(Reason::REFUSED_STREAM);
        return;
    };
    let mut headers = flatten(&parts.headers);
    headers.insert(":path".to_owned(), parts.uri.path().to_owned());
    headers.insert(":method".to_owned(), parts.method.to_string());
    if let Some(authority) = parts.uri.authority() {
        headers.insert(":authority".to_owned(), authority.to_string());
    }
    let exchange = Arc::new(Exchange::new(
        rpc,
        connection,
        headers,
        Outbound::H2 {
            respond: Some(respond),
            stream: None,
        },
        Arc::clone(&shared.closing),
        Arc::clone(severed),
    ));
    shared.register(&exchange);
    shared.update(|state| state.readers += 1);
    let reading = Arc::clone(shared);
    let gone = gone.clone();
    shared.spawn(async move {
        reading_request(exchange, body, gone).await;
        reading.update(|state| state.readers -= 1);
    });
}

async fn reading_request(
    exchange: Arc<Exchange>,
    mut body: RecvStream,
    mut gone: watch::Receiver<bool>,
) {
    let mut decoder = Decoder::default();
    let mut ended = false;
    let mut watching_reset = true;
    loop {
        let outbound_changed = exchange.outbound_changed.notified();
        tokio::pin!(outbound_changed);
        outbound_changed.as_mut().enable();
        if ended && *locked(&exchange.finished) {
            return;
        }
        tokio::select! {
            biased;
            reset = poll_fn(|cx| exchange.poll_reset(cx)), if watching_reset => if let Ok(reason) = reset {
                if !ended && drain(&exchange, &mut body, &mut decoder) && exchange.rpc.is_streaming() {
                    exchange.record_half_close();
                }
                exchange.record_reset(Some(reason));
                return;
            } else {
                watching_reset = false;
                if ended {
                    return;
                }
            },
            data = body.data(), if !ended => match data {
                Some(Ok(chunk)) => {
                    drop(body.flow_control().release_capacity(chunk.len()));
                    match decoder.push(&chunk) {
                        Ok(messages) => {
                            // An end the client wrote arrives with the frame it followed, and is recorded
                            // before that frame can be read, so a step that read the frame has the end
                            // behind it. Were it recorded after, whether an end counts as unread at the
                            // end of a run would follow the scheduling of this task.
                            if body.is_end_stream()
                                && decoder.is_between_messages()
                                && exchange.rpc.is_streaming()
                            {
                                exchange.record_half_close();
                            }
                            for message in messages {
                                exchange.push(Incoming::Message(message));
                            }
                        }
                        Err(error) => {
                            exchange.push(Incoming::Violation(error.to_string()));
                            return;
                        }
                    }
                }
                Some(Err(error)) => {
                    exchange.record_reset(error.reason());
                    return;
                }
                None => {
                    ended = true;
                    if !decoder.is_between_messages() {
                        exchange.push(Incoming::Violation(
                            "the stream ended inside a message".to_owned(),
                        ));
                        return;
                    }
                    if exchange.rpc.is_streaming() {
                        exchange.record_half_close();
                    }
                    if !watching_reset {
                        return;
                    }
                }
            },
            () = &mut outbound_changed => {}
            _ = gone.wait_for(|gone| *gone) => {
                drain(&exchange, &mut body, &mut decoder);
                return;
            }
        }
    }
}

async fn accepting_tokens(shared: Arc<Shared>, listener: TcpListener) {
    while let Ok((tcp, _peer)) = listener.accept().await {
        let connection = shared.update(|state| {
            state.next_token_connection += 1;
            state.next_token_connection
        });
        let served = Arc::clone(&shared);
        shared.spawn(async move { serving_tokens(&served, tcp, connection).await });
    }
}

struct HttpRequest {
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn serving_tokens(shared: &Arc<Shared>, mut tcp: TcpStream, connection: u64) {
    let mut buffer = BytesMut::new();
    while let Some(request) = read_http_request(&mut tcp, &mut buffer).await {
        let (reply, answer) = oneshot::channel();
        let exchange = Arc::new(Exchange::new(
            Rpc::Token,
            connection,
            request.headers,
            Outbound::Http(Some(reply)),
            Arc::clone(&shared.closing),
            Arc::default(),
        ));
        exchange.push(Incoming::Message(Bytes::from(token_body(
            exchange.header("content-type"),
            &request.body,
        ))));
        shared.register(&exchange);
        let Ok(reply) = answer.await else {
            return;
        };
        let reason = http::StatusCode::from_u16(reply.status)
            .ok()
            .and_then(|status| status.canonical_reason())
            .unwrap_or("");
        let response = format!(
            "HTTP/1.1 {} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: keep-alive\r\n\r\n{}",
            reply.status,
            reply.body.len(),
            reply.body
        );
        if tcp.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn read_http_request(tcp: &mut TcpStream, buffer: &mut BytesMut) -> Option<HttpRequest> {
    loop {
        if let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(buffer.get(..head_end)?).into_owned();
            let mut lines = head.split("\r\n");
            let mut request_line = lines.next()?.split_whitespace();
            let method = request_line.next()?.to_owned();
            let target = request_line.next()?.to_owned();
            let mut headers = BTreeMap::new();
            for line in lines {
                let (name, value) = line.split_once(':')?;
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
            let length: usize = headers
                .get("content-length")
                .and_then(|length| length.parse().ok())
                .unwrap_or(0);
            let body_start = head_end + 4;
            while buffer.len() < body_start + length {
                if tcp.read_buf(buffer).await.ok()? == 0 {
                    return None;
                }
            }
            let body = buffer.get(body_start..body_start + length)?.to_vec();
            drop(buffer.split_to(body_start + length));
            headers.insert(":method".to_owned(), method);
            headers.insert(":path".to_owned(), target);
            return Some(HttpRequest { headers, body });
        }
        if tcp.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    }
}

fn token_body(content_type: Option<&str>, body: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(body);
    let read = if content_type.is_some_and(|kind| kind.contains("x-www-form-urlencoded")) {
        let form: serde_json::Map<String, serde_json::Value> = text
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                (
                    form_decoded(name),
                    serde_json::Value::String(form_decoded(value)),
                )
            })
            .collect();
        serde_json::json!({ "form": form })
    } else if content_type.is_some_and(|kind| kind.contains("application/json")) {
        serde_json::from_str::<serde_json::Value>(&text).map_or_else(
            |_| serde_json::json!({ "raw": text }),
            |json| serde_json::json!({ "json": json }),
        )
    } else {
        serde_json::json!({ "raw": text })
    };
    read.to_string().into_bytes()
}

fn form_decoded(text: &str) -> String {
    percent_decode_str(&text.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;

/// Reads what the client sent that the connection had already delivered but the reader had not taken yet:
/// what it wrote before it ended its half, and before the connection went away. Answers whether the client's
/// half ended, which a reset that arrived with the last frame would otherwise hide.
fn drain(exchange: &Exchange, body: &mut RecvStream, decoder: &mut Decoder) -> bool {
    let mut context = Context::from_waker(std::task::Waker::noop());
    loop {
        match body.poll_data(&mut context) {
            Poll::Ready(Some(Ok(chunk))) => {
                drop(body.flow_control().release_capacity(chunk.len()));
                if let Ok(messages) = decoder.push(&chunk) {
                    for message in messages {
                        exchange.push(Incoming::Message(message));
                    }
                }
            }
            Poll::Ready(None) => return true,
            Poll::Ready(Some(Err(_))) | Poll::Pending => return false,
        }
    }
}
