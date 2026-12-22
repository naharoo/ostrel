//! The frames of a responder's Session: the ones this runtime writes, and the ones it reads and what each
//! says.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::{Duration, SystemTime};

use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::session_client_frame as client;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame::Frame;

use crate::client::{RESPONDER_CAPABILITIES, SDK_NAME, SDK_VERSION};
use crate::codes::{OutcomeCode, RejectReason};
use crate::responder::credits::CreditsError;
use crate::responder::ctx::{CallDetails, ForwardedToken, Identity, Progress};
use crate::responder::reported::Reported;
use crate::responder::stream::{StreamKind, StreamStart};
use crate::token::AccessToken;

/// The protocol a responder speaks, which the path of the rpc names too.
const PROTOCOL: &str = "ostrel.gateway.v1";

fn frame(frame: client::Frame) -> wire::SessionClientFrame {
    wire::SessionClientFrame { frame: Some(frame) }
}

pub(crate) fn hello(resume: Option<wire::Resume>) -> wire::SessionClientFrame {
    frame(client::Frame::Hello(wire::Hello {
        sdk: SDK_NAME.to_owned(),
        sdk_version: SDK_VERSION.to_owned(),
        protocol: PROTOCOL.to_owned(),
        capabilities: RESPONDER_CAPABILITIES
            .iter()
            .map(|capability| (*capability).to_owned())
            .collect(),
        resume,
    }))
}

pub(crate) fn register(register: wire::Register) -> wire::SessionClientFrame {
    frame(client::Frame::Register(register))
}

pub(crate) fn grant(reg_id: RegId, credits: NonZeroU32) -> wire::SessionClientFrame {
    frame(client::Frame::Grant(wire::GrantInvocations {
        reg_id: reg_id.to_string(),
        n: credits.get(),
    }))
}

pub(crate) fn heartbeat(in_flight: &[AttemptRef]) -> wire::SessionClientFrame {
    frame(client::Frame::Heartbeat(wire::Heartbeat {
        in_flight: in_flight
            .iter()
            .map(|attempt| wire::AttemptHeartbeat {
                r#ref: Some(wire_attempt(attempt)),
                progress: None,
            })
            .collect(),
    }))
}

/// The heartbeat that carries what one attempt reported, and no other attempt.
pub(crate) fn progress_heartbeat(
    attempt: &AttemptRef,
    progress: &Progress,
) -> wire::SessionClientFrame {
    frame(client::Frame::Heartbeat(wire::Heartbeat {
        in_flight: vec![wire::AttemptHeartbeat {
            r#ref: Some(wire_attempt(attempt)),
            progress: Some(wire::Progress {
                percent: progress.percent.map(u32::from),
                message: progress.message.clone(),
                at: None,
            }),
        }],
    }))
}

pub(crate) fn result(attempt: &AttemptRef, reported: &Reported) -> wire::SessionClientFrame {
    frame(client::Frame::Result(reported.to_wire(attempt)))
}

/// One item of a stream, which the responder writes to the channel `down`.
pub(crate) fn stream_item(
    attempt: &AttemptRef,
    seq: u64,
    payload: Vec<u8>,
) -> wire::SessionClientFrame {
    frame(client::Frame::Item(wire::SessionItem {
        r#ref: Some(wire_attempt(attempt)),
        seq,
        payload,
    }))
}

/// What the responder grants its caller to send on the channel `up`, added to what it granted before.
pub(crate) fn stream_credits(
    attempt: &AttemptRef,
    items: u32,
    bytes: u64,
) -> wire::SessionClientFrame {
    frame(client::Frame::StreamCredits(wire::SessionCredits {
        r#ref: Some(wire_attempt(attempt)),
        items,
        bytes,
    }))
}

pub(crate) fn drain() -> wire::SessionClientFrame {
    frame(client::Frame::Drain(wire::Drain {}))
}

pub(crate) fn deregister(reg_id: RegId) -> wire::SessionClientFrame {
    frame(client::Frame::Deregister(wire::Deregister {
        reg_id: reg_id.to_string(),
    }))
}

pub(crate) fn reauth(token: &AccessToken) -> wire::SessionClientFrame {
    frame(client::Frame::Reauth(wire::ReAuth {
        access_token: token.expose().to_owned(),
    }))
}

pub(crate) fn wire_attempt(attempt: &AttemptRef) -> wire::AttemptRef {
    wire::AttemptRef {
        call_id: attempt.call_id.to_string(),
        branch: attempt.branch.to_string(),
        attempt: attempt.attempt.get(),
    }
}

/// What a frame of the node's says, once it is read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Served {
    Welcome(Welcomed),
    Registered {
        reg_ref: String,
        reg_id: RegId,
    },
    RegisterFailed {
        reg_ref: String,
        reason: RejectReason,
        violations: Vec<String>,
    },
    Invocation(Box<Invoked>),
    UnreadableInvocation(UnreadableInvocation),
    HeartbeatAck {
        /// Each registration the node holds, and whether it is live.
        registrations: Vec<(RegId, bool)>,
        attempts: Vec<(AttemptRef, AttemptStatus)>,
    },
    ResultAck {
        attempt: AttemptRef,
        accepted: bool,
        retry: bool,
    },
    Cancel {
        attempt: AttemptRef,
        reason: String,
    },
    ReAuthed,
    GoAway {
        reconnect_after: Option<Duration>,
    },
    /// The node claims no more invocations for the Session, and has sent every one it had claimed.
    Drained,
    /// One item the caller sent on the channel `up`.
    StreamItem {
        attempt: AttemptRef,
        seq: u64,
        payload: Vec<u8>,
    },
    /// What the caller added to the grant of the channel `down`.
    StreamCredits {
        attempt: AttemptRef,
        items: u32,
        bytes: u64,
    },
    /// The caller sent nothing more on `up`: the marker is numbered `seq`.
    StreamHalfClose {
        attempt: AttemptRef,
        seq: u64,
    },
    /// The node ended the stream of the attempt.
    StreamEnd {
        attempt: AttemptRef,
        code: OutcomeCode,
        detail_code: String,
    },
}

/// The state of an attempt, as a node reports it in a `HeartbeatAck`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttemptStatus {
    Running,
    CancelRequested { reason: String },
    Gone,
}

/// What a `Welcome` tells the responder about the session it opened.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Welcomed {
    session_id: String,
    lease_ttl: Duration,
    heartbeat_interval: Duration,
    capabilities: Vec<String>,
    sdk_status: wire::SdkStatus,
    gone: Vec<AttemptRef>,
}

impl Welcomed {
    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    /// How long a node holds a lease nothing renewed.
    pub(crate) fn lease_ttl(&self) -> Duration {
        self.lease_ttl
    }

    pub(crate) fn heartbeat_interval(&self) -> Duration {
        self.heartbeat_interval
    }

    /// Whether the node lists a capability, which a responder uses only when it lists it too.
    pub(crate) fn lists(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|listed| listed == capability)
    }

    pub(crate) fn sdk_status(&self) -> wire::SdkStatus {
        self.sdk_status
    }

    /// The attempts of a resumed session that ended while the responder was away.
    pub(crate) fn gone(&self) -> &[AttemptRef] {
        &self.gone
    }
}

/// An invocation the runtime can run.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Invoked {
    /// The registration the node claimed the invocation for.
    pub(crate) reg_id: RegId,
    pub(crate) op: OpId,
    pub(crate) payload: Vec<u8>,
    pub(crate) details: CallDetails,
    /// What the attempt has left as the node told it, when the node tells it.
    pub(crate) time_left: Option<Duration>,
    /// What the invocation says about the channels of a streaming call; none for a unary one.
    pub(crate) stream: Option<StreamStart>,
    /// The context of the attempt span, which the handler's span is a child of.
    pub(crate) trace: Option<wire::TraceContext>,
}

/// An invocation the runtime cannot run, and the attempt it can still report as failed when it can tell which
/// one it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnreadableInvocation {
    pub(crate) attempt: Option<AttemptRef>,
    /// The registration the invocation names, when it names one that is an id.
    pub(crate) reg_id: Option<RegId>,
    pub(crate) fault: InvocationFault,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum InvocationFault {
    #[error("the invocation names no attempt")]
    NoAttempt,
    #[error("the invocation names `{attempt}`, which is no attempt")]
    AttemptUnreadable { attempt: String },
    #[error("the invocation names `{op}`, which is no op id")]
    OpUnreadable { op: String },
    #[error("the invocation names `{reg_id}`, which is no registration id")]
    RegistrationUnreadable { reg_id: String },
    #[error("the invocation carries no deadline")]
    NoDeadline,
    #[error("the deadline of the invocation is no point in time")]
    DeadlineNotATime,
    #[error("the time the invocation says its attempt has left is negative")]
    TimeLeftNegative,
    #[error("the invocation names no client identity")]
    NoClient,
    #[error("the invocation names no exchange pattern this sdk knows")]
    ExchangePatternUnreadable,
    #[error("the invocation of a request-stream carries no request")]
    NoRequest,
}

/// How the node's frames fail to form a session a responder can serve.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SessionViolation {
    #[error("a server frame of the session carries no frame")]
    EmptyFrame,
    #[error("the session's first frame is {frame}, not a Welcome")]
    FirstFrameNotWelcome { frame: &'static str },
    #[error("the node welcomed the session twice")]
    WelcomeTwice,
    #[error("the Welcome names no session id")]
    WelcomeWithoutSessionId,
    #[error("the Welcome names no positive heartbeat interval")]
    WelcomeHeartbeatInterval,
    #[error("the Welcome names no positive lease ttl")]
    WelcomeLeaseTtl,
    #[error("a frame of the session names no attempt")]
    NoAttempt,
    #[error("the session names `{attempt}`, which is no attempt")]
    AttemptUnreadable { attempt: String },
    #[error("the session names `{reg_id}`, which is no registration")]
    RegIdUnreadable { reg_id: String },
    #[error("a HeartbeatAck reports an attempt in a state this sdk cannot read")]
    AttemptStateUnreadable,
    #[error("the session carried {frame}, which a responder of unary ops never receives")]
    UnexpectedFrame { frame: &'static str },
    #[error(transparent)]
    Credits(#[from] CreditsError),
}

impl SessionViolation {
    /// A `Drained` answering a `Drain` the responder never sent.
    pub(crate) fn drained_unasked() -> Self {
        Self::UnexpectedFrame {
            frame: kind(&Frame::Drained(wire::Drained {})),
        }
    }
}

/// What a violation calls a server frame by.
pub(crate) fn kind(frame: &Frame) -> &'static str {
    match frame {
        Frame::Welcome(_) => "a Welcome",
        Frame::Registered(_) => "a Registered",
        Frame::RegisterFailed(_) => "a RegisterFailed",
        Frame::Invocation(_) => "an Invocation",
        Frame::HeartbeatAck(_) => "a HeartbeatAck",
        Frame::ResultAck(_) => "a ResultAck",
        Frame::Cancel(_) => "a CancelInvocation",
        Frame::Item(_) => "an item",
        Frame::StreamCredits(_) => "stream credits",
        Frame::HalfClose(_) => "a half-close",
        Frame::StreamEnd(_) => "a stream end",
        Frame::ReauthOk(_) => "a ReAuthOk",
        Frame::GoAway(_) => "a GoAway",
        Frame::Drained(_) => "a Drained",
    }
}

impl Served {
    pub(crate) fn of(frame: wire::SessionServerFrame) -> Result<Self, SessionViolation> {
        match frame.frame.ok_or(SessionViolation::EmptyFrame)? {
            Frame::Welcome(welcome) => welcomed(welcome).map(Self::Welcome),
            Frame::Registered(registered) => Ok(Self::Registered {
                reg_ref: registered.reg_ref,
                reg_id: reg_id_of(&registered.reg_id)?,
            }),
            Frame::RegisterFailed(failed) => Ok(Self::RegisterFailed {
                reason: RejectReason::from_wire(failed.reason),
                reg_ref: failed.reg_ref,
                violations: failed.violations,
            }),
            Frame::Invocation(invocation) => Ok(invoked(invocation)),
            Frame::HeartbeatAck(ack) => heartbeat_ack(&ack),
            Frame::ResultAck(ack) => Ok(Self::ResultAck {
                attempt: attempt_named(ack.r#ref.as_ref())?,
                accepted: ack.accepted,
                retry: ack.retry,
            }),
            Frame::Cancel(cancel) => Ok(Self::Cancel {
                attempt: attempt_named(cancel.r#ref.as_ref())?,
                reason: cancel.reason,
            }),
            Frame::ReauthOk(_) => Ok(Self::ReAuthed),
            Frame::GoAway(go_away) => Ok(Self::GoAway {
                reconnect_after: go_away
                    .reconnect_after
                    .and_then(|wait| Duration::try_from(wait).ok()),
            }),
            Frame::Drained(_) => Ok(Self::Drained),
            Frame::Item(item) => Ok(Self::StreamItem {
                attempt: attempt_named(item.r#ref.as_ref())?,
                seq: item.seq,
                payload: item.payload,
            }),
            Frame::StreamCredits(credits) => Ok(Self::StreamCredits {
                attempt: attempt_named(credits.r#ref.as_ref())?,
                items: credits.items,
                bytes: credits.bytes,
            }),
            Frame::HalfClose(close) => Ok(Self::StreamHalfClose {
                attempt: attempt_named(close.r#ref.as_ref())?,
                seq: close.seq,
            }),
            Frame::StreamEnd(end) => {
                let attempt = attempt_named(end.r#ref.as_ref())?;
                let (code, detail_code) = end.outcome.map_or(
                    (OutcomeCode::StreamInterrupted, String::new()),
                    |outcome| {
                        (
                            OutcomeCode::from_wire(outcome.code)
                                .unwrap_or(OutcomeCode::StreamInterrupted),
                            outcome.detail_code,
                        )
                    },
                );
                Ok(Self::StreamEnd {
                    attempt,
                    code,
                    detail_code,
                })
            }
        }
    }
}

/// The first frame of a session, which must be a `Welcome`.
pub(crate) fn first_welcome(frame: wire::SessionServerFrame) -> Result<Welcomed, SessionViolation> {
    let first = frame.frame.ok_or(SessionViolation::EmptyFrame)?;
    let Frame::Welcome(welcome) = first else {
        return Err(SessionViolation::FirstFrameNotWelcome {
            frame: kind(&first),
        });
    };
    welcomed(welcome)
}

fn positive(duration: Option<prost_types::Duration>) -> Option<Duration> {
    duration
        .and_then(|duration| Duration::try_from(duration).ok())
        .filter(|duration| !duration.is_zero())
}

fn welcomed(welcome: wire::Welcome) -> Result<Welcomed, SessionViolation> {
    if welcome.session_id.is_empty() {
        return Err(SessionViolation::WelcomeWithoutSessionId);
    }
    let heartbeat_interval =
        positive(welcome.heartbeat_interval).ok_or(SessionViolation::WelcomeHeartbeatInterval)?;
    let lease_ttl = positive(welcome.lease_ttl).ok_or(SessionViolation::WelcomeLeaseTtl)?;
    let sdk_status = welcome.sdk_status();
    Ok(Welcomed {
        gone: welcome
            .gone
            .iter()
            .map(attempt_of)
            .collect::<Result<_, _>>()?,
        session_id: welcome.session_id,
        lease_ttl,
        heartbeat_interval,
        capabilities: welcome.capabilities,
        sdk_status,
    })
}

fn reg_id_of(named: &str) -> Result<RegId, SessionViolation> {
    named
        .parse()
        .map_err(|_unreadable| SessionViolation::RegIdUnreadable {
            reg_id: named.to_owned(),
        })
}

/// The attempt a frame names, or the text it named it with when that is no attempt.
fn parse_attempt(named: &wire::AttemptRef) -> Result<AttemptRef, String> {
    let unreadable = || format!("{}/{}/{}", named.call_id, named.branch, named.attempt);
    Ok(AttemptRef {
        call_id: named
            .call_id
            .parse::<CallId>()
            .map_err(|_unreadable| unreadable())?,
        branch: named
            .branch
            .parse::<Branch>()
            .map_err(|_unreadable| unreadable())?,
        attempt: AttemptNumber::try_from(named.attempt).map_err(|_unreadable| unreadable())?,
    })
}

fn attempt_of(named: &wire::AttemptRef) -> Result<AttemptRef, SessionViolation> {
    parse_attempt(named).map_err(|attempt| SessionViolation::AttemptUnreadable { attempt })
}

fn attempt_named(named: Option<&wire::AttemptRef>) -> Result<AttemptRef, SessionViolation> {
    attempt_of(named.ok_or(SessionViolation::NoAttempt)?)
}

fn heartbeat_ack(ack: &wire::HeartbeatAck) -> Result<Served, SessionViolation> {
    let registrations = ack
        .registrations
        .iter()
        .map(|state| Ok((reg_id_of(&state.reg_id)?, state.live)))
        .collect::<Result<_, SessionViolation>>()?;
    let attempts = ack
        .attempts
        .iter()
        .map(|state| {
            let attempt = attempt_named(state.r#ref.as_ref())?;
            let status = match state.state() {
                wire::attempt_state::State::Running => AttemptStatus::Running,
                wire::attempt_state::State::CancelRequested => AttemptStatus::CancelRequested {
                    reason: state.cancel_reason.clone(),
                },
                wire::attempt_state::State::Gone => AttemptStatus::Gone,
                wire::attempt_state::State::Unspecified => {
                    return Err(SessionViolation::AttemptStateUnreadable);
                }
            };
            Ok((attempt, status))
        })
        .collect::<Result<_, SessionViolation>>()?;
    Ok(Served::HeartbeatAck {
        registrations,
        attempts,
    })
}

fn identity_of(identity: wire::Identity) -> Identity {
    Identity::new(
        identity.id,
        identity.labels.into_iter().collect(),
        identity.attributes,
    )
}

fn time_of(timestamp: prost_types::Timestamp) -> Option<SystemTime> {
    SystemTime::try_from(timestamp).ok()
}

/// What the invocation of a streaming op says of its channels and the limits of its items; a node that told no
/// limits imposes none.
fn stream_start(
    kind: StreamKind,
    carries_a_payload: bool,
    (credits, credit_bytes): (u32, u64),
    limits: Option<&wire::StreamLimits>,
) -> StreamStart {
    StreamStart {
        kind,
        first_item_carried: kind != StreamKind::RequestStream && carries_a_payload,
        credits,
        credit_bytes,
        max_item_bytes: limits.map_or(u64::MAX, |limits| limits.max_item_bytes),
        max_items: limits.and_then(|limits| Some(limits.max_items).filter(|limit| *limit > 0)),
    }
}

fn named_pattern(number: i32) -> Option<wire::ExchangePattern> {
    wire::ExchangePattern::try_from(number)
        .ok()
        .filter(|pattern| *pattern != wire::ExchangePattern::Unspecified)
}

fn invoked(invocation: wire::Invocation) -> Served {
    let named_registration = invocation.reg_id.parse::<RegId>().ok();
    let unreadable = |attempt, fault| {
        Served::UnreadableInvocation(UnreadableInvocation {
            attempt,
            reg_id: named_registration,
            fault,
        })
    };
    let Some(named) = invocation.r#ref.as_ref() else {
        return unreadable(None, InvocationFault::NoAttempt);
    };
    let attempt = match parse_attempt(named) {
        Ok(attempt) => attempt,
        Err(attempt) => return unreadable(None, InvocationFault::AttemptUnreadable { attempt }),
    };
    let Ok(op) = invocation.op.parse::<OpId>() else {
        return unreadable(
            Some(attempt),
            InvocationFault::OpUnreadable { op: invocation.op },
        );
    };
    let Some(reg_id) = named_registration else {
        return unreadable(
            Some(attempt),
            InvocationFault::RegistrationUnreadable {
                reg_id: invocation.reg_id,
            },
        );
    };
    let Some(deadline) = invocation.deadline else {
        return unreadable(Some(attempt), InvocationFault::NoDeadline);
    };
    let Some(mut deadline) = time_of(deadline) else {
        return unreadable(Some(attempt), InvocationFault::DeadlineNotATime);
    };
    let mut attempt_deadline = None;
    if let Some(timestamp) = invocation.attempt_deadline {
        match time_of(timestamp) {
            Some(own) => {
                deadline = deadline.min(own);
                attempt_deadline = Some(own);
            }
            None => return unreadable(Some(attempt), InvocationFault::DeadlineNotATime),
        }
    }
    let time_left = match invocation.time_left.map(Duration::try_from) {
        None => None,
        Some(Ok(left)) => Some(left),
        Some(Err(_negative)) => {
            return unreadable(Some(attempt), InvocationFault::TimeLeftNegative);
        }
    };
    let Some(client) = invocation.client else {
        return unreadable(Some(attempt), InvocationFault::NoClient);
    };
    let Some(pattern) = named_pattern(invocation.exchange_pattern) else {
        return unreadable(Some(attempt), InvocationFault::ExchangePatternUnreadable);
    };
    let stream = match StreamKind::of(pattern) {
        None => None,
        Some(kind) => {
            if kind == StreamKind::RequestStream && invocation.payload.is_none() {
                return unreadable(Some(attempt), InvocationFault::NoRequest);
            }
            Some(stream_start(
                kind,
                invocation.payload.is_some(),
                (invocation.initial_credits, invocation.initial_credit_bytes),
                invocation.stream.as_ref(),
            ))
        }
    };
    let non_empty = |text: String| Some(text).filter(|text| !text.is_empty());
    Served::Invocation(Box::new(Invoked {
        reg_id,
        op,
        payload: invocation.payload.unwrap_or_default(),
        time_left,
        stream,
        trace: invocation.trace,
        details: CallDetails {
            attempt,
            deadline,
            attempt_deadline,
            declared_errors: invocation.declared_errors,
            request_type: invocation.request_type,
            response_type: invocation.response_type,
            idempotency_key: non_empty(invocation.idempotency_key),
            metadata: invocation.metadata.into_iter().collect::<BTreeMap<_, _>>(),
            client: identity_of(client),
            user: invocation
                .user
                .filter(|user| !user.id.is_empty())
                .map(identity_of),
            tenant: invocation.tenant,
            forwarded_token: non_empty(invocation.forwarded_token).map(ForwardedToken::new),
        },
    }))
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
