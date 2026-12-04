//! The node a gateway unit test serves with: a client auth with fixed Clients, the Listener they reach it
//! on, the clock their tokens are read against, and a use case of the call lifecycle for each one that
//! answers what the test programmed and remembers what it was asked.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{ClientSecret, TokenEndpointLimits, TokenRequest};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CelLimitsConfig, HostPort, HousekeepingConfig, KeepaliveConfig, ListenerConfig,
    ListenerKind, SdkConfig, TenancyConfig,
};
use ostrel_core::admission::caller::{Caller, CallerAuth};
use ostrel_core::admission::rejection::AdmissionError;
use ostrel_core::admission::{AdmissionRequest, AdmittedCall};
use ostrel_core::attachments::{Attached, Attachment, CallLookup, CallRefused, Waiting};
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_core::dispatch::GroupSelection;
use ostrel_core::sdk_support::SupportWindow;
use ostrel_proto::identifiers::{CallId, NodeId, Ts};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use tonic::metadata::MetadataMap;

use crate::WallClock;
use crate::gateway::GatewayService;
use crate::gateway::authentication::{AuthenticatedCaller, CallerAuthentication};
use crate::gateway::drain::Drain;
use crate::gateway::use_cases::CallUseCases;
use crate::oauth::test_support::{NOW, at, client_auth};

/// The Client every fixture authenticates as.
pub(crate) const CLIENT: &str = "legacy-batch";
/// Its secret in the fixture's client registry.
const SECRET: &str = "s3cr3t";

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
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        http: None,
    }
}

fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::try_from(&CelLimitsConfig::default()).expect("the default limits hold"),
    )
}

pub(crate) fn caller_auth() -> CallerAuth {
    let cel = cel_compiler();
    CallerAuth::new(
        Arc::new(client_auth()),
        TenantExpression::compile(&cel, &TenancyConfig::default()).expect("the tenancy compiles"),
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())
            .expect("the default authz rules compile"),
    )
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
    SupportWindow::new(
        "1.9.0".parse().expect("a version"),
        &SdkConfig::default(),
    )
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

/// [`CLIENT`] as the party of a call.
pub(crate) fn calling_client() -> Caller {
    Caller {
        client: ClientIdentity {
            id: CLIENT.to_owned(),
            labels: BTreeMap::new(),
        },
        user: Attributes::default(),
        tenant: String::new(),
    }
}

/// An instant 30 seconds into the fixtures' Backend time.
pub(crate) fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
}

/// A call the admission admitted, with the policy of the fixtures.
pub(crate) fn admitted_call(call_id: CallId) -> AdmittedCall {
    AdmittedCall {
        call_id,
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: 3,
        admitted_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        deadline: deadline(),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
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

/// What the fake use cases answer, in the order they are asked.
#[derive(Default)]
struct Programmed {
    admits: VecDeque<Result<AdmittedCall, AdmissionError>>,
    attaches: VecDeque<Result<Attached, CallRefused>>,
    polls: VecDeque<Result<Waiting, CallRefused>>,
    look_ups: VecDeque<Result<CallLookup, CallRefused>>,
    cancels: VecDeque<Result<CancelResult, CallRefused>>,
}

/// What the fake use cases were asked, in the order they were asked.
#[derive(Default)]
pub(crate) struct Asked {
    pub(crate) admitted: Vec<AdmissionRequest>,
    pub(crate) attached: Vec<(String, CallId, Option<Duration>)>,
    pub(crate) polled: Vec<Attachment>,
    pub(crate) looked_up: Vec<(String, CallId)>,
    pub(crate) cancelled: Vec<(String, CallId, CancelReason)>,
}

/// A node whose use cases answer what a test programmed and remember what they were asked.
#[derive(Clone)]
pub(crate) struct FakeNode {
    programmed: Arc<Mutex<Programmed>>,
    asked: Arc<Mutex<Asked>>,
    drain: Arc<Drain>,
    keepalive_interval: Duration,
}

impl Default for FakeNode {
    fn default() -> Self {
        Self {
            programmed: Arc::default(),
            asked: Arc::default(),
            drain: Arc::new(Drain::new()),
            keepalive_interval: HousekeepingConfig::default()
                .invoke_keepalive_interval
                .as_duration(),
        }
    }
}

impl FakeNode {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A node whose open call streams carry a `Keepalive` every `interval`.
    pub(crate) fn keeping_alive_every(interval: Duration) -> Self {
        Self {
            keepalive_interval: interval,
            ..Self::default()
        }
    }

    pub(crate) fn will_admit(&self, answer: Result<AdmittedCall, AdmissionError>) -> &Self {
        self.programmed().admits.push_back(answer);
        self
    }

    pub(crate) fn will_attach(&self, answer: Result<Attached, CallRefused>) -> &Self {
        self.programmed().attaches.push_back(answer);
        self
    }

    pub(crate) fn will_poll(&self, answer: Result<Waiting, CallRefused>) -> &Self {
        self.programmed().polls.push_back(answer);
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
        GatewayService {
            calls: self.use_cases(),
            authentication: CallerAuthentication::new(listener(), caller_auth(), fixed_clock()),
            drain: self.drain.signal(),
            sdks: support_window(),
            node_id: node_id(),
            keepalive_interval: self.keepalive_interval,
        }
    }

    fn use_cases(&self) -> CallUseCases {
        let admitting = self.clone();
        let attaching = self.clone();
        let polling = self.clone();
        let looking_up = self.clone();
        let cancelling = self.clone();
        CallUseCases {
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
            attach: Arc::new(move |party, call_id, timeout| {
                let node = attaching.clone();
                Box::pin(async move {
                    node.asked()
                        .attached
                        .push((party.client.id.clone(), call_id, timeout));
                    node.programmed()
                        .attaches
                        .pop_front()
                        .expect("the test programmed an attach")
                })
            }),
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
            look_up: Arc::new(move |party, call_id| {
                let node = looking_up.clone();
                Box::pin(async move {
                    node.asked()
                        .looked_up
                        .push((party.client.id.clone(), call_id));
                    node.programmed()
                        .look_ups
                        .pop_front()
                        .expect("the test programmed a lookup")
                })
            }),
            cancel: Arc::new(move |party, call_id, reason| {
                let node = cancelling.clone();
                Box::pin(async move {
                    node.asked()
                        .cancelled
                        .push((party.client.id.clone(), call_id, reason));
                    node.programmed()
                        .cancels
                        .pop_front()
                        .expect("the test programmed a cancel")
                })
            }),
        }
    }
}
