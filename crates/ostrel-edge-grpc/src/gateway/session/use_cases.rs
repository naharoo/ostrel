//! The responder use cases the Session drives, and the state one node keeps for a Session.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_core::admission::rejection::Rejection;
use ostrel_core::local_seats::LocalSeats;
use ostrel_core::open_count::OpenCount;
use ostrel_core::responders::{
    AskedHeartbeat, AttemptHeartbeat, AttemptState, BackendChannel, BackendError, BegunClaim,
    BegunHeartbeat, Claimed, FeedTicket, Heartbeated, Invocation, InvocationStream,
    InvocationTypes, LeaseState, NotDelivered, RegisterError, Registered, RegistrationError,
    RegistrationRequest, Reopened, ReportId, ReportedResult, ResponderInstance, ResultRefused,
    ResumeRequest, Resumed, RevisionNumber, SessionId, SessionRegistrations, SessionTerms,
    SessionToken, StreamUnreadable, Unauthenticated,
};
use ostrel_gateway_proto::identifiers::{AttemptRef, OpId, RegId};

use super::seating::Seating;

/// The Session one node keeps for a responder instance: the instance its `Hello` named and the
/// registrations it holds with their credits.
///
/// The conversation that serves the Session is its only owner. A use case that does not await the Backend
/// takes it and gives it back; one that does is three steps, of which the conversation runs the first and the
/// last on it and the middle one, which asks the Backend, on a value of its own.
pub struct Session {
    pub instance: ResponderInstance,
    pub registrations: SessionRegistrations,
    pub(crate) seating: Seating,
}

impl Session {
    /// The Session of `instance` holding `registrations`, taking its seats in `seats`.
    #[must_use]
    pub fn new(
        instance: ResponderInstance,
        registrations: SessionRegistrations,
        seats: Arc<LocalSeats>,
    ) -> Self {
        Self {
            seating: Seating::new(seats, instance.session_id.clone()),
            instance,
            registrations,
        }
    }
}

/// What a use case answers once it has read the Backend.
pub(super) type Answer<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// What a use case of a Session answers, with the Session it was given back.
type Answered<T> = Pin<Box<dyn Future<Output = (Session, T)> + Send>>;

/// The access token the Session is authenticated by, read from the one its RPC carried. A Session is a
/// Client's, so an RPC that carried none is refused by the rule that says a Client must authenticate.
pub type AuthenticateSession =
    Arc<dyn Fn(Option<String>) -> Answer<Result<SessionToken, Rejection>> + Send + Sync>;
/// The responder instance of a Session this node opens, which the node names.
pub type NameInstance = Arc<dyn Fn(SessionToken) -> ResponderInstance + Send + Sync>;
/// The Session's token after a `ReAuth`, which must belong to the Client the Session authenticated as.
pub type RenewSessionToken = Arc<
    dyn Fn(SessionToken, String) -> Answer<Result<SessionToken, Unauthenticated>> + Send + Sync,
>;
pub type Register = Arc<
    dyn Fn(Session, RegistrationRequest) -> Answered<Result<Registered, RegisterError>>
        + Send
        + Sync,
>;
pub type Resume =
    Arc<dyn Fn(Session, ResumeRequest) -> Answered<Result<Resumed, RegisterError>> + Send + Sync>;
pub type Deregister =
    Arc<dyn Fn(Session, RegId) -> Answered<Result<(), RegistrationError>> + Send + Sync>;
/// What the Session is told when the Backend stopped one of the attempts of its node: nothing when the Session
/// does not hold the attempt.
pub type StoppedAttempt = Arc<
    dyn Fn(
            Session,
            AttemptRef,
        ) -> Answered<Result<Option<(AttemptRef, AttemptState)>, BackendError>>
        + Send
        + Sync,
>;
/// What a claim of a registration reads from the Session before the Backend is asked, in one synchronous turn:
/// nothing when the registration has no credit and no claim to repeat.
pub type BeginClaim =
    Arc<dyn Fn(&mut Session, RegId) -> Result<Option<BegunClaim>, RegistrationError> + Send + Sync>;
/// The Backend's answer to a claim, which reads nothing of the Session.
pub type AskForClaim =
    Arc<dyn Fn(BegunClaim) -> Answer<(BegunClaim, Result<Claimed, BackendError>)> + Send + Sync>;
/// What a claim took, booked in the Session in one synchronous turn: the invocations to deliver.
pub type FinishClaim = Arc<
    dyn Fn(
            &mut Session,
            &BegunClaim,
            Result<Claimed, BackendError>,
        ) -> Result<Vec<Invocation>, RegistrationError>
        + Send
        + Sync,
>;
/// What a heartbeat asks the Backend: the credits each registration advertises and the entries of the pass.
pub type BeginHeartbeat =
    Arc<dyn Fn(&mut Session, Vec<AttemptHeartbeat>) -> BegunHeartbeat + Send + Sync>;
/// The Backend's answer to the renewal of the registrations' leases of a heartbeat.
pub type AskToRenew = Arc<
    dyn Fn(BegunHeartbeat) -> Answer<Result<Vec<(RegId, LeaseState)>, BackendError>> + Send + Sync,
>;
/// The Backend's answer to the pass of the attempts of a heartbeat, which renews their leases.
pub type AskForProgress = Arc<
    dyn Fn(BegunHeartbeat) -> Answer<Result<Vec<(AttemptRef, AttemptState)>, BackendError>>
        + Send
        + Sync,
>;
/// Both answers of a heartbeat booked in the Session; an answer for the Responder only when both were had.
pub type FinishHeartbeat = Arc<
    dyn Fn(&mut Session, &BegunHeartbeat, AskedHeartbeat) -> Result<Heartbeated, BackendError>
        + Send
        + Sync,
>;
/// The request and response message types of an op in the revision a call was admitted under, empty where the
/// node cannot read them.
pub type DeclareInvocationTypes =
    Arc<dyn Fn(OpId, RevisionNumber) -> Answer<InvocationTypes> + Send + Sync>;
/// The streaming part of a claimed invocation, read from the Backend: none for a call that does not stream,
/// and an error for a streaming call whose streams the node cannot read, which is not delivered.
pub type DeclareInvocationStream = Arc<
    dyn Fn(Invocation) -> Answer<Result<Option<InvocationStream>, StreamUnreadable>> + Send + Sync,
>;
/// The claimed invocation as the responder is given it, its protected fields opened; an error for an invocation
/// whose call the node has ended because they cannot be, which is not delivered.
pub type OpenInvocation =
    Arc<dyn Fn(Invocation) -> Answer<Result<Invocation, NotDelivered>> + Send + Sync>;
/// What an attempt has left at the instant the node reads this, or nothing where the node cannot tell.
pub type TimeLeftOfInvocation =
    Arc<dyn Fn(&Invocation) -> Option<std::time::Duration> + Send + Sync>;
/// Subscribes to the channels of a registration's queues again, for at most the bound a subscription is given.
/// The Session's loop runs it beside its frames, never inside a claim.
pub type ReopenQueueWatch =
    Arc<dyn Fn(FeedTicket, Vec<BackendChannel>) -> Answer<Reopened> + Send + Sync>;
/// An id for a progress report the node has just received from a responder, drawn once for the report.
pub type DrawReportId = Arc<dyn Fn() -> ReportId + Send + Sync>;
/// Records the result a Session reported in the Backend, which reads nothing of the Session.
pub type RecordResult = Arc<
    dyn Fn(SessionId, AttemptRef, ReportedResult) -> Answer<Result<(), ResultRefused>>
        + Send
        + Sync,
>;
/// Frees what the attempt of a recorded result held in the Session, where the Backend's answer says it is over.
pub type BookResult =
    Arc<dyn Fn(&mut Session, &AttemptRef, &Result<(), ResultRefused>) + Send + Sync>;

/// The Sessions of responders as the gRPC listener drives them: one function per use case, so the listener
/// holds neither the Backend nor the node's own configuration. The composition root binds each of them to
/// `ostrel-core`, which owns every rule they apply.
#[derive(Clone)]
pub struct ResponderUseCases {
    /// The leases and the heartbeat cadence every Session this node opens is told about.
    pub terms: SessionTerms,
    pub authenticate: AuthenticateSession,
    pub instance: NameInstance,
    pub renew_token: RenewSessionToken,
    pub register: Register,
    pub resume: Resume,
    pub deregister: Deregister,
    pub begin_heartbeat: BeginHeartbeat,
    pub ask_to_renew: AskToRenew,
    pub ask_progress: AskForProgress,
    pub finish_heartbeat: FinishHeartbeat,
    pub stopped: StoppedAttempt,
    pub begin_claim: BeginClaim,
    pub ask_claim: AskForClaim,
    pub finish_claim: FinishClaim,
    pub types: DeclareInvocationTypes,
    pub streams: DeclareInvocationStream,
    pub open: OpenInvocation,
    pub time_left: TimeLeftOfInvocation,
    pub record_result: RecordResult,
    pub book_result: BookResult,
    pub draw_report_id: DrawReportId,
    pub reopen: ReopenQueueWatch,
    /// The Sessions this node holds open: a Session counts from the `Welcome` it is opened with until it ends.
    pub sessions: OpenCount,
}
