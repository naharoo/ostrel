//! The client a caller reaches Ostrel through: one connection to a gateway listener, the client's access
//! tokens, and the calls made over them.

use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachHeader, BranchResult as BranchFrame, CancelRequest, GetCallRequest, KeySelector,
    cancel_request,
};

use crate::backoff::ReconnectBackoff;
use crate::bounds::BoundsError;
use crate::call::{Call, CallTimeout, CancelReason};
use crate::channel::Generation;
use crate::config::{Config, ConfigError};
use crate::conversation::{AcceptedCall, Conversation, Ended, ProgressReport, Read, StreamRead};
use crate::gateway::{Following, Gateway, RpcFailed};
use crate::handle::whole_microseconds;
use crate::handle::{BroadcastHandle, CallHandle, Collected, decided};
use crate::outcome::{
    Completion, Failure, Interruption, ProtocolViolation, ServerFrameKind, StreamBroken,
};
use crate::propagation::CallSpan;
use crate::responder::handlers::IntoHandlers;
use crate::responder::serve::Serve;
use crate::rpc_code::RpcCode;
use crate::snapshot::CallSnapshot;
use crate::time::{Time, waits};
use crate::token::{ClientTokens, TokenError};
use crate::transport::{ConnectError, Connection};

/// How many times a call with a key is submitted in all, the first time and every one after a break before
/// acceptance.
const SUBMISSIONS: u32 = 4;

/// How long after the first submission of a call with a key it may still be submitted again: a later
/// submission can start a new execution once the first released its dedup record.
const RESUBMISSION_WINDOW: Duration = Duration::from_secs(60);

/// What every rpc of this runtime names itself with in the `ostrel-sdk` metadata.
pub const SDK_NAME: &str = "ostrel-rust";
/// The version of this runtime, which a release applies its support window to.
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The optional features of the Gateway protocol this caller runtime uses, in the `ostrel-capabilities`
/// metadata of every rpc whose stream is read for one result.
pub const CAPABILITIES: &str = "attach,cancel_by_key,moved,progress";
/// The features an rpc lists when it opens the stream of a streaming call.
pub(crate) const STREAM_CAPABILITIES: &str = "streams";
/// The features an rpc lists when the handle that reads its stream follows a Broadcast's branches.
pub(crate) const BROADCAST_CAPABILITIES: &str = "attach,broadcast,cancel_by_key,moved,progress";
/// The optional features of the Gateway protocol the responder runtime uses, in the `Hello` of a Session and
/// in the `ostrel-capabilities` metadata of its rpc.
pub const RESPONDER_CAPABILITIES: [&str; 4] = ["drain_ack", "progress", "resume", "streams"];

/// The client a caller reaches Ostrel through. Cloning it shares the connection and the access token.
#[derive(Clone)]
pub struct Client {
    gateway: Arc<Gateway>,
}

/// Why a client cannot be built.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Token(#[from] TokenError),
    #[error(transparent)]
    Bounds(#[from] BoundsError),
}

/// What a caller that joined a call holds: the handle it waits on, or how the call had already ended.
#[derive(Debug)]
pub enum Attachment {
    Running(CallHandle),
    Ended(Completion),
}

/// What a caller that joined a Broadcast holds: the handle it reads the branches from, or how the Broadcast
/// had already ended, with every branch of it.
#[derive(Debug)]
pub enum BroadcastAttachment {
    Running(Box<BroadcastHandle>),
    Ended(Collected),
}

/// What the first frames of a joined stream settled: a call that is running, or one that had finished, which a
/// node answers with the branches it owes and the `Final` frame, and no `Accepted`.
enum Joined {
    Running(CallHandle),
    Finished {
        outcome: Completion,
        received: Vec<BranchFrame>,
        listed: Vec<BranchFrame>,
    },
}

impl Attachment {
    /// The same attachment whose handle, if it runs, re-attaches with the context `trace` names.
    fn tracing(
        self,
        trace: Option<ostrel_gateway_proto::ostrel::gateway::v1::TraceContext>,
    ) -> Self {
        match self {
            Self::Running(handle) => Self::Running(handle.tracing(trace)),
            ended @ Self::Ended(_) => ended,
        }
    }
}

impl Joined {
    fn into_attachment(self) -> Attachment {
        match self {
            Self::Running(handle) => Attachment::Running(handle),
            Self::Finished { outcome, .. } => Attachment::Ended(outcome),
        }
    }

    fn into_broadcast(self) -> Result<BroadcastAttachment, Failure> {
        match self {
            Self::Running(handle) => Ok(BroadcastAttachment::Running(Box::new(
                handle.broadcasting(),
            ))),
            Self::Finished {
                outcome: Completion::Failed(failure),
                received,
                listed,
            } if received.is_empty() && listed.is_empty() => Err(failure),
            Self::Finished {
                outcome,
                received,
                listed,
            } if received.is_empty() && listed.is_empty() => {
                Ok(BroadcastAttachment::Ended(Collected::of_outcome(outcome)))
            }
            Self::Finished {
                outcome,
                received,
                listed,
            } => decided(&received, outcome, &listed)
                .map(BroadcastAttachment::Ended)
                .map_err(|violation| Failure::interrupted(Interruption::Protocol(violation))),
        }
    }
}

/// A streaming call Ostrel accepted, with the stream it is read on and the channel its caller writes to.
pub(crate) struct Opened {
    pub(crate) gateway: Arc<Gateway>,
    pub(crate) conversation: Conversation,
    pub(crate) up: tokio::sync::mpsc::UnboundedSender<
        ostrel_gateway_proto::ostrel::gateway::v1::InvokeClientFrame,
    >,
    pub(crate) call: AcceptedCall,
    /// The length of the first item the header carried, if it carried one.
    pub(crate) first_item: Option<u64>,
    /// The span of the call, which lasts as long as its stream.
    pub(crate) span: Option<CallSpan>,
}

impl Opened {
    /// The `seq` of the next item the caller sends: the first item of the header is item 1.
    pub(crate) fn next_seq(&self) -> u64 {
        if self.first_item.is_some() { 2 } else { 1 }
    }
}

/// Whether a status read asks for the result a finished call kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StatusRead {
    StateOnly,
    WithResult,
}

impl StatusRead {
    fn wants_result(self) -> bool {
        matches!(self, Self::WithResult)
    }
}

impl Client {
    /// The client this process's environment configures, with its first access token fetched.
    pub async fn from_env() -> Result<Self, ClientError> {
        Self::connect(&Config::from_env()?).await
    }

    /// The client a configuration describes, with its first access token fetched, so a caller learns of a
    /// credential the token endpoint refuses before its first call.
    pub async fn connect(config: &Config) -> Result<Self, ClientError> {
        Self::connect_with_time(config, Time::runtime()).await
    }

    /// The client [`Client::connect`] makes, whose every timer, the waits of its calls and of the Responders
    /// made from it, the renewal of its tokens and the deadlines it measures read `time` instead of the
    /// runtime's clock.
    pub async fn connect_with_time(config: &Config, time: Time) -> Result<Self, ClientError> {
        Self::connect_with_backoff(config, time, ReconnectBackoff::uniform()).await
    }

    /// [`Client::connect_with_time`] whose waits between submissions, re-attaches and Session reconnects are
    /// drawn by `backoff`, so a test that fixes the draw knows the moment a wait ends.
    pub async fn connect_with_backoff(
        config: &Config,
        time: Time,
        backoff: ReconnectBackoff,
    ) -> Result<Self, ClientError> {
        config.bounds.check()?;
        let connection = Connection::to_within(
            &config.endpoint,
            config.certificate_authority.as_deref(),
            &config.bounds,
            crate::channel::Runner::tokio(),
        )
        .await?;
        Self::over_connection(config, time, connection, backoff).await
    }

    /// [`Client::connect_with_time`] for a test that has to break a connection between its dial and the first
    /// request written on it: `hook` runs after each connection the client dials and before that request.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn connect_with_hooks(
        config: &Config,
        time: Time,
        hook: crate::test_hooks::AfterDial,
    ) -> Result<Self, ClientError> {
        config.bounds.check()?;
        let connection = Connection::to_within_hooked(
            &config.endpoint,
            config.certificate_authority.as_deref(),
            &config.bounds,
            crate::channel::Runner::tokio(),
            hook,
        )
        .await?;
        Self::over_connection(config, time, connection, ReconnectBackoff::uniform()).await
    }

    async fn over_connection(
        config: &Config,
        time: Time,
        connection: Connection,
        backoff: ReconnectBackoff,
    ) -> Result<Self, ClientError> {
        let credentials = config.credentials.clone();
        let source = crate::transport::token_source_trusting(
            &config.token_endpoint,
            config.certificate_authority.as_deref(),
            time.clone(),
        );
        let tokens = ClientTokens::new(credentials, source, &time)
            .with_token_endpoint(config.token_endpoint.clone());
        let client = Self::over(Arc::new(
            Gateway::new(connection.rpcs(&time), tokens, backoff, time).with_bounds(config.bounds),
        ));
        client.gateway.authenticate().await?;
        Ok(client)
    }

    pub(crate) fn over(gateway: Arc<Gateway>) -> Self {
        Self { gateway }
    }

    /// A responder of `handlers`, which serves them once it is told how and runs. It needs a group and a
    /// capacity; everything else narrows what a node sends it.
    pub fn serve(&self, handlers: impl IntoHandlers) -> Serve {
        Serve::new(Arc::clone(&self.gateway), handlers)
    }

    /// Submits the call and answers once Ostrel accepted it, or with how it ended before that.
    ///
    /// A call whose stream closed before Ostrel accepted it, or that a draining node moved, is submitted again
    /// with the same key if the contract marks it as keyed (naming a key does not), so the node attaches the
    /// submission to the call it may have admitted: at most `SUBMISSIONS` submissions in all, and only while
    /// the caller's timeout leaves room. Any other call is **never submitted again** (a request proved never
    /// written, below, is not a submission): a second submission could run the caller's op twice. The failure says `UNAVAILABLE` with an execution of `UNKNOWN`, and the
    /// caller decides. A request proved never written (the connection could not be made or handed the request back
    /// unwritten, or the node reset its stream `REFUSED_STREAM`) is sent once more on a connection of its own whatever the call is, and that sending
    /// counts toward none of the `SUBMISSIONS`, and a token the gateway refused is renewed once in a submission: a submission is sent at most three times, a keyed call at most three times `SUBMISSIONS`.
    pub async fn start(&self, call: Call) -> Result<Attachment, Failure> {
        let span = CallSpan::begin(call.op());
        let trace = span.trace();
        let started = Box::pin(self.start_following(call.traced(trace.clone()), Following::Result))
            .await
            .map(|attachment| attachment.tracing(trace));
        span.started(&started);
        started
    }

    async fn start_following(
        &self,
        call: Call,
        following: Following,
    ) -> Result<Attachment, Failure> {
        if call.names_an_empty_key() {
            return Err(Failure::interrupted(Interruption::InvalidRequest {
                detail: format!("the idempotency key of `{}` is empty", call.op()),
            }));
        }
        if call.is_keyed() {
            self.start_keyed(call, following).await
        } else {
            self.submit(call, following).await
        }
    }

    async fn submit(&self, call: Call, following: Following) -> Result<Attachment, Failure> {
        let stream = self.open(call, following).await?;
        self.joined(stream, None, following)
            .await
            .map(Joined::into_attachment)
    }

    async fn open(&self, call: Call, following: Following) -> Result<Conversation, Failure> {
        Box::pin(self.gateway.invoke(call.header(), following))
            .await
            .map_err(|failed| Failure::interrupted(failed.before_accepted()))
    }

    /// [`Client::submit`], giving up on opening the stream when `window` is over, which is before the call's
    /// header is written when the token or the connection is what is slow: nothing answers then. After the
    /// stream is open it is followed as any other.
    async fn submit_within(
        &self,
        call: Call,
        following: Following,
        window: Option<Duration>,
    ) -> Option<(Result<Attachment, Failure>, Option<Generation>)> {
        let opened = match window {
            None => self.open(call, following).await,
            Some(window) => self
                .gateway
                .time()
                .timeout(
                    waits::RESUBMISSION_WINDOW,
                    window,
                    self.open(call, following),
                )
                .await
                .ok()?,
        };
        Some(match opened {
            Ok(stream) => {
                let connection = stream.connection();
                let joined = self
                    .joined(stream, None, following)
                    .await
                    .map(Joined::into_attachment);
                (joined, connection)
            }
            Err(failure) => (Err(failure), None),
        })
    }

    /// Submits a call the node can recognise, again while it broke before acceptance and the window of
    /// resubmission is open. Every bound is measured on the monotonic clock from the first submission.
    async fn start_keyed(&self, call: Call, following: Following) -> Result<Attachment, Failure> {
        let mut may_have_been_written = false;
        Box::pin(self.submit_keyed(call, following, &mut may_have_been_written))
            .await
            .map_err(|failure| {
                if may_have_been_written {
                    failure.without_proof_of_nothing_written()
                } else {
                    failure
                }
            })
    }

    async fn submit_keyed(
        &self,
        call: Call,
        following: Following,
        may_have_been_written: &mut bool,
    ) -> Result<Attachment, Failure> {
        let time = self.gateway.time();
        let started = time.now();
        let deadline = call
            .timeout_limit()
            .and_then(|limit| started.checked_add(limit));
        let window_closes = started.checked_add(RESUBMISSION_WINDOW);
        let mut failures = 0_u32;
        let mut last_break = None;
        loop {
            let left = deadline.map(|deadline| deadline.saturating_duration_since(time.now()));
            let (next, left) = match left {
                None => (call.clone(), None),
                Some(left) => {
                    let left = whole_microseconds(left)
                        .ok_or_else(|| Failure::interrupted(Interruption::DeadlinePassed))?;
                    let tightened = match CallTimeout::try_from(left) {
                        Ok(timeout) if failures > 0 => call.clone().timeout(timeout),
                        _first_or_unrepresentable => call.clone(),
                    };
                    (tightened, Some(left))
                }
            };
            let window = (failures > 0)
                .then_some(window_closes)
                .flatten()
                .map(|closes| closes.saturating_duration_since(time.now()));
            let submitted = match left {
                None => self.submit_within(next, following, window).await,
                Some(left) => time
                    .timeout(
                        waits::CALL_DEADLINE,
                        left,
                        self.submit_within(next, following, window),
                    )
                    .await
                    .map_err(|_elapsed| Failure::interrupted(Interruption::DeadlinePassed))?,
            };
            let Some((answered, connection)) = submitted else {
                *may_have_been_written = true;
                return Err(last_break
                    .take()
                    .unwrap_or_else(|| Failure::interrupted(Interruption::DeadlinePassed)));
            };
            failures = failures.saturating_add(1);
            match answered {
                Err(failure) if failures < SUBMISSIONS && broke_before_acceptance(&failure) => {
                    *may_have_been_written |= !is_never_written_cause(&failure);
                    if !is_no_answer(&failure) {
                        self.gateway.abandon_connection(connection);
                    }
                    let wait = NonZeroU32::new(failures).map_or(Duration::ZERO, |failures| {
                        self.gateway.backoff().after(failures)
                    });
                    let resume = time.now().checked_add(wait);
                    let ends = [deadline, window_closes].into_iter().flatten().min();
                    match (resume, ends) {
                        (Some(resume), Some(ends)) if resume >= ends => {
                            time.sleep_until(waits::RESUBMISSION_BACKOFF, ends).await;
                        }
                        _within_the_bounds => {
                            time.sleep(waits::RESUBMISSION_BACKOFF, wait).await;
                        }
                    }
                    let now = time.now();
                    if deadline.is_some_and(|deadline| now >= deadline) {
                        return Err(Failure::interrupted(Interruption::DeadlinePassed));
                    }
                    if window_closes.is_some_and(|closes| now >= closes) {
                        return Err(failure);
                    }
                    last_break = Some(failure);
                }
                Err(failure) if never_written(&failure) => {
                    return Err(last_break.take().unwrap_or(failure));
                }
                answered => return answered,
            }
        }
    }

    /// Submits the call and waits for how it ends, re-attaching through whatever breaks for as long as the
    /// call's deadline leaves room.
    pub async fn call(&self, call: Call) -> Completion {
        self.call_reporting(call, |_report| {}).await
    }

    /// [`Client::call`], handing `observe` every report the call's responder makes while it is waited on.
    pub async fn call_reporting(
        &self,
        call: Call,
        observe: impl FnMut(ProgressReport),
    ) -> Completion {
        let span = CallSpan::begin(call.op());
        let trace = span.trace();
        let started = self
            .start_following(call.traced(trace.clone()), Following::Result)
            .await
            .map(|attachment| attachment.tracing(trace));
        span.started(&started);
        let completion = match started {
            Ok(Attachment::Running(handle)) => handle.result_reporting(observe).await,
            Ok(Attachment::Ended(completion)) => completion,
            Err(failure) => Completion::Failed(failure),
        };
        span.completed(&completion);
        completion
    }

    /// Submits a call of an op that dispatches to every group and waits for Ostrel to accept it, answering
    /// the handle that yields each branch as it ends. A Broadcast the node refuses before accepting it
    /// fails with the outcome it ended with.
    pub async fn start_broadcast(&self, call: Call) -> Result<BroadcastHandle, Failure> {
        let span = CallSpan::begin(call.op());
        let trace = span.trace();
        let started = self
            .start_following(call.traced(trace.clone()), Following::Branches)
            .await
            .map(|attachment| attachment.tracing(trace));
        span.started(&started);
        Self::broadcast_of(started?)
    }

    /// Joins the Broadcast another stream or another process started, as [`Client::start_broadcast`] does
    /// for one it starts: its branches as they end, with those that ended already. A Broadcast that had
    /// finished is answered how it ended, with every branch of it.
    pub async fn attach_broadcast(
        &self,
        call_id: CallId,
        timeout: Option<CallTimeout>,
    ) -> Result<BroadcastAttachment, Failure> {
        self.attach_following(call_id, None, timeout, Following::Branches)
            .await?
            .into_broadcast()
    }

    fn broadcast_of(attachment: Attachment) -> Result<BroadcastHandle, Failure> {
        match attachment {
            Attachment::Running(handle) => Ok(handle.broadcasting()),
            Attachment::Ended(Completion::Failed(failure)) => Err(failure),
            Attachment::Ended(_decided) => Err(Failure::interrupted(Interruption::Protocol(
                ProtocolViolation::CompletedBeforeAccepted,
            ))),
        }
    }

    /// Opens a streaming call and waits for Ostrel to accept it, or answers how it ended before that. A
    /// streaming call is sent once: it is never submitted again and never re-attached.
    pub(crate) async fn open_streaming(&self, call: Call) -> Result<Opened, Failure> {
        let span = CallSpan::begin(call.op());
        let header = call.traced(span.trace()).header();
        let opened = self.open_streaming_with(header).await;
        span.opened(|opened| opened.call.call_id(), &opened);
        opened.map(|opened| Opened {
            span: Some(span),
            ..opened
        })
    }

    async fn open_streaming_with(
        &self,
        header: ostrel_gateway_proto::ostrel::gateway::v1::CallHeader,
    ) -> Result<Opened, Failure> {
        let first_item = header
            .payload
            .as_ref()
            .map(|payload| u64::try_from(payload.len()).unwrap_or(u64::MAX));
        let link = self
            .gateway
            .invoke_streaming(header)
            .await
            .map_err(|failed| Failure::interrupted(failed.before_accepted()))?;
        let mut conversation = Conversation::streaming(link.frames, self.gateway.time().clone());
        match conversation.read_streaming().await {
            Ok(StreamRead::Accepted(call)) => Ok(Opened {
                gateway: Arc::clone(&self.gateway),
                conversation,
                up: link.up,
                call,
                first_item,
                span: None,
            }),
            Ok(StreamRead::Final(Completion::Failed(failure))) => Err(failure),
            Ok(StreamRead::Final(_ended)) => Err(Failure::interrupted(Interruption::Protocol(
                ProtocolViolation::CompletedBeforeAccepted,
            ))),
            Ok(StreamRead::Item(_item)) => Err(before_accepted(ServerFrameKind::Item)),
            Ok(StreamRead::Credits(_credits)) => Err(before_accepted(ServerFrameKind::Credits)),
            Err(Ended::Broken(cause)) => {
                Err(Failure::interrupted(Interruption::BeforeAccepted { cause }))
            }
            Err(Ended::Violated(violation)) => {
                Err(Failure::interrupted(Interruption::Protocol(violation)))
            }
        }
    }

    /// Submits a Broadcast and waits for it to be decided, answering the outcome of the call with every
    /// branch of it.
    pub async fn broadcast(&self, call: Call) -> Collected {
        match self.start_broadcast(call).await {
            Ok(handle) => handle.collect().await,
            Err(failure) => Collected::of_outcome(Completion::Failed(failure)),
        }
    }

    /// Attaches to a call another stream or another process started. Without a timeout the attachment asks
    /// for the call's own, which the op's policy tightens anyway.
    pub async fn attach(
        &self,
        call_id: CallId,
        timeout: Option<CallTimeout>,
    ) -> Result<Attachment, Failure> {
        self.attach_following(call_id, None, timeout, Following::Result)
            .await
            .map(Joined::into_attachment)
    }

    /// Attaches to a call that must be of `op`: a node answers a call of any other op with a refusal naming
    /// both ops, so the caller never reads another op's result as this op's.
    pub async fn attach_expecting(
        &self,
        op: &OpId,
        call_id: CallId,
        timeout: Option<CallTimeout>,
    ) -> Result<Attachment, Failure> {
        self.attach_following(call_id, Some(op), timeout, Following::Result)
            .await
            .map(Joined::into_attachment)
    }

    async fn attach_following(
        &self,
        call_id: CallId,
        expected_op: Option<&OpId>,
        timeout: Option<CallTimeout>,
        following: Following,
    ) -> Result<Joined, Failure> {
        let stream = self
            .gateway
            .attach(
                AttachHeader {
                    call_id: call_id.to_string(),
                    timeout: timeout.map(CallTimeout::into_wire),
                    trace: crate::propagation::current_trace(),
                    on_behalf_of: String::new(),
                    expected_op: expected_op.map_or_default(ToString::to_string),
                },
                following,
            )
            .await
            .map_err(|failed| Failure::interrupted(failed.on_attach()))?;
        self.joined(stream, Some(call_id), following).await
    }

    /// Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards.
    pub async fn cancel(
        &self,
        call_id: CallId,
        reason: CancelReason,
    ) -> Result<CallSnapshot, RpcFailed> {
        self.gateway
            .cancel(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
                reason: reason.as_str().to_owned(),
                on_behalf_of: String::new(),
            })
            .await
    }

    /// Asks Ostrel to stop the call that `key` names for `op`, in the scope of the identity this client acts
    /// as, and answers where it stands afterwards, which carries the call's id.
    ///
    /// `NOT_FOUND` says that no call this caller may cancel holds the key now: the key is unused, held in
    /// another scope, or held by a call this caller may not cancel, and the answer does not say which. It is
    /// not a statement about whether a call ever existed or has ended. A node that does not serve a cancel by
    /// key answers `UNIMPLEMENTED`, and the call id from `Accepted` is what to cancel by instead.
    pub async fn cancel_by_key(
        &self,
        op: OpId,
        key: String,
        reason: CancelReason,
    ) -> Result<CallSnapshot, RpcFailed> {
        self.gateway
            .cancel(CancelRequest {
                selector: Some(cancel_request::Selector::Key(KeySelector {
                    op: op.to_string(),
                    idempotency_key: key,
                })),
                reason: reason.as_str().to_owned(),
                on_behalf_of: String::new(),
            })
            .await
    }

    /// Where the call stands, without waiting on it.
    pub async fn call_status(
        &self,
        call_id: CallId,
        read: StatusRead,
    ) -> Result<CallSnapshot, RpcFailed> {
        self.gateway
            .call_status(GetCallRequest {
                call_id: call_id.to_string(),
                include_result: read.wants_result(),
                on_behalf_of: String::new(),
            })
            .await
    }

    /// Reads the first frame of a stream that was to join a call: the accepted call, or how the call had
    /// already ended. `joining` is the call an attachment named, which the gateway must answer about: a node
    /// answers an attachment to a finished call with no `Accepted`, only the branches it owes a caller that
    /// follows them and the `Final` frame.
    async fn joined(
        &self,
        mut stream: Conversation,
        joining: Option<CallId>,
        following: Following,
    ) -> Result<Joined, Failure> {
        match stream.read().await {
            Ok(Read::Accepted(accepted))
                if joining.is_some_and(|named| named != accepted.call_id()) =>
            {
                Err(Failure::interrupted(Interruption::Protocol(
                    ProtocolViolation::AttachedAnotherCall {
                        call_id: accepted.call_id().to_string(),
                    },
                )))
            }
            Ok(Read::Accepted(accepted)) => Ok(Joined::Running(CallHandle::accepted(
                Arc::clone(&self.gateway),
                accepted,
                stream,
            ))),
            Ok(Read::Completed(Completion::Failed(failure))) => Ok(finished(
                Completion::Failed(failure),
                Vec::new(),
                Vec::new(),
            )),
            Ok(Read::Completed(completion)) if joining.is_some() => {
                Ok(finished(completion, Vec::new(), Vec::new()))
            }
            Ok(Read::Decided(completion, listed)) if joining.is_some() => {
                Ok(finished(completion, Vec::new(), listed))
            }
            Ok(Read::Completed(_) | Read::Decided(..)) => Err(Failure::interrupted(
                Interruption::Protocol(ProtocolViolation::CompletedBeforeAccepted),
            )),
            Ok(Read::Branch(first))
                if joining.is_some() && matches!(following, Following::Branches) =>
            {
                Self::finished_after(stream, first).await
            }
            Ok(Read::Branch(_branch)) => Err(before_accepted(ServerFrameKind::Branch)),
            Ok(Read::Progress(_report)) => Err(before_accepted(ServerFrameKind::Progress)),
            Err(Ended::Broken(cause)) => {
                Err(Failure::interrupted(Interruption::BeforeAccepted { cause }))
            }
            Err(Ended::Violated(violation)) => {
                Err(Failure::interrupted(Interruption::Protocol(violation)))
            }
        }
    }

    /// Reads the rest of the stream of a finished Broadcast that began with a branch: the other branches it
    /// owes, then the `Final` frame.
    async fn finished_after(
        mut stream: Conversation,
        first: BranchFrame,
    ) -> Result<Joined, Failure> {
        let mut received = vec![first];
        loop {
            match stream.read().await {
                Ok(Read::Branch(branch)) => {
                    if received.iter().any(|seen| seen.group == branch.group) {
                        return Err(Failure::interrupted(Interruption::Protocol(
                            ProtocolViolation::BranchRepeated {
                                group: branch.group,
                            },
                        )));
                    }
                    received.push(branch);
                }
                Ok(Read::Completed(outcome)) => {
                    return Ok(finished(outcome, received, Vec::new()));
                }
                Ok(Read::Decided(outcome, listed)) => {
                    return Ok(finished(outcome, received, listed));
                }
                Ok(Read::Accepted(_call)) => {
                    return Err(Failure::interrupted(Interruption::Protocol(
                        ProtocolViolation::AcceptedAfterBranch,
                    )));
                }
                Ok(Read::Progress(_report)) => {
                    return Err(before_accepted(ServerFrameKind::Progress));
                }
                Err(Ended::Broken(cause)) => {
                    return Err(Failure::interrupted(Interruption::BeforeAccepted { cause }));
                }
                Err(Ended::Violated(violation)) => {
                    return Err(Failure::interrupted(Interruption::Protocol(violation)));
                }
            }
        }
    }
}

fn finished(outcome: Completion, received: Vec<BranchFrame>, listed: Vec<BranchFrame>) -> Joined {
    Joined::Finished {
        outcome,
        received,
        listed,
    }
}

fn before_accepted(frame: ServerFrameKind) -> Failure {
    Failure::interrupted(Interruption::Protocol(ProtocolViolation::BeforeAccepted {
        frame,
    }))
}

/// Whether a failure says the submission never reached a node, because the sdk had no token to write it with.
/// For a resubmission that says nothing of the call: an earlier submission may have been admitted, and its break
/// is what the caller is told.
fn never_written(failure: &Failure) -> bool {
    matches!(
        failure.interruption(),
        Some(Interruption::Unauthenticated { .. })
    )
}

/// Whether a failure says the node may have admitted the call without telling the caller, in a way another
/// submission may not meet again: a stream that closed or moved, or an rpc a later try may pass.
fn broke_before_acceptance(failure: &Failure) -> bool {
    match failure.interruption() {
        Some(Interruption::BeforeAccepted { cause }) => match cause {
            StreamBroken::Closed
            | StreamBroken::Moved { .. }
            | StreamBroken::NoNodeAnswered
            | StreamBroken::NeverWritten { .. } => true,
            // The silence that ends a stream outlasts the window of resubmission, so a resubmission would
            // always be written past it.
            StreamBroken::Silent { .. } => false,
            StreamBroken::Rpc { code, .. } => *code == RpcCode::Unavailable,
        },
        _other => false,
    }
}

/// Whether the failure says no sending of the submission reached a node.
fn is_never_written_cause(failure: &Failure) -> bool {
    matches!(
        failure.interruption(),
        Some(Interruption::BeforeAccepted {
            cause: StreamBroken::NeverWritten { .. }
        })
    )
}

/// Whether the failure is that no node answered within the attempt bound, which gave its connection up already.
fn is_no_answer(failure: &Failure) -> bool {
    matches!(
        failure.interruption(),
        Some(Interruption::BeforeAccepted {
            cause: StreamBroken::NoNodeAnswered
        })
    )
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Client")
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod client_test;
