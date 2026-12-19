//! The call streams and frames the unit tests of this crate build, so each test says only what it is about.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AppError, AttachHeader, BranchResult, CallHeader, CallStatus, CancelRequest, Final,
    GetCallRequest, InvokeClientFrame, InvokeServerFrame, Keepalive, Moved, Outcome, Progress,
    invoke_client_frame, invoke_server_frame,
};
use tokio::sync::mpsc::{Receiver, Sender, UnboundedReceiver, channel, unbounded_channel};
use tonic::{Code, Status};

use crate::codes::{Executed, OutcomeCode};
use crate::conversation::{AcceptedCall, Conversation, ServerFrames};
use crate::gateway::{Following, GatewayRpcs, Link, Opening, Rpc, StreamLink};
use crate::time::Time;
use crate::token::{AccessToken, ReadFile};

/// The failure bound of a wait in a paused-time test: generous, and measured on real time outside the paused
/// clock, because paused time does not advance while a task spins, so a `tokio::time::timeout` would never
/// fire on one.
pub(crate) const REAL_TIME_FAILURE_BOUND: Duration = Duration::from_secs(60);

/// Waits for `wait`, and fails saying `what` if it takes longer than the failure bound of real time.
pub(crate) async fn within_real_time<T>(what: &str, wait: impl Future<Output = T>) -> T {
    within(REAL_TIME_FAILURE_BOUND, what, wait).await
}

pub(crate) async fn within<T>(bound: Duration, what: &str, wait: impl Future<Output = T>) -> T {
    let (expired, reached) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(bound);
        let _delivered = expired.send(());
    });
    tokio::select! {
        waited = wait => waited,
        _bound_reached = reached => panic!("{what} did not end within {bound:?} of real time"),
    }
}

/// The point in time the tests of this crate call their wall clock's now.
pub(crate) const NOW: u64 = 1_800_000_000;

pub(crate) fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

/// Writes the server frames of one call stream, as a gateway does.
pub(crate) struct Gateway {
    frames: Sender<Result<InvokeServerFrame, Status>>,
}

impl Gateway {
    pub(crate) async fn writes(&self, frame: invoke_server_frame::Frame) {
        self.send(Ok(InvokeServerFrame { frame: Some(frame) }))
            .await;
    }

    /// Writes a server frame that carries no frame at all, which no gateway should.
    pub(crate) async fn writes_nothing(&self) {
        self.send(Ok(InvokeServerFrame { frame: None })).await;
    }

    pub(crate) async fn fails(&self, status: Status) {
        self.send(Err(status)).await;
    }

    /// Whether the caller dropped the stream: nothing is read from it any more.
    pub(crate) fn is_dropped(&self) -> bool {
        self.frames.is_closed()
    }

    async fn send(&self, frame: Result<InvokeServerFrame, Status>) {
        self.frames
            .send(frame)
            .await
            .expect("the test's own call stream is still read");
    }
}

/// A call stream whose server frames a test writes as it goes.
pub(crate) fn call_stream() -> (Gateway, ServerFrames) {
    let (frames, received) = channel(8);
    (Gateway { frames }, Box::pin(ReceivedFrames(received)))
}

/// A call stream that carries exactly the frames it was given and then closes.
pub(crate) fn carrying(frames: Vec<invoke_server_frame::Frame>) -> ServerFrames {
    let (sender, received) = channel(frames.len().max(1));
    for frame in frames {
        sender
            .try_send(Ok(InvokeServerFrame { frame: Some(frame) }))
            .expect("the test's own call stream has room");
    }
    Box::pin(ReceivedFrames(received))
}

/// A call stream that carries exactly the frames it was given and then carries nothing more, without
/// closing, as a gateway whose node died does.
pub(crate) fn then_silent(frames: Vec<invoke_server_frame::Frame>) -> ServerFrames {
    Box::pin(ThenSilent(
        frames
            .into_iter()
            .map(|frame| InvokeServerFrame { frame: Some(frame) })
            .collect(),
    ))
}

struct ThenSilent(VecDeque<InvokeServerFrame>);

impl Stream for ThenSilent {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.get_mut().0.pop_front() {
            Some(frame) => Poll::Ready(Some(Ok(frame))),
            None => Poll::Pending,
        }
    }
}

struct ReceivedFrames(Receiver<Result<InvokeServerFrame, Status>>);

impl Stream for ReceivedFrames {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().0.poll_recv(context)
    }
}

/// What a gateway answers one `Invoke` or `Attach` with.
pub(crate) enum Answer {
    /// A stream carrying these frames, which then closes.
    Closing(Vec<invoke_server_frame::Frame>),
    /// A stream carrying these frames, which then carries nothing more without closing.
    Silent(Vec<invoke_server_frame::Frame>),
    /// No stream: the rpc itself failed.
    Refused(Code, &'static str),
    /// No stream: the connection failed before any byte of the request was written, as the channel reports it.
    NeverWritten,
    /// [`Answer::NeverWritten`], with the message this failure is told apart by.
    NeverWrittenSaying(&'static str),
    /// The rpc never answers at all, as one to a node that stopped reading does.
    NeverAnswers,
    /// The rpc answers the other answer only after this long, on the clock of the test.
    Delayed(Duration, Box<Answer>),
}

/// Reads nothing: no platform projected an assertion for the clients of the tests that use it.
pub(crate) fn no_assertion() -> ReadFile {
    Arc::new(|_path: PathBuf| Box::pin(async { Err(io::Error::from(io::ErrorKind::NotFound)) }))
}

/// Logs at debug on the thread that holds the guard, so what the runtime reports on its way is formatted at
/// least once.
pub(crate) fn logging() -> tracing::subscriber::DefaultGuard {
    set_logger(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_test_writer()
            .finish(),
    )
}

/// Whatever a test's own lock holds; nothing in these helpers panics while one is held.
fn locked<T>(held: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    held.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The next answer a test programmed, in the order it programmed them.
fn next<T>(answers: &Mutex<VecDeque<T>>) -> Option<T> {
    locked(answers).pop_front()
}

/// A gateway a test programs: the answer of each `Invoke`, `Attach`, `Cancel` and `GetCall`, and everything
/// it was asked.
#[derive(Default)]
pub(crate) struct FakeGateway {
    invokes: Mutex<VecDeque<Answer>>,
    attaches: Mutex<VecDeque<Answer>>,
    statuses: Mutex<VecDeque<Result<CallStatus, (Code, &'static str)>>>,
    pub(crate) headers: Mutex<Vec<CallHeader>>,
    pub(crate) attachments: Mutex<Vec<AttachHeader>>,
    pub(crate) cancels: Mutex<Vec<CancelRequest>>,
    pub(crate) reads: Mutex<Vec<GetCallRequest>>,
    pub(crate) tokens: Mutex<Vec<String>>,
    pub(crate) followings: Mutex<Vec<(&'static str, Following)>>,
    links: Mutex<Vec<Link>>,
    abandons: std::sync::atomic::AtomicUsize,
    /// The connection each abandonment named, in order.
    abandoned: Mutex<Vec<Option<crate::channel::Generation>>>,
    /// The connection every stream this gateway opens says it was opened on.
    opened_on: Mutex<Option<crate::channel::Generation>>,
    /// How many of the next `Cancel`s and `GetCall`s are read and never answered.
    silent_reads: std::sync::atomic::AtomicUsize,
    detachments: Mutex<Vec<Receiver<()>>>,
    streams: Mutex<VecDeque<StreamAnswer>>,
    stream_headers: Mutex<Vec<CallHeader>>,
    ups: Mutex<VecDeque<UnboundedReceiver<InvokeClientFrame>>>,
}

/// What a gateway answers the `Invoke` of a streaming call with.
pub(crate) enum StreamAnswer {
    /// A stream the test writes the server frames of.
    Frames(ServerFrames),
    /// No stream: the rpc itself failed.
    Refused(Code, &'static str),
}

/// The frames a caller wrote to the `Invoke` stream of a streaming call, after its header.
pub(crate) struct UpFrames(UnboundedReceiver<InvokeClientFrame>);

impl UpFrames {
    /// The next frame the caller wrote. A caller that wrote none fails the test after the real-time bound.
    pub(crate) async fn next(&mut self) -> invoke_client_frame::Frame {
        within_real_time("the caller wrote a frame", self.0.recv())
            .await
            .and_then(|frame| frame.frame)
            .expect("the caller wrote a frame")
    }

    /// Every frame the caller writes until it drops everything that writes to the stream, which ends it.
    pub(crate) async fn until_closed(&mut self) -> Vec<invoke_client_frame::Frame> {
        let mut written = Vec::new();
        while let Some(frame) = within_real_time("the stream of the caller ended", self.0.recv())
            .await
            .and_then(|frame| frame.frame)
        {
            written.push(frame);
        }
        written
    }
}

impl FakeGateway {
    pub(crate) fn answering(answers: Vec<Answer>) -> Arc<Self> {
        let gateway = Self::default();
        *gateway.invokes.lock().expect("the test's own answers") = answers.into();
        Arc::new(gateway)
    }

    /// A gateway that answers the streaming `Invoke`s a test makes, in order.
    pub(crate) fn streaming(answers: Vec<StreamAnswer>) -> Arc<Self> {
        let gateway = Self::default();
        *locked(&gateway.streams) = answers.into();
        Arc::new(gateway)
    }

    /// The headers of the streaming `Invoke`s, in the order they were made.
    pub(crate) fn stream_headers(&self) -> Vec<CallHeader> {
        locked(&self.stream_headers).clone()
    }

    /// The frames written to the next streaming `Invoke` whose frames nobody took yet.
    pub(crate) fn up_frames(&self) -> UpFrames {
        UpFrames(
            locked(&self.ups)
                .pop_front()
                .expect("a streaming call was opened"),
        )
    }

    pub(crate) fn attaching(self: &Arc<Self>, answers: Vec<Answer>) -> Arc<Self> {
        *self.attaches.lock().expect("the test's own answers") = answers.into();
        Arc::clone(self)
    }

    pub(crate) fn reporting(
        self: &Arc<Self>,
        statuses: Vec<Result<CallStatus, (Code, &'static str)>>,
    ) -> Arc<Self> {
        *self.statuses.lock().expect("the test's own statuses") = statuses.into();
        Arc::clone(self)
    }

    /// The next `count` `Cancel`s and `GetCall`s are asked of a node that never answers them.
    pub(crate) fn silent_to_the_next_reads(self: &Arc<Self>, count: usize) -> Arc<Self> {
        self.silent_reads
            .store(count, std::sync::atomic::Ordering::SeqCst);
        Arc::clone(self)
    }

    fn goes_silent(&self) -> bool {
        self.silent_reads
            .try_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |left| left.checked_sub(1),
            )
            .is_ok()
    }

    pub(crate) fn headers(&self) -> Vec<CallHeader> {
        self.headers.lock().expect("the test's own headers").clone()
    }

    pub(crate) fn attachments(&self) -> Vec<AttachHeader> {
        self.attachments
            .lock()
            .expect("the test's own attachments")
            .clone()
    }

    pub(crate) fn cancels(&self) -> Vec<CancelRequest> {
        self.cancels.lock().expect("the test's own cancels").clone()
    }

    /// What each `Invoke` (`"invoke"`) and `Attach` (`"attach"`) said its stream's reader can follow, in the
    /// order the rpcs were made.
    pub(crate) fn followings(&self) -> Vec<(&'static str, Following)> {
        locked(&self.followings).clone()
    }

    /// The connection each `Invoke` was asked to be written on, in the order the rpcs were made.
    pub(crate) fn links(&self) -> Vec<Link> {
        locked(&self.links).clone()
    }

    /// The connection each abandonment of the shared connection named, in order.
    pub(crate) fn abandoned(&self) -> Vec<Option<crate::channel::Generation>> {
        locked(&self.abandoned).clone()
    }

    /// Every stream this gateway opens from now on says it was opened on `connection`.
    pub(crate) fn opening_on(
        self: &Arc<Self>,
        connection: crate::channel::Generation,
    ) -> Arc<Self> {
        *locked(&self.opened_on) = Some(connection);
        Arc::clone(self)
    }

    pub(crate) fn tokens(&self) -> Vec<String> {
        self.tokens.lock().expect("the test's own tokens").clone()
    }

    /// How many times the sdk gave the shared connection up.
    pub(crate) fn abandonments(&self) -> usize {
        self.abandons.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The rpcs of this gateway, each recording what it was asked and answering what the test programmed.
    pub(crate) fn rpcs(self: &Arc<Self>) -> GatewayRpcs {
        let invoked = Arc::clone(self);
        let attached = Arc::clone(self);
        let cancelled = Arc::clone(self);
        let read = Arc::clone(self);
        let streamed = Arc::clone(self);
        let abandoned = Arc::clone(self);
        GatewayRpcs {
            abandon: Arc::new(move |failed| {
                locked(&abandoned.abandoned).push(failed);
                abandoned
                    .abandons
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
            stream: Arc::new(move |header, token| {
                let gateway = Arc::clone(&streamed);
                Box::pin(async move {
                    locked(&gateway.stream_headers).push(header);
                    gateway.remember(&token);
                    match locked(&gateway.streams).pop_front() {
                        Some(StreamAnswer::Frames(frames)) => {
                            let (up, written) = unbounded_channel();
                            locked(&gateway.ups).push_back(written);
                            Ok(StreamLink { frames, up })
                        }
                        Some(StreamAnswer::Refused(code, message)) => {
                            Err(Status::new(code, message))
                        }
                        None => Err(Status::unavailable("no stream answer left")),
                    }
                })
            }),
            invoke: Arc::new(move |header, token, following, link| {
                let gateway = Arc::clone(&invoked);
                Box::pin(async move {
                    locked(&gateway.links).push(link);
                    locked(&gateway.followings).push(("invoke", following));
                    gateway
                        .headers
                        .lock()
                        .expect("the test's own headers")
                        .push(header);
                    gateway.remember(&token);
                    gateway.stream(&gateway.invokes).await
                })
            }),
            attach: Arc::new(move |header, token, following| {
                let gateway = Arc::clone(&attached);
                Box::pin(async move {
                    locked(&gateway.followings).push(("attach", following));
                    gateway
                        .attachments
                        .lock()
                        .expect("the test's own attachments")
                        .push(header);
                    gateway.remember(&token);
                    gateway.stream(&gateway.attaches).await
                })
            }),
            cancel: Arc::new(move |request, token| {
                let gateway = Arc::clone(&cancelled);
                Box::pin(async move {
                    gateway
                        .cancels
                        .lock()
                        .expect("the test's own cancels")
                        .push(request);
                    gateway.remember(&token);
                    if gateway.goes_silent() {
                        std::future::pending::<()>().await;
                    }
                    gateway.status()
                })
            }),
            call_status: Arc::new(move |request, token| {
                let gateway = Arc::clone(&read);
                Box::pin(async move {
                    gateway
                        .reads
                        .lock()
                        .expect("the test's own reads")
                        .push(request);
                    gateway.remember(&token);
                    if gateway.goes_silent() {
                        std::future::pending::<()>().await;
                    }
                    gateway.status()
                })
            }),
            ..refusing_every_call()
        }
    }

    fn remember(&self, token: &AccessToken) {
        locked(&self.tokens).push(token.expose().to_owned());
    }

    async fn stream(&self, answers: &Mutex<VecDeque<Answer>>) -> Result<Conversation, Status> {
        let mut answer =
            next(answers).unwrap_or(Answer::Refused(Code::Unavailable, "no answer left"));
        while let Answer::Delayed(wait, later) = answer {
            tokio::time::sleep(wait).await;
            answer = *later;
        }
        let frames = match answer {
            Answer::Closing(frames) => carrying(frames),
            Answer::Silent(frames) => then_silent(frames),
            Answer::Refused(code, message) => return Err(Status::new(code, message)),
            Answer::NeverWritten => return Err(never_written()),
            Answer::NeverWrittenSaying(message) => return Err(never_written_saying(message)),
            Answer::NeverAnswers => std::future::pending().await,
            Answer::Delayed(..) => unreachable!("every delay was waited out above"),
        };
        let (detach, signals) = channel(1);
        locked(&self.detachments).push(signals);
        Ok(Conversation::new(frames, detach, Time::runtime()).on(*locked(&self.opened_on)))
    }

    fn status(&self) -> Result<CallStatus, Status> {
        next(&self.statuses)
            .unwrap_or(Err((Code::Unavailable, "no status left")))
            .map_err(|(code, message)| Status::new(code, message))
    }
}

/// What a channel answers an rpc whose connection could not be made.
pub(crate) fn never_written() -> Status {
    never_written_saying("the connection could not be made")
}

pub(crate) fn never_written_saying(message: &'static str) -> Status {
    let mut status = Status::unavailable(message);
    status.set_source(Arc::new(crate::channel::Unwritten::because(message)));
    status
}

pub(crate) fn accepted(call_id: CallId, deadline: SystemTime) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(accepted_frame(call_id, deadline))
}

/// An `Accepted` of a streaming call that tells the caller the grant of `up` its node counts from.
pub(crate) fn accepted_granting(
    call_id: CallId,
    deadline: SystemTime,
    up_credits: u32,
    up_credit_bytes: u64,
) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(Accepted {
        up_credits,
        up_credit_bytes,
        ..accepted_frame(call_id, deadline)
    })
}

/// An `Accepted` that tells the caller how often the node's keepalives come, as the node wrote it.
pub(crate) fn accepted_every(
    call_id: CallId,
    deadline: SystemTime,
    keepalive_interval: prost_types::Duration,
) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(Accepted {
        keepalive_interval: Some(keepalive_interval),
        ..accepted_frame(call_id, deadline)
    })
}

/// The frame a node answers a resubmission of a call with when it joined the call an earlier submission made.
pub(crate) fn accepted_attaching(
    call_id: CallId,
    deadline: SystemTime,
) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(Accepted {
        attached: true,
        ..accepted_frame(call_id, deadline)
    })
}

/// The call a test's own handle waits on, read from the frame a gateway would have sent.
pub(crate) fn accepted_call(call_id: CallId, deadline: SystemTime) -> AcceptedCall {
    AcceptedCall::of(&accepted_frame(call_id, deadline)).expect("the test's own accepted call")
}

fn accepted_frame(call_id: CallId, deadline: SystemTime) -> Accepted {
    Accepted {
        call_id: call_id.to_string(),
        deadline: Some(deadline.into()),
        ..Accepted::default()
    }
}

pub(crate) fn keepalive() -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Keepalive(Keepalive {})
}

pub(crate) fn progress() -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Progress(Progress {
        percent: Some(40),
        message: "exporting".to_owned(),
        at: None,
    })
}

/// A `Progress` frame as a node wrote it.
pub(crate) fn progress_of(
    percent: Option<u32>,
    message: &str,
    at: Option<SystemTime>,
) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Progress(Progress {
        percent,
        message: message.to_owned(),
        at: at.map(Into::into),
    })
}

/// A branch of a Broadcast that ended `OK` with `payload`, as a node wrote it.
pub(crate) fn branch_result(group: &str, payload: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: payload.to_vec(),
    }
}

/// A branch of a Broadcast that ended with `code`, as a node wrote it.
pub(crate) fn branch_ended(group: &str, code: OutcomeCode) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: Some(Outcome {
            code: code.into(),
            executed: Executed::Unknown.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: Vec::new(),
    }
}

/// The frame that carries one branch of a Broadcast.
pub(crate) fn branch(result: BranchResult) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Branch(result)
}

/// The `Final` frame of a Broadcast decided `OK` with `payload`, listing `branches`.
pub(crate) fn decided(payload: &[u8], branches: Vec<BranchResult>) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: payload.to_vec(),
        branches,
    })
}

pub(crate) fn moved(reason: &str) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Moved(Moved {
        reason: reason.to_owned(),
    })
}

pub(crate) fn responded(payload: &[u8]) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: payload.to_vec(),
        branches: Vec::new(),
    })
}

pub(crate) fn failed(code: OutcomeCode, executed: Executed) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: code.into(),
            executed: executed.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: Vec::new(),
        branches: Vec::new(),
    })
}

pub(crate) fn declared(type_name: &str) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::AppError.into(),
            executed: Executed::Yes.into(),
            app_error: Some(AppError {
                r#type: type_name.to_owned(),
                payload: b"the error".to_vec(),
                retryable: false,
                message: "declared".to_owned(),
            }),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: Vec::new(),
        branches: Vec::new(),
    })
}

/// A client of `fake` whose token endpoint issues a token, with the clock of a paused test.
pub(crate) fn issuing_client(fake: &Arc<FakeGateway>) -> crate::client::Client {
    use crate::config::{ClientId, ClientSecret, Credentials};
    use crate::gateway::Gateway as GatewayOfClient;
    use crate::token::{ClientTokens, EndpointAnswer, TokenSource};

    let source = TokenSource {
        read_file: no_assertion(),
        ask: Arc::new(|_form| {
            Box::pin(async {
                Ok(EndpointAnswer {
                    status: 200,
                    body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
                })
            })
        }),
    };
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    crate::client::Client::over(Arc::new(GatewayOfClient::new(
        fake.rpcs(),
        ClientTokens::new(credentials, source, &Time::runtime()),
        crate::backoff::ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime().with_wall(|| at(NOW)),
    )))
}

/// An rpc no test of the call lifecycle opens a session with.
fn refused<Request: 'static, Answer: 'static>() -> Rpc<Request, Answer> {
    Arc::new(|_request, _token| {
        Box::pin(async { Err(Status::unimplemented("this test serves no such rpc")) })
    })
}

/// An rpc that opens a call's stream, which no test of the call lifecycle uses.
fn refused_opening<Request: 'static>() -> Opening<Request> {
    Arc::new(|_request, _token, _following| {
        Box::pin(async { Err(Status::unimplemented("this test serves no such rpc")) })
    })
}

/// Rpcs that answer `UNIMPLEMENTED` to every call, which a test overrides for the ones it is about.
pub(crate) fn refusing_every_call() -> GatewayRpcs {
    GatewayRpcs {
        invoke: Arc::new(|_header, _token, _following, _link| {
            Box::pin(async { Err(Status::unimplemented("this test serves no such rpc")) })
        }),
        stream: refused(),
        attach: refused_opening(),
        cancel: refused(),
        call_status: refused(),
        session: refused(),
        abandon: Arc::new(|_failed| {}),
    }
}

/// Tracing caches whether a callsite is enabled from the first thread that reaches it, and with one logger
/// alive that is the logger of that thread alone: a thread of another test that has none would cache
/// "disabled" for every test of the process. A logger every thread has, which writes nothing, keeps every
/// callsite enabled, so that the logger a test sets for its own thread sees what it should.
fn enable_every_callsite_for_every_thread() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry())
            .expect("no other logger is the default of the process");
    });
}

/// Makes `subscriber` the logger of the current thread until the guard is dropped.
pub(crate) fn set_logger(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
) -> tracing::subscriber::DefaultGuard {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::set_default(subscriber)
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// Installs a tracer provider whose finished spans a test reads. The provider is process-wide, so a test that
/// installs one runs in a process of its own, as every test of the workspace does under nextest.
pub(crate) fn recording() -> opentelemetry_sdk::trace::InMemorySpanExporter {
    let exporter = opentelemetry_sdk::trace::InMemorySpanExporter::default();
    opentelemetry::global::set_tracer_provider(
        opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build(),
    );
    exporter
}

/// The value of attribute `key` of `span`, as text.
pub(crate) fn attribute(span: &opentelemetry_sdk::trace::SpanData, key: &str) -> Option<String> {
    span.attributes
        .iter()
        .find(|pair| pair.key.as_str() == key)
        .map(|pair| pair.value.to_string())
}
