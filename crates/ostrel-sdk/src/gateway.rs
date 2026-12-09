//! The gateway listener a client reaches, and the rules every rpc on it follows.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use futures_core::Stream;
use ostrel_proto::ostrel::gateway::v1::{
    AttachHeader, CallHeader, CallStatus, CancelRequest, GetCallRequest, SessionClientFrame,
    SessionServerFrame,
};
use tokio::sync::mpsc::Sender;
use tokio::time::Duration;
use tonic::{Code, Status};

use crate::backoff::ReconnectBackoff;
use crate::conversation::Conversation;
use crate::outcome::{Interruption, ProtocolViolation, StreamBroken};
use crate::resubmission::proves_never_written;
use crate::snapshot::CallSnapshot;
use crate::token::{AccessToken, ClientTokens, TokenError};

/// Reads the current time; `SystemTime::now` in production.
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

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
    pub(crate) attach: Opening<AttachHeader>,
    pub(crate) cancel: Rpc<CancelRequest, CallStatus>,
    pub(crate) call_status: Rpc<GetCallRequest, CallStatus>,
    pub(crate) session: Rpc<SessionClientFrame, SessionStream>,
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
pub enum RpcFailed {
    #[error("the gateway answered {code:?}: {message}")]
    Refused { code: Code, message: String },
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
            other @ (Self::Refused { .. } | Self::Violated(_)) => other.before_accepted(),
        }
    }
}

/// Whether an rpc the gateway refused with `code` is worth another attempt, which decides whether a
/// re-attach waits and tries again or reports the refusal to the caller.
///
/// A node never writes `CANCELLED` itself: a transport reports it for a connection that was dropped under an
/// rpc, as a node that restarts does, and `refused` reads that as `UNAVAILABLE`. One that arrives without a
/// transport error was written by something between the caller and the node, and is as worth another attempt
/// as `UNAVAILABLE`.
pub(crate) fn is_transient(code: Code) -> bool {
    match code {
        Code::Cancelled
        | Code::Unknown
        | Code::DeadlineExceeded
        | Code::ResourceExhausted
        | Code::Aborted
        | Code::Internal
        | Code::Unavailable => true,
        Code::Ok
        | Code::InvalidArgument
        | Code::NotFound
        | Code::AlreadyExists
        | Code::PermissionDenied
        | Code::FailedPrecondition
        | Code::OutOfRange
        | Code::Unimplemented
        | Code::DataLoss
        | Code::Unauthenticated => false,
    }
}

/// One gateway listener as a client speaks to it: its rpcs, the client's access tokens, the waits between a
/// call's streams and the clock every deadline is measured against.
pub(crate) struct Gateway {
    rpcs: GatewayRpcs,
    tokens: ClientTokens,
    backoff: ReconnectBackoff,
    now: WallClock,
    /// Guards the one renewal of a token the gateway refused, so two racing rpcs renew once.
    renewing: Mutex<()>,
}

impl Gateway {
    pub(crate) fn new(
        rpcs: GatewayRpcs,
        tokens: ClientTokens,
        backoff: ReconnectBackoff,
        now: WallClock,
    ) -> Self {
        Self {
            rpcs,
            tokens,
            backoff,
            now,
            renewing: Mutex::new(()),
        }
    }

    pub(crate) fn now(&self) -> SystemTime {
        (self.now)()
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
        let deadline = self.deadline_of(&header);
        let first = self
            .invoke_on(header.clone(), following, Link::Shared)
            .await;
        match first {
            Err(Attempt::Refused(status)) if proves_never_written(&status) => {
                match self.with_time_left(header, deadline) {
                    Some(header) => self
                        .invoke_on(header, following, Link::Fresh)
                        .await
                        .map_err(Attempt::failed),
                    None => Err(refused(&status)),
                }
            }
            other => other.map_err(Attempt::failed),
        }
    }

    async fn invoke_on(
        &self,
        header: CallHeader,
        following: Following,
        link: Link,
    ) -> Result<Conversation, Attempt> {
        self.attempt(|token| (self.rpcs.invoke)(header.clone(), token, following, link))
            .await
    }

    /// When the call's own timeout runs out, if it has one.
    fn deadline_of(&self, header: &CallHeader) -> Option<SystemTime> {
        let timeout = header
            .timeout
            .and_then(|timeout| Duration::try_from(timeout).ok())?;
        self.now().checked_add(timeout)
    }

    /// `header` with its timeout cut to what is left before `deadline`, or nothing once none is left.
    fn with_time_left(
        &self,
        mut header: CallHeader,
        deadline: Option<SystemTime>,
    ) -> Option<CallHeader> {
        if let Some(deadline) = deadline {
            let left = remaining(deadline, &self.now())?;
            header.timeout = Some(prost_types::Duration::try_from(left).ok()?);
        }
        Some(header)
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
            .authenticated(|token| (self.rpcs.cancel)(request.clone(), token))
            .await?;
        CallSnapshot::of(status).map_err(RpcFailed::Violated)
    }

    /// Where the call the request names stands.
    pub(crate) async fn call_status(
        &self,
        request: GetCallRequest,
    ) -> Result<CallSnapshot, RpcFailed> {
        let status = self
            .authenticated(|token| (self.rpcs.call_status)(request.clone(), token))
            .await?;
        CallSnapshot::of(status).map_err(RpcFailed::Violated)
    }

    /// Runs one rpc with the client's token, and once more with a renewed token when the gateway answered
    /// `UNAUTHENTICATED`. A second `UNAUTHENTICATED` reaches the caller, so no token the gateway keeps
    /// refusing can make the sdk loop.
    async fn authenticated<Answer, Start, Running>(&self, start: Start) -> Result<Answer, RpcFailed>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        self.attempt(start).await.map_err(Attempt::failed)
    }

    async fn attempt<Answer, Start, Running>(&self, start: Start) -> Result<Answer, Attempt>
    where
        Start: Fn(AccessToken) -> Running,
        Running: Future<Output = Result<Answer, Status>>,
    {
        let token = self.token().await.map_err(Attempt::NoToken)?;
        match start(token).await {
            Ok(answer) => Ok(answer),
            Err(status) if status.code() == Code::Unauthenticated => {
                self.renew_token();
                let renewed = self.token().await.map_err(Attempt::NoToken)?;
                start(renewed).await.map_err(Attempt::Refused)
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
}

impl Attempt {
    fn failed(self) -> RpcFailed {
        match self {
            Self::NoToken(cause) => RpcFailed::NoToken(cause),
            Self::Refused(status) => refused(&status),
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
            Code::Unavailable
        } else {
            status.code()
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
