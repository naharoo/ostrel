//! The node a gateway unit test serves with: a client auth with fixed Clients, the Listener they reach it
//! on, the clock their tokens are read against, and a use case of the call lifecycle for each one that
//! answers what the test programmed and remembers what it was asked.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{AuthenticatedClient, ClientSecret, TokenEndpointLimits, TokenRequest};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CapsConfig, HostPort, HousekeepingConfig, KeepaliveConfig, ListenerConfig,
    ListenerKind, RespondersConfig, SdkConfig, TenancyConfig,
};
use ostrel_core::admission::caller::{Caller, CallerAuth};
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::admission::{AdmissionRequest, AdmittedCall, GroupLimits};
use ostrel_core::attachments::{
    Attached, Attachment, CallLookup, CallRefused, CallState, CallWatch, CancelAnswer, Polled,
    Waiting,
};
use ostrel_core::call_log::LogTrace;
use ostrel_core::cancellation::{
    CallMove, CallRole, CancelReason, CancelResult, KeyCancelRefused, LedTo, Made, Moved,
};
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::dispatch::{DispatchPlan, GroupSelection};
use ostrel_core::local_seats::LocalSeats;
use ostrel_core::open_count::OpenCount;
use ostrel_core::responders::{
    AttemptHeartbeat, AttemptState, BackendError, BegunClaim, Capacity, ClaimContinuation,
    ClaimOutcome, Claimed, GivenUpClaim, HandFedWakes, Invocation, InvocationStream,
    InvocationTypes, LeaseState, NotDelivered, PendingClaim, RegisterError, Registered,
    RegistrationError, RegistrationRequest, Reopened, ReportId, ReportedResult, ResponderInstance,
    ResponderSessions, ResultRefused, ResumeRequest, Resumed, RevisionNumber, SessionId,
    SessionTerms, SessionToken, SpanId, StreamUnreadable, Unauthenticated, UnknownRegistration,
};
use ostrel_core::sdk_support::{SdkSupport, SupportWindow};
use ostrel_core::stop_notices::StopNotices;
use ostrel_core::stream_reader::{Batch, ChannelReader, CreditForwarder, Forward, ReadFailed};
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Hello, Identity, Outcome, OutcomeCode, Register, Resume,
    SessionClientFrame, SessionServerFrame, TraceContext, session_client_frame,
};
use ostrel_proto::ostrel::internal::v1::{CallMetadata, ForwardBlob};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;
use prost::bytes::Bytes;
use tonic::metadata::MetadataMap;
use tonic::{Code, Status};

use crate::gateway::GatewayService;
use crate::gateway::authentication::{AuthenticatedCaller, CallerAuthentication};
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel, next_frame};
use crate::gateway::session::frames::wire_attempt;
use crate::gateway::session::hello::MetadataSdk;
use crate::gateway::session::use_cases::{
    AskForClaim, AskForProgress, AskToRenew, AuthenticateSession, BeginClaim, BeginHeartbeat,
    BookResult, DeclareInvocationStream, DeclareInvocationTypes, Deregister as DeregisterUseCase,
    DrawReportId, FinishClaim, NameInstance, OpenInvocation, RecordResult,
    Register as RegisterUseCase, RenewSessionToken, ReopenQueueWatch, ResponderUseCases,
    Resume as ResumeUseCase, Session, StoppedAttempt, TimeLeftOfInvocation,
};
use ostrel_auth::oauth_fixture::{NOW, at, client_auth};
use ostrel_core::call_use_cases::{
    AppendEnd, AppendItem, AttachToCall, CallUseCases, CancelUnruled, CountStreamItem,
    EndStreamViolating, GrantCredits, InterruptStream, ItemDirection, LookUpAfterCancel,
    PollAttachmentWithProgress, ReadStream, RequestCancel, RequestCancelOnListener, TellCredits,
    WatchCall,
};
use ostrel_core::drain::Drain;
use ostrel_core::responders::time_left::time_left;
use ostrel_core::waits::Waits;
use ostrel_core::wall_clock::WallClock;

/// The Client every fixture authenticates as.
pub(crate) const CLIENT: &str = "legacy-batch";
/// Its secret in the fixture's client registry.
const SECRET: &str = "s3cr3t";
/// The Session every responder fixture opens.
pub(crate) const SESSION: &str = "s_0192f8a4-7b3c-7d2e-9f10-aabbccddeeff";
/// The SDK every responder fixture comes from, within the fixtures' support window.
pub(crate) const SDK_NAMED: &str = "ostrel-rust/1.9.0";
/// How long the fixtures' access tokens last.
const TOKEN_LIFETIME: Duration = Duration::from_mins(15);

pub(crate) fn listener() -> ListenerConfig {
    ListenerConfig {
        name: "internal".to_owned(),
        kind: ListenerKind::Grpc,
        bind: HostPort::all_interfaces(7700),
        tls: None,
        expose: vec!["internal".to_owned()],
        require_client_auth: true,
        accept_user_auth: true,
        serve_oauth: None,
        max_connections: 10_000,
        max_concurrent_streams_per_connection: 1_000,
        max_streams_per_user: 64,
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        max_message_bytes: ostrel_config::ByteSize::from_mib(32),
        http: None,
    }
}

fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    )
}

pub(crate) fn caller_auth() -> CallerAuth {
    let cel = cel_compiler();
    CallerAuth::new(
        Arc::new(client_auth()),
        TenantExpression::compile(&cel, &TenancyConfig::default()).expect("the tenancy compiles"),
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())
            .expect("the default authz rules compile"),
        ostrel_auth::user_auth::RefusalLog::silent(),
    )
}

/// The wake of a party that is sent nothing but the answer to its read.
fn waiting_only(waiting: Waiting) -> Polled {
    Polled {
        branches: Vec::new(),
        waiting,
        progress: None,
    }
}

/// A clock fixed at the instant the fixtures issue their tokens at.
pub(crate) fn fixed_clock() -> WallClock {
    Arc::new(|| at(NOW))
}

/// The instant the fixtures' clock stands at.
pub(crate) fn now() -> SystemTime {
    at(NOW)
}

/// An access token of [`CLIENT`], issued at [`now`].
pub(crate) async fn access_token() -> String {
    let auth = client_auth();
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        scope: None,
        client_id: Some(CLIENT.to_owned()),
        client_secret: Some(ClientSecret::new(SECRET.to_owned())),
        client_assertion_type: None,
        client_assertion: None,
        basic_credentials: None,
    };
    auth.issue_token(&request, &TokenEndpointLimits::default(), now())
        .await
        .expect("the fixture's Client gets a token")
        .token
        .expose()
        .to_owned()
}

/// The support window of the fixture's release, whose minor leaves room for every band below it.
pub(crate) fn support_window() -> SupportWindow {
    SupportWindow::new("1.9.0".parse().expect("a version"), &SdkConfig::default())
}

pub(crate) fn node_id() -> NodeId {
    "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
        .parse()
        .expect("a node id")
}

/// The metadata an RPC of [`CLIENT`] carries its access token in.
pub(crate) async fn bearer_metadata() -> MetadataMap {
    let mut metadata = MetadataMap::new();
    metadata.insert(
        "authorization",
        format!("Bearer {}", access_token().await)
            .parse()
            .expect("a metadata value"),
    );
    metadata
}

/// [`CLIENT`] as the authentication of its own RPC identifies it.
pub(crate) async fn authenticated_client() -> AuthenticatedCaller {
    authentication()
        .authenticate(&bearer_metadata().await)
        .expect("the fixture's token authenticates")
}

pub(crate) fn authentication() -> CallerAuthentication {
    CallerAuthentication::new(listener(), caller_auth(), fixed_clock())
}

/// The authentication of the fixtures' listener, which sends and takes no message over `largest` bytes.
pub(crate) fn authentication_limited_to(largest: ostrel_config::ByteSize) -> CallerAuthentication {
    CallerAuthentication::new(
        ListenerConfig {
            max_message_bytes: largest,
            ..listener()
        },
        caller_auth(),
        fixed_clock(),
    )
}

/// The authentication of a listener that requires no client auth: its callers hold a user token, and the
/// issuer of the fixtures' tokens is the one issuer it trusts, so [`access_token`] is also a user token.
pub(crate) fn public_authentication() -> CallerAuthentication {
    CallerAuthentication::new(
        ListenerConfig {
            require_client_auth: false,
            ..listener()
        },
        caller_auth().with_user_auth(trusting_the_fixture_issuer()),
        fixed_clock(),
    )
}

/// The authentication of the fixtures' listener, which also trusts the issuer of the fixtures' tokens for users.
pub(crate) fn authentication_trusting_users() -> CallerAuthentication {
    CallerAuthentication::new(
        listener(),
        caller_auth().with_user_auth(trusting_the_fixture_issuer()),
        fixed_clock(),
    )
}

/// The subject of the user a fixture token names: the token is issued for [`CLIENT`], and the user issuer reads
/// its `sub`.
pub(crate) const USER: &str = CLIENT;

fn trusting_the_fixture_issuer() -> Arc<ostrel_auth::user_auth::UserAuth> {
    Arc::new(the_fixture_issuer_trusted(
        ostrel_auth::user_auth::RefusalLog::silent(),
    ))
}

/// The authentication of the fixtures' listener whose user auth says why it refused a token as `refusals`
/// allows, and that user auth.
pub(crate) fn authentication_saying_refusals_by(
    refusals: ostrel_auth::user_auth::RefusalLog,
) -> (CallerAuthentication, Arc<ostrel_auth::user_auth::UserAuth>) {
    let users = Arc::new(the_fixture_issuer_trusted(refusals));
    let authentication = CallerAuthentication::new(
        listener(),
        caller_auth().with_user_auth(Arc::clone(&users)),
        fixed_clock(),
    );
    (authentication, users)
}

/// The authentication of the fixtures' listener whose users the fixtures' issuer maps to a `login` and to no
/// `subject`.
pub(crate) fn authentication_trusting_users_with_no_subject() -> CallerAuthentication {
    CallerAuthentication::new(
        listener(),
        caller_auth().with_user_auth(Arc::new(the_fixture_issuer_mapping(
            "login",
            "claims.sub",
            Vec::new(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        ))),
        fixed_clock(),
    )
}

fn the_fixture_issuer_trusted(
    refusals: ostrel_auth::user_auth::RefusalLog,
) -> ostrel_auth::user_auth::UserAuth {
    the_fixture_issuer_mapping(
        "subject",
        "claims.sub",
        vec!["subject".to_owned()],
        refusals,
    )
}

fn the_fixture_issuer_mapping(
    attribute: &str,
    expression: &str,
    required_attributes: Vec<String>,
    refusals: ostrel_auth::user_auth::RefusalLog,
) -> ostrel_auth::user_auth::UserAuth {
    let issuer = ostrel_config::TokenIssuer {
        name: "idp".to_owned(),
        issuer: ostrel_auth::oauth_fixture::ISSUER.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-prod".to_owned()],
        algorithms: vec![ostrel_config::SigningAlgorithm::Es256],
        clock_skew: ostrel_config::ConfigDuration::from_secs(30),
        attributes: [(
            attribute.to_owned(),
            ostrel_config::CelExpression::new(expression),
        )]
        .into(),
        required_attributes,
    };
    let keys =
        ostrel_auth::jwt::KeySet::from_jwks_document(client_auth().jwks().to_string().as_bytes())
            .expect("the fixture's signing keys publish a key set");
    let fetch: ostrel_auth::client::FetchKeySet = Arc::new(move || {
        let keys = keys.clone();
        Box::pin(async move { Ok(keys) })
    });
    ostrel_auth::user_auth::UserAuth::verified(
        Some(
            ostrel_auth::token_issuers::TokenIssuers::new(
                vec![(issuer, fetch)],
                &cel_compiler(),
                ostrel_auth::client::JwksRefreshPolicy::new(
                    Duration::from_mins(10),
                    Duration::from_secs(30),
                )
                .expect("the refresh policy is valid"),
            )
            .expect("the fixture's user issuers are valid"),
        ),
        refusals,
    )
}

/// [`CLIENT`] as the party of a call.
pub(crate) fn calling_client() -> Caller {
    Caller {
        client: ClientIdentity {
            id: CLIENT.to_owned(),
            labels: BTreeMap::new(),
        },
        user: Attributes::default(),
        tenant: String::new(),
        anonymous: false,
    }
}

/// An instant 30 seconds into the fixtures' Backend time.
fn thirty_seconds_before_the_deadline() -> Ts {
    Ts::try_from(deadline().unix_micros() - 30_000_000).expect("the instant is valid")
}

pub(crate) fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
}

/// A call the admission admitted, with the policy of the fixtures.
pub(crate) fn admitted_call(call_id: CallId) -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id,
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: 3,
        admitted_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        deadline: deadline(),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

/// The access token the fixtures' Session is authenticated by.
pub(crate) fn session_token() -> SessionToken {
    SessionToken::new(&AuthenticatedClient {
        identity: ClientIdentity {
            id: CLIENT.to_owned(),
            labels: BTreeMap::new(),
        },
        expires_at: now() + TOKEN_LIFETIME,
    })
}

/// An access token that expired a moment before the fixtures' clock stands.
pub(crate) fn spent_token() -> SessionToken {
    SessionToken::new(&AuthenticatedClient {
        identity: ClientIdentity {
            id: CLIENT.to_owned(),
            labels: BTreeMap::new(),
        },
        expires_at: now() - Duration::from_secs(1),
    })
}

/// The leases and the heartbeat cadence the fixtures' node opens every Session on.
pub(crate) fn session_terms() -> SessionTerms {
    let responders = RespondersConfig::default();
    SessionTerms {
        lease_ttl: responders.lease_ttl.as_duration(),
        heartbeat_interval: responders.heartbeat_interval.as_duration(),
    }
}

/// The responder instance of the fixtures' Session.
pub(crate) fn responder_instance() -> ResponderInstance {
    ResponderInstance::new(session_id(), session_token())
}

fn session_id() -> SessionId {
    SessionId::try_from(SESSION).expect("a session id")
}

pub(crate) fn reg_id() -> RegId {
    "r_0192f8a4-7b3c-7d2e-9f10-112233445566"
        .parse()
        .expect("a registration id")
}

/// A registration the Backend holds, with one op and room for two invocations.
pub(crate) fn registered() -> Registered {
    registered_with_room_for(2)
}

/// A registration the Backend holds, with one op and room for `invocations` of them.
pub(crate) fn registered_with_room_for(invocations: u32) -> Registered {
    Registered {
        reg_id: reg_id(),
        group: "orders".parse().expect("a group name"),
        ops: vec!["acme.orders.v1.Orders/Create".parse().expect("an op id")],
        capacity: Capacity::new(invocations, &CapsConfig::default())
            .expect("a capacity within the caps"),
        lease_expires_at: deadline(),
    }
}

/// The first attempt of a call, which is the only one the core loop makes.
pub(crate) fn attempt_of(call_id: CallId) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    }
}

/// The identities a call's `ForwardBlob` delivers to its responder.
pub(crate) fn forwarded(user: Option<Identity>) -> Bytes {
    ForwardBlob {
        client: Some(Identity {
            id: CLIENT.to_owned(),
            ..Identity::default()
        }),
        user,
    }
    .encode_to_vec()
    .into()
}

/// A `Hello` of the fixtures' SDK, with no resume.
pub(crate) fn hello() -> SessionClientFrame {
    hello_of(None)
}

/// A `Hello` that re-binds what a previous Session held.
pub(crate) fn hello_resuming(resume: Resume) -> SessionClientFrame {
    hello_of(Some(resume))
}

/// A `Hello` of the fixtures' SDK that lists exactly `capabilities`.
pub(crate) fn hello_listing(capabilities: &[&str]) -> SessionClientFrame {
    let session_client_frame::Frame::Hello(hello) = hello_of(None).frame.expect("a frame") else {
        unreachable!("hello_of builds a Hello");
    };
    session_frame(session_client_frame::Frame::Hello(Hello {
        capabilities: capabilities.iter().map(|&name| name.to_owned()).collect(),
        ..hello
    }))
}

fn hello_of(resume: Option<Resume>) -> SessionClientFrame {
    session_frame(session_client_frame::Frame::Hello(Hello {
        sdk: "ostrel-rust".to_owned(),
        sdk_version: "1.9.0".to_owned(),
        protocol: "ostrel.gateway.v1".to_owned(),
        capabilities: vec!["resume".to_owned()],
        resume,
    }))
}

pub(crate) fn session_frame(frame: session_client_frame::Frame) -> SessionClientFrame {
    SessionClientFrame { frame: Some(frame) }
}

/// The `Result` frame a responder whose handler returned `response` reports.
pub(crate) fn session_frame_of_result(
    attempt: &AttemptRef,
    response: Vec<u8>,
) -> SessionClientFrame {
    session_frame(session_client_frame::Frame::Result(wire::Result {
        r#ref: Some(wire_attempt(attempt)),
        result: Some(wire::result::Result::Payload(response)),
    }))
}

/// A `Register` of the fixtures' op, with room for two invocations.
pub(crate) fn register() -> Register {
    Register {
        reg_ref: "the-orders".to_owned(),
        reg_id: String::new(),
        group: "orders".to_owned(),
        ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        capacity: 2,
        descriptor_set: b"the contract".to_vec(),
        descriptor_hash: "sha256:abc".to_owned(),
        labels: HashMap::new(),
    }
}

/// One invocation the Backend answered a claim with, carrying the request, the call's custom metadata and
/// the identities its caller was authenticated as.
pub(crate) fn invocation(attempt: AttemptRef) -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: attempt,
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: RevisionNumber::try_from(3).expect("a revision number"),
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline: deadline(),
        idempotency_key: None,
        payload: b"the request".to_vec().into(),
        metadata: CallMetadata {
            entries: [("x-acme-tenant".to_owned(), "acme".to_owned())]
                .into_iter()
                .collect(),
        }
        .encode_to_vec()
        .into(),
        forward: forwarded(None),
        trace: TraceContext {
            traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
            ..TraceContext::default()
        },
        lease_expires_at: deadline(),
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
        attempt_span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        encrypt_payloads: false,
    }
}

/// The outcome of a call that ran.
pub(crate) fn ok_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

/// A call whose streams the fake node cannot read.
#[derive(Debug, Clone, Copy)]
struct StreamRefusal;

/// What the fake use cases answer, in the order they are asked.
#[derive(Default)]
struct Programmed {
    /// The instant this node reads when it tells what an attempt has left; thirty seconds before the deadline
    /// of the invocations below until a test sets it.
    now: Option<Ts>,
    time_unreadable: bool,
    admits: VecDeque<Result<(Caller, AdmittedCall), AdmissionError>>,
    attaches: VecDeque<Result<(Attached, Option<LogTrace>), CallRefused>>,
    polls: VecDeque<Result<Waiting, CallRefused>>,
    branch_polls: VecDeque<Result<Polled, CallRefused>>,
    progress_polls: VecDeque<Result<Polled, CallRefused>>,
    look_ups: VecDeque<Result<CallLookup, CallRefused>>,
    look_ups_after_cancel: VecDeque<Result<CancelAnswer, CallRefused>>,
    cancels: VecDeque<Result<CancelResult, CallRefused>>,
    key_cancels: VecDeque<Result<CancelResult, KeyCancelRefused>>,
    authentications: VecDeque<Result<SessionToken, Rejection>>,
    token_renewals: VecDeque<Result<SessionToken, Unauthenticated>>,
    registers: VecDeque<Result<Registered, RegisterError>>,
    resumes: VecDeque<Result<Resumed, RegisterError>>,
    deregisters: VecDeque<Result<(), RegistrationError>>,
    renewals: VecDeque<Result<Vec<(RegId, LeaseState)>, BackendError>>,
    rebindings: VecDeque<Result<Vec<(AttemptRef, AttemptState)>, BackendError>>,
    claims: VecDeque<Result<Vec<Invocation>, RegistrationError>>,
    /// Where each answer in `claims` stopped, in step with it.
    claims_stopped_at: VecDeque<Option<ClaimContinuation>>,
    completions: VecDeque<Result<(), ResultRefused>>,
    type_names: BTreeMap<OpId, InvocationTypes>,
    /// What the node tells of the streams of a claimed call; a call it was told nothing of has none.
    streams: BTreeMap<CallId, Result<InvocationStream, StreamRefusal>>,
    /// What the node makes of the claimed invocation of a call; a call it was told nothing of is opened as it
    /// was claimed.
    openings: BTreeMap<CallId, Result<Invocation, NotDelivered>>,
    /// The calls whose opening waits, once asked, for a permit of its gate: a key the node waits for.
    opening_gates: BTreeMap<CallId, Arc<tokio::sync::Semaphore>>,
    stops: VecDeque<Result<Option<(AttemptRef, AttemptState)>, BackendError>>,
    watches: VecDeque<CallWatch>,
    watch_gate: Option<Arc<tokio::sync::Semaphore>>,
    claim_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Claims the fake answers as the core does for a registration the Session no longer holds, which the
    /// booking of the answer refuses, in step with the claims asked.
    refused_claims: VecDeque<UnknownRegistration>,
    completion_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// What the next writes into a channel answer, in order; a write past them is taken.
    write_answers: VecDeque<Result<(), WriteRefused>>,
    write_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Held, once asked, by the cancels of calls whose caller left.
    departed_cancel_gate: Option<Arc<tokio::sync::Semaphore>>,
    read_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// The grants the next credit grants come back holding, as the total they kept; a grant past them gives back
    /// the grants it was given.
    grants_after: VecDeque<ChannelGrants>,
    /// What the next reads of a channel find, in order; a read past them finds nothing.
    reads: VecDeque<Result<Batch, ReadFailed>>,
    /// How many of the next requests to interrupt a stream the node fails.
    interrupts_to_fail: usize,
    /// What the next reads of a grant find, in order; a read past them finds nothing to tell.
    tells: VecDeque<Result<Forward, ReadFailed>>,
    heartbeat_gate: Option<Arc<tokio::sync::Semaphore>>,
    renewal_gate: Option<Arc<tokio::sync::Semaphore>>,
    completion_panics: usize,
    /// The registrations that get a queue watch when the node accepts them, with the group and op it watches.
    watched: BTreeMap<RegId, (GroupName, OpId)>,
    /// Those whose reopen is answered with the feed the node's wakes give, unless an answer was programmed.
    hub_fed: BTreeSet<RegId>,
    reopens: VecDeque<Reopened>,
    reopen_gate: Option<Arc<tokio::sync::Semaphore>>,
    reopen_entered: Option<Arc<tokio::sync::Notify>>,
    reopen_panics: usize,
    authentication_gate: Option<(Arc<tokio::sync::Semaphore>, Arc<tokio::sync::Notify>)>,
}

/// What the fake use cases were asked, in the order they were asked.
#[derive(Default)]
pub(crate) struct Asked {
    /// The claims the node gave up, in order.
    pub(crate) given_up: Vec<GivenUpClaim>,
    pub(crate) admitted: Vec<AdmissionRequest>,
    pub(crate) attached: Vec<(String, CallId, Option<Duration>, Option<OpId>)>,
    pub(crate) polled: Vec<Attachment>,
    /// The attachment and the groups already given of each poll that also reads branches, in order.
    pub(crate) branch_polled: Vec<(Attachment, BTreeSet<String>)>,
    /// The attachment of each poll that reads the report alone, in order.
    pub(crate) progress_polled: Vec<Attachment>,
    pub(crate) looked_up: Vec<(String, CallId)>,
    pub(crate) looked_up_after_cancel: Vec<(String, CallId)>,
    pub(crate) cancelled: Vec<(String, CallId, CancelReason)>,
    /// The calls the node itself cancelled because their caller left, in order; each is also in `cancelled`.
    pub(crate) unruled: Vec<CallId>,
    /// What the party was to the call in each cancel its call's own stream sent, in order.
    pub(crate) roles: Vec<CallRole>,
    /// The user attributes of the party of each standalone cancel by call id, in order.
    pub(crate) cancelling_users: Vec<Attributes>,
    pub(crate) interrupted: Vec<CallId>,
    pub(crate) ended_violating: Vec<(CallId, Outcome)>,
    pub(crate) counted: Vec<(OpId, ItemDirection)>,
    /// The party, the name of the listener, the op, the key and the reason of each cancel by key.
    pub(crate) cancelled_by_key: Vec<(Caller, String, OpId, String, CancelReason)>,
    /// The listener each attach, look-up and standalone cancel by call id was asked for, in order.
    pub(crate) listeners_of_named_calls: Vec<String>,
    /// The channels of each reopen of a queue watch the Session asked for, in order.
    pub(crate) reopened: Vec<Vec<ostrel_core::responders::BackendChannel>>,
    pub(crate) authenticated: Vec<String>,
    pub(crate) named: usize,
    pub(crate) token_renewals: Vec<String>,
    pub(crate) registered: Vec<RegistrationRequest>,
    /// What the Session the node registered through listed of `streams`, at each registration, in order.
    pub(crate) registered_streams: Vec<StreamsCapability>,
    /// The SDK the Session the node registered through declared, at each registration, in order.
    pub(crate) registered_sdks: Vec<Option<String>>,
    pub(crate) resumed: Vec<ResumeRequest>,
    /// What the Session the node resumed listed of `streams`, at each resume, in order.
    pub(crate) resumed_streams: Vec<StreamsCapability>,
    pub(crate) deregistered: Vec<RegId>,
    pub(crate) renewed: usize,
    /// The credits each registration of the Session advertised at each renewal, in order.
    pub(crate) advertised: Vec<Vec<(RegId, u32)>>,
    pub(crate) rebound: Vec<Vec<AttemptHeartbeat>>,
    /// The renewals of leases a heartbeat step asked the Backend, whether or not it answered yet.
    pub(crate) lease_renewals: usize,
    /// The entries of each pass a heartbeat step asked the Backend, in order, whether or not it answered yet.
    pub(crate) passes: Vec<Vec<AttemptHeartbeat>>,
    pub(crate) claimed: Vec<RegId>,
    /// The registrations a reopen gave the feed of the node's wakes, in order.
    pub(crate) fed: Vec<RegId>,
    /// The claim each of those was, as the Session's registrations numbered it: none while the registration had
    /// no credit and no unanswered claim to make.
    pub(crate) claims: Vec<(RegId, Option<PendingClaim>)>,
    /// How many claims the Session booked the answer of, whatever it was.
    pub(crate) booked_claims: usize,
    /// The op and revision of each invocation the node was asked the types of, in order.
    pub(crate) typed: Vec<(OpId, RevisionNumber)>,
    /// The call of each invocation the node was asked the streams of, in order.
    pub(crate) streamed: Vec<CallId>,
    /// The call of each invocation the node was asked to open, in order.
    pub(crate) opened: Vec<CallId>,
    pub(crate) completed: Vec<(AttemptRef, ReportedResult)>,
    /// The attempts whose recorded result was booked in the Session, in order.
    pub(crate) booked_results: Vec<AttemptRef>,
    pub(crate) stopped: Vec<AttemptRef>,
    pub(crate) watched: Vec<CallId>,
    /// What the node was asked to write into the channels of a call, in the order it was asked.
    pub(crate) written: Vec<ChannelWrite>,
    /// The detail code each interruption of a stream carried, in the order they were asked.
    pub(crate) interrupt_details: Vec<Option<&'static str>>,
    /// How many writes were begun while another was still unanswered.
    pub(crate) overlapped_writes: usize,
    /// The reader of each read of a channel the node was asked for, in order.
    pub(crate) read: Vec<ChannelReader>,
    /// The forwarder of each read of a grant the node was asked for, in order.
    pub(crate) told: Vec<CreditForwarder>,
}

/// One write the caller's conversation asked the node for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChannelWrite {
    Item {
        channel: ChannelWriter,
        seq: u64,
        payload: Vec<u8>,
    },
    End {
        channel: ChannelWriter,
        seq: u64,
    },
    Grant {
        grants: ChannelGrants,
        items: u32,
        bytes: u64,
    },
}

/// A node whose use cases answer what a test programmed and remember what they were asked.
/// A cancel that started the call's attempt stopping: the answer the edge reads only the call id of.
pub(crate) fn cancel_stopping(call_id: CallId) -> CancelResult {
    CancelResult::Stopping {
        call_id,
        moved: cancel_moved(CallState::Running, None),
    }
}

/// A cancel that found the call finished with `outcome`.
pub(crate) fn cancel_finished(call_id: CallId, outcome: Outcome) -> CancelResult {
    CancelResult::Finished {
        call_id,
        moved: cancel_moved(CallState::Completed, Some(outcome.clone())),
        outcome,
    }
}

fn cancel_moved(state: CallState, outcome: Option<Outcome>) -> Moved {
    Moved {
        made: Made::Replay,
        call: CallMove {
            sampled: false,
            trace_id: None,
            led_to: LedTo::Nothing,
            op: "acme.orders.v1.Orders/Create"
                .parse()
                .expect("the sample op is an op id"),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: Ts::UNIX_EPOCH,
            left: state,
            entered: state,
            outcome,
        },
        attempts: Vec::new(),
    }
}

#[derive(Clone)]
pub(crate) struct FakeNode {
    programmed: Arc<Mutex<Programmed>>,
    asked: Arc<Mutex<Asked>>,
    drain: Arc<Drain>,
    stops: StopNotices,
    wakes: Arc<HandFedWakes>,
    asked_something: Arc<tokio::sync::Notify>,
    times_read: Arc<tokio::sync::watch::Sender<usize>>,
    keepalive_interval: Duration,
    claim_interval: Duration,
    waits: Waits,
    logged_user_attributes: Vec<String>,
    user_streams: crate::gateway::user_streams::UserStreams,
    first_reading: Arc<std::sync::OnceLock<tokio::time::Instant>>,
    writes_in_flight: Arc<std::sync::atomic::AtomicUsize>,
    sessions: OpenCount,
    seats: Arc<LocalSeats>,
}

impl Default for FakeNode {
    fn default() -> Self {
        Self {
            programmed: Arc::default(),
            asked: Arc::default(),
            drain: Arc::new(Drain::new()),
            stops: StopNotices::new(),
            wakes: Arc::new(HandFedWakes::new()),
            asked_something: Arc::new(tokio::sync::Notify::new()),
            times_read: Arc::new(tokio::sync::watch::channel(0).0),
            keepalive_interval: HousekeepingConfig::default()
                .invoke_keepalive_interval
                .as_duration(),
            claim_interval: HousekeepingConfig::default().poll_interval.as_duration(),
            waits: Waits::on_runtime(),
            logged_user_attributes: Vec::new(),
            user_streams: crate::gateway::user_streams::UserStreams::unbounded(),
            first_reading: Arc::default(),
            writes_in_flight: Arc::default(),
            sessions: OpenCount::default(),
            seats: LocalSeats::new(),
        }
    }
}

impl FakeNode {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// How many Sessions this node holds open.
    pub(crate) fn sessions_open(&self) -> i64 {
        self.sessions.current()
    }

    /// The reading the claims of this node are timed by: the runtime's time since this node's first reading,
    /// which a test on the paused runtime moves.
    fn runtime_reading(&self) -> Duration {
        self.first_reading
            .get_or_init(tokio::time::Instant::now)
            .elapsed()
    }

    /// A node whose open call streams carry a `Keepalive` every `interval`.
    pub(crate) fn keeping_alive_every(interval: Duration) -> Self {
        Self {
            keepalive_interval: interval,
            ..Self::default()
        }
    }

    /// A node that lets a user hold `cap` streams.
    pub(crate) fn capping_user_streams(cap: usize) -> Self {
        Self {
            user_streams: crate::gateway::user_streams::UserStreams::new(cap),
            ..Self::default()
        }
    }

    /// A node whose log lines of a call carry the attributes of its user that `names` name.
    pub(crate) fn logging_user_attributes(names: &[&str]) -> Self {
        Self {
            logged_user_attributes: names.iter().map(|name| (*name).to_owned()).collect(),
            ..Self::default()
        }
    }

    /// The interval at which this node's open call streams carry a `Keepalive`.
    pub(crate) fn keepalive_interval(&self) -> Duration {
        self.keepalive_interval
    }

    /// The next admission identifies [`calling_client`] as the caller.
    pub(crate) fn will_admit(&self, answer: Result<AdmittedCall, AdmissionError>) -> &Self {
        self.will_admit_for(calling_client(), answer)
    }

    /// The next admission identifies `caller` as the caller, whatever tokens the request carries.
    pub(crate) fn will_admit_for(
        &self,
        caller: Caller,
        answer: Result<AdmittedCall, AdmissionError>,
    ) -> &Self {
        self.programmed()
            .admits
            .push_back(answer.map(|admitted| (caller, admitted)));
        self
    }

    pub(crate) fn will_attach(&self, answer: Result<Attached, CallRefused>) -> &Self {
        self.programmed()
            .attaches
            .push_back(answer.map(|attached| (attached, None)));
        self
    }

    /// An attach whose call's record kept `trace`.
    pub(crate) fn will_attach_in(
        &self,
        trace: LogTrace,
        answer: Result<Attached, CallRefused>,
    ) -> &Self {
        self.programmed()
            .attaches
            .push_back(answer.map(|attached| (attached, Some(trace))));
        self
    }

    pub(crate) fn will_poll(&self, answer: Result<Waiting, CallRefused>) -> &Self {
        self.programmed().polls.push_back(answer);
        self
    }

    /// The next poll that also reads branches answers `answer`; one with nothing programmed answers the next
    /// programmed poll with no branch to send.
    pub(crate) fn will_poll_with_branches(&self, answer: Result<Polled, CallRefused>) -> &Self {
        self.programmed().branch_polls.push_back(answer);
        self
    }

    /// The next poll that reads the report alone answers `answer`; one with nothing programmed answers the next
    /// programmed poll with no branch to send.
    pub(crate) fn will_poll_with_progress(&self, answer: Result<Polled, CallRefused>) -> &Self {
        self.programmed().progress_polls.push_back(answer);
        self
    }

    pub(crate) fn will_cancel_by_key(
        &self,
        answer: Result<CancelResult, KeyCancelRefused>,
    ) -> &Self {
        self.programmed().key_cancels.push_back(answer);
        self
    }

    pub(crate) fn will_look_up_after_cancel(
        &self,
        answer: Result<CancelAnswer, CallRefused>,
    ) -> &Self {
        self.programmed().look_ups_after_cancel.push_back(answer);
        self
    }

    pub(crate) fn will_look_up(&self, answer: Result<CallLookup, CallRefused>) -> &Self {
        self.programmed().look_ups.push_back(answer);
        self
    }

    pub(crate) fn will_cancel(&self, answer: Result<CancelResult, CallRefused>) -> &Self {
        self.programmed().cancels.push_back(answer);
        self
    }

    pub(crate) fn will_authenticate(&self, answer: Result<SessionToken, Rejection>) -> &Self {
        self.programmed().authentications.push_back(answer);
        self
    }

    pub(crate) fn will_renew_token(&self, answer: Result<SessionToken, Unauthenticated>) -> &Self {
        self.programmed().token_renewals.push_back(answer);
        self
    }

    pub(crate) fn will_register(&self, answer: Result<Registered, RegisterError>) -> &Self {
        self.programmed().registers.push_back(answer);
        self
    }

    pub(crate) fn will_resume(&self, answer: Result<Resumed, RegisterError>) -> &Self {
        self.programmed().resumes.push_back(answer);
        self
    }

    pub(crate) fn will_deregister(&self, answer: Result<(), RegistrationError>) -> &Self {
        self.programmed().deregisters.push_back(answer);
        self
    }

    pub(crate) fn will_renew(
        &self,
        answer: Result<Vec<(RegId, LeaseState)>, BackendError>,
    ) -> &Self {
        self.programmed().renewals.push_back(answer);
        self
    }

    pub(crate) fn will_rebind(
        &self,
        answer: Result<Vec<(AttemptRef, AttemptState)>, BackendError>,
    ) -> &Self {
        self.programmed().rebindings.push_back(answer);
        self
    }

    pub(crate) fn will_stop(
        &self,
        answer: Result<Option<(AttemptRef, AttemptState)>, BackendError>,
    ) -> &Self {
        self.programmed().stops.push_back(answer);
        self
    }

    /// The next call a party waits on is watched through the returned handle, which announces its changes.
    pub(crate) fn will_watch(&self, call_id: CallId) -> CallChanges {
        let (changes, events) = tokio::sync::mpsc::unbounded_channel();
        self.programmed().watches.push_back(CallWatch::from_events(
            call_id,
            Box::pin(Announcements(events)),
        ));
        CallChanges(changes)
    }

    /// The registration `reg_id`, once the node accepts it, watches the queue of `group` for the op of the fake
    /// contract, and its reopen is answered with the feed the node's wakes give it: the returned handle queues a
    /// call, which the wakes hand to one registration of `group` that has credits, as a node would.
    pub(crate) fn will_watch_queues(&self, reg_id: RegId, group: &str) -> QueuedCalls {
        let calls = self.will_watch_closed_queues_of(reg_id, group);
        self.programmed().hub_fed.insert(reg_id);
        calls
    }

    /// The registration `reg_id`, once the node accepts it, has a queue watch whose subscription is closed: the
    /// Session asks to reopen it at its claim ticks.
    pub(crate) fn will_watch_closed_queues(&self, reg_id: RegId) -> &Self {
        let _calls = self.will_watch_closed_queues_of(reg_id, "orders");
        self
    }

    fn will_watch_closed_queues_of(&self, reg_id: RegId, group: &str) -> QueuedCalls {
        let op: OpId = "acme.orders.v1.Orders/Create".parse().expect("an op id");
        let group: GroupName = group.parse().expect("a group name");
        self.programmed()
            .watched
            .insert(reg_id, (group.clone(), op.clone()));
        QueuedCalls {
            wakes: Arc::clone(&self.wakes),
            op,
            group,
        }
    }

    /// Resolves once the node was asked to open `count` claimed invocations in all.
    pub(crate) async fn until_openings(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().opened.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            let opened = self.asked().opened.clone();
            panic!("the node was asked to open {count} invocations, but only {opened:?}");
        }
    }

    /// Resolves once the Session has claimed `count` times in all, for any registration: what it claimed
    /// through each is recorded in [`Asked::claimed`].
    pub(crate) async fn until_claims(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().claimed.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            let claimed = self.asked().claimed.clone();
            panic!("the Session made {count} claims, but made only {claimed:?}");
        }
    }

    /// Resolves once the Session has begun `count` claims in all that asked the Backend for invocations: the
    /// claims it began with nothing to ask are not counted. What each asked for is recorded in [`Asked::claims`].
    pub(crate) async fn until_claims_asking(&self, count: usize) {
        let asking = |asked: &Asked| -> Vec<PendingClaim> {
            asked
                .claims
                .iter()
                .filter_map(|(_reg_id, pending)| pending.clone())
                .collect()
        };
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if asking(&self.asked()).len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            let asked = asking(&self.asked());
            panic!(
                "the Session made {count} claims that asked for invocations, but only {asked:?}"
            );
        }
    }

    /// Resolves once the Session has booked the answers of `count` claims in all.
    pub(crate) async fn until_claims_booked(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().booked_claims >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            let booked = self.asked().booked_claims;
            panic!("the Session booked {count} claims, but only {booked}");
        }
    }

    /// Resolves once the Session has asked for the recording of `count` results in all.
    pub(crate) async fn until_completions(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().completed.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the Session asked for {count} recordings of a result, but for only {}",
                self.asked().completed.len()
            );
        }
    }

    /// Resolves once a reopen gave `reg_id` the feed of the node's wakes.
    pub(crate) async fn until_fed(&self, reg_id: RegId) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().fed.contains(&reg_id) {
                    return;
                }
                asked.await;
            }
        };
        assert!(
            tokio::time::timeout(Duration::from_secs(60), waiting)
                .await
                .is_ok(),
            "no reopen gave {reg_id} the feed of the node's wakes"
        );
    }

    /// What the next reopen of a queue watch answers; a reopen with nothing programmed is refused.
    pub(crate) fn will_reopen(&self, answer: Reopened) -> &Self {
        self.programmed().reopens.push_back(answer);
        self
    }

    /// The next `times` reopens of a queue watch panic once asked, as a task of the Session that failed would.
    pub(crate) fn will_panic_in_the_reopens(&self, times: usize) -> &Self {
        self.programmed().reopen_panics = times;
        self
    }

    /// Every reopen of a queue watch is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_reopens(&self) -> ReopenGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let mut programmed = self.programmed();
        programmed.reopen_gate = Some(Arc::clone(&gate));
        programmed.reopen_entered = Some(Arc::clone(&entered));
        ReopenGate { gate, entered }
    }

    /// Every watch of a call is held unopened until the returned gate lets one through.
    pub(crate) fn will_hold_the_watch(&self) -> WatchGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().watch_gate = Some(Arc::clone(&gate));
        WatchGate(gate)
    }

    /// Every authentication of a Session is held, once asked, until the returned gate lets one through: the
    /// node has read the `Hello` and has not yet answered it.
    pub(crate) fn will_hold_the_authentication(&self) -> AuthenticationGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        self.programmed().authentication_gate = Some((Arc::clone(&gate), Arc::clone(&entered)));
        AuthenticationGate { gate, entered }
    }

    /// Every claim is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_claims(&self) -> ClaimGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().claim_gate = Some(Arc::clone(&gate));
        ClaimGate(gate)
    }

    /// Every recording of a result is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_completions(&self) -> CompletionGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().completion_gate = Some(Arc::clone(&gate));
        CompletionGate(gate)
    }

    /// The next write into a channel is refused with `refused`, after the writes programmed before it.
    pub(crate) fn will_refuse_a_write(&self, refused: WriteRefused) -> &Self {
        self.programmed().write_answers.push_back(Err(refused));
        self
    }

    /// The next grant of credits comes back holding `kept`, which the next grant of the same stream must be given.
    pub(crate) fn will_keep_grants(&self, kept: ChannelGrants) -> &Self {
        self.programmed().grants_after.push_back(kept);
        self
    }

    /// Every read of a channel is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_reads(&self) -> ReadGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().read_gate = Some(Arc::clone(&gate));
        ReadGate(gate)
    }

    /// Every cancel of a call whose caller left is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_departed_cancels(&self) -> DepartedCancelGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().departed_cancel_gate = Some(Arc::clone(&gate));
        DepartedCancelGate(gate)
    }

    /// Every write into a channel is held, once asked, until the returned gate lets one through.
    pub(crate) fn will_hold_the_writes(&self) -> WriteGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().write_gate = Some(Arc::clone(&gate));
        WriteGate(gate)
    }

    /// The next read of a channel finds `batch`, after the reads programmed before it.
    pub(crate) fn will_read(&self, batch: Batch) -> &Self {
        self.programmed().reads.push_back(Ok(batch));
        self
    }

    /// The next `count` requests to interrupt a stream fail.
    pub(crate) fn will_fail_interrupts(&self, count: usize) -> &Self {
        self.programmed().interrupts_to_fail = count;
        self
    }

    /// The next read of a channel fails, after the reads programmed before it.
    pub(crate) fn will_fail_a_read(&self) -> &Self {
        self.programmed()
            .reads
            .push_back(Err(ReadFailed::from(BackendError::Invalid {
                detail: "the test's read failed".to_owned(),
            })));
        self
    }

    /// The next read of a grant finds `forward`, after the reads programmed before it.
    pub(crate) fn will_tell(&self, forward: Forward) -> &Self {
        self.programmed().tells.push_back(Ok(forward));
        self
    }

    /// Resolves once the node has been asked for `count` reads of channels in all.
    pub(crate) async fn until_reads(&self, count: usize) {
        self.until_asked("reads of channels", count, |asked| asked.read.len())
            .await;
    }

    /// Resolves once the node has been asked for `count` reads of grants in all.
    pub(crate) async fn until_tells(&self, count: usize) {
        self.until_asked("reads of grants", count, |asked| asked.told.len())
            .await;
    }

    async fn until_asked(&self, what: &str, count: usize, counted: impl Fn(&Asked) -> usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if counted(&self.asked()) >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the node was asked for {count} {what}, but for only {}",
                counted(&self.asked())
            );
        }
    }

    /// Resolves once the node has been asked for `count` writes into channels in all.
    pub(crate) async fn until_writes(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().written.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the node was asked for {count} writes, but for only {:?}",
                self.asked().written
            );
        }
    }

    /// Resolves once the node has been asked for `count` cancels of a call in all.
    pub(crate) async fn until_cancels(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().cancelled.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the node was asked for {count} cancels, but for only {:?}",
                self.asked().cancelled
            );
        }
    }

    /// The renewal of the leases every heartbeat asks the Backend is held, once asked, until the returned gate
    /// lets one through.
    pub(crate) fn will_hold_the_renewals(&self) -> HeartbeatGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().renewal_gate = Some(Arc::clone(&gate));
        HeartbeatGate(gate)
    }

    /// The pass of the attempts every heartbeat asks the Backend is held, once asked, until the returned gate
    /// lets one through.
    pub(crate) fn will_hold_the_heartbeats(&self) -> HeartbeatGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed().heartbeat_gate = Some(Arc::clone(&gate));
        HeartbeatGate(gate)
    }

    /// The next `times` recordings of a result panic once asked, as a step of the Session that failed would.
    pub(crate) fn will_panic_in_the_completions(&self, times: usize) -> &Self {
        self.programmed().completion_panics = times;
        self
    }

    /// Where the node's listener publishes the cancels of its attempts.
    pub(crate) fn stop_notices(&self) -> &StopNotices {
        &self.stops
    }

    /// From now on this node reads `now` when it tells what an attempt has left.
    pub(crate) fn will_read_the_time(&self, now: Ts) -> &Self {
        self.programmed().now = Some(now);
        self
    }

    /// Resolves once the node has read the time `times` times to tell what an attempt has left.
    pub(crate) async fn until_the_time_was_read(&self, times: usize) {
        let mut read = self.times_read.subscribe();
        within_real_time(
            "the node reading the time often enough",
            tokio::time::timeout(
                Duration::from_mins(5),
                read.wait_for(|reads| *reads >= times),
            ),
        )
        .await
        .expect("the node read the time often enough")
        .expect("the fixture holds its sender");
    }

    /// From now on this node cannot read Backend time when it tells what an attempt has left.
    pub(crate) fn will_not_read_the_time(&self) -> &Self {
        self.programmed().time_unreadable = true;
        self
    }

    pub(crate) fn will_claim(&self, answer: Result<Vec<Invocation>, RegistrationError>) -> &Self {
        let mut programmed = self.programmed();
        programmed.claims.push_back(answer);
        programmed.claims_stopped_at.push_back(None);
        drop(programmed);
        self
    }

    /// The next claim answers `invocations` and stops at the bound of what the Backend passes over, leaving
    /// `continuation` to go on from.
    pub(crate) fn will_claim_stopping_at(
        &self,
        invocations: Vec<Invocation>,
        continuation: &str,
    ) -> &Self {
        let mut programmed = self.programmed();
        programmed.claims.push_back(Ok(invocations));
        programmed.claims_stopped_at.push_back(Some(
            ClaimContinuation::try_from(continuation).expect("the test continuation is not empty"),
        ));
        drop(programmed);
        self
    }

    /// A node whose loops wait on `waits`.
    pub(crate) fn waiting_on(mut self, waits: Waits) -> Self {
        self.waits = waits;
        self
    }

    /// A node whose claim tick is `interval`.
    pub(crate) fn claiming_every(mut self, interval: Duration) -> Self {
        self.claim_interval = interval;
        self
    }

    /// The node declares `request` and `response` as the message types of `op`; an op it was told nothing of has
    /// none.
    pub(crate) fn will_declare_types(&self, op: &str, request: &str, response: &str) -> &Self {
        self.programmed().type_names.insert(
            op.parse().expect("an op id"),
            InvocationTypes {
                request: request.to_owned(),
                response: response.to_owned(),
            },
        );
        self
    }

    /// The node tells `stream` of the call `call_id`.
    pub(crate) fn will_declare_stream(&self, call_id: CallId, stream: InvocationStream) -> &Self {
        self.programmed().streams.insert(call_id, Ok(stream));
        self
    }

    /// The node opens the claimed invocation of the call `call_id` into `opened`, or cannot.
    pub(crate) fn will_open(
        &self,
        call_id: CallId,
        opened: Result<Invocation, NotDelivered>,
    ) -> &Self {
        self.programmed().openings.insert(call_id, opened);
        self
    }

    /// The opening of the claimed invocation of the call `call_id` waits, once asked, until the returned gate lets
    /// it through: the node waits for a key its provider cannot give yet.
    pub(crate) fn will_hold_the_opening_of(&self, call_id: CallId) -> OpeningGate {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.programmed()
            .opening_gates
            .insert(call_id, Arc::clone(&gate));
        OpeningGate(gate)
    }

    /// The node cannot read the streams of the call `call_id`.
    pub(crate) fn will_not_read_the_streams_of(&self, call_id: CallId) -> &Self {
        self.programmed()
            .streams
            .insert(call_id, Err(StreamRefusal));
        self
    }

    pub(crate) fn will_complete(&self, answer: Result<(), ResultRefused>) -> &Self {
        self.programmed().completions.push_back(answer);
        self
    }

    /// Answers every further poll of an attachment with the same wait.
    pub(crate) fn will_keep_waiting(&self, after: Duration, times: usize) -> &Self {
        for _ in 0..times {
            self.will_poll(Ok(Waiting::Poll { after }));
        }
        self
    }

    pub(crate) fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().expect("the fixture's lock holds")
    }

    pub(crate) fn drain(&self) {
        self.drain.start();
    }

    fn programmed(&self) -> MutexGuard<'_, Programmed> {
        self.programmed.lock().expect("the fixture's lock holds")
    }

    /// The Gateway service of this node, with a fake for every use case of the call lifecycle.
    pub(crate) fn service(&self) -> GatewayService {
        self.service_authenticating(authentication())
    }

    /// The Gateway service of this node, authenticating the callers of its Listener with `authentication`.
    pub(crate) fn service_authenticating(
        &self,
        authentication: CallerAuthentication,
    ) -> GatewayService {
        GatewayService {
            calls: self.use_cases(),
            responders: self.responder_use_cases(),
            authentication,
            drain: self.drain.signal(),
            stops: self.stops.clone(),
            sdks: support_window(),
            node_id: node_id(),
            keepalive_interval: self.keepalive_interval,
            claim_interval: self.claim_interval,
            waits: self.waits.clone(),
            logged_user_attributes: self.logged_user_attributes.clone(),
            user_streams: self.user_streams.clone(),
            seats: Arc::clone(&self.seats),
        }
    }

    /// The seats this node's Sessions take, which its dispatch would reserve from.
    pub(crate) fn seats(&self) -> &Arc<LocalSeats> {
        &self.seats
    }

    /// The responder use cases of this node. Each answers what the test programmed, except the two that
    /// read no Backend: a Session is authenticated by the fixtures' token and names the fixtures' instance.
    fn responder_use_cases(&self) -> ResponderUseCases {
        ResponderUseCases {
            terms: session_terms(),
            authenticate: self.authenticating(),
            instance: self.naming(),
            renew_token: self.renewing_token(),
            register: self.registering(),
            resume: self.resuming(),
            deregister: self.deregistering(),
            begin_heartbeat: self.beginning_heartbeats(),
            ask_to_renew: self.asking_to_renew(),
            ask_progress: self.asking_for_progress(),
            finish_heartbeat: Arc::new(|session, begun, asked| {
                ResponderSessions::finish_heartbeat(&mut session.registrations, begun, asked)
            }),
            stopped: self.stopping(),
            begin_claim: self.beginning_claims(),
            ask_claim: self.asking_for_claims(),
            finish_claim: self.finishing_claims(),
            types: self.declaring_types(),
            streams: self.declaring_streams(),
            open: self.opening(),
            time_left: self.telling_time_left(),
            record_result: self.recording_results(),
            book_result: self.booking_results(),
            reopen: self.reopening(),
            draw_report_id: Self::drawing_report_ids(),
            sessions: self.sessions.clone(),
        }
    }

    /// Draws the report ids 1, 2, 3 and so on, so that a test reads which report an entry carries.
    fn drawing_report_ids() -> DrawReportId {
        let drawn = Arc::new(AtomicU64::new(0));
        Arc::new(move || {
            let number = drawn.fetch_add(1, Ordering::SeqCst) + 1;
            ReportId::from_nonzero(NonZeroU64::new(number).unwrap_or(NonZeroU64::MIN))
        })
    }

    fn authenticating(&self) -> AuthenticateSession {
        let node = self.clone();
        Arc::new(move |token| {
            let node = node.clone();
            Box::pin(async move {
                let held = node.programmed().authentication_gate.clone();
                if let Some((gate, entered)) = held {
                    entered.notify_one();
                    gate.acquire()
                        .await
                        .expect("the gate stays open for the life of the node")
                        .forget();
                }
                node.asked().authenticated.push(token.unwrap_or_default());
                node.programmed()
                    .authentications
                    .pop_front()
                    .unwrap_or_else(|| Ok(session_token()))
            })
        })
    }

    fn naming(&self) -> NameInstance {
        let node = self.clone();
        Arc::new(move |token| {
            node.asked().named += 1;
            ResponderInstance::new(session_id(), token)
        })
    }

    fn renewing_token(&self) -> RenewSessionToken {
        let node = self.clone();
        Arc::new(move |_held, token| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().token_renewals.push(token);
                node.programmed()
                    .token_renewals
                    .pop_front()
                    .expect("the test programmed a token renewal")
            })
        })
    }

    /// Has the Session watch the queues of `reg_id` if the test said it does, enrolled among the node's wakes
    /// as a node enrolls a registration its Backend accepted.
    fn watch_queues_of(&self, session: &mut Session, reg_id: &RegId) {
        let watched = self.programmed().watched.remove(reg_id);
        if let Some((group, op)) = watched {
            let mut queues = self.wakes.watch(*reg_id, &group, &[op]);
            queues.enroll_in(self.wakes.wakes());
            session.registrations.watch_queues(reg_id, queues);
        }
    }

    fn registering(&self) -> RegisterUseCase {
        let node = self.clone();
        Arc::new(move |session, request| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().registered.push(request);
                node.asked()
                    .registered_sdks
                    .push(session.instance.sdk.clone());
                node.asked()
                    .registered_streams
                    .push(session.registrations.streams());
                let answer = node
                    .programmed()
                    .registers
                    .pop_front()
                    .expect("the test programmed a registration");
                let mut session = held(session, &answer);
                if let Ok(registration) = &answer {
                    node.watch_queues_of(&mut session, &registration.reg_id);
                }
                (session, answer)
            })
        })
    }

    fn resuming(&self) -> ResumeUseCase {
        let node = self.clone();
        Arc::new(move |session, request| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().resumed.push(request);
                node.asked()
                    .resumed_streams
                    .push(session.registrations.streams());
                let answer = node
                    .programmed()
                    .resumes
                    .pop_front()
                    .expect("the test programmed a resume");
                let mut session = resumed(session, &answer);
                if let Ok(rebound) = &answer {
                    for registration in rebound.registrations.iter().flatten() {
                        node.watch_queues_of(&mut session, &registration.reg_id);
                    }
                }
                (session, answer)
            })
        })
    }

    fn deregistering(&self) -> DeregisterUseCase {
        let node = self.clone();
        Arc::new(move |mut session, reg_id| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().deregistered.push(reg_id);
                let answer = node.programmed().deregisters.pop_front().unwrap_or(Ok(()));
                if answer.is_ok() {
                    let _released = session.registrations.release(&reg_id);
                }
                (session, answer)
            })
        })
    }

    fn beginning_heartbeats(&self) -> BeginHeartbeat {
        let node = self.clone();
        Arc::new(move |session, attempts| {
            node.asked().renewed += 1;
            node.asked().advertised.push(
                session
                    .registrations
                    .renewals()
                    .into_iter()
                    .map(|renewal| (renewal.reg_id, renewal.advertised_credits))
                    .collect(),
            );
            node.asked().rebound.push(attempts.clone());
            ResponderSessions::begin_heartbeat(
                &session.instance,
                &mut session.registrations,
                &attempts,
            )
        })
    }

    fn asking_to_renew(&self) -> AskToRenew {
        let node = self.clone();
        Arc::new(move |_begun| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().lease_renewals += 1;
                let gate = node.programmed().renewal_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                node.programmed()
                    .renewals
                    .pop_front()
                    .unwrap_or_else(|| Ok(Vec::new()))
            })
        })
    }

    fn asking_for_progress(&self) -> AskForProgress {
        let node = self.clone();
        Arc::new(move |begun| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().passes.push(begun.sent);
                let gate = node.programmed().heartbeat_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                node.programmed()
                    .rebindings
                    .pop_front()
                    .unwrap_or_else(|| Ok(Vec::new()))
            })
        })
    }

    fn polling_progress(&self) -> PollAttachmentWithProgress {
        let node = self.clone();
        Arc::new(move |attachment| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().progress_polled.push(attachment);
                let mut programmed = node.programmed();
                match programmed.progress_polls.pop_front() {
                    Some(answer) => answer,
                    None => programmed
                        .polls
                        .pop_front()
                        .expect("the test programmed a poll")
                        .map(waiting_only),
                }
            })
        })
    }

    fn attaching(&self) -> AttachToCall {
        let node = self.clone();
        Arc::new(move |party, call_id, timeout, expected_op, listener| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().listeners_of_named_calls.push(listener.name);
                node.asked().attached.push((
                    party.client.id.clone(),
                    call_id,
                    timeout,
                    expected_op,
                ));
                node.programmed()
                    .attaches
                    .pop_front()
                    .expect("the test programmed an attach")
            })
        })
    }

    fn watching(&self) -> WatchCall {
        let node = self.clone();
        Arc::new(move |call_id| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().watched.push(call_id);
                let gate = node.programmed().watch_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                node.programmed()
                    .watches
                    .pop_front()
                    .unwrap_or_else(|| CallWatch::unwatched(call_id))
            })
        })
    }

    fn stopping(&self) -> StoppedAttempt {
        let node = self.clone();
        Arc::new(move |session, attempt| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().stopped.push(attempt);
                let answer = node.programmed().stops.pop_front().unwrap_or(Ok(None));
                (session, answer)
            })
        })
    }

    fn beginning_claims(&self) -> BeginClaim {
        let node = self.clone();
        Arc::new(move |session, reg_id| {
            let given_up = session
                .registrations
                .give_up_stale_claims(&session.instance.session_id, node.runtime_reading());
            node.asked().given_up.extend(given_up);
            session
                .registrations
                .claim_began(&reg_id)
                .map_err(RegistrationError::from)?;
            let pending = session
                .registrations
                .pending_claim(&session.instance.session_id, &reg_id)
                .ok()
                .flatten();
            node.asked().claimed.push(reg_id);
            node.asked().claims.push((reg_id, pending.clone()));
            node.asked_something.notify_waiters();
            if pending.is_none() {
                session
                    .registrations
                    .claim_ended(&reg_id, ClaimOutcome::NotMade);
            }
            Ok(pending.map(|pending| BegunClaim {
                reg_id,
                session_id: session.instance.session_id.clone(),
                pending,
                began: node.runtime_reading(),
            }))
        })
    }

    fn asking_for_claims(&self) -> AskForClaim {
        let node = self.clone();
        Arc::new(move |begun| {
            let node = node.clone();
            Box::pin(async move {
                let gate = node.programmed().claim_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                let (answer, stopped_at) = {
                    let mut programmed = node.programmed();
                    (
                        programmed
                            .claims
                            .pop_front()
                            .unwrap_or_else(|| Ok(Vec::new())),
                        programmed.claims_stopped_at.pop_front().flatten(),
                    )
                };
                let answered = match answer {
                    Ok(invocations) => Ok(Claimed {
                        invocations: invocations
                            .into_iter()
                            .take(usize::try_from(begun.pending.max.get()).unwrap_or(usize::MAX))
                            .collect(),
                        continuation: stopped_at,
                        passed_over: false,
                    }),
                    Err(RegistrationError::Backend(error)) => Err(error),
                    Err(RegistrationError::UnknownRegistration(unknown)) => {
                        node.programmed().refused_claims.push_back(unknown);
                        Ok(Claimed::default())
                    }
                    Err(refused @ RegistrationError::ClaimInFlight { .. }) => {
                        panic!("the fake Backend does not answer {refused}")
                    }
                };
                (begun, answered)
            })
        })
    }

    /// What a claim books, which is the core's own rule: the fake only answers a claim the test said the core
    /// refuses.
    fn finishing_claims(&self) -> FinishClaim {
        let node = self.clone();
        Arc::new(move |session, begun, answered| {
            let booked = match node.programmed().refused_claims.pop_front() {
                Some(unknown) => Err(RegistrationError::UnknownRegistration(unknown)),
                None => {
                    ResponderSessions::finish_claim(&mut session.registrations, begun, answered)
                }
            };
            node.asked().booked_claims += 1;
            node.asked_something.notify_waiters();
            booked
        })
    }

    fn reopening(&self) -> ReopenQueueWatch {
        let node = self.clone();
        Arc::new(move |ticket, channels| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().reopened.push(channels);
                let (gate, entered) = {
                    let programmed = node.programmed();
                    (
                        programmed.reopen_gate.clone(),
                        programmed.reopen_entered.clone(),
                    )
                };
                if let Some(entered) = entered {
                    entered.notify_one();
                }
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                let panics = {
                    let mut programmed = node.programmed();
                    let panics = programmed.reopen_panics > 0;
                    programmed.reopen_panics = programmed.reopen_panics.saturating_sub(1);
                    panics
                };
                assert!(!panics, "the fake's reopen was told to panic");
                let programmed = node.programmed().reopens.pop_front();
                if let Some(answer) = programmed {
                    return answer;
                }
                let reg_id = ticket.reg_id();
                if !node.programmed().hub_fed.contains(&reg_id) {
                    return Err("the fake refuses the subscription".to_owned());
                }
                let feed = node.wakes.feed(ticket);
                if feed.is_ok() {
                    node.asked().fed.push(reg_id);
                    node.asked_something.notify_waiters();
                }
                feed
            })
        })
    }

    /// What an attempt has left on this node: the rule of the core, read at the instant the test set.
    fn telling_time_left(&self) -> TimeLeftOfInvocation {
        let node = self.clone();
        Arc::new(move |claimed| {
            node.times_read.send_modify(|reads| *reads += 1);
            let programmed = node.programmed();
            if programmed.time_unreadable {
                return None;
            }
            let now = programmed
                .now
                .unwrap_or_else(thirty_seconds_before_the_deadline);
            Some(time_left(claimed.deadline, claimed.attempt_deadline, now))
        })
    }

    fn declaring_types(&self) -> DeclareInvocationTypes {
        let node = self.clone();
        Arc::new(move |op, revision| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().typed.push((op.clone(), revision));
                node.programmed()
                    .type_names
                    .get(&op)
                    .cloned()
                    .unwrap_or_default()
            })
        })
    }

    fn opening(&self) -> OpenInvocation {
        let node = self.clone();
        Arc::new(move |claimed| {
            let node = node.clone();
            Box::pin(async move {
                let call_id = claimed.attempt_ref.call_id;
                node.asked().opened.push(call_id);
                node.asked_something.notify_waiters();
                let gate = node.programmed().opening_gates.get(&call_id).cloned();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                node.programmed()
                    .openings
                    .get(&call_id)
                    .cloned()
                    .unwrap_or(Ok(claimed))
            })
        })
    }

    fn declaring_streams(&self) -> DeclareInvocationStream {
        let node = self.clone();
        Arc::new(move |claimed| {
            let node = node.clone();
            Box::pin(async move {
                let call_id = claimed.attempt_ref.call_id;
                node.asked().streamed.push(call_id);
                match node.programmed().streams.get(&call_id) {
                    None => Ok(None),
                    Some(Ok(stream)) => Ok(Some(stream.clone())),
                    Some(Err(StreamRefusal)) => Err(StreamUnreadable::CallMissing { call_id }),
                }
            })
        })
    }

    fn booking_results(&self) -> BookResult {
        let node = self.clone();
        Arc::new(move |session, attempt, recorded| {
            node.asked().booked_results.push(attempt.clone());
            ResponderSessions::book_result(&mut session.registrations, attempt, recorded);
        })
    }

    fn recording_results(&self) -> RecordResult {
        let node = self.clone();
        Arc::new(move |_session_id, attempt, reported| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().completed.push((attempt.clone(), reported));
                node.asked_something.notify_waiters();
                let gate = node.programmed().completion_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                let panics = {
                    let mut programmed = node.programmed();
                    let panics = programmed.completion_panics > 0;
                    programmed.completion_panics = programmed.completion_panics.saturating_sub(1);
                    panics
                };
                assert!(!panics, "the fake's completion was told to panic");
                node.programmed()
                    .completions
                    .pop_front()
                    .expect("the test programmed a completion")
            })
        })
    }

    fn counting(&self) -> CountStreamItem {
        let node = self.clone();
        Arc::new(move |op, direction| {
            node.asked().counted.push((op.clone(), direction));
        })
    }

    fn ending_violating(&self) -> EndStreamViolating {
        let node = self.clone();
        Arc::new(move |call_id, outcome| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().ended_violating.push((call_id, outcome));
                node.asked_something.notify_waiters();
                Ok(())
            })
        })
    }

    /// Resolves once the node has been asked to end `count` streams for what their items did.
    pub(crate) async fn until_violations(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().ended_violating.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the node was asked to end {count} streams for their items, but only {:?}",
                self.asked().ended_violating
            );
        }
    }

    fn interrupting(&self) -> InterruptStream {
        let node = self.clone();
        Arc::new(move |call_id, detail_code| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().interrupted.push(call_id);
                node.asked().interrupt_details.push(detail_code);
                node.asked_something.notify_waiters();
                let failing = std::mem::take(&mut node.programmed().interrupts_to_fail);
                if failing > 0 {
                    node.programmed().interrupts_to_fail = failing - 1;
                    return Err(BackendError::Invalid {
                        detail: "the test's interruption failed".to_owned(),
                    });
                }
                Ok(())
            })
        })
    }

    /// Resolves once the node has been asked to interrupt `count` streams in all.
    pub(crate) async fn until_interrupts(&self, count: usize) {
        let waiting = async {
            loop {
                let asked = self.asked_something.notified();
                tokio::pin!(asked);
                asked.as_mut().enable();
                if self.asked().interrupted.len() >= count {
                    return;
                }
                asked.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(60), waiting)
            .await
            .is_err()
        {
            panic!(
                "the node was asked to interrupt {count} streams, but only {:?}",
                self.asked().interrupted
            );
        }
    }

    /// The writes into the channels of a call, which record what they were asked and answer as programmed.
    fn writing_channels(&self) -> (AppendItem, AppendEnd, GrantCredits) {
        let writing_items = self.clone();
        let writing_ends = self.clone();
        let granting = self.clone();
        let append_item: AppendItem = Arc::new(move |channel, seq, payload| {
            let node = writing_items.clone();
            Box::pin(async move {
                node.written(ChannelWrite::Item {
                    channel,
                    seq,
                    payload,
                })
                .await
            })
        });
        let append_end: AppendEnd = Arc::new(move |channel, seq| {
            let node = writing_ends.clone();
            Box::pin(async move { node.written(ChannelWrite::End { channel, seq }).await })
        });
        let grant_credits: GrantCredits = Arc::new(move |grants, items, bytes| {
            let node = granting.clone();
            Box::pin(async move {
                let answer = node
                    .written(ChannelWrite::Grant {
                        grants: grants.clone(),
                        items,
                        bytes,
                    })
                    .await;
                let kept = node.programmed().grants_after.pop_front();
                (kept.unwrap_or(grants), answer)
            })
        });
        (append_item, append_end, grant_credits)
    }

    /// The reads of channels and of grants, which record the reader they were asked for and find what was programmed.
    fn reading_channels(&self) -> (ReadStream, TellCredits) {
        let reading = self.clone();
        let telling = self.clone();
        let read_stream: ReadStream = Arc::new(move |reader| {
            let node = reading.clone();
            Box::pin(async move {
                node.asked().read.push(reader.clone());
                node.asked_something.notify_waiters();
                let gate = node.programmed().read_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                let found = node.programmed().reads.pop_front().unwrap_or_else(|| {
                    Ok(Batch {
                        entries: Vec::new(),
                        more: false,
                        gap: false,
                    })
                });
                (reader, found)
            })
        });
        let tell_credits: TellCredits = Arc::new(move |forwarder| {
            let node = telling.clone();
            Box::pin(async move {
                node.asked().told.push(forwarder.clone());
                node.asked_something.notify_waiters();
                let found = node.programmed().tells.pop_front().unwrap_or(Ok(Forward {
                    credits: None,
                    blocked: false,
                    closed: false,
                }));
                (forwarder, found)
            })
        });
        (read_stream, tell_credits)
    }

    /// Records a write the conversation asked for and answers it as programmed, once the gate lets it through.
    async fn written(&self, write: ChannelWrite) -> Result<(), WriteRefused> {
        use std::sync::atomic::Ordering;
        if self.writes_in_flight.fetch_add(1, Ordering::SeqCst) > 0 {
            self.asked().overlapped_writes += 1;
        }
        self.asked().written.push(write);
        self.asked_something.notify_waiters();
        let gate = self.programmed().write_gate.clone();
        if let Some(gate) = gate {
            gate.acquire().await.expect("the gate stays open").forget();
        }
        self.writes_in_flight.fetch_sub(1, Ordering::SeqCst);
        self.programmed()
            .write_answers
            .pop_front()
            .unwrap_or(Ok(()))
    }

    fn cancelling_on_listener(&self) -> RequestCancelOnListener {
        let node = self.clone();
        Arc::new(move |party, call_id, reason, listener| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().listeners_of_named_calls.push(listener.name);
                node.asked()
                    .cancelled
                    .push((party.client.id.clone(), call_id, reason));
                node.asked().cancelling_users.push(party.user.clone());
                node.asked_something.notify_waiters();
                node.programmed()
                    .cancels
                    .pop_front()
                    .expect("the test programmed a cancel")
            })
        })
    }

    fn looking_up_after_cancel(&self) -> LookUpAfterCancel {
        let node = self.clone();
        Arc::new(move |party, call_id, listener| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().listeners_of_named_calls.push(listener.name);
                node.asked()
                    .looked_up_after_cancel
                    .push((party.client.id.clone(), call_id));
                node.programmed()
                    .look_ups_after_cancel
                    .pop_front()
                    .expect("the test programmed a lookup after a cancel")
            })
        })
    }

    /// The cancel the call's own stream sends, with what its party is to the call.
    fn cancelling_from_stream(&self) -> RequestCancel {
        let node = self.clone();
        Arc::new(move |party, call_id, reason, role, _surface| {
            let node = node.clone();
            Box::pin(async move {
                node.asked()
                    .cancelled
                    .push((party.client.id.clone(), call_id, reason));
                node.asked().roles.push(role);
                node.asked().cancelling_users.push(party.user.clone());
                node.asked_something.notify_waiters();
                node.programmed()
                    .cancels
                    .pop_front()
                    .expect("the test programmed a cancel")
            })
        })
    }

    /// A cancel no cancel rule judged: recorded with the cancels, and told apart from them in
    /// [`Asked::unruled`].
    fn cancelling_unruled(&self) -> CancelUnruled {
        let node = self.clone();
        Arc::new(move |call_id, by, reason| {
            let node = node.clone();
            Box::pin(async move {
                node.asked().cancelled.push((by, call_id, reason));
                node.asked().unruled.push(call_id);
                node.asked_something.notify_waiters();
                let gate = node.programmed().departed_cancel_gate.clone();
                if let Some(gate) = gate {
                    gate.acquire().await.expect("the gate stays open").forget();
                }
                node.programmed()
                    .cancels
                    .pop_front()
                    .expect("the test programmed a cancel")
            })
        })
    }

    fn use_cases(&self) -> CallUseCases {
        let admitting = self.clone();
        let attaching = self.attaching();
        let polling = self.clone();
        let reading_branches = self.clone();
        let looking_up = self.clone();
        let cancelling_by_key = self.clone();
        let watching = self.watching();
        let (append_item, append_end, grant_credits) = self.writing_channels();
        let (read_stream, tell_credits) = self.reading_channels();
        CallUseCases {
            watch: watching,
            read_stream,
            tell_credits,
            interrupt_stream: self.interrupting(),
            end_stream_violating: self.ending_violating(),
            count_stream_item: self.counting(),
            append_item,
            append_end,
            grant_credits,
            admit: Arc::new(move |request| {
                let node = admitting.clone();
                Box::pin(async move {
                    node.asked().admitted.push(request);
                    node.programmed()
                        .admits
                        .pop_front()
                        .expect("the test programmed an admission")
                })
            }),
            attach: attaching,
            poll: Arc::new(move |attachment| {
                let node = polling.clone();
                Box::pin(async move {
                    node.asked().polled.push(attachment);
                    node.programmed()
                        .polls
                        .pop_front()
                        .expect("the test programmed a poll")
                })
            }),
            poll_branches: Arc::new(move |attachment, given| {
                let node = reading_branches.clone();
                Box::pin(async move {
                    node.asked().branch_polled.push((attachment, given));
                    let mut programmed = node.programmed();
                    match programmed.branch_polls.pop_front() {
                        Some(answer) => answer,
                        None => programmed
                            .polls
                            .pop_front()
                            .expect("the test programmed a poll")
                            .map(waiting_only),
                    }
                })
            }),
            poll_progress: self.polling_progress(),
            look_up: Arc::new(move |party, call_id, listener| {
                let node = looking_up.clone();
                Box::pin(async move {
                    node.asked().listeners_of_named_calls.push(listener.name);
                    node.asked()
                        .looked_up
                        .push((party.client.id.clone(), call_id));
                    node.programmed()
                        .look_ups
                        .pop_front()
                        .expect("the test programmed a lookup")
                })
            }),
            look_up_after_cancel: self.looking_up_after_cancel(),
            cancel: self.cancelling_from_stream(),
            cancel_unruled: self.cancelling_unruled(),
            cancel_on: self.cancelling_on_listener(),
            cancel_by_key: Arc::new(move |party, op, key, reason, listener| {
                let node = cancelling_by_key.clone();
                Box::pin(async move {
                    node.asked()
                        .cancelled_by_key
                        .push((party, listener.name, op, key, reason));
                    node.programmed()
                        .key_cancels
                        .pop_front()
                        .expect("the test programmed a cancel by key")
                })
            }),
        }
    }
}

/// The Session after a registration the core accepted, which holds it with no credits.
fn held(mut session: Session, answer: &Result<Registered, RegisterError>) -> Session {
    if let Ok(registration) = answer {
        session
            .registrations
            .hold(registration.reg_id, registration.capacity);
    }
    session
}

/// The Session after a resume, which holds every registration it re-bound.
fn resumed(mut session: Session, answer: &Result<Resumed, RegisterError>) -> Session {
    if let Ok(rebound) = answer {
        for registration in rebound.registrations.iter().flatten() {
            session
                .registrations
                .hold(registration.reg_id, registration.capacity);
        }
    }
    session
}

/// One `Session`: the frames the responder sends, and the frames the node answers with.
pub(crate) struct ResponderSession {
    client: FrameSink<SessionClientFrame>,
    server: Result<FrameStream<SessionServerFrame>, Status>,
}

/// Opens a Session of a supported SDK with `first` as its first client frame, leaving `pipelined` waiting
/// behind it as a responder that did not wait for its `Welcome` would.
pub(crate) async fn open_session(
    node: &FakeNode,
    first: SessionClientFrame,
    pipelined: &[SessionClientFrame],
) -> ResponderSession {
    let (client, frames) = frame_channel::<SessionClientFrame>();
    client.send(first).await.expect("the conversation reads");
    for frame in pipelined {
        client
            .send(frame.clone())
            .await
            .expect("the conversation reads");
    }
    let server = crate::gateway::session::serve(
        &node.service(),
        authenticated_client().await,
        supported_sdk(),
        Box::pin(frames),
    )
    .await;
    ResponderSession { client, server }
}

/// Opens a Session whose node has read the `Hello` and not yet opened the Session when `queued` is sent behind
/// it: the order a real connection cannot be made to take, because the node reads its first frame before any
/// other. The open is held until the frames are queued, and it has not ended before then.
pub(crate) async fn open_session_with_frames_queued_during_the_open(
    node: &FakeNode,
    queued: &[SessionClientFrame],
) -> ResponderSession {
    let gate = node.will_hold_the_authentication();
    let (client, frames) = frame_channel::<SessionClientFrame>();
    client.send(hello()).await.expect("the conversation reads");
    let service = node.service();
    let caller = authenticated_client().await;
    let opening = tokio::spawn(async move {
        crate::gateway::session::serve(&service, caller, supported_sdk(), Box::pin(frames)).await
    });
    gate.entered().await;
    assert!(
        !opening.is_finished(),
        "the open waits for the authentication the node was asked for"
    );
    for frame in queued {
        client
            .send(frame.clone())
            .await
            .expect("the conversation reads");
    }
    gate.open_one();
    let server = within_real_time("the session to be opened or refused", opening)
        .await
        .expect("the open ran to its end");
    ResponderSession { client, server }
}

/// Opens a Session whose stream breaks right behind its `Hello`, as a transport failure does.
pub(crate) async fn open_broken_session(node: &FakeNode, status: Status) -> ResponderSession {
    let (client, frames) = frame_channel::<SessionClientFrame>();
    client.send(hello()).await.expect("the conversation reads");
    client.fail(status).await;
    let server = crate::gateway::session::serve(
        &node.service(),
        authenticated_client().await,
        supported_sdk(),
        Box::pin(frames),
    )
    .await;
    ResponderSession { client, server }
}

/// The SDK metadata of a Session the support window admits.
pub(crate) fn supported_sdk() -> MetadataSdk {
    MetadataSdk {
        support: SdkSupport::Supported,
        named: Some(SDK_NAMED.parse().expect("an sdk")),
    }
}

impl ResponderSession {
    fn stream(&mut self) -> &mut FrameStream<SessionServerFrame> {
        self.server.as_mut().expect("the session was opened")
    }

    /// The next frame, which the node writes within the five minutes the paused clock lets pass.
    pub(crate) async fn next_frame(&mut self) -> SessionServerFrame {
        within_real_time(
            "the next frame of the node",
            tokio::time::timeout(Duration::from_mins(5), next_frame(self.stream())),
        )
        .await
        .expect("the node wrote a frame")
        .expect("a server frame")
        .expect("a frame, not a status")
    }

    /// The `Welcome` every open Session reads first.
    pub(crate) async fn welcome(&mut self) -> wire::Welcome {
        let Some(wire::session_server_frame::Frame::Welcome(welcome)) =
            self.next_frame().await.frame
        else {
            panic!("the first server frame of a session is its welcome");
        };
        welcome
    }

    /// The status the Session was closed with, after the frames it carried.
    pub(crate) async fn closed(&mut self) -> Status {
        loop {
            match next_frame(self.stream()).await {
                Some(Ok(_frame)) => {}
                Some(Err(status)) => return status,
                None => panic!("the session closed without a status"),
            }
        }
    }

    pub(crate) async fn ended(&mut self) -> bool {
        next_frame(self.stream()).await.is_none()
    }

    pub(crate) async fn send(&self, frame: SessionClientFrame) {
        self.client
            .send(frame)
            .await
            .expect("the conversation reads");
    }

    /// Stops sending, as a responder whose connection ends does.
    pub(crate) fn hang_up(&mut self) {
        let (client, _frames) = frame_channel::<SessionClientFrame>();
        self.client = client;
    }

    /// Stops reading, as a responder whose connection ends mid-stream does.
    pub(crate) fn stop_reading(&mut self) {
        self.server = Err(Status::cancelled("the test stopped reading"));
    }

    /// Breaks the stream the responder sends on, as a transport failure does.
    pub(crate) async fn break_stream(&self, status: Status) {
        self.client.fail(status).await;
    }

    pub(crate) fn refusal(self) -> Status {
        self.server.err().expect("the session was refused")
    }
}

/// How long a wait lasts on real time before the test fails: the failure bound that holds also where a task
/// never lets the paused clock move, which a `tokio::time::timeout` cannot end.
const REAL_TIME_FAILURE_BOUND: Duration = Duration::from_secs(60);

/// Waits for `wait`, and fails saying what it waited for if it takes longer than the failure bound of real time.
pub(crate) async fn within_real_time<T>(what: &str, wait: impl Future<Output = T>) -> T {
    within(REAL_TIME_FAILURE_BOUND, what, wait).await
}

async fn within<T>(bound: Duration, what: &str, wait: impl Future<Output = T>) -> T {
    let (watchdog, reached) = Watchdog::start(bound);
    let waited = tokio::select! {
        waited = wait => waited,
        _bound_reached = reached => panic!("{what} did not end within {bound:?} of real time"),
    };
    drop(watchdog);
    waited
}

/// A thread that says on a channel when `bound` of real time has passed, and ends at once when dropped, so a
/// wait that ends in time leaves no thread sleeping out the bound.
struct Watchdog {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watchdog {
    fn start(bound: Duration) -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let (expired, reached) = tokio::sync::oneshot::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            if released.recv_timeout(bound) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let _delivered = expired.send(());
            }
        });
        let watchdog = Self {
            release: Some(release),
            thread: Some(thread),
        };
        (watchdog, reached)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        drop(self.release.take());
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the watchdog thread does not panic");
        }
    }
}

/// Runs the test `body` on a thread of its own, on a runtime of its own with paused time, and fails the test if
/// it has not ended within the real-time failure bound. A conversation that spins without ever yielding holds
/// its thread for good, so the bound is kept by the thread that waits for it. The spinning thread is left to
/// end with the process.
pub(crate) fn within_real_time_on_a_thread_of_its_own<F>(what: &str, body: fn() -> F)
where
    F: Future<Output = ()> + 'static,
{
    let (ended, reached) = std::sync::mpsc::channel::<std::thread::Result<()>>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("a runtime is built");
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.block_on(body());
        }));
        let _sent = ended.send(outcome);
    });
    match reached.recv_timeout(REAL_TIME_FAILURE_BOUND) {
        Ok(Ok(())) => {}
        Ok(Err(panicked)) => std::panic::resume_unwind(panicked),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("{what} did not end within {REAL_TIME_FAILURE_BOUND:?} of real time")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("the thread of {what} ended without a result")
        }
    }
}

/// Waits until the conversation reading `client` has ended, which it does after it saw its caller gone. A
/// failure bound on real time, for a test that does not pause the clock.
pub(crate) async fn conversation_ended<T>(client: &FrameSink<T>) {
    tokio::time::timeout(Duration::from_secs(10), client.closed())
        .await
        .expect("the conversation ended once its caller was gone");
}

/// The code and the message a refusal carries.
pub(crate) fn refused(status: &Status) -> (Code, &str) {
    (status.code(), status.message())
}

/// What a test's logger wrote.
#[derive(Clone, Default)]
pub(crate) struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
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

impl tracing_subscriber::fmt::MakeWriter<'_> for Logs {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Logs {
    pub(crate) fn text(&self) -> String {
        let bytes = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Every line of the log that carries `message`, in the order written.
    pub(crate) fn lines_with(&self, message: &str) -> Vec<String> {
        self.text()
            .lines()
            .filter(|line| line.contains(message))
            .map(str::to_owned)
            .collect()
    }

    /// The line of the log that carries `message`.
    pub(crate) fn line_with(&self, message: &str) -> Option<String> {
        self.text()
            .lines()
            .find(|line| line.contains(message))
            .map(str::to_owned)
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

/// A logger that writes every event of every level into the returned buffer, for the thread that holds the
/// guard: the one thread a `current_thread` test runs all its tasks on, the ones it spawns included.
pub(crate) fn capturing_logs() -> (Logs, tracing::subscriber::DefaultGuard) {
    enable_every_callsite_for_every_thread();
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (logs, tracing::subscriber::set_default(subscriber))
}

/// How many frames a stream may still carry before the test gives up on its end.
const FRAMES_BEFORE_THE_END: usize = 64;

/// Reads `frames` to the end of the stream, which fails the test, saying what the last frame was, where more
/// than [`FRAMES_BEFORE_THE_END`] arrive first.
pub(crate) async fn until_the_stream_ends<T: std::fmt::Debug>(
    frames: &mut FrameStream<T>,
) -> Vec<Result<T, Status>> {
    let mut read = Vec::new();
    for _ in 0..FRAMES_BEFORE_THE_END {
        match within_real_time("the next frame of the stream", next_frame(frames)).await {
            None => return read,
            Some(frame) => read.push(frame),
        }
    }
    panic!("the stream did not end within {FRAMES_BEFORE_THE_END} frames; the last were {read:?}");
}

/// Lets the watches a test held open, one at a time.
pub(crate) struct WatchGate(Arc<tokio::sync::Semaphore>);

impl WatchGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the opening a test held, once.
pub(crate) struct OpeningGate(Arc<tokio::sync::Semaphore>);

impl OpeningGate {
    pub(crate) fn open(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the claims a test held open, one at a time.
pub(crate) struct ClaimGate(Arc<tokio::sync::Semaphore>);

impl ClaimGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the heartbeats a test held open, one at a time.
pub(crate) struct HeartbeatGate(Arc<tokio::sync::Semaphore>);

impl HeartbeatGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the recordings of a result a test held open, one at a time.
pub(crate) struct CompletionGate(Arc<tokio::sync::Semaphore>);

impl CompletionGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the reads of a channel a test held open through, one at a time.
pub(crate) struct ReadGate(Arc<tokio::sync::Semaphore>);

impl ReadGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the cancels of calls whose caller left, which a test held, through one at a time.
pub(crate) struct DepartedCancelGate(Arc<tokio::sync::Semaphore>);

impl DepartedCancelGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the writes into a channel a test held open, one at a time.
pub(crate) struct WriteGate(Arc<tokio::sync::Semaphore>);

impl WriteGate {
    pub(crate) fn open_one(&self) {
        self.0.add_permits(1);
    }
}

/// Lets the authentications of a Session a test held open through one at a time, and says when one was asked.
pub(crate) struct AuthenticationGate {
    gate: Arc<tokio::sync::Semaphore>,
    entered: Arc<tokio::sync::Notify>,
}

impl AuthenticationGate {
    pub(crate) fn open_one(&self) {
        self.gate.add_permits(1);
    }

    /// Ready once the node has read a `Hello` and asked to authenticate it.
    pub(crate) async fn entered(&self) {
        within_real_time(
            "the node to ask for the authentication of the hello",
            self.entered.notified(),
        )
        .await;
    }
}

/// Lets the reopens of a queue watch a test held open, one at a time, and says when one was asked.
pub(crate) struct ReopenGate {
    gate: Arc<tokio::sync::Semaphore>,
    entered: Arc<tokio::sync::Notify>,
}

impl ReopenGate {
    pub(crate) fn open_one(&self) {
        self.gate.add_permits(1);
    }

    /// Ready once a reopen was asked for.
    pub(crate) async fn entered(&self) {
        self.entered.notified().await;
    }
}

/// The changes of one call a test announces to the party waiting on it.
pub(crate) struct CallChanges(
    tokio::sync::mpsc::UnboundedSender<ostrel_core::attachments::BackendEvent>,
);

impl CallChanges {
    /// An entry was taken into a stream channel of the call.
    pub(crate) fn stream_active(&self, call_id: CallId) {
        self.0
            .send(ostrel_core::attachments::BackendEvent::StreamActivity {
                stream: ostrel_core::attachments::BackendStreamRef {
                    call_id,
                    direction: ostrel_core::attachments::BackendStreamDirection::Down,
                },
            })
            .expect("the party is still watching");
    }

    /// Whether the party still holds the watch these changes are announced to.
    pub(crate) fn is_watching(&self) -> bool {
        !self.0.is_closed()
    }

    pub(crate) fn changed(&self, call_id: CallId) {
        self.0
            .send(ostrel_core::attachments::BackendEvent::CallChanged {
                call_id,
                state: ostrel_core::attachments::BackendCallState::Completed,
            })
            .expect("the party is still watching");
    }
}

struct Announcements(tokio::sync::mpsc::UnboundedReceiver<ostrel_core::attachments::BackendEvent>);

impl futures_core::Stream for Announcements {
    type Item = ostrel_core::attachments::BackendEvent;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(context)
    }
}

/// The calls a test queues in the queue of one group of the fake node.
pub(crate) struct QueuedCalls {
    wakes: Arc<HandFedWakes>,
    op: OpId,
    group: GroupName,
}

impl QueuedCalls {
    /// A call was queued for the group: the node's wakes hand it to one registration that has credits.
    pub(crate) fn queue(&self) {
        self.wakes.enqueue(&self.op, &self.group);
    }
}

/// A subscription that is open and never has a notification.
pub(crate) struct Quiet;

impl futures_core::Stream for Quiet {
    type Item = ostrel_core::responders::BackendEvent;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::task::Poll::Pending
    }
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// The judge of the items of a stream whose message is `Item { string id = 1; }`: at most `max_item_bytes` bytes
/// each, `max_items` in all, `taken` of them counted already; they are not validated beyond decoding.
pub(crate) fn item_judge(
    sender: ostrel_core::stream_items::Sender,
    max_item_bytes: u64,
    max_items: Option<u64>,
    taken: u64,
) -> ostrel_core::stream_items::ItemJudge {
    use prost_types::{
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
        field_descriptor_proto::{Label, Type},
    };
    let message = DescriptorProto {
        name: Some("Item".to_owned()),
        field: vec![FieldDescriptorProto {
            name: Some("id".to_owned()),
            number: Some(1),
            label: Some(Label::Optional.into()),
            r#type: Some(Type::String.into()),
            json_name: Some("id".to_owned()),
            ..FieldDescriptorProto::default()
        }],
        ..DescriptorProto::default()
    };
    let file = FileDescriptorProto {
        name: Some("items.proto".to_owned()),
        package: Some("items.v1".to_owned()),
        message_type: vec![message],
        syntax: Some("proto3".to_owned()),
        ..FileDescriptorProto::default()
    };
    let pool = prost_reflect::DescriptorPool::from_file_descriptor_set(FileDescriptorSet {
        file: vec![file],
    })
    .expect("the descriptor set is valid");
    let schema = ostrel_registry::schema_validation::PayloadSchema::new(
        pool.get_message_by_name("items.v1.Item")
            .expect("Item is declared"),
    )
    .expect("the schema is built");
    ostrel_core::stream_items::ItemJudge::new(
        ostrel_core::stream_items::ItemRules {
            max_item_bytes,
            max_items,
            validate: false,
            schema,
        },
        sender,
        taken,
    )
}

/// An encoded `Item` whose id is `id`.
pub(crate) fn encoded_item(id: &str) -> Vec<u8> {
    let mut encoded = vec![0x0a, u8::try_from(id.len()).expect("a short id")];
    encoded.extend_from_slice(id.as_bytes());
    encoded
}
