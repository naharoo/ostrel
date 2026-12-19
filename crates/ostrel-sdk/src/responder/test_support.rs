//! The node, the frames and the clients the tests of the responder runtime are written with, so each test
//! says only what it is about.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    session_client_frame as client, session_server_frame as server,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::{
    Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel,
};
use tokio::task::JoinHandle;
use tonic::Status;

use crate::backoff::ReconnectBackoff;
use crate::client::Client;
use crate::config::{ClientId, ClientSecret, Credentials};
use crate::gateway::{Gateway, GatewayRpcs, SessionStream};
use crate::responder::attempts::Ack;
use crate::responder::ctx::{CallDetails, Cancelled, Ctx, Identity, ProgressSlot};
use crate::responder::frames::Invoked;
use crate::responder::handlers::{Handled, Handler, Handlers};
use crate::responder::serve::{Serve, ServeError};
use crate::responder::stream::{RawIncoming, RawSender, StreamKind, StreamStart};
use crate::test_support::{NOW, at, no_assertion};
use crate::time::Time;
use crate::token::{ClientTokens, EndpointAnswer, TokenError, TokenSource};

pub(crate) const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
pub(crate) const OTHER_CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";
pub(crate) const CREATE: &str = "acme.orders.v1.Orders/Create";
pub(crate) const TRACK: &str = "acme.orders.v1.Orders/Track";
pub(crate) const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e71";
pub(crate) const DESCRIPTOR_SET: &[u8] = b"the canonical descriptor set";
pub(crate) const CONTENT_HASH: &str =
    "sha256:9e15f0a3eb3a695ea48b711c2297a50bd368a2adeb8441558003d2213795e86d";
pub(crate) const ISSUE: &str = "acme.billing.v1.Invoices/Issue";
pub(crate) const REG_BILLING: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e73";
pub(crate) const BILLING_DESCRIPTOR_SET: &[u8] = b"the canonical descriptor set of billing";
pub(crate) const BILLING_CONTENT_HASH: &str =
    "sha256:1c7e5a9d2b4f60831c7e5a9d2b4f60831c7e5a9d2b4f60831c7e5a9d2b4f6083";
pub(crate) const SESSION: &str = "session-1";
pub(crate) const DEADLINE: u64 = NOW + 30;
pub(crate) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
pub(crate) const LEASE_TTL: Duration = Duration::from_secs(30);

impl Ack {
    pub(crate) const ACCEPTED: Self = Self {
        accepted: true,
        retry: false,
    };
    pub(crate) const REFUSED: Self = Self {
        accepted: false,
        retry: false,
    };
    pub(crate) const SEND_AGAIN: Self = Self {
        accepted: false,
        retry: true,
    };
}

pub(crate) fn attempt(call: &str, number: u32) -> AttemptRef {
    AttemptRef {
        call_id: call.parse().expect("the test's own call id"),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(number).expect("the test's own attempt number"),
    }
}

pub(crate) fn wire_attempt(attempt: &AttemptRef) -> wire::AttemptRef {
    wire::AttemptRef {
        call_id: attempt.call_id.to_string(),
        branch: attempt.branch.to_string(),
        attempt: attempt.attempt.get(),
    }
}

/// A handler of `op` that runs `run`.
pub(crate) fn handler<Run, Running>(op: &str, run: Run) -> Handler
where
    Run: Fn(Ctx, Vec<u8>) -> Running + Send + Sync + 'static,
    Running: Future<Output = Handled> + Send + 'static,
{
    Handler::of(op, move |ctx, payload| Box::pin(run(ctx, payload)))
        .expect("the test's own op is an op id")
}

/// A handler of `op` that answers the request it was given.
pub(crate) fn echoing(op: &str) -> Handler {
    handler(
        op,
        |_ctx, payload| async move { Handled::Response(payload) },
    )
}

pub(crate) fn handlers(handlers: Vec<Handler>) -> Handlers {
    Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, handlers)
        .expect("the test's own handlers form a contract")
}

/// The handlers of the second contract of the tests, `acme.billing.v1`.
pub(crate) fn billing_handlers(handlers: Vec<Handler>) -> Handlers {
    Handlers::new(BILLING_DESCRIPTOR_SET, BILLING_CONTENT_HASH, handlers)
        .expect("the test's own handlers form a contract")
}

pub(crate) fn identity(id: &str) -> Identity {
    Identity::new(id.to_owned(), BTreeMap::new(), HashMap::new())
}

/// What a handler of the call `CALL` is told about it.
pub(crate) fn details() -> CallDetails {
    CallDetails {
        attempt: attempt(CALL, 1),
        deadline: at(DEADLINE),
        attempt_deadline: None,
        declared_errors: Vec::new(),
        request_type: String::new(),
        response_type: String::new(),
        idempotency_key: None,
        metadata: BTreeMap::new(),
        client: identity("billing-worker"),
        user: None,
        tenant: String::new(),
        forwarded_token: None,
    }
}

/// A context of the test's own, and the ends of it a runtime holds.
pub(crate) struct Built {
    pub(crate) ctx: Ctx,
    pub(crate) stop: tokio::sync::watch::Sender<Option<Cancelled>>,
    pub(crate) progress: Arc<ProgressSlot>,
    pub(crate) woken: Arc<Notify>,
}

pub(crate) fn built(details: CallDetails) -> Built {
    let (stop, stopped) = tokio::sync::watch::channel(None);
    let woken = Arc::new(Notify::new());
    let progress = Arc::new(ProgressSlot::new(Arc::clone(&woken)));
    Built {
        ctx: Ctx::of(details, stopped, Arc::clone(&progress)),
        stop,
        progress,
        woken,
    }
}

type Incoming = Pin<Box<dyn Stream<Item = Result<wire::SessionServerFrame, Status>> + Send>>;

struct Received(Receiver<Result<wire::SessionServerFrame, Status>>);

impl Stream for Received {
    type Item = Result<wire::SessionServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().0.poll_recv(context)
    }
}

/// The node's end of one session the sdk opened.
pub(crate) struct NodeSession {
    from_sdk: Receiver<wire::SessionClientFrame>,
    to_sdk: Sender<Result<wire::SessionServerFrame, Status>>,
    seen: Vec<client::Frame>,
}

impl NodeSession {
    /// The next frame the sdk wrote, which the test wanted to be `wanted`.
    async fn wanted(&mut self, wanted: &str) -> client::Frame {
        self.frame()
            .await
            .unwrap_or_else(|| panic!("the sdk closed its stream while the test wanted {wanted}"))
    }

    /// The next frame the sdk wrote, or nothing once it closed its stream.
    pub(crate) async fn frame(&mut self) -> Option<client::Frame> {
        let frame = self
            .from_sdk
            .recv()
            .await
            .map(|frame| frame.frame.expect("a session frame carries a frame"))?;
        self.seen.push(frame.clone());
        Some(frame)
    }

    pub(crate) async fn hello(&mut self) -> wire::Hello {
        let frame = self.wanted("a Hello").await;
        if let client::Frame::Hello(hello) = frame {
            hello
        } else {
            panic!("the test wanted a Hello, got {frame:?}")
        }
    }

    pub(crate) async fn register(&mut self) -> wire::Register {
        let frame = self.wanted("a Register").await;
        if let client::Frame::Register(register) = frame {
            register
        } else {
            panic!("the test wanted a Register, got {frame:?}")
        }
    }

    pub(crate) async fn grant(&mut self) -> wire::GrantInvocations {
        let frame = self.wanted("a GrantInvocations").await;
        if let client::Frame::Grant(grant) = frame {
            grant
        } else {
            panic!("the test wanted a GrantInvocations, got {frame:?}")
        }
    }

    pub(crate) async fn heartbeat(&mut self) -> wire::Heartbeat {
        let frame = self.wanted("a Heartbeat").await;
        if let client::Frame::Heartbeat(heartbeat) = frame {
            heartbeat
        } else {
            panic!("the test wanted a Heartbeat, got {frame:?}")
        }
    }

    pub(crate) async fn result(&mut self) -> wire::Result {
        let frame = self.wanted("a Result").await;
        if let client::Frame::Result(result) = frame {
            result
        } else {
            panic!("the test wanted a Result, got {frame:?}")
        }
    }

    pub(crate) async fn drain(&mut self) -> wire::Drain {
        let frame = self.wanted("a Drain").await;
        if let client::Frame::Drain(drain) = frame {
            drain
        } else {
            panic!("the test wanted a Drain, got {frame:?}")
        }
    }

    pub(crate) async fn deregister(&mut self) -> wire::Deregister {
        let frame = self.wanted("a Deregister").await;
        if let client::Frame::Deregister(deregister) = frame {
            deregister
        } else {
            panic!("the test wanted a Deregister, got {frame:?}")
        }
    }

    /// The next result, answering every heartbeat the sdk writes on the way, as a node that stays alive does.
    pub(crate) async fn result_acking_heartbeats(&mut self) -> wire::Result {
        loop {
            let frame = self.wanted("a Result").await;
            if let client::Frame::Heartbeat(_) = frame {
                self.send(heartbeat_ack(Vec::new())).await;
            } else if let client::Frame::Result(result) = frame {
                return result;
            } else {
                panic!("the test wanted a Result, got {frame:?}")
            }
        }
    }

    /// The next frame that is no heartbeat, answering every heartbeat on the way as a node that stays alive does.
    pub(crate) async fn frame_acking_heartbeats(&mut self) -> client::Frame {
        loop {
            let frame = self.wanted("a frame").await;
            if let client::Frame::Heartbeat(_) = frame {
                self.send(heartbeat_ack(Vec::new())).await;
            } else {
                return frame;
            }
        }
    }

    /// The next re-authentication, answering every heartbeat on the way.
    pub(crate) async fn reauth_acking_heartbeats(&mut self) -> wire::ReAuth {
        loop {
            let frame = self.wanted("a ReAuth").await;
            if let client::Frame::Heartbeat(_) = frame {
                self.send(heartbeat_ack(Vec::new())).await;
            } else if let client::Frame::Reauth(reauth) = frame {
                return reauth;
            } else {
                panic!("the test wanted a ReAuth, got {frame:?}")
            }
        }
    }

    /// The deregistration, whatever heartbeats and results the sdk wrote before it.
    pub(crate) async fn deregister_amid_heartbeats(&mut self) -> wire::Deregister {
        loop {
            let frame = self.wanted("a Deregister").await;
            if let client::Frame::Heartbeat(_) | client::Frame::Result(_) = frame {
                continue;
            }
            if let client::Frame::Deregister(deregister) = frame {
                return deregister;
            }
            panic!("the test wanted a Deregister, got {frame:?}")
        }
    }

    /// The deregistration, answering every heartbeat the sdk writes on the way, as a node that stays alive does.
    pub(crate) async fn deregister_acking_heartbeats(&mut self) -> wire::Deregister {
        loop {
            let frame = self.wanted("a Deregister").await;
            if let client::Frame::Heartbeat(_) = frame {
                self.send(heartbeat_ack(Vec::new())).await;
            } else if let client::Frame::Deregister(deregister) = frame {
                return deregister;
            } else {
                panic!("the test wanted a Deregister, got {frame:?}")
            }
        }
    }

    /// Stops reading what the sdk writes, as a node that hung does, and leaves the session open.
    pub(crate) fn stop_reading(&mut self) {
        self.from_sdk.close();
    }

    /// Whether the sdk closed its stream, having written nothing more.
    pub(crate) async fn closed_by_the_sdk(&mut self) -> bool {
        self.from_sdk.recv().await.is_none()
    }

    /// What the sdk wrote that is waiting to be read, without waiting for more.
    pub(crate) fn written(&mut self) -> Vec<client::Frame> {
        let mut frames = Vec::new();
        while let Ok(frame) = self.from_sdk.try_recv() {
            frames.push(frame.frame.expect("a session frame carries a frame"));
        }
        self.seen.extend(frames.iter().cloned());
        frames
    }

    /// Every byte of every frame the sdk wrote on this session so far, read or not.
    pub(crate) fn everything_written(&mut self) -> Vec<u8> {
        self.written();
        encoded(&self.seen)
    }

    pub(crate) async fn send(&self, frame: server::Frame) {
        self.to_sdk
            .send(Ok(wire::SessionServerFrame { frame: Some(frame) }))
            .await
            .expect("the sdk still reads its session");
    }

    /// Ends the session with a status, as a node that failed it does.
    pub(crate) async fn fail(&self, status: Status) {
        self.to_sdk
            .send(Err(status))
            .await
            .expect("the sdk still reads its session");
    }

    /// The `Hello`, a `Welcome`, the `Register` it asks for, the `Registered` that answers it and the
    /// grant that follows: a session of a fresh responder, up and serving.
    pub(crate) async fn established(&mut self) -> wire::Register {
        self.established_with(welcome()).await
    }

    /// A session established with the `Welcome` the test chose.
    pub(crate) async fn established_with(&mut self, welcome: wire::Welcome) -> wire::Register {
        self.hello().await;
        self.send(server::Frame::Welcome(welcome)).await;
        let register = self.register().await;
        self.send(registered(&register.reg_ref)).await;
        self.grant().await;
        register
    }
}

/// A node the sdk opens sessions on, which hands the test the node's end of each.
pub(crate) struct FakeNode {
    sessions: Mutex<UnboundedReceiver<NodeSession>>,
    opened: UnboundedSender<NodeSession>,
    refusals: Mutex<VecDeque<Status>>,
    hanging: std::sync::atomic::AtomicBool,
    silent_opens: std::sync::atomic::AtomicUsize,
    abandons: std::sync::atomic::AtomicUsize,
    tokens: Mutex<Vec<String>>,
    room: usize,
}

impl FakeNode {
    pub(crate) fn new() -> Arc<Self> {
        Self::with_room(256)
    }

    /// A node whose sessions hold `room` frames the sdk wrote and the test has not read.
    pub(crate) fn with_room(room: usize) -> Arc<Self> {
        let (opened, sessions) = unbounded_channel();
        Arc::new(Self {
            sessions: Mutex::new(sessions),
            opened,
            refusals: Mutex::new(VecDeque::new()),
            hanging: std::sync::atomic::AtomicBool::new(false),
            silent_opens: std::sync::atomic::AtomicUsize::new(0),
            abandons: std::sync::atomic::AtomicUsize::new(0),
            tokens: Mutex::new(Vec::new()),
            room,
        })
    }

    /// Refuses the next open of a session with `status`.
    pub(crate) fn refuses(&self, status: Status) {
        self.refusals
            .lock()
            .expect("the test's own refusals")
            .push_back(status);
    }

    /// From now on a request to open a session is never answered.
    pub(crate) fn hangs(&self) {
        self.hanging.store(true, Ordering::SeqCst);
    }

    /// The next open of a session is never answered; the one after it is answered as usual.
    pub(crate) fn ignores_the_next_open(&self) {
        self.ignores_the_next_opens(1);
    }

    /// The next `count` opens of a session are never answered; the one after them is answered as usual.
    pub(crate) fn ignores_the_next_opens(&self, count: usize) {
        self.silent_opens.store(count, Ordering::SeqCst);
    }

    /// How many times the sdk gave the connection of its sessions up.
    pub(crate) fn abandonments(&self) -> usize {
        self.abandons.load(Ordering::SeqCst)
    }

    /// The tokens the sdk opened its sessions with, in the order it did.
    pub(crate) fn tokens(&self) -> Vec<String> {
        self.tokens.lock().expect("the test's own tokens").clone()
    }

    /// The next session the sdk opened.
    pub(crate) async fn session(&self) -> NodeSession {
        let mut sessions = std::mem::replace(
            &mut *self.sessions.lock().expect("the test's own sessions"),
            unbounded_channel().1,
        );
        let session = sessions.recv().await.expect("the node is still listening");
        *self.sessions.lock().expect("the test's own sessions") = sessions;
        session
    }

    pub(crate) fn rpcs(self: &Arc<Self>) -> GatewayRpcs {
        let node = Arc::clone(self);
        let abandoned = Arc::clone(self);
        GatewayRpcs {
            abandon: Arc::new(move |_failed| {
                abandoned.abandons.fetch_add(1, Ordering::SeqCst);
            }),
            session: Arc::new(move |hello, token| {
                let node = Arc::clone(&node);
                Box::pin(async move {
                    node.tokens
                        .lock()
                        .expect("the test's own tokens")
                        .push(token.expose().to_owned());
                    if node
                        .silent_opens
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok()
                    {
                        std::future::pending::<()>().await;
                    }
                    if node.hanging.load(Ordering::SeqCst) {
                        std::future::pending::<()>().await;
                    }
                    let refusal = node
                        .refusals
                        .lock()
                        .expect("the test's own refusals")
                        .pop_front();
                    if let Some(status) = refusal {
                        return Err(status);
                    }
                    let (to_node, from_sdk) = channel(node.room);
                    to_node
                        .try_send(hello)
                        .expect("a session has room for its hello");
                    let (to_sdk, incoming) = channel(256);
                    let incoming: Incoming = Box::pin(Received(incoming));
                    node.opened
                        .send(NodeSession {
                            from_sdk,
                            to_sdk,
                            seen: Vec::new(),
                        })
                        .expect("the test still waits for sessions");
                    Ok(SessionStream::new(to_node, incoming))
                })
            }),
            ..crate::test_support::refusing_every_call()
        }
    }
}

/// Tokens that live 900 seconds, each the next of `at-1`, `at-2`, …
pub(crate) fn issuing_tokens() -> TokenSource {
    let issued = Arc::new(AtomicU32::new(0));
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let number = issued.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                Ok(EndpointAnswer {
                    status: 200,
                    body: format!(r#"{{"access_token": "at-{number}", "expires_in": 900}}"#)
                        .into_bytes(),
                })
            })
        }),
    }
}

/// Tokens that answer what the test lists, one answer per grant.
pub(crate) fn tokens_that_answer(answers: Vec<Result<EndpointAnswer, TokenError>>) -> TokenSource {
    let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let answer = answers
                .lock()
                .expect("the test's own answers")
                .pop_front()
                .expect("the test programmed an answer for every grant");
            Box::pin(async move { answer })
        }),
    }
}

/// A token endpoint that issues `token` after `delay`, for every grant.
pub(crate) fn tokens_that_answer_after(delay: Duration, token: &str) -> TokenSource {
    let token = token.to_owned();
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let answer = issued(&token);
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                Ok(answer)
            })
        }),
    }
}

/// A token endpoint that issues `first` and never answers any grant after it.
pub(crate) fn tokens_that_stop_answering_after(first: &str) -> TokenSource {
    let first = Arc::new(Mutex::new(Some(issued(first))));
    TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(move |_form| {
            let answer = first.lock().expect("the test's own answer").take();
            Box::pin(async move {
                match answer {
                    Some(answer) => Ok(answer),
                    None => std::future::pending().await,
                }
            })
        }),
    }
}

/// The answer of a token endpoint that issues `token`, which lives 900 seconds.
pub(crate) fn issued(token: &str) -> EndpointAnswer {
    EndpointAnswer {
        status: 200,
        body: format!(r#"{{"access_token": "{token}", "expires_in": 900}}"#).into_bytes(),
    }
}

/// A client of `node`, whose reconnect waits are the longest its backoff may draw.
pub(crate) fn client_of(node: &Arc<FakeNode>, tokens: TokenSource) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "billing-worker".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    Client::over(Arc::new(Gateway::new(
        node.rpcs(),
        ClientTokens::new(credentials, tokens, &Time::runtime()),
        ReconnectBackoff::drawn_by(Arc::new(|window| window)),
        Time::runtime().with_wall(|| at(NOW)),
    )))
}

/// [`client_of`] waiting as `bounds` say.
pub(crate) fn client_bounded(node: &Arc<FakeNode>, bounds: crate::bounds::Bounds) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "billing-worker".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    Client::over(Arc::new(
        Gateway::new(
            node.rpcs(),
            ClientTokens::new(credentials, issuing_tokens(), &Time::runtime()),
            ReconnectBackoff::drawn_by(Arc::new(|window| window)),
            Time::runtime().with_wall(|| at(NOW)),
        )
        .with_bounds(bounds),
    ))
}

/// [`client_of`] whose timers read `time`, the renewal of its tokens among them.
pub(crate) fn client_on(node: &Arc<FakeNode>, tokens: TokenSource, time: Time) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "billing-worker".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    Client::over(Arc::new(Gateway::new(
        node.rpcs(),
        ClientTokens::new(credentials, tokens, &time),
        ReconnectBackoff::drawn_by(Arc::new(|window| window)),
        time,
    )))
}

/// [`serving`] on a client whose timers read `time`.
pub(crate) fn serving_on(node: &Arc<FakeNode>, handlers: Handlers, time: Time) -> Serve {
    client_on(node, issuing_tokens(), time)
        .serve(handlers)
        .group("billing")
        .capacity(2)
}

/// A responder of `node` that serves `handlers` in the group `billing` with a capacity of two.
pub(crate) fn serving(node: &Arc<FakeNode>, handlers: Handlers) -> Serve {
    client_of(node, issuing_tokens())
        .serve(handlers)
        .group("billing")
        .capacity(2)
}

/// A running responder, which the test stops by asking it to shut down.
pub(crate) struct Running {
    task: JoinHandle<Result<(), ServeError>>,
    stop: Arc<Notify>,
}

impl Running {
    pub(crate) fn shut_down(&self) {
        self.stop.notify_one();
    }

    /// Whether the responder is still serving.
    pub(crate) fn is_serving(&self) -> bool {
        !self.task.is_finished()
    }

    /// How the responder ended.
    pub(crate) async fn ended(self) -> Result<(), ServeError> {
        self.task.await.expect("the responder never panics")
    }
}

pub(crate) fn running(serve: Serve) -> Running {
    let stop = Arc::new(Notify::new());
    let stopped = Arc::clone(&stop);
    Running {
        task: tokio::spawn(async move {
            serve
                .run_until(async move { stopped.notified().await })
                .await
        }),
        stop,
    }
}

pub(crate) fn welcome() -> wire::Welcome {
    wire::Welcome {
        session_id: SESSION.to_owned(),
        node_id: "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e72".to_owned(),
        capabilities: vec!["progress".to_owned(), "resume".to_owned()],
        lease_ttl: Some(LEASE_TTL.try_into().expect("a duration")),
        heartbeat_interval: Some(HEARTBEAT_INTERVAL.try_into().expect("a duration")),
        token_expires_at: None,
        sdk_status: wire::SdkStatus::Supported.into(),
        gone: Vec::new(),
    }
}

/// The `Welcome` of a node that answers a `Drain` with `Drained`.
pub(crate) fn welcome_listing_drain_ack() -> wire::Welcome {
    wire::Welcome {
        capabilities: vec![
            "drain_ack".to_owned(),
            "progress".to_owned(),
            "resume".to_owned(),
        ],
        ..welcome()
    }
}

/// An invocation of `CREATE` that tells its attempt has `left`, with a deadline instant at `deadline`.
pub(crate) fn invocation_with_time_left(
    deadline: SystemTime,
    left: Option<Duration>,
) -> server::Frame {
    server::Frame::Invocation(wire::Invocation {
        deadline: Some(deadline.into()),
        time_left: left.map(|left| left.try_into().expect("a time the wire holds")),
        ..invocation_frame(CALL, 1, CREATE, b"")
    })
}

pub(crate) fn drained() -> server::Frame {
    server::Frame::Drained(wire::Drained {})
}

pub(crate) fn registered(reg_ref: &str) -> server::Frame {
    server::Frame::Registered(wire::Registered {
        reg_ref: reg_ref.to_owned(),
        reg_id: REG.to_owned(),
        lease_expires_at: None,
    })
}

/// The answer to the registration the node knew as `reg_ref`, which it holds as `reg_id`.
pub(crate) fn registered_as(reg_ref: &str, reg_id: &str) -> server::Frame {
    server::Frame::Registered(wire::Registered {
        reg_ref: reg_ref.to_owned(),
        reg_id: reg_id.to_owned(),
        lease_expires_at: None,
    })
}

pub(crate) fn invocation_frame(
    call: &str,
    number: u32,
    op: &str,
    payload: &[u8],
) -> wire::Invocation {
    wire::Invocation {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        reg_id: if op == ISSUE { REG_BILLING } else { REG }.to_owned(),
        op: op.to_owned(),
        revision: 1,
        exchange_pattern: wire::ExchangePattern::RequestResponse.into(),
        deadline: Some(at(DEADLINE).into()),
        time_left: Some(
            Duration::from_secs(DEADLINE - NOW)
                .try_into()
                .expect("a time the wire holds"),
        ),
        attempt: number,
        payload: Some(payload.to_vec()),
        client: Some(wire::Identity {
            id: "billing-worker".to_owned(),
            ..wire::Identity::default()
        }),
        ..wire::Invocation::default()
    }
}

pub(crate) fn invocation(call: &str, number: u32, op: &str, payload: &[u8]) -> server::Frame {
    server::Frame::Invocation(invocation_frame(call, number, op, payload))
}

/// An invocation the node claimed through the registration it holds as `reg_id`.
pub(crate) fn invocation_through(
    reg_id: &str,
    call: &str,
    number: u32,
    op: &str,
    payload: &[u8],
) -> server::Frame {
    server::Frame::Invocation(wire::Invocation {
        reg_id: reg_id.to_owned(),
        ..invocation_frame(call, number, op, payload)
    })
}

fn attempt_state(
    call: &str,
    number: u32,
    state: wire::attempt_state::State,
    reason: &str,
) -> wire::AttemptState {
    wire::AttemptState {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        state: state.into(),
        cancel_reason: reason.to_owned(),
    }
}

pub(crate) fn running_state(call: &str, number: u32) -> wire::AttemptState {
    attempt_state(call, number, wire::attempt_state::State::Running, "")
}

pub(crate) fn cancel_requested_state(call: &str, number: u32, reason: &str) -> wire::AttemptState {
    attempt_state(
        call,
        number,
        wire::attempt_state::State::CancelRequested,
        reason,
    )
}

pub(crate) fn gone_state(call: &str, number: u32) -> wire::AttemptState {
    attempt_state(call, number, wire::attempt_state::State::Gone, "")
}

pub(crate) fn heartbeat_ack(attempts: Vec<wire::AttemptState>) -> server::Frame {
    server::Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: vec![wire::RegState {
            reg_id: REG.to_owned(),
            live: true,
            lease_expires_at: None,
        }],
        attempts,
    })
}

pub(crate) fn result_ack(call: &str, number: u32, accepted: bool, retry: bool) -> server::Frame {
    server::Frame::ResultAck(wire::ResultAck {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        accepted,
        retry,
    })
}

pub(crate) fn cancel(call: &str, number: u32, reason: &str) -> server::Frame {
    server::Frame::Cancel(wire::CancelInvocation {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        reason: reason.to_owned(),
    })
}

pub(crate) fn go_away(reconnect_after: Option<Duration>) -> server::Frame {
    server::Frame::GoAway(wire::GoAway {
        reason: "DRAINING".to_owned(),
        reconnect_after: reconnect_after.map(|wait| wait.try_into().expect("a duration")),
    })
}

/// The invocation of the attempt `number` of `call`, which asks `CREATE` to handle `the request`.
pub(crate) fn invoked(call: &str, number: u32) -> Invoked {
    Invoked {
        reg_id: REG.parse().expect("the test's own registration id"),
        op: CREATE.parse().expect("the test's own op id"),
        payload: b"the request".to_vec(),
        details: CallDetails {
            attempt: attempt(call, number),
            ..details()
        },
        time_left: Some(Duration::from_secs(DEADLINE - NOW)),
        stream: None,
        trace: None,
    }
}

/// What the runtime logged while a test ran.
pub(crate) struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("the test's own log")).into_owned()
    }
}

struct Sink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Collects what the runtime logs on this thread until the guard is dropped.
pub(crate) fn captured() -> (Logs, tracing::subscriber::DefaultGuard) {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&buffer);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || Sink(Arc::clone(&sink)))
        .finish();
    (Logs(buffer), crate::test_support::set_logger(subscriber))
}

pub(crate) const WATCH: &str = "acme.orders.v1.Orders/Watch";
pub(crate) const SYNC: &str = "acme.orders.v1.Orders/Sync";
pub(crate) const CHAT: &str = "acme.orders.v1.Orders/Chat";

fn op_id(op: &str) -> ostrel_gateway_proto::identifiers::OpId {
    op.parse().expect("the test's own op id")
}

/// A handler of a request-stream op that runs `run`.
pub(crate) fn request_streaming<Run, Running>(op: &str, run: Run) -> Handler
where
    Run: Fn(Ctx, Vec<u8>, RawSender) -> Running + Send + Sync + 'static,
    Running: Future<Output = Handled> + Send + 'static,
{
    Handler::for_request_stream(op_id(op), move |ctx, request, out| {
        Box::pin(run(ctx, request, out))
    })
}

/// A handler of a stream-request op that runs `run`.
pub(crate) fn stream_requesting<Run, Running>(op: &str, run: Run) -> Handler
where
    Run: Fn(Ctx, RawIncoming) -> Running + Send + Sync + 'static,
    Running: Future<Output = Handled> + Send + 'static,
{
    Handler::for_stream_request(op_id(op), move |ctx, items| Box::pin(run(ctx, items)))
}

/// A handler of a channel op that runs `run`.
pub(crate) fn channelling<Run, Running>(op: &str, run: Run) -> Handler
where
    Run: Fn(Ctx, RawIncoming, RawSender) -> Running + Send + Sync + 'static,
    Running: Future<Output = Handled> + Send + 'static,
{
    Handler::for_channel(op_id(op), move |ctx, items, out| {
        Box::pin(run(ctx, items, out))
    })
}

/// A channel handler that answers every item it reads with the same bytes upper-cased, and returns the
/// bytes `done` when the caller half-closed.
pub(crate) fn shouting(op: &str) -> Handler {
    channelling(op, |_ctx, mut items, out| async move {
        while let Some(read) = items.next().await {
            match read {
                Ok(item) => {
                    if out.send(item.to_ascii_uppercase()).await.is_err() {
                        return Handled::Cancelled;
                    }
                }
                Err(error) => return Handled::Response(error.to_string().into_bytes()),
            }
        }
        Handled::Response(Vec::new())
    })
}

/// The invocation of the attempt `number` of `call` that asks `op`, of `kind`, to handle `payload`, and
/// grants `down` `credits` items and `credit_bytes` bytes.
pub(crate) fn stream_invoked(
    call: &str,
    number: u32,
    kind: StreamKind,
    payload: Option<&[u8]>,
    credits: u32,
    credit_bytes: u64,
) -> Invoked {
    Invoked {
        payload: payload.map_or_else(Vec::new, <[u8]>::to_vec),
        stream: Some(StreamStart {
            kind,
            first_item_carried: kind != StreamKind::RequestStream && payload.is_some(),
            credits,
            credit_bytes,
            max_item_bytes: u64::MAX,
            max_items: None,
        }),
        ..invoked(call, number)
    }
}

/// An invocation frame of a streaming op.
pub(crate) fn stream_invocation(
    call: &str,
    number: u32,
    op: &str,
    pattern: wire::ExchangePattern,
    payload: Option<&[u8]>,
    credits: u32,
    credit_bytes: u64,
) -> server::Frame {
    server::Frame::Invocation(wire::Invocation {
        exchange_pattern: pattern.into(),
        payload: payload.map(<[u8]>::to_vec),
        initial_credits: credits,
        initial_credit_bytes: credit_bytes,
        ..invocation_frame(call, number, op, b"")
    })
}

pub(crate) fn caller_item(call: &str, number: u32, seq: u64, payload: &[u8]) -> server::Frame {
    server::Frame::Item(wire::SessionItem {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        seq,
        payload: payload.to_vec(),
    })
}

pub(crate) fn caller_credits(call: &str, number: u32, items: u32, bytes: u64) -> server::Frame {
    server::Frame::StreamCredits(wire::SessionCredits {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        items,
        bytes,
    })
}

pub(crate) fn caller_half_close(call: &str, number: u32, seq: u64) -> server::Frame {
    server::Frame::HalfClose(wire::SessionHalfClose {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        seq,
    })
}

pub(crate) fn stream_end(
    call: &str,
    number: u32,
    code: wire::OutcomeCode,
    detail: &str,
) -> server::Frame {
    server::Frame::StreamEnd(wire::StreamEnd {
        r#ref: Some(wire_attempt(&attempt(call, number))),
        outcome: Some(wire::Outcome {
            code: code.into(),
            detail_code: detail.to_owned(),
            ..wire::Outcome::default()
        }),
    })
}

/// What every frame a test collected carries, encoded, so a test can look for bytes that must not be
/// among them.
pub(crate) fn encoded(frames: &[client::Frame]) -> Vec<u8> {
    use prost::Message as _;
    frames
        .iter()
        .flat_map(|frame| {
            wire::SessionClientFrame {
                frame: Some(frame.clone()),
            }
            .encode_to_vec()
        })
        .collect()
}

/// Lets every task that can run, run, which with a paused clock is a millisecond of nothing happening.
pub(crate) async fn settled() {
    settled_within(crate::test_support::REAL_TIME_FAILURE_BOUND).await;
}

/// [`settled`] that fails, saying what it waited for, once `bound` of real time has passed.
pub(crate) async fn settled_within(bound: Duration) {
    crate::test_support::within(
        bound,
        "the runtime to go idle",
        tokio::time::sleep(Duration::from_millis(1)),
    )
    .await;
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;
