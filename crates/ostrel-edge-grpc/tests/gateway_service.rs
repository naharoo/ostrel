//! The Gateway service as a gRPC client reaches it: the frames of a call stream, and the status every RPC
//! completes with.

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::body::{Body, HttpBody};
use axum::http::{HeaderMap, Request, header};
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{
    AccessTokenSettings, AccessTokens, ClientAuth, ClientRegistry, ClientSecret, Federation,
    JwksRefreshPolicy, SigningKeySet, TokenEndpointLimits, TokenRequest,
};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, CelLimitsConfig, ClientAuthConfig, ClientEntry, ClientMethods, ClientSecretHash,
    ClientSecretMethod, ConfigDuration, HostPort, KeepaliveConfig, ListenerConfig, ListenerKind,
    SecretRef, SecretSource, TenancyConfig,
};
use ostrel_core::admission::caller::CallerAuth;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::admission::{AdmissionRequest, AdmittedCall};
use ostrel_core::attachments::{CallLookup, CallRefused, Finished, Waiting};
use ostrel_core::dispatch::GroupSelection;
use ostrel_edge_grpc::gateway::authentication::CallerAuthentication;
use ostrel_edge_grpc::gateway::drain::Drain;
use ostrel_edge_grpc::gateway::use_cases::CallUseCases;
use ostrel_edge_grpc::gateway::{GatewayService, server};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, Executed, GetCallRequest, InvokeClientFrame, InvokeServerFrame, Item, Outcome,
    OutcomeCode, invoke_client_frame, invoke_server_frame,
};
use prost::Message as _;
use tonic::Code;
use tower::ServiceExt as _;

const ISSUER: &str = "https://ostrel.internal.acme.com";
const CLIENT: &str = "legacy-batch";
const SECRET: &str = "s3cr3t";
/// The argon2id hash of `s3cr3t` with the smallest parameters, so tests stay fast.
const S3CR3T_HASH: &str =
    "$argon2id$v=19$m=8,t=1,p=1$c2FsdHNhbHRzYWx0c2FsdA$PNTacFLFmgjMvvaV17Xp6rKPr7/EbMPkJtZBCt/QVKQ";
const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
const NOW: u64 = 1_800_000_000;

const GRPC_STATUS: &str = "grpc-status";
const GRPC_MESSAGE: &str = "grpc-message";
const GRPC_CONTENT_TYPE: &str = "application/grpc";
/// The compression flag and the big-endian length every gRPC message is prefixed with.
const PREFIX_BYTES: usize = 5;

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

fn client_auth_config() -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: ISSUER.to_owned(),
        token_endpoint: None,
        audience: Some("ostrel-prod".to_owned()),
        token_ttl: ConfigDuration::from_mins(15),
        signing_keys: SecretRef::Env("OSTREL_SIGNING_KEYS".to_owned()),
        federation: Vec::new(),
        clients: vec![ClientEntry {
            id: CLIENT.to_owned(),
            enabled: true,
            labels: BTreeMap::new(),
            methods: ClientMethods {
                client_secret: Some(ClientSecretMethod {
                    hash: ClientSecretHash::Inline(S3CR3T_HASH.to_owned()),
                }),
                ..ClientMethods::default()
            },
        }],
        clients_files: Vec::new(),
    }
}

fn client_auth() -> ClientAuth {
    let config = client_auth_config();
    let no_secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::other("no secret files in tests")),
    };
    let registry = ClientRegistry::load(
        &config,
        |_| Ok(Vec::new()),
        |_| Err(io::Error::other("no registry files in tests")),
        &no_secrets,
    )
    .expect("the fixture's client registry loads");
    let keys = SigningKeySet::from_json(
        format!(
            r#"{{"keys": [{{"kid": "sk-2", "status": "active",
                 "jwk": {{"kty": "EC", "crv": "P-256", "x": "{P256_X}", "y": "{P256_Y}", "d": "{P256_D}"}}}}]}}"#
        )
        .as_bytes(),
    )
    .expect("the fixture's signing keys load");
    let settings =
        AccessTokenSettings::from_config(&config, "cluster").expect("the token settings hold");
    let cel = cel_compiler();
    let federation = Federation::new(
        Vec::new(),
        &cel,
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30))
            .expect("the refresh policy holds"),
    )
    .expect("the federation loads");
    ClientAuth::new(registry, AccessTokens::new(settings, keys), federation)
}

fn cel_compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::try_from(&CelLimitsConfig::default()).expect("the default limits hold"),
    )
}

fn listener() -> ListenerConfig {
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

async fn access_token() -> String {
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        scope: None,
        client_id: Some(CLIENT.to_owned()),
        client_secret: Some(ClientSecret::new(SECRET.to_owned())),
        client_assertion_type: None,
        client_assertion: None,
        basic_credentials: None,
    };
    client_auth()
        .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await
        .expect("the fixture's Client gets a token")
        .token
        .expose()
        .to_owned()
}

/// A node whose admission and attachments answer what the test programmed.
struct Node {
    admit: Option<Result<AdmittedCall, AdmissionError>>,
    poll: Option<Waiting>,
    look_up: Option<CallLookup>,
}

impl Node {
    fn new() -> Self {
        Self {
            admit: None,
            poll: None,
            look_up: None,
        }
    }

    fn service(self) -> GatewayService {
        let admit = self.admit;
        let poll = self.poll;
        let look_up = self.look_up;
        GatewayService {
            calls: CallUseCases {
                admit: Arc::new(move |_request: AdmissionRequest| {
                    let answer = admit.clone();
                    Box::pin(async move { answer.expect("the test programmed an admission") })
                }),
                attach: Arc::new(|_party, call_id, _timeout| {
                    Box::pin(async move { Err(CallRefused::NotFound { call_id }) })
                }),
                poll: Arc::new(move |_attachment| {
                    let answer = poll.clone();
                    Box::pin(async move { Ok(answer.expect("the test programmed a poll")) })
                }),
                look_up: Arc::new(move |_party, call_id| {
                    let answer = look_up.clone();
                    Box::pin(async move { answer.ok_or(CallRefused::NotFound { call_id }) })
                }),
                cancel: Arc::new(|_party, _call_id, _reason| {
                    Box::pin(async move { Ok(ostrel_core::cancellation::CancelResult::NotFound) })
                }),
            },
            authentication: CallerAuthentication::new(
                listener(),
                caller_auth(),
                Arc::new(|| at(NOW)),
            ),
            drain: Drain::new().signal(),
            node_id: "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
                .parse()
                .expect("a node id"),
            keepalive_interval: Duration::from_secs(30),
        }
    }
}

fn caller_auth() -> CallerAuth {
    let cel = cel_compiler();
    CallerAuth::new(
        Arc::new(client_auth()),
        TenantExpression::compile(&cel, &TenancyConfig::default()).expect("the tenancy compiles"),
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())
            .expect("the default authz rules compile"),
    )
}

fn admitted_call(call_id: CallId) -> AdmittedCall {
    AdmittedCall {
        call_id,
        op: "acme.orders.v1.Orders/Create".parse().expect("an op id"),
        revision: 3,
        admitted_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        deadline: Ts::try_from(1_800_000_030_000_000).expect("an instant"),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
    }
}

fn ok_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

/// The length-prefixed wire form of the messages a client sends in one request.
fn grpc_body<M: prost::Message>(messages: &[M]) -> Body {
    let mut wire = Vec::new();
    for message in messages {
        let encoded = message.encode_to_vec();
        wire.push(0);
        wire.extend_from_slice(
            &u32::try_from(encoded.len())
                .expect("a test message fits")
                .to_be_bytes(),
        );
        wire.extend_from_slice(&encoded);
    }
    Body::from(wire)
}

/// What a gRPC client reads of one answer: the status of the RPC and the messages it carried.
struct Answer {
    code: Code,
    message: String,
    payload: Vec<u8>,
}

impl Answer {
    /// The server frames of a call stream the answer carried.
    fn frames(&self) -> Vec<InvokeServerFrame> {
        let mut frames = Vec::new();
        let mut rest = self.payload.as_slice();
        while rest.len() >= PREFIX_BYTES {
            let (prefix, body) = rest.split_at(PREFIX_BYTES);
            let length = usize::try_from(u32::from_be_bytes([
                prefix[1], prefix[2], prefix[3], prefix[4],
            ]))
            .expect("a message length fits")
            .min(body.len());
            let (message, remaining) = body.split_at(length);
            frames.push(InvokeServerFrame::decode(message).expect("a server frame"));
            rest = remaining;
        }
        frames
    }
}

async fn call<M: prost::Message>(
    service: GatewayService,
    method: &str,
    messages: &[M],
    token: Option<&str>,
) -> Answer {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/ostrel.gateway.v1.Gateway/{method}"))
        .header(header::CONTENT_TYPE, GRPC_CONTENT_TYPE);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = request
        .body(grpc_body(messages))
        .expect("a well formed request");
    let response = server(service)
        .oneshot(request)
        .await
        .expect("the gateway answers");
    let (parts, body) = response.into_parts();
    read_answer(&parts.headers, Body::new(body)).await
}

async fn read_answer(headers: &HeaderMap, body: Body) -> Answer {
    let mut body = Box::pin(body);
    let mut payload = Vec::new();
    let mut trailers = HeaderMap::new();
    while let Some(frame) = poll_fn(|context| Pin::as_mut(&mut body).poll_frame(context)).await {
        let frame = frame.expect("the answer's body reads");
        match frame.into_data() {
            Ok(data) => payload.extend_from_slice(&data),
            Err(frame) => {
                if let Ok(carried) = frame.into_trailers() {
                    trailers = carried;
                }
            }
        }
    }
    Answer {
        code: status_code(headers, &trailers),
        message: status_message(headers, &trailers),
        payload,
    }
}

/// The status of an answer, which a message-less refusal carries in its headers and every other answer in
/// its trailers.
fn status_code(headers: &HeaderMap, trailers: &HeaderMap) -> Code {
    let code = header_value(headers, GRPC_STATUS)
        .or_else(|| header_value(trailers, GRPC_STATUS))
        .expect("every answer carries a status");
    Code::from(code.parse::<i32>().expect("a status code"))
}

fn status_message(headers: &HeaderMap, trailers: &HeaderMap) -> String {
    header_value(headers, GRPC_MESSAGE)
        .or_else(|| header_value(trailers, GRPC_MESSAGE))
        .unwrap_or_default()
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .map(|value| percent_decoded(value.to_str().expect("a text header")))
}

/// gRPC percent-encodes the status message; only the escapes these tests produce are decoded.
fn percent_decoded(value: &str) -> String {
    value.replace("%20", " ").replace("%2C", ",")
}

fn header(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

fn create() -> CallHeader {
    CallHeader {
        op: "acme.orders.v1.Orders/Create".to_owned(),
        payload: Some(b"the request".to_vec()),
        ..CallHeader::default()
    }
}

#[tokio::test]
async fn an_admitted_call_is_accepted_then_final_and_the_rpc_completes_ok() {
    let call_id = CallId::generate();
    let token = access_token().await;
    let node = Node {
        admit: Some(Ok(admitted_call(call_id))),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
        })),
        ..Node::new()
    };

    let answer = call(node.service(), "Invoke", &[header(create())], Some(&token)).await;

    assert_eq!(answer.code, Code::Ok);
    let frames = answer.frames();
    assert_eq!(frames.len(), 2, "accepted, then final");
    let Some(invoke_server_frame::Frame::Accepted(accepted)) = &frames[0].frame else {
        panic!("the first frame is accepted, got {:?}", frames[0]);
    };
    assert_eq!(accepted.call_id, call_id.to_string());
    let Some(invoke_server_frame::Frame::Final(ending)) = &frames[1].frame else {
        panic!("the last frame is final, got {:?}", frames[1]);
    };
    assert_eq!(ending.outcome, Some(ok_outcome()));
    assert_eq!(ending.payload, b"the response".to_vec());
}

#[tokio::test]
async fn a_failed_call_is_a_successful_rpc_carrying_its_final_frame() {
    let token = access_token().await;
    let node = Node {
        admit: Some(Err(AdmissionError::Rejected(Rejection::UnknownOp))),
        ..Node::new()
    };

    let answer = call(node.service(), "Invoke", &[header(create())], Some(&token)).await;

    assert_eq!(answer.code, Code::Ok, "a refused call is a completed rpc");
    let frames = answer.frames();
    assert_eq!(frames.len(), 1, "a final frame, with no accepted");
    let Some(invoke_server_frame::Frame::Final(ending)) = &frames[0].frame else {
        panic!("the only frame is final, got {:?}", frames[0]);
    };
    let outcome = ending.outcome.clone().expect("an outcome");
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.detail, "unknown op");
}

#[tokio::test]
async fn a_broken_protocol_fails_the_rpc_and_carries_no_frame() {
    let token = access_token().await;

    let answer = call(
        Node::new().service(),
        "Invoke",
        &[InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq: 1,
                payload: b"an item".to_vec(),
            })),
        }],
        Some(&token),
    )
    .await;

    assert_eq!(answer.code, Code::InvalidArgument);
    assert_eq!(
        answer.message,
        "the first frame of a call stream must be its header"
    );
    assert!(answer.frames().is_empty());
}

#[tokio::test]
async fn an_unauthenticated_call_fails_before_any_frame() {
    let answer = call(Node::new().service(), "Invoke", &[header(create())], None).await;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert_eq!(answer.message, "the client access token is missing");
    assert!(answer.frames().is_empty());
}

#[tokio::test]
async fn an_unauthenticated_attach_fails_before_any_frame() {
    let answer = call(Node::new().service(), "Attach", &[header(create())], None).await;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert!(answer.frames().is_empty());
}

#[tokio::test]
async fn a_status_read_answers_the_call_it_names() {
    let call_id = CallId::generate();
    let token = access_token().await;
    let node = Node {
        look_up: Some(CallLookup::Finished(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
        })),
        ..Node::new()
    };

    let answer = call(
        node.service(),
        "GetCall",
        &[GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        }],
        Some(&token),
    )
    .await;

    assert_eq!(answer.code, Code::Ok);
}

#[tokio::test]
async fn a_status_read_of_an_unknown_call_is_not_found() {
    let token = access_token().await;

    let answer = call(
        Node::new().service(),
        "GetCall",
        &[GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        }],
        Some(&token),
    )
    .await;

    assert_eq!(answer.code, Code::NotFound);
    assert_eq!(answer.message, "unknown call");
}

#[tokio::test]
async fn responder_sessions_are_not_served_yet() {
    let token = access_token().await;

    let answer = call(
        Node::new().service(),
        "Session",
        &[InvokeClientFrame { frame: None }],
        Some(&token),
    )
    .await;

    assert_eq!(answer.code, Code::Unimplemented);
    assert_eq!(answer.message, "responder sessions are not served yet");
}

#[tokio::test]
async fn the_gateway_serves_nothing_but_its_own_service() {
    let token = access_token().await;

    let answer = call(
        Node::new().service(),
        "Dispatch",
        &[InvokeClientFrame { frame: None }],
        Some(&token),
    )
    .await;

    assert_eq!(answer.code, Code::Unimplemented);
}
