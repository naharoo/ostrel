//! The responder use cases the Session drives, and the state one node keeps for a Session.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use ostrel_core::admission::rejection::Rejection;
use ostrel_core::responders::{
    AttemptHeartbeat, AttemptState, BackendChannel, BackendError, InstanceLabelsError, Invocation,
    InvocationTypes, LeaseState, RegisterError, Registered, RegistrationError, RegistrationRequest,
    Reopened, ReportedResult, ResponderInstance, ResultRefused, ResumeRequest, Resumed,
    RevisionNumber, SessionRegistrations, SessionTerms, SessionToken, Unauthenticated,
};
use ostrel_proto::identifiers::{AttemptRef, OpId, RegId};

/// The Session one node keeps for a responder instance: the instance its `Hello` named and the
/// registrations it holds with their credits.
///
/// Every use case takes it and gives it back, because each of them reads the registrations and writes to
/// them across a Backend read, and the conversation that serves the Session is its only owner.
pub struct Session {
    pub instance: ResponderInstance,
    pub registrations: SessionRegistrations,
    /// Whether the `Hello` lists `time_left`, which is what makes the node send an invocation the time its
    /// attempt has left.
    pub lists_time_left: bool,
    /// Whether the `Hello` lists `registration_labels`, which is what makes the node read the labels of each
    /// `Register` and keep them with its registration.
    pub lists_registration_labels: bool,
}

/// What a use case answers once it has read the Backend.
type Answer<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// What a use case of a Session answers, with the Session it was given back.
type Answered<T> = Pin<Box<dyn Future<Output = (Session, T)> + Send>>;

/// The access token the Session is authenticated by, read from the one its RPC carried. A Session is a
/// Client's, so an RPC that carried none is refused by the rule that says a Client must authenticate.
pub type AuthenticateSession =
    Arc<dyn Fn(Option<String>) -> Answer<Result<SessionToken, Rejection>> + Send + Sync>;
/// The responder instance of a Session this node opens: the node names it, and the instance labels the
/// `Hello` carries are parsed once.
pub type NameInstance = Arc<
    dyn Fn(SessionToken, BTreeMap<String, String>) -> Result<ResponderInstance, InstanceLabelsError>
        + Send
        + Sync,
>;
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
pub type RenewRegistrations =
    Arc<dyn Fn(Session) -> Answered<Result<Vec<(RegId, LeaseState)>, BackendError>> + Send + Sync>;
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
pub type RebindAttempts = Arc<
    dyn Fn(
            Session,
            Vec<AttemptHeartbeat>,
        ) -> Answered<Result<Vec<(AttemptRef, AttemptState)>, BackendError>>
        + Send
        + Sync,
>;
pub type ClaimInvocations = Arc<
    dyn Fn(Session, RegId) -> Answered<Result<Vec<Invocation>, RegistrationError>> + Send + Sync,
>;
/// The request and response message types of an op in the revision a call was admitted under, empty where the
/// node cannot read them.
pub type DeclareInvocationTypes =
    Arc<dyn Fn(OpId, RevisionNumber) -> Answer<InvocationTypes> + Send + Sync>;
/// What an attempt has left at the instant the node reads this, or nothing where the node cannot tell.
pub type TimeLeftOfInvocation =
    Arc<dyn Fn(&Invocation) -> Option<std::time::Duration> + Send + Sync>;
/// Subscribes to the channels of a registration's queues again, for at most the bound a subscription is given.
/// The Session's loop runs it beside its frames, never inside a claim.
pub type ReopenQueueWatch = Arc<dyn Fn(Vec<BackendChannel>) -> Answer<Reopened> + Send + Sync>;
pub type CompleteAttempt = Arc<
    dyn Fn(Session, AttemptRef, ReportedResult) -> Answered<Result<(), ResultRefused>>
        + Send
        + Sync,
>;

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
    pub renew: RenewRegistrations,
    pub rebind: RebindAttempts,
    pub stopped: StoppedAttempt,
    pub claim: ClaimInvocations,
    pub types: DeclareInvocationTypes,
    pub time_left: TimeLeftOfInvocation,
    pub complete: CompleteAttempt,
    pub reopen: ReopenQueueWatch,
}
