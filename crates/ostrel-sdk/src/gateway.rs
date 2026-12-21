//! The gateway listener a client reaches, and the rules every rpc on it follows.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_core::Stream;
use ostrel_gateway_proto::ostrel::gateway::v1::InvokeClientFrame;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachHeader, CallHeader, CallStatus, CancelRequest, GetCallRequest, SessionClientFrame,
    SessionServerFrame,
};
use tokio::sync::mpsc::{Sender, UnboundedSender};
use tonic::{Code, Status};

use crate::rpc_code::RpcCode;

use crate::backoff::ReconnectBackoff;
use crate::bounds::Bounds;
use crate::channel::{Generation, Probe};
use crate::conversation::{Conversation, ServerFrames};
use crate::outcome::{Interruption, ProtocolViolation, StreamBroken};
use crate::resubmission::proves_never_written;
use crate::snapshot::CallSnapshot;
use crate::time::{Time, Wait, waits};
use crate::token::{AccessToken, ClientTokens, TokenError};

/// Reads the current time; `SystemTime::now` in production.
pub(crate) type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// One rpc on the gateway, as the call lifecycle asks for it.
pub(crate) type Rpc<Request, Answer> = Arc<
    dyn Fn(Request, AccessToken) -> Pin<Box<dyn Future<Output = Result<Answer, Status>> + Send>>
        + Send
        + Sync,
>;

/// An rpc that opens a call's stream, which names what the handle that reads the stream can follow.
pub(crate) type Opening<Request> = Arc<
    dyn Fn(
            Request,
            AccessToken,
            Following,
        ) -> Pin<Box<dyn Future<Output = Result<Conversation, Status>> + Send>>
        + Send
        + Sync,
>;

/// An rpc that opens a call's stream, which also says which connection the request is written on.
pub(crate) type Invoking = Arc<
    dyn Fn(
            CallHeader,
            AccessToken,
            Following,
            Link,
        ) -> Pin<Box<dyn Future<Output = Result<Conversation, Status>> + Send>>
        + Send
        + Sync,
>;

/// An rpc that opens the `Invoke` stream of a streaming call: the frames the server writes, and where the
/// caller writes its own after the header.
pub(crate) type Streaming = Rpc<CallHeader, StreamLink>;

/// The open `Invoke` stream of a streaming call.
pub(crate) struct StreamLink {
    pub(crate) frames: ServerFrames,
    pub(crate) up: UnboundedSender<InvokeClientFrame>,
}

/// Which connection an `Invoke` is written on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Link {
    /// The connection every rpc of the client shares.
    Shared,
    /// A connection made for this request alone, so that it is not the one that refused an earlier one.
    Fresh,
}

/// What the handle that reads a call's stream can follow, which is what the rpc that opened the stream lists
/// in its capabilities: a node sends a Broadcast's branch frames only to a stream that can read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Following {
    /// The call's progress and its one result.
    Result,
    /// The call's progress, each branch of a Broadcast as it ends, and its decision.
    Branches,
}

/// What a caller does on one gateway listener. The runtime binds each to the Gateway service of its
/// connection; a test answers them directly.
#[derive(Clone)]
pub(crate) struct GatewayRpcs {
    pub(crate) invoke: Invoking,
    pub(crate) stream: Streaming,
    pub(crate) attach: Opening<AttachHeader>,
    pub(crate) cancel: Rpc<CancelRequest, CallStatus>,
    pub(crate) call_status: Rpc<GetCallRequest, CallStatus>,
    pub(crate) session: Rpc<SessionClientFrame, SessionStream>,
    /// Gives the connection every rpc shares up: the rpcs that start after it use a new one.
    pub(crate) abandon: Arc<dyn Fn(Option<Generation>) + Send + Sync>,
}

/// The server frames of a responder's `Session`.
pub(crate) type SessionFrames =
    Pin<Box<dyn Stream<Item = Result<SessionServerFrame, Status>> + Send>>;

/// One open `Session`: the frames a responder writes, and the frames the node answers with.
pub(crate) struct SessionStream {
    pub(crate) outgoing: Sender<SessionClientFrame>,
    pub(crate) incoming: SessionFrames,
}

impl SessionStream {
    pub(crate) fn new(outgoing: Sender<SessionClientFrame>, incoming: SessionFrames) -> Self {
        Self { outgoing, incoming }
    }
}

/// Why an rpc on the gateway answered no result.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RpcFailed {
    #[error("the gateway answered {code:?}: {message}")]
    Refused { code: RpcCode, message: String },
    /// A node accepted the connection and answered nothing within the bound of an attempt, which gave the
    /// connection up. Never a status a node wrote, whatever its words.
    #[error("no node answered within the bound of an attempt")]
    NoNodeAnswered,
    /// An `Invoke` no sending of which reached a node: every one was proven never written.
    #[error("no sending of the request reached a node: {message}")]
    Unwritten { message: String },
    #[error("the caller has no access token: {0}")]
    NoToken(TokenError),
    #[error("the gateway broke the call protocol: {0}")]
    Violated(ProtocolViolation),
}

impl RpcFailed {
    /// What the sdk stood in for Ostrel with when the rpc that was to accept a call failed. The execution
    /// stays unknown for every refusal: a node that refused the rpc may still have admitted the call.
    pub(crate) fn before_accepted(self) -> Interruption {
        match self {
            Self::NoToken(cause) => Interruption::Unauthenticated { cause },
            Self::Refused { code, message } => Interruption::BeforeAccepted {
                cause: StreamBroken::Rpc { code, message },
            },
            Self::NoNodeAnswered => Interruption::BeforeAccepted {
                cause: StreamBroken::NoNodeAnswered,
            },
            Self::Unwritten { message } => Interruption::BeforeAccepted {
                cause: StreamBroken::NeverWritten { message },
            },
            Self::Violated(violation) => Interruption::Protocol(violation),
        }
    }
}

impl RpcFailed {
    /// What the sdk stood in for Ostrel with when the rpc that was to attach to a call Ostrel accepted failed.
    /// A caller with no token to write it with knows nothing of whether the call ran.
    pub(crate) fn on_attach(self) -> Interruption {
        match self {
            Self::NoToken(cause) => Interruption::AttachUnauthenticated { cause },
            other @ (Self::Refused { .. }
            | Self::NoNodeAnswered
            | Self::Unwritten { .. }
            | Self::Violated(_)) => other.before_accepted(),
        }
    }
}

/// One gateway listener as a client speaks to it: its rpcs, the client's access tokens, the waits between a
/// call's streams and the clock every deadline is measured against.
pub(crate) struct Gateway {
    rpcs: GatewayRpcs,
    tokens: ClientTokens,
    backoff: ReconnectBackoff,
    time: Time,
    bounds: Bounds,
    /// Guards the one renewal of a token the gateway refused, so two racing rpcs renew once.
    renewing: Mutex<()>,
}

impl Gateway {
    pub(crate) fn new(
        rpcs: GatewayRpcs,
        tokens: ClientTokens,
        backoff: ReconnectBackoff,
        time: Time,
    ) -> Self {
        Self {
            rpcs,
            tokens,
            backoff,
            time,
            bounds: Bounds::default(),
            renewing: Mutex::new(()),
        }
    }

    /// The same gateway waiting as `bounds` say.
    #[must_use]
    pub(crate) fn with_bounds(self, bounds: Bounds) -> Self {
        Self { bounds, ..self }
    }

    pub(crate) fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    pub(crate) fn time(&self) -> &Time {
        &self.time
    }

    pub(crate) fn now(&self) -> SystemTime {
        self.time.wall()
    }

    pub(crate) fn backoff(&self) -> &ReconnectBackoff {
        &self.backoff
    }

    /// Fetches the client's first access token, so a caller learns of a credential the token endpoint
    /// refuses before its first call rather than during it.
    pub(crate) async fn authenticate(&self) -> Result<(), TokenError> {
        self.tokens.token().await.map(|_first| ())
    }

    /// Opens the call's `Invoke` stream. A request proved never written is submitted once more on a connection
    /// of its own, while the call's own deadline leaves room, with the header it had less the time already
    /// spent; any other failure ends the rpc as it is.
    pub(crate) async fn invoke(
        &self,
        header: CallHeader,
        following: Following,
    ) -> Result<Conversation, RpcFailed> {
        let started = self.time.now();
        let mut renewed = false;
        let first = self
            .invoke_bounded(header.clone(), following, Link::Shared, &mut renewed)
            .await;
        let last = match first {
            Err(Attempt::Refused(status)) if proves_never_written(&status) => {
                match Self::with_time_left(
                    header,
                    self.time.now().saturating_duration_since(started),
                ) {
                    Some(header) => {
                        self.invoke_bounded(header, following, Link::Fresh, &mut renewed)
                            .await
                    }
                    None => Err(Attempt::Refused(status)),
                }
            }
            other => other,
        };
        // A sending the node, or a proxy in front of it, answered `UNAUTHENTICATED` was read by something, so
        // no later never-written sending makes the call one no node can have run.
        last.map_err(|attempt| {
            if renewed {
                attempt.failed()
            } else {
                attempt.failed_sending()
            }
        })
    }

    /// [`Gateway::invoke_on`], given up when a node that accepted the connection has not answered within the
    /// attempt bound, or the call's own timeout if that is shorter: the connection is given up with it, so that
    /// the next rpc is not written on a connection nobody answers, and the failure says no node answered.
    async fn invoke_bounded(
        &self,
        header: CallHeader,
        following: Following,
        link: Link,
        renewed: &mut bool,
    ) -> Result<Conversation, Attempt> {
        self.token().await.map_err(Attempt::NoToken)?;
        let bound = self.bound_by(header.timeout);
        let mut connection = None;
        self.asked_within(
            bound,
            &|token| (self.rpcs.invoke)(header.clone(), token, following, link),
            renewed,
            &mut connection,
        )
        .await
        .map(|conversation| {
            let named = conversation.connection();
            conversation.on(connection.or(named))
        })
    }

    /// One asking of an rpc, given up when no node answers it within `bound`, counted from the moment the rpc has
    /// a connection to be sent on: a node that does not accept the connection is the connection attempt's to
    /// bound, which proves the request was never written, and a request that waits behind another's dial waits
    /// for it. A token the gateway refused is renewed before the asking is made again, and the renewal is the
    /// token endpoint's to bound, not this bound's.
    async fn asked_within<Answer, Start, Running>(
        &self,
        bound: Duration,
        start: &Start,
        renewed: &mut bool,
        connection: &mut Option<Generation>,
    ) -> Result<Answer, Attempt>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        loop {
            let token = self.token().await.map_err(Attempt::NoToken)?;
            let probe = Probe::new();
            let asked = Box::pin(self.timed_by(waits::RPC_ATTEMPT, bound, &probe, async {
                start(token).await
            }))
            .await;
            *connection = probe.connection();
            match asked {
                Ok(Err(status)) if status.code() == Code::Unauthenticated && !*renewed => {
                    *renewed = true;
                    self.renew_token();
                    self.token().await.map_err(Attempt::NoToken)?;
                }
                Ok(answered) => return answered.map_err(Attempt::Refused),
                Err(_elapsed) => return Err(Attempt::Silent),
            }
        }
    }

    /// `asking`, given up with the connection it was sent on when `bound` has passed since it waited for no
    /// connection.
    pub(crate) async fn timed<Answer>(
        &self,
        wait: Wait,
        bound: Duration,
        asking: impl Future<Output = Answer>,
    ) -> Result<Answer, crate::time::Elapsed> {
        Box::pin(self.timed_by(wait, bound, &Probe::new(), asking)).await
    }

    /// [`Gateway::timed`], reading from `probe` the connection the asking was sent on.
    async fn timed_by<Answer>(
        &self,
        wait: Wait,
        bound: Duration,
        probe: &Arc<Probe>,
        asking: impl Future<Output = Answer>,
    ) -> Result<Answer, crate::time::Elapsed> {
        let mut watched = Box::pin(probe.watching(asking));
        let elapsed = async {
            probe.until_connected().await;
            self.time.sleep(wait, bound).await;
        };
        tokio::select! {
            biased;
            answered = &mut watched => Ok(answered),
            () = elapsed => {
                (self.rpcs.abandon)(probe.connection());
                Err(crate::time::Elapsed)
            }
        }
    }

    /// The attempt bound, or what `timeout` is if that is shorter.
    fn bound_by(&self, timeout: Option<prost_types::Duration>) -> Duration {
        timeout
            .and_then(|timeout| Duration::try_from(timeout).ok())
            .map_or(self.bounds.attempt, |timeout| {
                timeout.min(self.bounds.attempt)
            })
    }

    /// `header` with its timeout cut to what is left of it after `spent`, or nothing once none is left. The
    /// time is counted on the monotonic clock, so no step of the wall clock lengthens it, and what is left is
    /// never above the timeout the caller gave.
    fn with_time_left(mut header: CallHeader, spent: Duration) -> Option<CallHeader> {
        if let Some(timeout) = header
            .timeout
            .and_then(|timeout| Duration::try_from(timeout).ok())
        {
            let left = timeout.checked_sub(spent).filter(|left| !left.is_zero())?;
            header.timeout = Some(prost_types::Duration::try_from(left).ok()?);
        }
        Some(header)
    }

    /// Opens the `Invoke` stream of a streaming call. It is sent once: a streaming call is never submitted
    /// again, and the token is renewed once if the gateway refuses it.
    pub(crate) async fn invoke_streaming(
        &self,
        header: CallHeader,
    ) -> Result<StreamLink, RpcFailed> {
        self.authenticated(|token| (self.rpcs.stream)(header.clone(), token))
            .await
    }

    /// Fetches the token if the client holds none that is current. An rpc whose opening is bounded takes it first,
    /// so its bound is what the connection and the node take, and a slow token endpoint, which has its own bound,
    /// is not mistaken for an unanswered node.
    pub(crate) async fn hold_token(&self) -> Result<(), RpcFailed> {
        self.token()
            .await
            .map(|_held| ())
            .map_err(RpcFailed::NoToken)
    }

    /// Gives up the connection the rpcs share if it is `connection`, which the rpc that failed was sent on; a
    /// failure that cannot name its connection (it was refused before any was held) gives up the one that is held.
    pub(crate) fn abandon_connection(&self, connection: Option<Generation>) {
        (self.rpcs.abandon)(connection);
    }

    /// Opens an `Attach` stream on the call the header names.
    pub(crate) async fn attach(
        &self,
        header: AttachHeader,
        following: Following,
    ) -> Result<Conversation, RpcFailed> {
        self.authenticated(|token| (self.rpcs.attach)(header.clone(), token, following))
            .await
    }

    /// Opens the `Session` of a responder with its `Hello`, which a node reads before it answers the rpc.
    pub(crate) async fn session(
        &self,
        hello: SessionClientFrame,
    ) -> Result<SessionStream, RpcFailed> {
        self.authenticated(|token| (self.rpcs.session)(hello.clone(), token))
            .await
    }

    /// The access token the client holds now, fetched when the held one is past its renewal point.
    pub(crate) async fn current_token(&self) -> Result<AccessToken, TokenError> {
        self.tokens.token().await
    }

    /// Asks that the call the request selects stop, and answers where it stands afterwards.
    pub(crate) async fn cancel(&self, request: CancelRequest) -> Result<CallSnapshot, RpcFailed> {
        let status = self
            .read_bounded(|token| (self.rpcs.cancel)(request.clone(), token))
            .await?;
        CallSnapshot::of(status).map_err(RpcFailed::Violated)
    }

    /// Where the call the request names stands.
    pub(crate) async fn call_status(
        &self,
        request: GetCallRequest,
    ) -> Result<CallSnapshot, RpcFailed> {
        let status = self
            .read_bounded(|token| (self.rpcs.call_status)(request.clone(), token))
            .await?;
        CallSnapshot::of(status).map_err(RpcFailed::Violated)
    }

    /// [`Gateway::authenticated`] for an rpc that is safe to ask again (a read, and a cancel, which is idempotent):
    /// each asking is given up when a node that accepted the connection has not answered within the attempt bound,
    /// and the next is made on a connection of its own, [`READ_ASKINGS`] in all, after which no node answered.
    async fn read_bounded<Answer, Start, Running>(&self, start: Start) -> Result<Answer, RpcFailed>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        self.token().await.map_err(RpcFailed::NoToken)?;
        let mut renewed = false;
        for _asking in 0..READ_ASKINGS {
            match self
                .asked_within(self.bounds.attempt, &start, &mut renewed, &mut None)
                .await
            {
                Err(Attempt::Silent) => {}
                answered => return answered.map_err(Attempt::failed),
            }
        }
        Err(Attempt::Silent.failed())
    }

    /// Runs one rpc with the client's token, and once more with a renewed token when the gateway answered
    /// `UNAUTHENTICATED`. A second `UNAUTHENTICATED` reaches the caller, so no token the gateway keeps
    /// refusing can make the sdk loop.
    async fn authenticated<Answer, Start, Running>(&self, start: Start) -> Result<Answer, RpcFailed>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        self.attempt(start, &mut false)
            .await
            .map_err(Attempt::failed)
    }

    /// One sending of an rpc. `renewed` tells whether the token was already renewed in the submission this
    /// sending belongs to, and is set when this one renews it: a submission renews its token once, whatever
    /// the number of its sendings.
    async fn attempt<Answer, Start, Running>(
        &self,
        start: Start,
        renewed: &mut bool,
    ) -> Result<Answer, Attempt>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        let token = self.token().await.map_err(Attempt::NoToken)?;
        match start(token).await {
            Ok(answer) => Ok(answer),
            Err(status) if status.code() == Code::Unauthenticated && !*renewed => {
                *renewed = true;
                self.renew_token();
                let token = self.token().await.map_err(Attempt::NoToken)?;
                start(token).await.map_err(Attempt::Refused)
            }
            Err(status) => Err(Attempt::Refused(status)),
        }
    }

    async fn token(&self) -> Result<AccessToken, TokenError> {
        self.tokens.token().await
    }

    /// Drops the held token. The lock keeps two rpcs that were refused together from each dropping the
    /// other's renewal, and is never held across an await.
    pub(crate) fn renew_token(&self) {
        let _renewing = self.renewing.lock();
        self.tokens.renew();
    }
}

/// How one attempt at an rpc failed, with the status the channel returned kept whole so that what it proves can
/// be read from it.
enum Attempt {
    NoToken(TokenError),
    Refused(Status),
    /// A node accepted the connection and answered nothing within the bound.
    Silent,
}

/// How many times a `Cancel` or a `GetCall` is asked of nodes that do not answer.
const READ_ASKINGS: u32 = 3;

impl Attempt {
    /// [`Attempt::failed`] for the last sending of an `Invoke`, every earlier one of which was proven never
    /// written: when this one was too, no node can have run the call.
    fn failed_sending(self) -> RpcFailed {
        match self {
            Self::Refused(status) if proves_never_written(&status) => RpcFailed::Unwritten {
                message: status.message().to_owned(),
            },
            other @ (Self::NoToken(_) | Self::Refused(_) | Self::Silent) => other.failed(),
        }
    }

    fn failed(self) -> RpcFailed {
        match self {
            Self::NoToken(cause) => RpcFailed::NoToken(cause),
            Self::Refused(status) => refused(&status),
            Self::Silent => RpcFailed::NoNodeAnswered,
        }
    }
}

/// Whether `status` carries the error of the connection under the rpc, which a transport reports as `UNKNOWN` or
/// `CANCELLED` whatever broke: the gateway answered nothing. Only a status the gateway wrote is its answer.
pub(crate) fn carries_transport_error(status: &Status) -> bool {
    std::error::Error::source(status).is_some()
}

/// What an rpc that ended with `status` says: the status the gateway answered, or, for a connection that broke
/// under it, that no node answered, `UNAVAILABLE`, which a call that may have been admitted is resubmitted after.
fn refused(status: &Status) -> RpcFailed {
    RpcFailed::Refused {
        code: if carries_transport_error(status) {
            RpcCode::Unavailable
        } else {
            RpcCode::of(status.code())
        },
        message: status.message().to_owned(),
    }
}

/// How long is left of a deadline, or nothing once it has passed.
pub(crate) fn remaining(deadline: SystemTime, now: &SystemTime) -> Option<Duration> {
    deadline
        .duration_since(*now)
        .ok()
        .filter(|left| !left.is_zero())
}

#[cfg(test)]
#[path = "gateway_test.rs"]
mod gateway_test;
