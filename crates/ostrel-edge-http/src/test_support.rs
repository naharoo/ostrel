//! The node an edge unit test serves with: a client auth with fixed Clients, a listener, the clock their tokens
//! are read against, and an admission that answers what the test programmed and remembers what it was asked.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, Response};
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{ClientSecret, TokenEndpointLimits, TokenRequest};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CorsConfig, HostPort, HttpListenerConfig, KeepaliveConfig, ListenerConfig,
    ListenerKind, TenancyConfig,
};
use ostrel_core::admission::authentication::CallerAuthentication;
use ostrel_core::admission::caller::{Caller, CallerAuth};
use ostrel_core::admission::rejection::AdmissionError;
use ostrel_core::admission::{AdmissionRequest, AdmittedCall, GroupLimits};
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use ostrel_core::call_use_cases::Admit;
use ostrel_core::dispatch::{DispatchPlan, GroupSelection};
use ostrel_core::waits::Wait;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::{NodeId, Ts};
use tower::ServiceExt as _;

use crate::cors::Cors;
use crate::edge::{AcceptedCall, CallResponses, EdgeSettings, HttpEdge, ResourceRequest, Served};
use ostrel_auth::oauth_fixture::{NOW, at, client_auth};

pub(crate) const CLIENT: &str = "legacy-batch";
const SECRET: &str = "s3cr3t";
pub(crate) const SITE: &str = "https://app.acme.com";
pub(crate) const MAX_BODY: usize = 64;
/// The longest a request body may take, distinct from every other duration of a test.
pub(crate) const BODY_READ_TIMEOUT: Duration = Duration::from_secs(13);
/// How many event streams a user may hold where a test does not say.
const EVENT_STREAMS_PER_USER: usize = 1_000;

pub(crate) fn listener(require_client_auth: bool) -> ListenerConfig {
    ListenerConfig {
        name: "public".to_owned(),
        kind: ListenerKind::Http,
        bind: HostPort::all_interfaces(7701),
        tls: None,
        expose: vec!["public".to_owned()],
        require_client_auth,
        accept_user_auth: true,
        serve_oauth: None,
        max_connections: 10_000,
        max_concurrent_streams_per_connection: 1_000,
        max_streams_per_user: 64,
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        max_message_bytes: ostrel_config::ByteSize::from_mib(32),
        http: Some(HttpListenerConfig::default()),
    }
}

fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    )
}

fn caller_auth() -> CallerAuth {
    let cel = cel_compiler();
    CallerAuth::new(
        Arc::new(client_auth()),
        TenantExpression::compile(&cel, &TenancyConfig::default()).expect("the tenancy compiles"),
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())
            .expect("the default authz rules compile"),
        ostrel_auth::user_auth::RefusalLog::silent(),
    )
}

/// The user auth that trusts the issuer of the fixtures' tokens, so a fixture token is also a user token.
fn trusting_the_fixture_issuer() -> Arc<ostrel_auth::user_auth::UserAuth> {
    let issuer = ostrel_config::TokenIssuer {
        name: "idp".to_owned(),
        issuer: ostrel_auth::oauth_fixture::ISSUER.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-prod".to_owned()],
        algorithms: vec![ostrel_config::SigningAlgorithm::Es256],
        clock_skew: ostrel_config::ConfigDuration::from_secs(30),
        attributes: [(
            "subject".to_owned(),
            ostrel_config::CelExpression::new("claims.sub"),
        )]
        .into(),
        required_attributes: vec!["subject".to_owned()],
    };
    let keys =
        ostrel_auth::jwt::KeySet::from_jwks_document(client_auth().jwks().to_string().as_bytes())
            .expect("the fixture's signing keys publish a key set");
    let fetch: ostrel_auth::client::FetchKeySet = Arc::new(move || {
        let keys = keys.clone();
        Box::pin(async move { Ok(keys) })
    });
    Arc::new(ostrel_auth::user_auth::UserAuth::verified(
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
        ostrel_auth::user_auth::RefusalLog::silent(),
    ))
}

/// An access token of [`CLIENT`], which on a listener that trusts the fixture issuer is also a user token.
pub(crate) async fn access_token() -> String {
    client_auth()
        .issue_token(
            &TokenRequest {
                grant_type: Some("client_credentials".to_owned()),
                scope: None,
                client_id: Some(CLIENT.to_owned()),
                client_secret: Some(ClientSecret::new(SECRET.to_owned())),
                client_assertion_type: None,
                client_assertion: None,
                basic_credentials: None,
            },
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .expect("the fixture's Client gets a token")
        .token
        .expose()
        .to_owned()
}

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

pub(crate) fn admitted_call() -> AdmittedCall {
    AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id: CallId::generate(),
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: 3,
        admitted_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        deadline: Ts::try_from(1_800_000_030_000_000).expect("an instant"),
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

/// What the admission answers a call with.
pub(crate) type Admission = Result<(Caller, AdmittedCall), AdmissionError>;

/// What the edge asked of the parts it leaves to others.
#[derive(Default)]
pub(crate) struct Asked {
    pub admitted: Vec<AdmissionRequest>,
    pub responded: Vec<AcceptedCall>,
    pub resources: Vec<ResourceRequest>,
}

/// A node that answers each admission with what the test programmed, and each seam with a fixed response.
#[derive(Clone, Default)]
pub(crate) struct Node {
    asked: Arc<Mutex<Asked>>,
    admits: Arc<Mutex<VecDeque<Admission>>>,
    body_limit: Option<usize>,
    event_streams_per_user: Option<usize>,
    body_read: Option<Wait>,
    failures: AuthFailures,
}

impl Node {
    /// The credentials this node's edge refused, by surface and reason.
    pub(crate) fn refused(&self, reason: AuthFailureReason) -> u64 {
        self.failures.total(AuthSurface::Http, reason)
    }

    /// This node, whose listener takes bodies of up to `bytes` rather than [`MAX_BODY`].
    pub(crate) fn with_body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = Some(bytes);
        self
    }

    /// This node, whose listener lets a user hold `streams` event streams rather than a thousand.
    pub(crate) fn with_event_streams_per_user(mut self, streams: usize) -> Self {
        self.event_streams_per_user = Some(streams);
        self
    }

    /// This node, whose request bodies wait for their time on `wait` rather than on the runtime's timer.
    pub(crate) fn with_body_read_on(mut self, wait: Wait) -> Self {
        self.body_read = Some(wait);
        self
    }

    pub(crate) fn programmed(self, answer: Admission) -> Self {
        self.admits.lock().unwrap().push_back(answer);
        self
    }

    pub(crate) fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.asked.lock().unwrap()
    }

    fn admit(&self) -> Admit {
        let node = self.clone();
        Arc::new(move |request| {
            let node = node.clone();
            Box::pin(async move {
                node.asked.lock().unwrap().admitted.push(request);
                node.admits
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Ok((calling_client(), admitted_call())))
            })
        })
    }

    pub(crate) fn router(&self, require_client_auth: bool, cors: bool) -> Router {
        self.router_answering(Arc::new(self.clone()), require_client_auth, cors)
    }

    /// The router of an edge whose accepted calls and call resources are answered by `responses`.
    pub(crate) fn router_answering(
        &self,
        responses: Arc<dyn CallResponses>,
        require_client_auth: bool,
        cors: bool,
    ) -> Router {
        let authentication = CallerAuthentication::new(
            listener(require_client_auth),
            caller_auth().with_user_auth(trusting_the_fixture_issuer()),
            Arc::new(|| at(NOW)),
        )
        .counting(self.failures.clone());
        let cors = cors.then(|| {
            Cors::new(
                &CorsConfig {
                    allowed_origins: vec![SITE.to_owned()],
                    max_age: None,
                },
                &["x-acme-".to_owned()],
            )
        });
        HttpEdge::new(
            self.admit(),
            authentication,
            EdgeSettings {
                node_id: "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
                    .parse::<NodeId>()
                    .expect("a node id"),
                max_body_bytes: self.body_limit.unwrap_or(MAX_BODY),
                max_event_streams_per_user: self
                    .event_streams_per_user
                    .unwrap_or(EVENT_STREAMS_PER_USER),
                body_read_timeout: BODY_READ_TIMEOUT,
                body_read: self.body_read.clone().unwrap_or_else(Wait::on_runtime),
                allowed_prefixes: vec!["x-acme-".to_owned()],
                cors,
            },
            responses,
        )
        .router()
    }
}

impl CallResponses for Node {
    fn respond(&self, call: AcceptedCall) -> Served {
        let call_id = call.admitted.call_id;
        self.asked.lock().unwrap().responded.push(call);
        Box::pin(async move {
            Response::builder()
                .status(200)
                .header("x-test-answer", call_id.to_string())
                .body(Body::empty())
                .expect("a response")
        })
    }

    fn resource(&self, request: ResourceRequest) -> Served {
        self.asked.lock().unwrap().resources.push(request);
        Box::pin(async {
            Response::builder()
                .status(200)
                .header("x-test-answer", "resource")
                .body(Body::empty())
                .expect("a response")
        })
    }
}

/// A request to `path` with the given headers and body.
pub(crate) fn request(
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(Body::from(body.to_vec())).expect("a request")
}

/// A request whose body arrives as the given chunks, the last of which may be the failure of the connection
/// that carried it.
pub(crate) fn streamed(
    path: &str,
    headers: &[(&str, &str)],
    chunks: Vec<Result<&'static [u8], std::io::Error>>,
) -> Request<Body> {
    let mut request = Request::builder().method(Method::POST).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let chunks = chunks
        .into_iter()
        .map(|chunk| chunk.map(axum::body::Bytes::from_static));
    request
        .body(Body::from_stream(futures_util::stream::iter(chunks)))
        .expect("a request")
}

/// A request whose body delivers `chunks` and then stalls for ever: a caller that stopped sending.
pub(crate) fn stalled_after(
    path: &str,
    headers: &[(&str, &str)],
    chunks: Vec<&'static [u8]>,
) -> Request<Body> {
    use futures_util::StreamExt as _;
    let mut request = Request::builder().method(Method::POST).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let chunks = chunks
        .into_iter()
        .map(|chunk| Ok::<_, std::io::Error>(axum::body::Bytes::from_static(chunk)));
    request
        .body(Body::from_stream(
            futures_util::stream::iter(chunks).chain(futures_util::stream::pending()),
        ))
        .expect("a request")
}

pub(crate) async fn send(router: &Router, request: Request<Body>) -> Response<Body> {
    router
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

pub(crate) async fn json_of(response: Response<Body>) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    serde_json::from_slice(&bytes).expect("a JSON body")
}

pub(crate) fn header(response: &Response<Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().expect("text").to_owned())
}
