//! The Gateway service as a gRPC client reaches it: the frames of a call stream, and the status every RPC
//! completes with.

use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use std::collections::BTreeMap;
use std::error::Error;
use std::future::poll_fn;
use std::io;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use axum::body::{Body, HttpBody};
use axum::http::{HeaderMap, Request, header};
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits, ClientIdentity};
use ostrel_auth::client::{
    AccessTokenSettings, AccessTokens, AuthenticatedClient, ClientAuth, ClientRegistry,
    ClientSecret, Federation, JwksRefreshPolicy, SigningKeySet, TokenEndpointLimits, TokenRequest,
};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::{
    AuthzDefaults, ClientAuthConfig, ClientEntry, ClientMethods, ClientSecretHash,
    ClientSecretMethod, ConfigDuration, HostPort, KeepaliveConfig, ListenerConfig, ListenerKind,
    SdkConfig, SecretRef, SecretSource, TenancyConfig,
};
use ostrel_core::admission::caller::{Caller, CallerAuth};
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::admission::{AdmissionRequest, AdmittedCall, GroupLimits};
use ostrel_core::attachments::{
    Attached, Attachment, CallLookup, CallRefused, CallWatch, Finished, Polled, Reported, Waiting,
};
use ostrel_core::call_use_cases::{
    AppendEnd, AppendItem, CallUseCases, GrantCredits, LookUpAfterCancel, ReadStream, TellCredits,
};
use ostrel_core::cancellation::CancelResult;
use ostrel_core::dispatch::{DispatchPlan, GroupSelection};
use ostrel_core::drain::{Drain, DrainSignal};
use ostrel_core::open_count::OpenCount;
use ostrel_core::responders::{
    Claimed, InvocationTypes, RegisterError, RegisterRefused, ReportId, ResponderInstance,
    ResponderSessions, Resumed, SessionId, SessionTerms, SessionToken,
};
use ostrel_core::sdk_support::SupportWindow;
use ostrel_core::stream_reader::{Batch, Forward};
use ostrel_edge_grpc::gateway::authentication::CallerAuthentication;
use ostrel_edge_grpc::gateway::session::use_cases::ResponderUseCases;
use ostrel_edge_grpc::gateway::{GatewayService, server};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, AttachHeader, BranchResult, CallHeader, CancelRequest, Executed,
    GetCallRequest, Hello, InvokeClientFrame, InvokeServerFrame, Item, Outcome, OutcomeCode,
    Progress, RejectReason, SessionClientFrame, SessionServerFrame, attach_client_frame,
    cancel_request, invoke_client_frame, invoke_server_frame, session_client_frame,
    session_server_frame,
};
use ostrel_values::Ts;
use tonic::Code;
use tower::ServiceExt as _;

/// What a fixture of these tests answers with when it cannot be built; every one of them is built inside a
/// test, which fails with it.
type Fixture<T> = Result<T, Box<dyn Error>>;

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
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
/// The release the fixture node runs, whose minor leaves room for the bands of the support window below it.
const RELEASE: &str = "1.9.0";
const OP: &str = "acme.orders.v1.Orders/Create";
/// The Session the fixture node opens for every responder.
const SESSION: &str = "s_0192f8a4-7b3c-7d2e-9f10-aabbccddeeff";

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
        token_rate_per_second: 20,
        token_burst: 40,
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

fn client_auth() -> Fixture<ClientAuth> {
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
    )?;
    let keys = SigningKeySet::from_json(
        format!(
            r#"{{"keys": [{{"kid": "sk-2", "status": "active",
                 "jwk": {{"kty": "EC", "crv": "P-256", "x": "{P256_X}", "y": "{P256_Y}", "d": "{P256_D}"}}}}]}}"#
        )
        .as_bytes(),
    )?;
    let settings = AccessTokenSettings::from_config(&config, "cluster")?;
    let federation = Federation::new(
        Vec::new(),
        &cel_compiler()?,
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30))?,
    )?;
    Ok(ClientAuth::new(
        registry,
        AccessTokens::new(settings, keys),
        federation,
    ))
}

fn cel_compiler() -> Fixture<CelCompiler> {
    Ok(CelCompiler::new(CelLimits::new(
        4096,
        100_000,
        Duration::from_hours(1),
    )?))
}

fn caller_auth() -> Fixture<CallerAuth> {
    let cel = cel_compiler()?;
    Ok(CallerAuth::new(
        Arc::new(client_auth()?),
        TenantExpression::compile(&cel, &TenancyConfig::default())?,
        AuthzDefaultRules::compile(&cel, &AuthzDefaults::default())?,
        ostrel_auth::user_auth::RefusalLog::silent(),
    ))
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
        max_streams_per_user: 64,
        keepalive: KeepaliveConfig::default(),
        trusted_proxies: Vec::new(),
        max_message_bytes: ostrel_config::ByteSize::from_mib(32),
        http: None,
    }
}

async fn access_token() -> Fixture<String> {
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        scope: None,
        client_id: Some(CLIENT.to_owned()),
        client_secret: Some(ClientSecret::new(SECRET.to_owned())),
        client_assertion_type: None,
        client_assertion: None,
        basic_credentials: None,
    };
    Ok(client_auth()?
        .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await?
        .token
        .expose()
        .to_owned())
}

/// A node whose admission and lookups answer what the test programmed.
#[derive(Default)]
struct Node {
    admit: Option<Result<AdmittedCall, AdmissionError>>,
    poll: Option<Waiting>,
    look_up: Option<CallLookup>,
    attach: Option<Attached>,
    /// What the wake of a caller that is sent branches answers, where it differs from `poll`.
    branch_poll: Option<Polled>,
    /// The report the first read of a stream that is sent branches or progress finds, which the read after it
    /// no longer finds.
    report: Option<Reported>,
    /// Whether the listener the node serves requires no client auth.
    on_a_public_listener: bool,
}

/// `answer`, or while `report` is unsent a wake that polls again and carries it.
fn reporting_first(report: Option<&(Reported, Arc<AtomicBool>)>, answer: Polled) -> Polled {
    match report {
        Some((report, sent)) if !sent.swap(true, Ordering::SeqCst) => Polled {
            branches: Vec::new(),
            waiting: Waiting::Poll {
                after: Duration::from_millis(10),
            },
            progress: Some(report.clone()),
        },
        _ => answer,
    }
}

/// The writes into the channels of a call, which these tests never reach: each is taken.
fn taking_every_write() -> (AppendItem, AppendEnd, GrantCredits) {
    (
        Arc::new(|_channel, _seq, _payload| Box::pin(async move { Ok(()) })),
        Arc::new(|_channel, _seq| Box::pin(async move { Ok(()) })),
        Arc::new(|grants, _items, _bytes| Box::pin(async move { (grants, Ok(())) })),
    )
}

/// The reads of the channels of a call, which these tests never reach: each finds nothing.
fn finding_nothing_in_any_channel() -> (ReadStream, TellCredits) {
    (
        Arc::new(|reader| {
            Box::pin(async move {
                (
                    reader,
                    Ok(Batch {
                        entries: Vec::new(),
                        more: false,
                        gap: false,
                    }),
                )
            })
        }),
        Arc::new(|forwarder| {
            Box::pin(async move {
                (
                    forwarder,
                    Ok(Forward {
                        credits: None,
                        blocked: false,
                        closed: false,
                    }),
                )
            })
        }),
    )
}

impl Node {
    #[expect(
        clippy::too_many_lines,
        reason = "the fixture is one struct literal of every use case the Gateway service holds"
    )]
    fn service(self) -> Fixture<GatewayService> {
        let admit = self.admit;
        let poll = self.poll;
        let look_up = self.look_up;
        let attach = self.attach;
        let branch_poll = self.branch_poll;
        let progress_poll = branch_poll.clone();
        let report = self
            .report
            .map(|report| (report, Arc::new(AtomicBool::new(false))));
        let branch_report = report.clone();
        let (append_item, append_end, grant_credits) = taking_every_write();
        let (read_stream, tell_credits) = finding_nothing_in_any_channel();
        Ok(GatewayService {
            logged_user_attributes: Vec::new(),
            user_streams: ostrel_edge_grpc::gateway::user_streams::UserStreams::unbounded(),
            seats: ostrel_core::local_seats::LocalSeats::new(),
            calls: CallUseCases {
                admit: Arc::new(move |_request: AdmissionRequest| {
                    let answer = admit.clone();
                    Box::pin(async move {
                        answer
                            .unwrap_or(Err(AdmissionError::Unavailable))
                            .map(|admitted| (the_caller(), admitted))
                    })
                }),
                attach: Arc::new(move |_party, call_id, _timeout, _expected_op, _listener| {
                    let answer = attach.clone();
                    Box::pin(async move {
                        answer
                            .map(|attached| (attached, None))
                            .ok_or(CallRefused::NotFound { call_id })
                    })
                }),
                watch: Arc::new(|call_id| Box::pin(async move { CallWatch::unwatched(call_id) })),
                poll: Arc::new(move |_attachment| {
                    let answer = poll.clone();
                    Box::pin(async move {
                        answer.map_or(
                            Ok(Waiting::Poll {
                                after: Duration::from_secs(1),
                            }),
                            Ok,
                        )
                    })
                }),
                poll_branches: Arc::new(move |_attachment, _given| {
                    let answer = branch_poll.clone();
                    let report = branch_report.clone();
                    Box::pin(async move {
                        Ok(reporting_first(
                            report.as_ref(),
                            answer.unwrap_or(Polled {
                                branches: Vec::new(),
                                waiting: Waiting::Poll {
                                    after: Duration::from_secs(1),
                                },
                                progress: None,
                            }),
                        ))
                    })
                }),
                poll_progress: Arc::new(move |_attachment| {
                    let answer = progress_poll.clone();
                    let report = report.clone();
                    Box::pin(async move {
                        Ok(reporting_first(
                            report.as_ref(),
                            answer.map_or_else(
                                || Polled {
                                    branches: Vec::new(),
                                    waiting: Waiting::Poll {
                                        after: Duration::from_secs(1),
                                    },
                                    progress: None,
                                },
                                |answered| Polled {
                                    branches: Vec::new(),
                                    ..answered
                                },
                            ),
                        ))
                    })
                }),
                look_up: Arc::new(move |_party, call_id, _listener| {
                    let answer = look_up.clone();
                    Box::pin(async move { answer.ok_or(CallRefused::NotFound { call_id }) })
                }),
                look_up_after_cancel: nothing_to_look_up_after_a_cancel(),
                cancel: Arc::new(|_party, _call_id, _reason, _role, _surface| {
                    Box::pin(async move { Ok(CancelResult::NotFound) })
                }),
                cancel_unruled: Arc::new(|_call_id, _by, _reason| {
                    Box::pin(async move { Ok(CancelResult::NotFound) })
                }),
                cancel_on: Arc::new(|_party, _call_id, _reason, _listener| {
                    Box::pin(async move { Ok(CancelResult::NotFound) })
                }),
                cancel_by_key: Arc::new(|_party, _op, _key, _reason, _listener| {
                    Box::pin(async move { Ok(CancelResult::NotFound) })
                }),
                append_item,
                append_end,
                grant_credits,
                read_stream,
                tell_credits,
                interrupt_stream: Arc::new(|_call_id, _detail| Box::pin(async { Ok(()) })),
                end_stream_violating: Arc::new(|_call_id, _outcome| Box::pin(async { Ok(()) })),
                count_stream_item: Arc::new(|_op, _direction| {}),
            },
            responders: responder_use_cases()?,
            authentication: if self.on_a_public_listener {
                public_authentication()?
            } else {
                fixture_authentication()?
            },
            drain: drain_signal(),
            sdks: SupportWindow::new(RELEASE.parse()?, &SdkConfig::default()),
            node_id: NODE.parse()?,
            keepalive_interval: Duration::from_secs(30),
            claim_interval: Duration::from_secs(1),
            stops: ostrel_core::stop_notices::StopNotices::new(),
            waits: ostrel_core::waits::Waits::on_runtime(),
        })
    }
}

fn fixture_authentication() -> Fixture<CallerAuthentication> {
    Ok(CallerAuthentication::new(
        listener(),
        caller_auth()?,
        Arc::new(|| at(NOW)),
    ))
}

/// The authentication of a listener that requires no client auth: the fixture's, with the listener opened.
fn public_authentication() -> Fixture<CallerAuthentication> {
    Ok(CallerAuthentication::new(
        ListenerConfig {
            require_client_auth: false,
            ..listener()
        },
        caller_auth()?,
        Arc::new(|| at(NOW)),
    ))
}

/// The drain switch of the fixture node, held for as long as the tests run: a node whose switch is gone
/// counts as draining, and every stream it serves would be moved at once.
fn drain_signal() -> DrainSignal {
    static DRAIN: OnceLock<Drain> = OnceLock::new();
    DRAIN.get_or_init(Drain::new).signal()
}

/// Responder use cases that open a Session and serve nothing further: these tests read the handshake a gRPC
/// client sees, and every rule of a Session is tested where it lives.
fn responder_use_cases() -> Fixture<ResponderUseCases> {
    let session_id = SessionId::try_from(SESSION)?;
    Ok(ResponderUseCases {
        terms: SessionTerms {
            lease_ttl: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(10),
        },
        authenticate: Arc::new(|_token| {
            Box::pin(async {
                Ok(SessionToken::new(&AuthenticatedClient {
                    identity: ClientIdentity {
                        id: CLIENT.to_owned(),
                        labels: BTreeMap::new(),
                    },
                    expires_at: at(NOW) + Duration::from_mins(15),
                }))
            })
        }),
        instance: Arc::new(move |token| ResponderInstance::new(session_id.clone(), token)),
        renew_token: Arc::new(|held, _token| Box::pin(async move { Ok(held) })),
        register: Arc::new(|session, _request| {
            Box::pin(async move { (session, Err(RegisterError::Refused(RegisterRefused::NoOps))) })
        }),
        resume: Arc::new(|session, _request| {
            Box::pin(async move {
                (
                    session,
                    Ok(Resumed {
                        registrations: Vec::new(),
                        attempts: Vec::new(),
                    }),
                )
            })
        }),
        deregister: Arc::new(|session, _reg_id| Box::pin(async move { (session, Ok(())) })),
        begin_heartbeat: Arc::new(|session, attempts| {
            ResponderSessions::begin_heartbeat(
                &session.instance,
                &mut session.registrations,
                &attempts,
            )
        }),
        ask_to_renew: Arc::new(|_begun| Box::pin(async { Ok(Vec::new()) })),
        ask_progress: Arc::new(|_begun| Box::pin(async { Ok(Vec::new()) })),
        finish_heartbeat: Arc::new(|session, begun, asked| {
            ResponderSessions::finish_heartbeat(&mut session.registrations, begun, asked)
        }),
        stopped: Arc::new(|session, _attempt| Box::pin(async move { (session, Ok(None)) })),
        begin_claim: Arc::new(|_session, _reg_id| Ok(None)),
        ask_claim: Arc::new(|begun| Box::pin(async move { (begun, Ok(Claimed::default())) })),
        finish_claim: Arc::new(|_session, _begun, _answered| Ok(Vec::new())),
        types: Arc::new(|_op, _revision| Box::pin(async { InvocationTypes::default() })),
        open: Arc::new(|claimed| Box::pin(async move { Ok(claimed) })),
        streams: Arc::new(|_claimed| Box::pin(async { Ok(None) })),
        time_left: Arc::new(|_invocation| None),
        record_result: Arc::new(|_session_id, _attempt, _reported| Box::pin(async { Ok(()) })),
        book_result: Arc::new(|_session, _attempt, _recorded| {}),
        reopen: Arc::new(|_reg_id, _channels| {
            Box::pin(async { Err("these tests hold no queue watch".to_owned()) })
        }),
        draw_report_id: Arc::new(|| ReportId::from_nonzero(NonZeroU64::MIN)),
        sessions: OpenCount::default(),
    })
}

fn the_caller() -> Caller {
    Caller {
        client: ClientIdentity::default(),
        user: Attributes::default(),
        tenant: String::new(),
        anonymous: false,
    }
}

fn admitted_call(call_id: CallId) -> Fixture<AdmittedCall> {
    Ok(AdmittedCall {
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id,
        op: OP.parse()?,
        revision: 3,
        admitted_at: Ts::try_from(1_800_000_000_000_000)?,
        deadline: Ts::try_from(1_800_000_030_000_000)?,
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
    })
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
fn grpc_body<M: prost::Message>(messages: &[M]) -> Fixture<Body> {
    let mut wire = Vec::new();
    for message in messages {
        let encoded = message.encode_to_vec();
        wire.push(0);
        wire.extend_from_slice(&u32::try_from(encoded.len())?.to_be_bytes());
        wire.extend_from_slice(&encoded);
    }
    Ok(Body::from(wire))
}

/// What a gRPC client reads of one answer: the status of the RPC and the messages it carried.
struct Answer {
    code: Code,
    message: String,
    payload: Vec<u8>,
}

impl Answer {
    /// The server frames of a call stream the answer carried.
    fn frames(&self) -> Fixture<Vec<InvokeServerFrame>> {
        self.decoded()
    }

    /// The server frames of a Session the answer carried.
    fn session_frames(&self) -> Fixture<Vec<SessionServerFrame>> {
        self.decoded()
    }

    fn decoded<M: prost::Message + Default>(&self) -> Fixture<Vec<M>> {
        let mut frames = Vec::new();
        let mut rest = self.payload.as_slice();
        while rest.len() >= PREFIX_BYTES {
            let (prefix, body) = rest.split_at(PREFIX_BYTES);
            let (_compressed, length) = prefix.split_at(1);
            let length = usize::try_from(u32::from_be_bytes(length.try_into()?))?.min(body.len());
            let (message, remaining) = body.split_at(length);
            frames.push(M::decode(message)?);
            rest = remaining;
        }
        Ok(frames)
    }
}

/// Calls one method of the served Gateway service, as a gRPC client does.
async fn call<M: prost::Message>(
    service: GatewayService,
    method: &str,
    messages: &[M],
    token: Option<&str>,
) -> Fixture<Answer> {
    of_sdk(service, method, messages, token, None).await
}

/// Calls one method of the served Gateway service, naming the SDK the RPC comes from.
async fn of_sdk<M: prost::Message>(
    service: GatewayService,
    method: &str,
    messages: &[M],
    token: Option<&str>,
    sdk: Option<&str>,
) -> Fixture<Answer> {
    exchange(service, method, messages, token, sdk, None).await
}

/// Calls one method of the served Gateway service, listing `capabilities` the way a caller states what it
/// can read.
async fn listing<M: prost::Message>(
    service: GatewayService,
    method: &str,
    messages: &[M],
    token: &str,
    capabilities: &str,
) -> Fixture<Answer> {
    exchange(
        service,
        method,
        messages,
        Some(token),
        None,
        Some(capabilities),
    )
    .await
}

async fn exchange<M: prost::Message>(
    service: GatewayService,
    method: &str,
    messages: &[M],
    token: Option<&str>,
    sdk: Option<&str>,
    capabilities: Option<&str>,
) -> Fixture<Answer> {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/ostrel.gateway.v1.Gateway/{method}"))
        .header(header::CONTENT_TYPE, GRPC_CONTENT_TYPE);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(sdk) = sdk {
        request = request.header("ostrel-sdk", sdk);
    }
    if let Some(capabilities) = capabilities {
        request = request.header("ostrel-capabilities", capabilities);
    }
    let response = server(service)
        .oneshot(request.body(grpc_body(messages)?)?)
        .await?;
    let (parts, body) = response.into_parts();
    read_answer(&parts.headers, Body::new(body)).await
}

async fn read_answer(headers: &HeaderMap, body: Body) -> Fixture<Answer> {
    let mut body = Box::pin(body);
    let mut payload = Vec::new();
    let mut trailers = HeaderMap::new();
    while let Some(frame) = poll_fn(|context| Pin::as_mut(&mut body).poll_frame(context)).await {
        match frame?.into_data() {
            Ok(data) => payload.extend_from_slice(&data),
            Err(frame) => {
                if let Ok(carried) = frame.into_trailers() {
                    trailers = carried;
                }
            }
        }
    }
    let code = header_value(headers, GRPC_STATUS)
        .or_else(|| header_value(&trailers, GRPC_STATUS))
        .ok_or("the answer carries no status")?;
    Ok(Answer {
        code: Code::from(code.parse::<i32>()?),
        message: header_value(headers, GRPC_MESSAGE)
            .or_else(|| header_value(&trailers, GRPC_MESSAGE))
            .unwrap_or_default(),
        payload,
    })
}

/// The value of a header the gateway sets, which gRPC percent-encodes; only the escapes these tests produce
/// are decoded.
fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?;
    Some(value.replace("%20", " ").replace("%2C", ","))
}

fn header(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

fn create() -> CallHeader {
    CallHeader {
        op: OP.to_owned(),
        payload: Some(b"the request".to_vec()),
        ..CallHeader::default()
    }
}

#[tokio::test]
async fn an_admitted_call_is_accepted_then_final_and_the_rpc_completes_ok() -> Fixture<()> {
    let call_id = CallId::generate();
    let token = access_token().await?;
    let node = Node {
        admit: Some(Ok(admitted_call(call_id)?)),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })),
        look_up: None,
        ..Node::default()
    };

    let answer = call(node.service()?, "Invoke", &[header(create())], Some(&token)).await?;

    assert_eq!(answer.code, Code::Ok);
    let frames = answer.frames()?;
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
    Ok(())
}

#[tokio::test]
async fn a_failed_call_is_a_successful_rpc_carrying_its_final_frame() -> Fixture<()> {
    let token = access_token().await?;
    let node = Node {
        admit: Some(Err(AdmissionError::Rejected(Rejection::UnknownOp))),
        ..Node::default()
    };

    let answer = call(node.service()?, "Invoke", &[header(create())], Some(&token)).await?;

    assert_eq!(answer.code, Code::Ok, "a refused call is a completed rpc");
    let frames = answer.frames()?;
    assert_eq!(frames.len(), 1, "a final frame, with no accepted");
    let Some(invoke_server_frame::Frame::Final(ending)) = &frames[0].frame else {
        panic!("the only frame is final, got {:?}", frames[0]);
    };
    let outcome = ending
        .outcome
        .clone()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.detail, "unknown op");
    Ok(())
}

#[tokio::test]
async fn a_broken_protocol_fails_the_rpc_and_carries_no_frame() -> Fixture<()> {
    let token = access_token().await?;

    let answer = call(
        Node::default().service()?,
        "Invoke",
        &[InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq: 1,
                payload: b"an item".to_vec(),
            })),
        }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::InvalidArgument);
    assert_eq!(
        answer.message,
        "the first frame of a call stream must be its header"
    );
    assert!(answer.frames()?.is_empty(), "a failed rpc carries no frame");
    Ok(())
}

#[tokio::test]
async fn an_unauthenticated_call_fails_before_any_frame() -> Fixture<()> {
    let answer = call(
        Node::default().service()?,
        "Invoke",
        &[header(create())],
        None,
    )
    .await?;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert_eq!(answer.message, "the client access token is missing");
    assert!(answer.frames()?.is_empty(), "a failed rpc carries no frame");
    Ok(())
}

#[tokio::test]
async fn an_unauthenticated_attach_fails_before_any_frame() -> Fixture<()> {
    let answer = call(
        Node::default().service()?,
        "Attach",
        &[header(create())],
        None,
    )
    .await?;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert!(answer.frames()?.is_empty(), "a failed rpc carries no frame");
    Ok(())
}

const NO_TOKEN_AT_ALL: &str = "a user token is required";

fn on_a_public_listener() -> Node {
    Node {
        on_a_public_listener: true,
        ..Node::default()
    }
}

#[tokio::test]
async fn a_session_on_a_public_listener_without_a_client_token_is_refused_before_any_frame()
-> Fixture<()> {
    let answer = of_sdk(
        on_a_public_listener().service()?,
        "Session",
        &[hello()],
        None,
        Some("ostrel-rust/1.9.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert_eq!(answer.message, "the client access token is missing");
    assert!(
        answer.session_frames()?.is_empty(),
        "a refused rpc carries no frame"
    );
    Ok(())
}

#[tokio::test]
async fn a_session_on_a_public_listener_with_a_client_token_is_welcomed() -> Fixture<()> {
    let token = access_token().await?;

    let answer = of_sdk(
        on_a_public_listener().service()?,
        "Session",
        &[hello()],
        Some(&token),
        Some("ostrel-rust/1.9.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    assert_eq!(answer.session_frames()?.len(), 1, "a welcome");
    Ok(())
}

#[tokio::test]
async fn an_attach_on_a_public_listener_with_no_token_at_all_is_refused_in_a_final_frame()
-> Fixture<()> {
    let answer = call(
        on_a_public_listener().service()?,
        "Attach",
        &[AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Header(AttachHeader {
                call_id: CallId::generate().to_string(),
                ..AttachHeader::default()
            })),
        }],
        None,
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    let frames = answer.frames()?;
    let [frame] = frames.as_slice() else {
        panic!("one final frame, got {frames:?}");
    };
    let Some(invoke_server_frame::Frame::Final(ending)) = &frame.frame else {
        panic!("a refusal ends the stream with a final frame, got {frame:?}");
    };
    let outcome = ending.outcome.as_ref().ok_or("an outcome")?;
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.detail, NO_TOKEN_AT_ALL);
    Ok(())
}

#[tokio::test]
async fn a_cancel_and_a_status_read_on_a_public_listener_with_no_token_at_all_are_refused_with_a_status()
-> Fixture<()> {
    let cancel = call(
        on_a_public_listener().service()?,
        "Cancel",
        &[CancelRequest {
            selector: Some(cancel_request::Selector::CallId(
                CallId::generate().to_string(),
            )),
            ..CancelRequest::default()
        }],
        None,
    )
    .await?;
    let get = call(
        on_a_public_listener().service()?,
        "GetCall",
        &[GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        }],
        None,
    )
    .await?;

    assert_eq!(cancel.code, Code::Unauthenticated);
    assert_eq!(cancel.message, NO_TOKEN_AT_ALL);
    assert_eq!(get.code, Code::Unauthenticated);
    assert_eq!(get.message, NO_TOKEN_AT_ALL);
    Ok(())
}

#[tokio::test]
async fn a_status_read_on_a_public_listener_is_answered_to_a_client_token_alone() -> Fixture<()> {
    let token = access_token().await?;
    let node = Node {
        look_up: Some(CallLookup::Finished {
            op: OP.parse()?,
            cancel_requested: false,
            finished: Finished {
                outcome: ok_outcome(),
                response: "the response".into(),
                branches: Vec::new(),
            },
        }),
        on_a_public_listener: true,
        ..Node::default()
    };

    let answer = call(
        node.service()?,
        "GetCall",
        &[GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    Ok(())
}

#[tokio::test]
async fn a_status_read_answers_the_call_it_names() -> Fixture<()> {
    let token = access_token().await?;
    let node = Node {
        look_up: Some(CallLookup::Finished {
            op: OP.parse()?,
            cancel_requested: false,
            finished: Finished {
                outcome: ok_outcome(),
                response: "the response".into(),
                branches: Vec::new(),
            },
        }),
        ..Node::default()
    };

    let answer = call(
        node.service()?,
        "GetCall",
        &[GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    Ok(())
}

#[tokio::test]
async fn a_status_read_of_an_unknown_call_is_not_found() -> Fixture<()> {
    let token = access_token().await?;

    let answer = call(
        Node::default().service()?,
        "GetCall",
        &[GetCallRequest {
            call_id: CallId::generate().to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::NotFound);
    assert_eq!(answer.message, "unknown call");
    Ok(())
}

#[tokio::test]
async fn the_gateway_serves_nothing_but_its_own_service() -> Fixture<()> {
    let token = access_token().await?;

    let answer = call(
        Node::default().service()?,
        "Dispatch",
        &[InvokeClientFrame { frame: None }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::Unimplemented);
    Ok(())
}

#[tokio::test]
async fn an_invoke_of_an_sdk_this_release_no_longer_serves_carries_a_final_frame() -> Fixture<()> {
    let token = access_token().await?;
    let node = Node {
        admit: Some(Ok(admitted_call(CallId::generate())?)),
        ..Node::default()
    };

    let answer = of_sdk(
        node.service()?,
        "Invoke",
        &[header(create())],
        Some(&token),
        Some("ostrel-java/1.2.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok, "a refused sdk is a completed rpc");
    let frames = answer.frames()?;
    assert_eq!(frames.len(), 1, "a final frame, with no accepted");
    let Some(invoke_server_frame::Frame::Final(ending)) = &frames[0].frame else {
        panic!("the only frame is final, got {:?}", frames[0]);
    };
    let outcome = ending
        .outcome
        .clone()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.reject_reason(), RejectReason::SdkUnsupported);
    assert_eq!(
        outcome.detail,
        "the sdk of this request is older than this release of Ostrel serves"
    );
    Ok(())
}

#[tokio::test]
async fn an_attach_of_an_sdk_this_release_no_longer_serves_carries_a_final_frame() -> Fixture<()> {
    let token = access_token().await?;

    let answer = of_sdk(
        Node::default().service()?,
        "Attach",
        &[header(create())],
        Some(&token),
        Some("ostrel-java/1.2.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    assert_eq!(answer.frames()?.len(), 1, "a final frame, with no accepted");
    Ok(())
}

#[tokio::test]
async fn an_invoke_of_a_deprecated_sdk_runs() -> Fixture<()> {
    let call_id = CallId::generate();
    let token = access_token().await?;
    let node = Node {
        admit: Some(Ok(admitted_call(call_id)?)),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })),
        look_up: None,
        ..Node::default()
    };

    let answer = of_sdk(
        node.service()?,
        "Invoke",
        &[header(create())],
        Some(&token),
        Some("ostrel-java/1.4.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    assert_eq!(answer.frames()?.len(), 2, "accepted, then final");
    Ok(())
}

fn hello() -> SessionClientFrame {
    SessionClientFrame {
        frame: Some(session_client_frame::Frame::Hello(Hello {
            sdk: "ostrel-rust".to_owned(),
            sdk_version: RELEASE.to_owned(),
            protocol: "ostrel.gateway.v1".to_owned(),
            ..Hello::default()
        })),
    }
}

#[tokio::test]
async fn a_session_is_welcomed_and_ends_when_its_responder_stops_sending() -> Fixture<()> {
    let token = access_token().await?;

    let answer = of_sdk(
        Node::default().service()?,
        "Session",
        &[hello()],
        Some(&token),
        Some("ostrel-rust/1.9.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    let frames = answer.session_frames()?;
    assert_eq!(frames.len(), 1, "a welcome, and nothing more");
    let Some(session_server_frame::Frame::Welcome(welcome)) = &frames[0].frame else {
        panic!("the first frame is a welcome, got {:?}", frames[0]);
    };
    assert_eq!(welcome.session_id, SESSION);
    assert_eq!(welcome.node_id, NODE);
    Ok(())
}

#[tokio::test]
async fn a_session_whose_first_frame_is_not_a_hello_fails_the_rpc() -> Fixture<()> {
    let token = access_token().await?;

    let answer = call(
        Node::default().service()?,
        "Session",
        &[SessionClientFrame {
            frame: Some(session_client_frame::Frame::Drain(
                ostrel_gateway_proto::ostrel::gateway::v1::Drain {},
            )),
        }],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::InvalidArgument);
    assert_eq!(
        answer.message,
        "the first frame of a session must be its hello"
    );
    assert!(
        answer.session_frames()?.is_empty(),
        "a failed rpc carries no frame"
    );
    Ok(())
}

#[tokio::test]
async fn a_session_of_an_sdk_this_release_no_longer_serves_is_refused() -> Fixture<()> {
    let token = access_token().await?;

    let answer = of_sdk(
        Node::default().service()?,
        "Session",
        &[hello()],
        Some(&token),
        Some("ostrel-java/1.2.0"),
    )
    .await?;

    assert_eq!(answer.code, Code::FailedPrecondition);
    assert_eq!(
        answer.message,
        "the sdk of this request is older than this release of Ostrel serves"
    );
    Ok(())
}

#[tokio::test]
async fn an_unauthenticated_session_fails_before_any_frame() -> Fixture<()> {
    let answer = call(Node::default().service()?, "Session", &[hello()], None).await?;

    assert_eq!(answer.code, Code::Unauthenticated);
    assert!(
        answer.session_frames()?.is_empty(),
        "a session that cannot authenticate carries no frame"
    );
    Ok(())
}

fn east() -> BranchResult {
    BranchResult {
        group: "east".to_owned(),
        outcome: Some(ok_outcome()),
        payload: b"east".to_vec(),
    }
}

fn finished_with_east() -> Finished {
    Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches: vec![east()],
    }
}

/// A node whose plain poll answers with `Final` alone and whose wake of a caller sent branches adds the frame.
fn a_broadcast_that_ended() -> Node {
    Node {
        poll: Some(Waiting::Answered(finished_with_east())),
        branch_poll: Some(Polled {
            branches: vec![east()],
            waiting: Waiting::Answered(finished_with_east()),
            progress: None,
        }),
        ..Node::default()
    }
}

fn kinds(frames: &[InvokeServerFrame]) -> Vec<&'static str> {
    frames
        .iter()
        .map(|frame| match &frame.frame {
            Some(invoke_server_frame::Frame::Accepted(_)) => "accepted",
            Some(invoke_server_frame::Frame::Branch(_)) => "branch",
            Some(invoke_server_frame::Frame::Progress(_)) => "progress",
            Some(invoke_server_frame::Frame::Final(_)) => "final",
            _ => "other",
        })
        .collect()
}

#[tokio::test]
async fn an_invoke_whose_capabilities_name_broadcast_is_sent_a_frame_per_branch_and_any_other_is_not()
-> Fixture<()> {
    let token = access_token().await?;
    let call_id = CallId::generate();
    for (capabilities, expected) in [
        ("broadcast", vec!["accepted", "branch", "final"]),
        (
            "attach, broadcast ,progress",
            vec!["accepted", "branch", "final"],
        ),
        ("attach,progress", vec!["accepted", "final"]),
        ("broadcasts", vec!["accepted", "final"]),
        ("", vec!["accepted", "final"]),
    ] {
        let answer = listing(
            a_broadcast_that_ended_for(call_id)?.service()?,
            "Invoke",
            &[header(create())],
            &token,
            capabilities,
        )
        .await?;

        assert_eq!(answer.code, Code::Ok, "{capabilities:?}");
        assert_eq!(kinds(&answer.frames()?), expected, "{capabilities:?}");
    }
    let answer = call(
        a_broadcast_that_ended_for(call_id)?.service()?,
        "Invoke",
        &[header(create())],
        Some(&token),
    )
    .await?;
    assert_eq!(
        kinds(&answer.frames()?),
        vec!["accepted", "final"],
        "no capability header"
    );
    Ok(())
}

fn a_broadcast_that_ended_for(call_id: CallId) -> Fixture<Node> {
    Ok(Node {
        admit: Some(Ok(admitted_call(call_id)?)),
        ..a_broadcast_that_ended()
    })
}

fn attaching(call_id: CallId) -> AttachClientFrame {
    AttachClientFrame {
        frame: Some(attach_client_frame::Frame::Header(AttachHeader {
            call_id: call_id.to_string(),
            ..AttachHeader::default()
        })),
    }
}

#[tokio::test]
async fn an_attach_whose_capabilities_name_broadcast_is_sent_a_frame_per_branch_and_any_other_is_not()
-> Fixture<()> {
    let token = access_token().await?;
    let call_id = CallId::generate();
    let waiting = || Node {
        attach: Some(Attached::Waiting(Attachment::of_broadcast(
            call_id,
            Ts::try_from(1_800_000_030_000_000_i64).expect("an instant"),
        ))),
        ..a_broadcast_that_ended()
    };
    for (capabilities, expected) in [
        ("broadcast", vec!["accepted", "branch", "final"]),
        ("attach, broadcast", vec!["accepted", "branch", "final"]),
        ("attach", vec!["accepted", "final"]),
        ("", vec!["accepted", "final"]),
    ] {
        let answer = listing(
            waiting().service()?,
            "Attach",
            &[attaching(call_id)],
            &token,
            capabilities,
        )
        .await?;

        assert_eq!(answer.code, Code::Ok, "{capabilities:?}");
        assert_eq!(kinds(&answer.frames()?), expected, "{capabilities:?}");
    }
    Ok(())
}

#[tokio::test]
async fn an_attach_to_a_finished_broadcast_sends_every_branch_only_to_a_caller_that_lists_broadcast()
-> Fixture<()> {
    let token = access_token().await?;
    let call_id = CallId::generate();
    let finished = || Node {
        attach: Some(Attached::Finished(finished_with_east())),
        ..Node::default()
    };

    let capable = listing(
        finished().service()?,
        "Attach",
        &[attaching(call_id)],
        &token,
        "broadcast",
    )
    .await?;
    let declining = listing(
        finished().service()?,
        "Attach",
        &[attaching(call_id)],
        &token,
        "attach",
    )
    .await?;

    assert_eq!(kinds(&capable.frames()?), vec!["branch", "final"]);
    assert_eq!(kinds(&declining.frames()?), vec!["final"]);
    Ok(())
}

fn a_call_that_reported_and_ended() -> Fixture<Node> {
    let ended = || Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches: Vec::new(),
    };
    Ok(Node {
        poll: Some(Waiting::Answered(ended())),
        branch_poll: Some(Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(ended()),
            progress: None,
        }),
        report: Some(Reported {
            report: Progress {
                percent: Some(40),
                message: "exporting".to_owned(),
                at: None,
            },
            read_at: Ts::try_from(10_000_000_i64)?,
        }),
        ..Node::default()
    })
}

const CAPABILITIES_AND_THE_FRAMES_THEY_ARE_SENT: [(&str, [&str; 3]); 6] = [
    ("progress", ["accepted", "progress", "final"]),
    (
        "attach, broadcast ,progress",
        ["accepted", "progress", "final"],
    ),
    ("broadcast", ["accepted", "final", ""]),
    ("progresses", ["accepted", "final", ""]),
    ("attach", ["accepted", "final", ""]),
    ("", ["accepted", "final", ""]),
];

fn frames_sent(expected: [&'static str; 3]) -> Vec<&'static str> {
    expected
        .into_iter()
        .filter(|kind| !kind.is_empty())
        .collect()
}

#[tokio::test]
async fn an_invoke_whose_capabilities_name_progress_is_sent_the_report_of_its_call_and_any_other_is_not()
-> Fixture<()> {
    let token = access_token().await?;
    let call_id = CallId::generate();
    for (capabilities, expected) in CAPABILITIES_AND_THE_FRAMES_THEY_ARE_SENT {
        let node = Node {
            admit: Some(Ok(admitted_call(call_id)?)),
            ..a_call_that_reported_and_ended()?
        };
        let answer = listing(
            node.service()?,
            "Invoke",
            &[header(create())],
            &token,
            capabilities,
        )
        .await?;

        assert_eq!(answer.code, Code::Ok, "{capabilities:?}");
        assert_eq!(
            kinds(&answer.frames()?),
            frames_sent(expected),
            "{capabilities:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_attach_whose_capabilities_name_progress_is_sent_the_report_of_its_call_and_any_other_is_not()
-> Fixture<()> {
    let token = access_token().await?;
    let call_id = CallId::generate();
    for (capabilities, expected) in CAPABILITIES_AND_THE_FRAMES_THEY_ARE_SENT {
        let node = Node {
            attach: Some(Attached::Waiting(Attachment::new(
                call_id,
                Ts::try_from(1_800_000_030_000_000_i64).expect("an instant"),
            ))),
            ..a_call_that_reported_and_ended()?
        };
        let answer = listing(
            node.service()?,
            "Attach",
            &[attaching(call_id)],
            &token,
            capabilities,
        )
        .await?;

        assert_eq!(answer.code, Code::Ok, "{capabilities:?}");
        assert_eq!(
            kinds(&answer.frames()?),
            frames_sent(expected),
            "{capabilities:?}"
        );
    }
    Ok(())
}

/// The status read after a cancel, for a scenario whose cancels answer nothing: no call is found.
fn nothing_to_look_up_after_a_cancel() -> LookUpAfterCancel {
    Arc::new(|_party, call_id, _listener| {
        Box::pin(async move { Err(CallRefused::NotFound { call_id }) })
    })
}

/// The service of `node` on a listener whose largest message is `largest` bytes.
fn on_a_listener_taking(node: Node, largest: u64) -> Fixture<GatewayService> {
    let mut service = node.service()?;
    service.authentication = CallerAuthentication::new(
        ListenerConfig {
            max_message_bytes: ostrel_config::ByteSize::from_bytes(largest),
            ..listener()
        },
        caller_auth()?,
        Arc::new(|| at(NOW)),
    );
    Ok(service)
}

fn a_call_of_a_kilobyte() -> CallHeader {
    CallHeader {
        payload: Some(vec![b'x'; 1024]),
        ..create()
    }
}

#[tokio::test]
async fn a_message_past_the_largest_message_of_the_listener_is_refused() -> Fixture<()> {
    let token = access_token().await?;
    let node = Node::default();

    let answer = call(
        on_a_listener_taking(node, 512)?,
        "Invoke",
        &[header(a_call_of_a_kilobyte())],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::OutOfRange);
    assert!(
        answer.frames()?.is_empty(),
        "a refused rpc carries no frame"
    );
    Ok(())
}

#[tokio::test]
async fn the_same_message_within_the_largest_message_of_the_listener_is_taken() -> Fixture<()> {
    let call_id = CallId::generate();
    let token = access_token().await?;
    let node = Node {
        admit: Some(Ok(admitted_call(call_id)?)),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })),
        look_up: None,
        ..Node::default()
    };

    let answer = call(
        on_a_listener_taking(node, 2048)?,
        "Invoke",
        &[header(a_call_of_a_kilobyte())],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::Ok);
    Ok(())
}

#[tokio::test]
async fn a_message_the_node_would_send_past_the_largest_message_of_the_listener_is_not_sent()
-> Fixture<()> {
    let call_id = CallId::generate();
    let token = access_token().await?;
    let node = Node {
        admit: Some(Ok(admitted_call(call_id)?)),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: vec![b'y'; 1024].into(),
            branches: Vec::new(),
        })),
        look_up: None,
        ..Node::default()
    };

    let answer = call(
        on_a_listener_taking(node, 512)?,
        "Invoke",
        &[header(create())],
        Some(&token),
    )
    .await?;

    assert_eq!(answer.code, Code::OutOfRange);
    assert!(
        answer.message.ends_with("the limit is: 512 bytes"),
        "{}",
        answer.message
    );
    Ok(())
}

#[tokio::test]
async fn a_message_of_exactly_the_largest_message_of_the_listener_is_taken_and_one_byte_more_is_not()
-> Fixture<()> {
    let token = access_token().await?;
    let frame = header(CallHeader {
        payload: Some(vec![b'x'; 400]),
        ..create()
    });
    let exact = u64::try_from(prost::Message::encoded_len(&frame))?;

    let at_the_limit = call(
        on_a_listener_taking(answering_ok()?, exact)?,
        "Invoke",
        std::slice::from_ref(&frame),
        Some(&token),
    )
    .await?;
    let past_the_limit = call(
        on_a_listener_taking(answering_ok()?, exact - 1)?,
        "Invoke",
        std::slice::from_ref(&frame),
        Some(&token),
    )
    .await?;

    assert_eq!(at_the_limit.code, Code::Ok);
    assert_eq!(past_the_limit.code, Code::OutOfRange);
    Ok(())
}

fn answering_ok() -> Fixture<Node> {
    Ok(Node {
        admit: Some(Ok(admitted_call(CallId::generate())?)),
        poll: Some(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })),
        look_up: None,
        ..Node::default()
    })
}
