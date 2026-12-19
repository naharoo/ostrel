use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::Attributes;
use ostrel_auth::cel::{CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{
    AccessTokenSettings, AccessTokens, ClientAuth, ClientRegistry, Federation, JwksRefreshPolicy,
    SigningKeySet,
};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_backend::types::{Invocation, RevisionNumber};
use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::{
    AuthzDefaults, ClientAuthConfig, ClusterConfig, ConfigDuration, ListenerKind, SecretRef,
    SecretSource, TenancyConfig,
};
use ostrel_core::admission::caller::{Caller, CallerAuth};
use ostrel_core::admission::caller_options::CallOptions;
use ostrel_core::admission::rejection::Rejection;
use ostrel_core::admission::{AdmissionRequest, PayloadForm};
use ostrel_core::attachments::CallRefused;
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use ostrel_core::call_authz::CallAuthz;
use ostrel_core::cancellation::CallRole;
use ostrel_core::cancellation::CancelReason;
use ostrel_core::cancellation::CancelResult;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::node_clock::NodeClock;
use ostrel_core::payload_seal::PayloadSeal;
use ostrel_core::responders::{AskedHeartbeat, SessionRegistrations, SessionToken};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::op_policy::ClusterPolicy;
use ostrel_values::{NodeId, Ts};

use ostrel_core::open_count::OpenCount;

use super::*;

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

const CONFIG: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
";

fn listener() -> ostrel_config::ListenerConfig {
    config()
        .listeners
        .into_iter()
        .next()
        .expect("the fixture's config has a listener")
}

fn config() -> ClusterConfig {
    ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses")
}

fn cel() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    )
}

fn client_auth_config() -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: "https://ostrel.internal.acme.com".to_owned(),
        token_endpoint: None,
        audience: Some("ostrel".to_owned()),
        token_ttl: ConfigDuration::from_mins(15),
        token_rate_per_second: 20,
        token_burst: 40,
        signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
        federation: Vec::new(),
        clients: Vec::new(),
        clients_files: Vec::new(),
    }
}

fn client_auth() -> Arc<ClientAuth> {
    let config = client_auth_config();
    let nothing = SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    };
    let registry = ClientRegistry::load(
        &config,
        |_| Ok(Vec::new()),
        |_| Err(io::Error::other("no registry files in these tests")),
        &nothing,
    )
    .expect("the registry loads");
    let keys = SigningKeySet::from_json(
        format!(
            r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
        )
        .as_bytes(),
    )
    .expect("the signing keys load");
    let settings =
        AccessTokenSettings::from_config(&config, "test-cluster").expect("the settings hold");
    let federation = Federation::new(
        Vec::new(),
        &cel(),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30))
            .expect("the policy holds"),
    )
    .expect("there is nothing to federate");
    Arc::new(ClientAuth::new(
        registry,
        AccessTokens::new(settings, keys),
        federation,
    ))
}

/// A node with nothing in its Backend, whose parts live as long as the test process.
struct Node {
    calls: CallUseCases,
    responders: ResponderUseCases,
    failures: AuthFailures,
}

async fn node() -> Node {
    node_with(client_auth()).await
}

async fn node_with(client: Arc<ClientAuth>) -> Node {
    node_reading(client, Arc::new(SystemClock)).await
}

/// A node whose Backend and local time are both read from `time`.
async fn node_reading(client: Arc<ClientAuth>, time: Arc<dyn Clock>) -> Node {
    let config = config();
    let backend: &'static dyn Backend = Box::leak(Box::new(MemoryBackend::new(Arc::clone(&time))));
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(time, backend)
            .await
            .expect("the in-memory backend answers"),
    ));
    let policy = ClusterPolicy::from_config(&config).expect("the default policy holds");
    let rules: &'static Arc<ContractRules> = Box::leak(Box::new(Arc::new(ContractRules::new(
        policy.clone(),
        cel(),
        config.listeners.clone(),
        config.quotas.clone(),
    ))));
    let latest: &'static LatestRevisions =
        Box::leak(Box::new(LatestRevisions::new(Arc::clone(rules))));
    let compiler: &'static CelCompiler = rules.cel();
    let authz: &'static AuthzDefaultRules = Box::leak(Box::new(
        AuthzDefaultRules::compile(compiler, &AuthzDefaults::default())
            .expect("the default rules compile"),
    ));
    let caller_auth = CallerAuth::new(
        Arc::clone(&client),
        TenantExpression::compile(compiler, &TenancyConfig::default())
            .expect("the tenancy compiles"),
        authz.clone(),
        ostrel_auth::user_auth::RefusalLog::silent(),
    );
    let admission = Box::leak(Box::new(AdmissionPipeline::new(
        backend,
        latest,
        clock,
        &caller_auth,
        compiler,
        &config.metadata,
        &config.housekeeping,
        &config.quotas,
        NodeId::generate(),
    )));
    let attachments = Box::leak(Box::new(Attachments::new(
        backend,
        clock,
        CallAuthz::new(latest, compiler, authz),
        &config.housekeeping,
    )));
    let cancellations = Box::leak(Box::new(Cancellations::new(
        backend,
        clock.local(),
        CallAuthz::new(latest, compiler, authz),
    )));
    let sessions = Box::leak(Box::new(ResponderSessions::new(
        backend,
        latest,
        Arc::new(policy),
        clock,
        compiler,
        authz,
        &config.responders,
        &config.caps,
        NodeId::generate(),
    )));
    let failures = AuthFailures::default();
    Node {
        failures: failures.clone(),
        calls: call_use_cases(CallParts {
            admission,
            attachments,
            cancellations,
            backend,
            metrics: Arc::new(ostrel_core::metrics::Metrics::new(
                NodeId::generate(),
                false,
                &ostrel_core::metrics::BuildInfo {
                    version: "test",
                    protocol: "ostrel.gateway.v1",
                },
            )),
            seal: Arc::new(PayloadSeal::disabled()),
            clock,
        }),
        responders: responder_use_cases(
            sessions,
            &client,
            Arc::new(SystemTime::now),
            OpenCount::default(),
            failures,
        ),
    }
}

fn party() -> Caller {
    Caller {
        client: ClientIdentity {
            id: "legacy-batch".to_owned(),
            labels: BTreeMap::new(),
        },
        user: Attributes::default(),
        tenant: String::new(),
        anonymous: false,
    }
}

#[tokio::test]
async fn looking_a_call_up_that_does_not_exist_answers_that_it_is_not_there() {
    let node = node().await;
    let call_id = CallId::generate();

    let looked_up = (node.calls.look_up)(party(), call_id, listener()).await;

    assert_eq!(looked_up, Err(CallRefused::NotFound { call_id }));
}

#[tokio::test]
async fn attaching_to_a_call_that_does_not_exist_answers_that_it_is_not_there() {
    let node = node().await;
    let call_id = CallId::generate();

    let attached = (node.calls.attach)(party(), call_id, None, None, listener()).await;

    assert_eq!(attached, Err(CallRefused::NotFound { call_id }));
}

#[tokio::test]
async fn cancelling_a_call_that_does_not_exist_answers_that_it_is_not_there() {
    let node = node().await;

    for role in [CallRole::MadeTheCall, CallRole::Attached] {
        let cancelled = (node.calls.cancel)(
            party(),
            CallId::generate(),
            CancelReason::try_from("a test").expect("a reason"),
            role,
            ListenerKind::Grpc,
        )
        .await;

        assert_eq!(cancelled, Ok(CancelResult::NotFound), "{role:?}");
    }
}

#[tokio::test]
async fn admitting_a_call_of_an_op_no_contract_declares_is_refused() {
    let node = node().await;

    let admitted = (node.calls.admit)(AdmissionRequest {
        op: "acme.orders.v1.Orders/Create".to_owned(),
        listener: config().listeners.swap_remove(0),
        client_token: None,
        user_token: None,
        payload: None,
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id: NodeId::generate(),
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    })
    .await;

    assert!(
        admitted.is_err(),
        "a listener that requires client auth refuses a call that carries no token"
    );
}

#[tokio::test]
async fn a_session_that_carries_no_access_token_is_not_authenticated() {
    let node = node().await;

    let authenticated = (node.responders.authenticate)(None).await;

    assert_eq!(authenticated, Err(Rejection::ClientTokenMissing));
}

#[tokio::test]
async fn a_session_that_carries_a_token_no_client_issued_is_not_authenticated() {
    let node = node().await;

    let authenticated = (node.responders.authenticate)(Some("not-a-token".to_owned())).await;

    assert!(
        matches!(authenticated, Err(Rejection::ClientTokenInvalid(_))),
        "the token is read and refused"
    );
}

#[tokio::test]
async fn the_instance_of_a_session_is_named_after_this_node() {
    let node = node().await;
    let token = SessionToken::new(&ostrel_auth::client::AuthenticatedClient {
        identity: ClientIdentity {
            id: "legacy-batch".to_owned(),
            labels: BTreeMap::new(),
        },
        expires_at: SystemTime::now() + Duration::from_mins(15),
    });

    let instance = (node.responders.instance)(token);

    assert!(
        instance.session_id.as_str().starts_with("s_"),
        "{} names a session",
        instance.session_id
    );
}

#[tokio::test]
async fn a_session_that_holds_no_registration_renews_nothing() {
    let node = node().await;
    let token = SessionToken::new(&ostrel_auth::client::AuthenticatedClient {
        identity: ClientIdentity {
            id: "legacy-batch".to_owned(),
            labels: BTreeMap::new(),
        },
        expires_at: SystemTime::now() + Duration::from_mins(15),
    });
    let instance = (node.responders.instance)(token);
    let session = Session::new(
        instance,
        SessionRegistrations::default(),
        ostrel_core::local_seats::LocalSeats::new(),
    );

    let mut session = session;
    let begun = (node.responders.begin_heartbeat)(&mut session, Vec::new());
    let asked = AskedHeartbeat {
        leases: (node.responders.ask_to_renew)(begun.clone()).await,
        states: (node.responders.ask_progress)(begun.clone()).await,
    };
    let heartbeated = (node.responders.finish_heartbeat)(&mut session, &begun, asked);

    assert_eq!(
        heartbeated
            .expect("a session with no registration renews nothing")
            .leases,
        Vec::new()
    );
}

fn open_client_auth() -> Arc<ClientAuth> {
    let config = client_auth_config();
    let keys = SigningKeySet::from_json(
        format!(
            r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
        )
        .as_bytes(),
    )
    .expect("the signing keys load");
    let settings =
        AccessTokenSettings::from_config(&config, "test-cluster").expect("the settings hold");
    Arc::new(ClientAuth::open_to_anyone(AccessTokens::new(
        settings, keys,
    )))
}

#[tokio::test]
async fn a_session_that_carries_no_access_token_is_the_client_dev_under_an_open_auth() {
    let node = node_with(open_client_auth()).await;

    let authenticated = (node.responders.authenticate)(None).await;

    assert_eq!(
        authenticated.map(|token| token.client().id.clone()),
        Ok("dev".to_owned())
    );
}

#[tokio::test]
async fn a_session_that_carries_a_token_no_client_issued_is_not_authenticated_under_an_open_auth() {
    let auth = open_client_auth();
    let reason = auth
        .validate_access_token("not-a-token", SystemTime::now())
        .expect_err("a token nobody signed does not validate");
    let node = node_with(auth).await;

    let authenticated = (node.responders.authenticate)(Some("not-a-token".to_owned())).await;

    assert_eq!(authenticated, Err(Rejection::ClientTokenInvalid(reason)));
}

/// A claimed invocation whose deadlines are the given instants, which only the time left reads.
fn claimed_ending(deadline: Ts, attempt_deadline: Option<Ts>) -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: "acme.orders.v1.Orders/Create"
            .parse()
            .expect("the test op id is valid"),
        revision: RevisionNumber::try_from(1).expect("a test revision number"),
        attempt_span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        encrypt_payloads: false,
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: deadline,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline,
    }
}

fn seconds_after(now: Ts, seconds: i64) -> Ts {
    Ts::try_from(now.unix_micros() + seconds * 1_000_000).expect("the test instant is valid")
}

#[tokio::test]
async fn the_time_left_of_a_claimed_invocation_is_what_the_node_reads_of_its_deadlines() {
    let time = Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("the test instant is valid"),
    ));
    let node = node_reading(client_auth(), Arc::clone(&time) as Arc<dyn Clock>).await;
    let now = time.now();

    let nearer_attempt = (node.responders.time_left)(&claimed_ending(
        seconds_after(now, 90),
        Some(seconds_after(now, 25)),
    ));
    let nearer_call = (node.responders.time_left)(&claimed_ending(
        seconds_after(now, 12),
        Some(seconds_after(now, 25)),
    ));
    time.advance(Duration::from_secs(5))
        .expect("the test clock stays in range");
    let later = (node.responders.time_left)(&claimed_ending(seconds_after(now, 90), None));
    let at_the_deadline = (node.responders.time_left)(&claimed_ending(seconds_after(now, 5), None));

    assert_eq!(
        (nearer_attempt, nearer_call, later, at_the_deadline),
        (
            Some(Duration::from_secs(25)),
            Some(Duration::from_secs(12)),
            Some(Duration::from_secs(85)),
            Some(Duration::ZERO)
        )
    );
}

fn session_refusals(node: &Node, reason: AuthFailureReason) -> u64 {
    node.failures.total(AuthSurface::Grpc, reason)
}

#[tokio::test]
async fn a_session_whose_token_is_refused_is_counted_and_one_that_authenticates_is_not() {
    let node = node().await;

    drop((node.responders.authenticate)(None).await);
    assert_eq!(session_refusals(&node, AuthFailureReason::Missing), 1);

    drop((node.responders.authenticate)(Some("not-a-token".to_owned())).await);
    assert_eq!(session_refusals(&node, AuthFailureReason::Malformed), 1);
    assert_eq!(session_refusals(&node, AuthFailureReason::Missing), 1);
}

#[tokio::test]
async fn a_session_whose_renewing_token_is_refused_is_counted() {
    let node = node().await;
    let held = SessionToken::new(&ostrel_auth::client::AuthenticatedClient {
        identity: ClientIdentity {
            id: "legacy-batch".to_owned(),
            labels: BTreeMap::new(),
        },
        expires_at: SystemTime::now() + Duration::from_mins(15),
    });

    let renewed = (node.responders.renew_token)(held, "not-a-token".to_owned()).await;

    assert!(renewed.is_err());
    assert_eq!(session_refusals(&node, AuthFailureReason::Malformed), 1);
}
