//! A relay between a client and the nodes that counts the frames of every stream and swallows exactly the
//! ones a scenario names.
//!
//! It is a gRPC service built on the generated types of the gateway, so it reads each frame whole: a
//! scenario counts the `Heartbeat`s a responder writes, or drops one `CancelInvocation`, one `ResultAck`, and
//! everything else crosses unchanged. It forwards the credentials of the caller and nothing else of its
//! headers.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AttachClientFrame, CallStatus, CancelRequest, CancelResponse, GetCallRequest,
    InvokeClientFrame, InvokeServerFrame, SessionClientFrame, SessionServerFrame,
    attach_client_frame, invoke_client_frame, invoke_server_frame, session_client_frame,
    session_server_frame,
};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Channel, Server};
use tonic::{Request, Response, Status, Streaming};

use crate::raw_client::Frames;
use crate::wait::{Stalled, until};

/// How many frames of one direction a stream holds that the other end has not taken yet.
const FRAMES: usize = 64;
/// How long the relay gives a backend to accept before it tries the next.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// The headers of a caller the relay forwards: who it is, and which sdk and features it speaks.
const FORWARDED_HEADERS: [&str; 3] = ["authorization", "ostrel-sdk", "ostrel-capabilities"];
const EMPTY: &str = "Empty";

/// The rpcs of the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rpc {
    Invoke,
    Attach,
    Session,
    Cancel,
    GetCall,
}

/// Which way a frame crosses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    /// From the client to the node.
    ToNode,
    /// From the node to the client.
    ToClient,
}

type Key = (Rpc, Direction, &'static str);

/// Why a scenario's question to the relay is no question it can answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayError {
    #[error("a {rpc:?} stream carries no `{kind}` frame {direction:?}")]
    UnknownKind {
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    },
}

/// What the relay does with a frame it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Forward,
    Swallow,
}

/// The name of the kind of a frame, which is the name of its variant in the protocol.
trait Kinded {
    fn kind(&self) -> &'static str;

    /// The frame as an `Accepted`, which announces the keepalive interval of the stream.
    fn accepted(&self) -> Option<&Accepted> {
        None
    }
}

impl Kinded for InvokeClientFrame {
    fn kind(&self) -> &'static str {
        use invoke_client_frame::Frame;
        match &self.frame {
            Some(Frame::Header(_)) => "Header",
            Some(Frame::Item(_)) => "Item",
            Some(Frame::Credits(_)) => "Credits",
            Some(Frame::HalfClose(_)) => "HalfClose",
            Some(Frame::Cancel(_)) => "Cancel",
            Some(Frame::Detach(_)) => "Detach",
            None => EMPTY,
        }
    }
}

impl Kinded for InvokeServerFrame {
    fn kind(&self) -> &'static str {
        use invoke_server_frame::Frame;
        match &self.frame {
            Some(Frame::Accepted(_)) => "Accepted",
            Some(Frame::Item(_)) => "Item",
            Some(Frame::Credits(_)) => "Credits",
            Some(Frame::Progress(_)) => "Progress",
            Some(Frame::Branch(_)) => "Branch",
            Some(Frame::Final(_)) => "Final",
            Some(Frame::Moved(_)) => "Moved",
            Some(Frame::Keepalive(_)) => "Keepalive",
            None => EMPTY,
        }
    }

    fn accepted(&self) -> Option<&Accepted> {
        match &self.frame {
            Some(invoke_server_frame::Frame::Accepted(accepted)) => Some(accepted),
            _other => None,
        }
    }
}

impl Kinded for AttachClientFrame {
    fn kind(&self) -> &'static str {
        use attach_client_frame::Frame;
        match &self.frame {
            Some(Frame::Header(_)) => "Header",
            Some(Frame::Cancel(_)) => "Cancel",
            Some(Frame::Detach(_)) => "Detach",
            None => EMPTY,
        }
    }
}

impl Kinded for SessionClientFrame {
    fn kind(&self) -> &'static str {
        use session_client_frame::Frame;
        match &self.frame {
            Some(Frame::Hello(_)) => "Hello",
            Some(Frame::Register(_)) => "Register",
            Some(Frame::Deregister(_)) => "Deregister",
            Some(Frame::Grant(_)) => "Grant",
            Some(Frame::Heartbeat(_)) => "Heartbeat",
            Some(Frame::Result(_)) => "Result",
            Some(Frame::Item(_)) => "Item",
            Some(Frame::StreamCredits(_)) => "StreamCredits",
            Some(Frame::HalfClose(_)) => "HalfClose",
            Some(Frame::Reauth(_)) => "Reauth",
            Some(Frame::Drain(_)) => "Drain",
            None => EMPTY,
        }
    }
}

impl Kinded for SessionServerFrame {
    fn kind(&self) -> &'static str {
        use session_server_frame::Frame;
        match &self.frame {
            Some(Frame::Welcome(_)) => "Welcome",
            Some(Frame::Registered(_)) => "Registered",
            Some(Frame::RegisterFailed(_)) => "RegisterFailed",
            Some(Frame::Invocation(_)) => "Invocation",
            Some(Frame::HeartbeatAck(_)) => "HeartbeatAck",
            Some(Frame::ResultAck(_)) => "ResultAck",
            Some(Frame::Cancel(_)) => "Cancel",
            Some(Frame::Item(_)) => "Item",
            Some(Frame::StreamCredits(_)) => "StreamCredits",
            Some(Frame::HalfClose(_)) => "HalfClose",
            Some(Frame::StreamEnd(_)) => "StreamEnd",
            Some(Frame::ReauthOk(_)) => "ReauthOk",
            Some(Frame::GoAway(_)) => "GoAway",
            Some(Frame::Drained(_)) => "Drained",
            None => EMPTY,
        }
    }
}

macro_rules! unary {
    ($($message:ty => $kind:literal),+ $(,)?) => {
        $(impl Kinded for $message {
            fn kind(&self) -> &'static str {
                $kind
            }
        })+
    };
}

unary!(CancelRequest => "Request", GetCallRequest => "Request", CancelResponse => "Response", CallStatus => "Response");

/// The kinds of frame a stream carries in a direction.
pub fn kinds(rpc: Rpc, direction: Direction) -> &'static [&'static str] {
    match (rpc, direction) {
        (Rpc::Invoke, Direction::ToNode) => &[
            "Header",
            "Item",
            "Credits",
            "HalfClose",
            "Cancel",
            "Detach",
            EMPTY,
        ],
        (Rpc::Invoke | Rpc::Attach, Direction::ToClient) => &[
            "Accepted",
            "Item",
            "Credits",
            "Progress",
            "Branch",
            "Final",
            "Moved",
            "Keepalive",
            EMPTY,
        ],
        (Rpc::Attach, Direction::ToNode) => &["Header", "Cancel", "Detach", EMPTY],
        (Rpc::Session, Direction::ToNode) => &[
            "Hello",
            "Register",
            "Deregister",
            "Grant",
            "Heartbeat",
            "Result",
            "Item",
            "StreamCredits",
            "HalfClose",
            "Reauth",
            "Drain",
            EMPTY,
        ],
        (Rpc::Session, Direction::ToClient) => &[
            "Welcome",
            "Registered",
            "RegisterFailed",
            "Invocation",
            "HeartbeatAck",
            "ResultAck",
            "Cancel",
            "Item",
            "StreamCredits",
            "HalfClose",
            "StreamEnd",
            "ReauthOk",
            "GoAway",
            "Drained",
            EMPTY,
        ],
        (Rpc::Cancel | Rpc::GetCall, Direction::ToNode) => &["Request"],
        (Rpc::Cancel | Rpc::GetCall, Direction::ToClient) => &["Response"],
    }
}

#[derive(Debug, Default)]
struct Tally {
    seen: BTreeMap<Key, usize>,
    swallowed: BTreeMap<Key, usize>,
    armed: Vec<Key>,
    keepalive_intervals: Vec<Option<prost_types::Duration>>,
}

/// What the relay counts and which frames it is to swallow, with the backends it forwards to.
#[derive(Debug)]
struct State {
    backends: Mutex<Vec<SocketAddr>>,
    next: AtomicUsize,
    tally: Mutex<Tally>,
    held: watch::Sender<BTreeSet<(Rpc, Direction)>>,
}

impl State {
    fn new(backends: Vec<SocketAddr>) -> Self {
        Self {
            backends: Mutex::new(backends),
            next: AtomicUsize::new(0),
            tally: Mutex::default(),
            held: watch::Sender::new(BTreeSet::new()),
        }
    }

    fn hold(&self, rpc: Rpc, direction: Direction) {
        self.held.send_modify(|held| {
            held.insert((rpc, direction));
        });
    }

    fn release(&self, rpc: Rpc, direction: Direction) {
        self.held.send_modify(|held| {
            held.remove(&(rpc, direction));
        });
    }

    /// Answers once frames of `rpc` may cross in `direction`.
    async fn until_released(&self, rpc: Rpc, direction: Direction) {
        let mut held = self.held.subscribe();
        drop(
            held.wait_for(|held| !held.contains(&(rpc, direction)))
                .await,
        );
    }

    fn tally(&self) -> std::sync::MutexGuard<'_, Tally> {
        self.tally.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts a frame, and says whether it crosses.
    fn observe(&self, rpc: Rpc, direction: Direction, kind: &'static str) -> Verdict {
        let key = (rpc, direction, kind);
        let mut tally = self.tally();
        *tally.seen.entry(key).or_default() += 1;
        match tally.armed.iter().position(|armed| *armed == key) {
            Some(position) => {
                tally.armed.remove(position);
                *tally.swallowed.entry(key).or_default() += 1;
                Verdict::Swallow
            }
            None => Verdict::Forward,
        }
    }

    fn announce_keepalive(&self, interval: Option<prost_types::Duration>) {
        self.tally().keepalive_intervals.push(interval);
    }

    fn keepalive_intervals(&self) -> Vec<Option<prost_types::Duration>> {
        self.tally().keepalive_intervals.clone()
    }

    fn check(rpc: Rpc, direction: Direction, kind: &'static str) -> Result<Key, RelayError> {
        kinds(rpc, direction)
            .iter()
            .find(|known| **known == kind)
            .map(|known| (rpc, direction, *known))
            .ok_or(RelayError::UnknownKind {
                rpc,
                direction,
                kind,
            })
    }

    fn swallow_next(
        &self,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    ) -> Result<(), RelayError> {
        let key = Self::check(rpc, direction, kind)?;
        self.tally().armed.push(key);
        Ok(())
    }

    fn seen(&self, rpc: Rpc, direction: Direction, kind: &'static str) -> usize {
        self.tally()
            .seen
            .get(&(rpc, direction, kind))
            .copied()
            .unwrap_or_default()
    }

    fn swallowed(&self, rpc: Rpc, direction: Direction, kind: &'static str) -> usize {
        self.tally()
            .swallowed
            .get(&(rpc, direction, kind))
            .copied()
            .unwrap_or_default()
    }

    fn count_of(
        &self,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    ) -> Result<usize, RelayError> {
        Self::check(rpc, direction, kind)?;
        Ok(self.seen(rpc, direction, kind))
    }

    /// The backends in the order the next connection tries them, which rotates by one each time.
    fn next_backends(&self) -> Vec<SocketAddr> {
        let backends = self
            .backends
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if backends.is_empty() {
            return backends;
        }
        let first = self.next.fetch_add(1, Ordering::SeqCst) % backends.len();
        backends
            .iter()
            .cycle()
            .skip(first)
            .take(backends.len())
            .copied()
            .collect()
    }
}

/// A relay on a loopback port of its own, until it is dropped.
#[derive(Debug)]
pub struct FrameRelay {
    address: SocketAddr,
    state: Arc<State>,
    serving: JoinHandle<()>,
}

impl FrameRelay {
    /// Relays every rpc to the first backend that accepts a connection, the backends taking turns.
    pub async fn start(backends: Vec<SocketAddr>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let state = Arc::new(State::new(backends));
        let relay = Relay {
            state: Arc::clone(&state),
        };
        let serving = tokio::spawn(async move {
            drop(
                Server::builder()
                    .add_service(GatewayServer::new(relay))
                    .serve_with_incoming(TcpIncoming::from(listener))
                    .await,
            );
        });
        Ok(Self {
            address,
            state,
            serving,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The backends new rpcs go to from now on. Streams already open stay where they are.
    pub fn point_at(&self, backends: Vec<SocketAddr>) {
        *self
            .state
            .backends
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = backends;
    }

    /// Arms the relay to drop the next frame of `kind` that crosses in `direction` on `rpc`, once. Armed twice,
    /// it drops two. A unary rpc dropped is answered `UNAVAILABLE`.
    pub fn swallow_next(
        &self,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    ) -> Result<(), RelayError> {
        self.state.swallow_next(rpc, direction, kind)
    }

    /// Stops the frames of a stream rpc crossing in `direction`: from now on each one the relay reads waits, in order and
    /// with every frame behind it, until [`FrameRelay::release`]. A frame is counted when it is read, so
    /// [`FrameRelay::until_count`] sees a frame that is held.
    pub fn hold(&self, rpc: Rpc, direction: Direction) {
        self.state.hold(rpc, direction);
    }

    /// Lets what [`FrameRelay::hold`] stopped cross, in order, and everything after it.
    pub fn release(&self, rpc: Rpc, direction: Direction) {
        self.state.release(rpc, direction);
    }

    /// How many frames of `kind` the relay has read, which includes the ones it swallowed.
    pub fn count(
        &self,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    ) -> Result<usize, RelayError> {
        self.state.count_of(rpc, direction, kind)
    }

    /// How many frames of `kind` the relay has swallowed.
    pub fn swallowed(
        &self,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
    ) -> Result<usize, RelayError> {
        State::check(rpc, direction, kind)?;
        Ok(self.state.swallowed(rpc, direction, kind))
    }

    /// The keepalive interval each `Accepted` frame the relay read announced, in the order they crossed.
    pub fn keepalive_intervals(&self) -> Vec<Option<prost_types::Duration>> {
        self.state.keepalive_intervals()
    }

    /// Waits until the relay has read `at_least` frames of `kind`.
    pub async fn until_count(
        &self,
        what: &'static str,
        rpc: Rpc,
        direction: Direction,
        kind: &'static str,
        at_least: usize,
        within: Duration,
    ) -> Result<usize, Stalled> {
        until(what, within, || async move {
            let seen = self.state.seen(rpc, direction, kind);
            (seen >= at_least).then_some(seen)
        })
        .await
    }
}

impl Drop for FrameRelay {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// The service the relay serves: the gateway, answered by the gateway of a node.
struct Relay {
    state: Arc<State>,
}

impl Relay {
    async fn connect(&self) -> Result<GatewayClient<Channel>, Status> {
        for backend in self.state.next_backends() {
            let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{backend}"))
                .map_err(|unusable| Status::internal(unusable.to_string()))?
                .connect_timeout(CONNECT_TIMEOUT);
            if let Ok(channel) = endpoint.connect().await {
                return Ok(GatewayClient::new(channel));
            }
        }
        Err(Status::unavailable("the relay has no backend that accepts"))
    }

    async fn stream<Out, In, Call, Answer>(
        &self,
        rpc: Rpc,
        request: Request<Streaming<Out>>,
        call: Call,
    ) -> Result<Response<Frames<Result<In, Status>>>, Status>
    where
        Out: Kinded + Send + 'static,
        In: Kinded + Send + 'static,
        Call: FnOnce(GatewayClient<Channel>, Request<Frames<Out>>) -> Answer,
        Answer: Future<Output = Result<Response<Streaming<In>>, Status>>,
    {
        let (metadata, _extensions, mut inbound) = request.into_parts();
        let client = self.connect().await?;
        let (to_node, node_frames) = mpsc::channel(FRAMES);
        let to_node = gated(&self.state, rpc, Direction::ToNode, to_node);
        let mut outbound = Request::new(Frames(node_frames));
        forward_credentials(&metadata, outbound.metadata_mut());
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            while let Ok(Some(frame)) = inbound.message().await {
                let verdict = state.observe(rpc, Direction::ToNode, frame.kind());
                if verdict == Verdict::Forward && to_node.send(frame).await.is_err() {
                    break;
                }
            }
        });
        let mut answered = call(client, outbound).await?.into_inner();
        let (to_client, client_frames) = mpsc::channel(FRAMES);
        let to_client = gated(&self.state, rpc, Direction::ToClient, to_client);
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            loop {
                match answered.message().await {
                    Ok(Some(frame)) => {
                        if let Some(accepted) = frame.accepted() {
                            state.announce_keepalive(accepted.keepalive_interval);
                        }
                        let verdict = state.observe(rpc, Direction::ToClient, frame.kind());
                        if verdict == Verdict::Forward && to_client.send(Ok(frame)).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(status) => {
                        drop(to_client.send(Err(status)).await);
                        break;
                    }
                }
            }
        });
        Ok(Response::new(Frames(client_frames)))
    }

    async fn unary<Req, Res, Call, Answer>(
        &self,
        rpc: Rpc,
        request: Request<Req>,
        call: Call,
    ) -> Result<Response<Res>, Status>
    where
        Req: Kinded,
        Res: Kinded,
        Call: FnOnce(GatewayClient<Channel>, Request<Req>) -> Answer,
        Answer: Future<Output = Result<Response<Res>, Status>>,
    {
        let swallowed = || Status::unavailable("the relay swallowed the frame");
        if self
            .state
            .observe(rpc, Direction::ToNode, request.get_ref().kind())
            == Verdict::Swallow
        {
            return Err(swallowed());
        }
        let (metadata, _extensions, message) = request.into_parts();
        let mut outbound = Request::new(message);
        forward_credentials(&metadata, outbound.metadata_mut());
        let answer = call(self.connect().await?, outbound).await?;
        if self
            .state
            .observe(rpc, Direction::ToClient, answer.get_ref().kind())
            == Verdict::Swallow
        {
            return Err(swallowed());
        }
        Ok(answer)
    }
}

/// A queue in front of `onward` that passes a frame on only while its direction is not held. It is read
/// ahead of the hold, so the frames behind a held one are read and counted.
fn gated<T: Send + 'static>(
    state: &Arc<State>,
    rpc: Rpc,
    direction: Direction,
    onward: mpsc::Sender<T>,
) -> mpsc::Sender<T> {
    let (queue, mut waiting) = mpsc::channel(FRAMES);
    let state = Arc::clone(state);
    tokio::spawn(async move {
        while let Some(frame) = waiting.recv().await {
            state.until_released(rpc, direction).await;
            if onward.send(frame).await.is_err() {
                break;
            }
        }
    });
    queue
}

type Answered<In> = Result<Response<Frames<Result<In, Status>>>, Status>;

#[tonic::async_trait]
impl Gateway for Relay {
    type InvokeStream = Frames<Result<InvokeServerFrame, Status>>;
    type AttachStream = Frames<Result<InvokeServerFrame, Status>>;
    type SessionStream = Frames<Result<SessionServerFrame, Status>>;

    async fn invoke(
        &self,
        request: Request<Streaming<InvokeClientFrame>>,
    ) -> Answered<InvokeServerFrame> {
        self.stream(Rpc::Invoke, request, |mut client, request| async move {
            client.invoke(request).await
        })
        .await
    }

    async fn attach(
        &self,
        request: Request<Streaming<AttachClientFrame>>,
    ) -> Answered<InvokeServerFrame> {
        self.stream(Rpc::Attach, request, |mut client, request| async move {
            client.attach(request).await
        })
        .await
    }

    async fn cancel(
        &self,
        request: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        self.unary(Rpc::Cancel, request, |mut client, request| async move {
            client.cancel(request).await
        })
        .await
    }

    async fn get_call(
        &self,
        request: Request<GetCallRequest>,
    ) -> Result<Response<CallStatus>, Status> {
        self.unary(Rpc::GetCall, request, |mut client, request| async move {
            client.get_call(request).await
        })
        .await
    }

    async fn session(
        &self,
        request: Request<Streaming<SessionClientFrame>>,
    ) -> Answered<SessionServerFrame> {
        self.stream(Rpc::Session, request, |mut client, request| async move {
            client.session(request).await
        })
        .await
    }
}

fn forward_credentials(from: &tonic::metadata::MetadataMap, to: &mut tonic::metadata::MetadataMap) {
    for name in FORWARDED_HEADERS {
        if let Some(value) = from.get(name) {
            to.insert(name, value.clone());
        }
    }
}

#[cfg(test)]
#[path = "frame_relay_test.rs"]
mod frame_relay_test;
