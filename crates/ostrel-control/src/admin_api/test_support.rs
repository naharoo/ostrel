//! Tokens, principals and scripted pipeline calls shared by the Admin API tests.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{FetchKeySet, JwksRefreshPolicy, KeySetFetch};
use ostrel_auth::control::{ControlAuth, ControlPrincipal};
use ostrel_auth::jwt::KeySet;
use ostrel_auth::token_issuers::{BearerToken, TokenIssuers};
use ostrel_config::{CelExpression, ConfigDuration, ControlRoles, SigningAlgorithm, TokenIssuer};
use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_registry::pipeline::{
    CheckReport, PipelineError, PushReport, PushRequest, RevisionChange, RevisionNumber,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use tracing::Dispatch;
use tracing::dispatcher::DefaultGuard;

use crate::admin_api::{AdminReads, AdminWrites, Read, ReadError, WriteError, WriteTasks};

type AdminWrite<Q, T> = crate::admin_api::Write<Q, T>;

pub(crate) const NOW: u64 = 1_800_000_000;
pub(crate) const CORP: &str = "https://login.acme.com";
pub(crate) const AUDIENCE: &str = "ostrel-control";
const SEED: [u8; 32] = [7; 32];
pub(crate) const CONTENT_HASH: &str =
    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn key_pair() -> &'static Ed25519KeyPair {
    static PAIR: OnceLock<Ed25519KeyPair> = OnceLock::new();
    PAIR.get_or_init(|| Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap())
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn key_set() -> KeySet {
    let jwk = json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": b64(key_pair().public_key().as_ref()),
        "kid": "corp-1",
    });
    KeySet::from_jwks_document(json!({"keys": [jwk]}).to_string().as_bytes()).unwrap()
}

fn compiler() -> CelCompiler {
    CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    )
}

fn issuer() -> TokenIssuer {
    TokenIssuer {
        name: "corp".to_owned(),
        issuer: CORP.to_owned(),
        jwks_uri: None,
        audiences: vec![AUDIENCE.to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            ("subject", "claims.sub"),
            ("email", "claims.email"),
            ("groups", "claims.groups"),
        ]
        .into_iter()
        .map(|(name, expression)| (name.to_owned(), CelExpression::new(expression)))
        .collect(),
        required_attributes: Vec::new(),
    }
}

fn fetch() -> FetchKeySet {
    Arc::new(|| {
        let keys = key_set();
        let fetched: KeySetFetch = Box::pin(async move { Ok(keys) });
        fetched
    })
}

fn roles() -> ControlRoles {
    ControlRoles {
        viewer: Some(CelExpression::new("has(control.email)")),
        operator: Some(CelExpression::new("'ostrel-operators' in control.groups")),
        admin: Some(CelExpression::new("'ostrel-admins' in control.groups")),
    }
}

/// Control auth trusting issuer `corp`, whose roles are the spec's.
pub(crate) fn control_auth() -> ControlAuth {
    let cel = compiler();
    let issuers = TokenIssuers::new(
        vec![(issuer(), fetch())],
        &cel,
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    ControlAuth::new(issuers, &roles(), &cel).unwrap()
}

fn claims(subject: &str, email: Option<&str>, groups: Option<&[&str]>) -> Value {
    let mut claims = json!({
        "iss": CORP,
        "aud": AUDIENCE,
        "sub": subject,
        "iat": NOW,
        "exp": NOW + 600,
    });
    if let Some(email) = email {
        claims["email"] = json!(email);
    }
    if let Some(groups) = groups {
        claims["groups"] = json!(groups);
    }
    claims
}

/// A signed bearer token of issuer `corp`.
pub(crate) fn token(subject: &str, email: Option<&str>, groups: Option<&[&str]>) -> BearerToken {
    let header = json!({"alg": "EdDSA", "kid": "corp-1"});
    let claims = claims(subject, email, groups);
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let signature = key_pair().sign(input.as_bytes());
    BearerToken::new(format!("{input}.{}", b64(signature.as_ref())))
}

/// A token whose subject holds the admin role.
pub(crate) fn admin_token() -> BearerToken {
    token(
        "root",
        Some("root@acme.com"),
        Some(&["ostrel-admins", "ostrel-operators"]),
    )
}

/// A token whose subject holds the operator role and no more.
pub(crate) fn operator_token() -> BearerToken {
    token("olga", Some("olga@acme.com"), Some(&["ostrel-operators"]))
}

/// A token whose subject holds the viewer role only.
pub(crate) fn viewer_token() -> BearerToken {
    token("ann", Some("ann@acme.com"), Some(&[]))
}

/// A token whose subject holds no role at all.
pub(crate) fn roleless_token() -> BearerToken {
    token("sam", None, None)
}

/// A token signed by another key, so its signature does not verify.
pub(crate) fn forged_token() -> BearerToken {
    let other = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    let header = json!({"alg": "EdDSA", "kid": "corp-1"});
    let claims = claims("root", Some("root@acme.com"), Some(&["ostrel-admins"]));
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let signature = other.sign(input.as_bytes());
    BearerToken::new(format!("{input}.{}", b64(signature.as_ref())))
}

/// A token of an issuer no token issuer trusts, signed by the trusted key so only its `iss` refuses it.
pub(crate) fn foreign_issuer_token() -> BearerToken {
    let header = json!({"alg": "EdDSA", "kid": "corp-1"});
    let mut claims = claims("root", Some("root@acme.com"), Some(&["ostrel-admins"]));
    claims["iss"] = json!("https://login.other.example");
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let signature = key_pair().sign(input.as_bytes());
    BearerToken::new(format!("{input}.{}", b64(signature.as_ref())))
}

/// The current time of the test tokens.
pub(crate) fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)
}

/// The content hash the scripted reports carry.
pub(crate) fn content_hash() -> ContentHash {
    CONTENT_HASH.parse().unwrap()
}

/// A report of a contract that passed every check.
pub(crate) fn check_report() -> CheckReport {
    CheckReport {
        content_hash: content_hash(),
        previous: None,
        warnings: Vec::new(),
        removed_ops: Vec::new(),
        forced_changes: Vec::new(),
    }
}

/// A report of a push that wrote revision 3.
pub(crate) fn push_report() -> PushReport {
    PushReport {
        revision: RevisionNumber::try_from(3u32).unwrap(),
        change: RevisionChange::Unchanged,
        checked: check_report(),
    }
}

/// The calls a scripted pipeline function received.
#[derive(Clone, Default)]
pub(crate) struct Calls(Arc<Mutex<Vec<(ControlPrincipal, PushRequest)>>>);

impl Calls {
    pub(crate) fn calls(&self) -> Vec<(ControlPrincipal, PushRequest)> {
        self.0.lock().unwrap().clone()
    }
}

/// A check that answers `answer` and records what it was called with.
pub(crate) fn scripted_check(
    answer: impl Fn() -> Result<CheckReport, PipelineError> + Send + Sync + 'static,
) -> (crate::admin_api::ContractCheck, Calls) {
    let calls = Calls::default();
    let recorded = calls.clone();
    let check = crate::admin_api::ContractCheck::new(move |principal, request| {
        recorded.0.lock().unwrap().push((principal, request));
        let answer = answer();
        Box::pin(async move { answer })
    });
    (check, calls)
}

/// A push that answers `answer` and records what it was called with.
pub(crate) fn scripted_push(
    answer: impl Fn() -> Result<PushReport, PipelineError> + Send + Sync + 'static,
) -> (crate::admin_api::ContractPush, Calls) {
    let calls = Calls::default();
    let recorded = calls.clone();
    let push = crate::admin_api::ContractPush::new(move |principal, request| {
        recorded.0.lock().unwrap().push((principal, request));
        let answer = answer();
        Box::pin(async move { answer })
    });
    (push, calls)
}

/// The queries a scripted read received.
pub(crate) struct Queries<Q>(Arc<Mutex<Vec<Q>>>);

impl<Q> Clone for Queries<Q> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<Q: Clone> Queries<Q> {
    pub(crate) fn received(&self) -> Vec<Q> {
        self.0.lock().unwrap().clone()
    }
}

/// A read that answers `answer` and records what it was asked.
pub(crate) fn scripted_read<Q: Clone + Send + 'static, T: Send + 'static>(
    answer: impl Fn() -> Result<T, ReadError> + Send + Sync + 'static,
) -> (Read<Q, T>, Queries<Q>) {
    let queries = Queries(Arc::new(Mutex::new(Vec::new())));
    let recorded = queries.clone();
    let read = Read::new(move |query: Q| {
        recorded.0.lock().unwrap().push(query);
        let answer = answer();
        Box::pin(async move { answer })
    });
    (read, queries)
}

/// `inner`, except that while `down` is set it fails with the unavailable problem `why`.
pub(crate) fn failing_while<Q: Send + 'static, T: Send + 'static>(
    down: Arc<std::sync::atomic::AtomicBool>,
    why: &str,
    inner: Read<Q, T>,
) -> Read<Q, T> {
    let why = why.to_owned();
    Read::new(move |query: Q| {
        if down.load(std::sync::atomic::Ordering::SeqCst) {
            let error = ReadError::Unavailable(why.clone());
            Box::pin(async move { Err(error) })
        } else {
            let inner = inner.clone();
            Box::pin(async move { inner.read(query).await })
        }
    })
}

/// Every read of the Admin API, none of which the test using it may reach; a test replaces the ones it scripts.
pub(crate) fn unreachable_reads() -> AdminReads {
    AdminReads {
        audit: unreachable_read(),
        calls: unreachable_read(),
        calls_shown: unreachable_read(),
        call: unreachable_read(),
        payload: unreachable_read(),
        config: unreachable_read(),
        ops: unreachable_read(),
        op: unreachable_read(),
        counts: unreachable_read(),
        streams: unreachable_read(),
        registrations: unreachable_read(),
        nodes: unreachable_read(),
        shards: unreachable_read(),
        listeners: unreachable_read(),
        clients: unreachable_read(),
        dedup: unreachable_read(),
        contracts: unreachable_read(),
        contract: unreachable_read(),
        revisions: unreachable_read(),
        revision: unreachable_read(),
        diff: unreachable_read(),
    }
}

/// The commands a scripted write received.
pub(crate) type Commands<Q> = Queries<Q>;

/// A write that answers `answer` and records what it was commanded.
pub(crate) fn scripted_write<Q: Clone + Send + 'static, T: Send + 'static>(
    answer: impl Fn() -> Result<T, WriteError> + Send + Sync + 'static,
) -> (AdminWrite<Q, T>, Commands<Q>) {
    let commands = Queries(Arc::new(Mutex::new(Vec::new())));
    let recorded = commands.clone();
    let write = AdminWrite::new(move |command: Q| {
        recorded.0.lock().unwrap().push(command);
        let answer = answer();
        Box::pin(async move { answer })
    });
    (write, commands)
}

/// The gate of a held write: the test learns that the write has begun, and decides when it ends.
pub(crate) struct Hold {
    entered: Arc<tokio::sync::Semaphore>,
    release: Arc<tokio::sync::Semaphore>,
}

impl Hold {
    /// Completes once the write has begun.
    pub(crate) async fn entered(&self) {
        self.entered.acquire().await.unwrap().forget();
    }

    /// Lets the write answer.
    pub(crate) fn release(&self) {
        self.release.add_permits(1);
    }
}

/// A write that answers `answer` once its `Hold` releases it, however long the request that asked for it lives.
pub(crate) fn held_write<Q: Send + 'static, T: Send + 'static>(
    answer: impl Fn() -> Result<T, WriteError> + Send + Sync + 'static,
) -> (AdminWrite<Q, T>, Hold) {
    let entered = Arc::new(tokio::sync::Semaphore::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let hold = Hold {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    };
    let write = AdminWrite::new(move |_command: Q| {
        entered.add_permits(1);
        let release = Arc::clone(&release);
        let answer = answer();
        Box::pin(async move {
            release.acquire().await.unwrap().forget();
            answer
        })
    });
    (write, hold)
}

/// Every write of the Admin API, none of which the test using it may reach; a test replaces the ones it scripts.
pub(crate) fn unreachable_writes() -> AdminWrites {
    AdminWrites {
        tasks: WriteTasks::default(),
        cancel: unreachable_write(),
        cancel_matching: unreachable_write(),
        remove_registration: unreachable_write(),
        delete_contract: unreachable_write(),
    }
}

/// A write no test of the route using it may reach.
pub(crate) fn unreachable_write<Q: Send + 'static, T: Send + 'static>() -> AdminWrite<Q, T> {
    AdminWrite::new(|_command: Q| panic!("the route did not ask for this write"))
}

/// A read no test of the route using it may reach.
pub(crate) fn unreachable_read<Q: Send + 'static, T: Send + 'static>() -> Read<Q, T> {
    Read::new(|_query: Q| panic!("the route did not ask for this read"))
}

/// The log output a tracing subscriber writes for the current thread.
#[derive(Clone)]
pub(crate) struct CapturedLog {
    buffer: Arc<Mutex<Vec<u8>>>,
    writer: LogWriter,
    dispatch: Arc<Dispatch>,
}

impl Default for CapturedLog {
    fn default() -> Self {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let writer = LogWriter(Arc::clone(&buffer));
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let writer = LogWriter(Arc::clone(&buffer));
        Self {
            buffer,
            writer,
            dispatch: Arc::new(Dispatch::new(subscriber)),
        }
    }
}

impl CapturedLog {
    /// The log output written so far.
    pub(crate) fn text(&self) -> String {
        let mut writer = self.writer.clone();
        writer.flush().unwrap();
        String::from_utf8(self.buffer.lock().unwrap().clone()).unwrap()
    }

    /// Makes this log the one the current thread writes to, until the guard is dropped.
    pub(crate) fn guard(&self) -> DefaultGuard {
        enable_every_callsite_for_every_thread();
        tracing::dispatcher::set_default(self.dispatch.as_ref())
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

#[derive(Clone)]
struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        buffer.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// The Admin API over `reads`, with no contract pipeline and an audit log that only logs.
pub(crate) fn app_over(reads: AdminReads) -> axum::Router {
    app_over_all(reads, unreachable_writes())
}

/// The Admin API over `writes`, whose reads no test using it may reach.
pub(crate) fn app_writing(writes: AdminWrites) -> axum::Router {
    app_over_all(unreachable_reads(), writes)
}

pub(crate) fn app_over_all(reads: AdminReads, writes: AdminWrites) -> axum::Router {
    app_with_source(source(1_000, &[]), reads, writes)
}

/// The sources the tests of one request see: refusals of `burst` (at one a second, or at `burst` a second
/// where the limit would be more than a minute of the rate), by a clock that stands still,
/// and `networks` trusted as proxies.
pub(crate) fn source(burst: u32, networks: &[&str]) -> crate::ClientSource {
    let limits = Arc::new(ostrel_auth::client::TokenEndpointLimits::new(
        ostrel_auth::client::RateLimit::new(
            std::num::NonZeroU32::new(if burst > 60 { burst } else { 1 }).unwrap(),
            std::num::NonZeroU32::new(burst).unwrap(),
        )
        .unwrap(),
    ));
    let proxies = ostrel_auth::client::TrustedProxies::new(
        networks
            .iter()
            .map(|network| network.parse::<ostrel_config::Cidr>().unwrap())
            .collect(),
    );
    crate::ClientSource::new(proxies, limits, Arc::new(now))
}

pub(crate) fn app_with_source(
    source: crate::ClientSource,
    reads: AdminReads,
    writes: AdminWrites,
) -> axum::Router {
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    app_with_check(source, check, reads, writes)
}

/// The Admin API whose contract check is `check`.
pub(crate) fn app_with_check(
    source: crate::ClientSource,
    check: crate::admin_api::ContractCheck,
    reads: AdminReads,
    writes: AdminWrites,
) -> axum::Router {
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    crate::admin_api::router(crate::admin_api::AdminApiState {
        failures: ostrel_core::auth_failures::AuthFailures::default(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(ostrel_core::audit::AuditLog::log_only(Arc::new(|| {
            Some(ostrel_values::Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        reads,
        writes,
        source,
    })
}

/// A request with the headers given and from `peer`: the status, the headers and the body as text.
pub(crate) async fn send_raw(
    app: axum::Router,
    method: axum::http::Method,
    path: &str,
    headers: &[(&str, &str)],
    peer: [u8; 4],
) -> (axum::http::StatusCode, axum::http::HeaderMap, String) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(axum::body::Body::empty()).unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            peer, 40_000,
        ))));
    let response = app.oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    (
        parts.status,
        parts.headers,
        String::from_utf8(body.to_vec()).unwrap(),
    )
}

/// A GET of `path` bearing `token`: the status and the body as text.
pub(crate) async fn get_text(
    app: axum::Router,
    path: &str,
    token: &BearerToken,
) -> (axum::http::StatusCode, String) {
    send_text(app, axum::http::Method::GET, path, token, None).await
}

/// Asserts that a GET of `path` bearing the roleless token is refused 403 with the forbidden problem and
/// a `control.denied` record, which is what every route that needs a role answers.
pub(crate) async fn assert_refused_for_want_of_a_role(app: axum::Router, path: &str) {
    let log = CapturedLog::default();

    let (status, body) = {
        let _guard = log.guard();
        get_json(app, path, &roleless_token()).await
    };

    assert_eq!(status, axum::http::StatusCode::FORBIDDEN, "{path}");
    assert_eq!(
        body,
        serde_json::json!({
            "type": "urn:ostrel:control:forbidden",
            "title": "Forbidden",
            "status": 403,
            "detail": "the bearer token grants no control role",
            "ok": false,
            "errors": [],
            "warnings": []
        }),
        "{path}"
    );
    let audited = log.text();
    assert!(
        audited.contains(
            "subject=sam client_id= ip=10.0.0.1 action=control.denied target= outcome=denied"
        ),
        "{path}: {audited}"
    );
    assert!(
        audited.contains("details=detail=the bearer token grants no control role"),
        "{path}: {audited}"
    );
}

/// A POST of the JSON `body` to `path` bearing `token`: the status and the body as JSON.
pub(crate) async fn post_json(
    app: axum::Router,
    path: &str,
    token: &BearerToken,
    body: &str,
) -> (axum::http::StatusCode, Value) {
    let (status, text) = send_text(
        app,
        axum::http::Method::POST,
        path,
        token,
        Some(body.to_owned()),
    )
    .await;
    (status, serde_json::from_str(&text).unwrap())
}

/// A DELETE of `path` bearing `token`: the status and the body as JSON.
pub(crate) async fn delete_json(
    app: axum::Router,
    path: &str,
    token: &BearerToken,
) -> (axum::http::StatusCode, Value) {
    let (status, text) = send_text(app, axum::http::Method::DELETE, path, token, None).await;
    (status, serde_json::from_str(&text).unwrap())
}

async fn send_text(
    app: axum::Router,
    method: axum::http::Method,
    path: &str,
    token: &BearerToken,
    body: Option<String>,
) -> (axum::http::StatusCode, String) {
    let content_type = body.as_ref().map(|_| "application/json");
    let (status, _content_type, text) = send_full(
        app,
        method,
        path,
        token,
        content_type,
        body.map(String::into_bytes),
    )
    .await;
    (status, text)
}

/// A request of `method` to `path` bearing `token`, with the content type and the body given: the status, the
/// content type of the answer and its body as text.
pub(crate) async fn send_full(
    app: axum::Router,
    method: axum::http::Method,
    path: &str,
    token: &BearerToken,
    content_type: Option<&str>,
    body: Option<Vec<u8>>,
) -> (axum::http::StatusCode, Option<String>, String) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", token.expose()),
        );
    if let Some(content_type) = content_type {
        request = request.header(axum::http::header::CONTENT_TYPE, content_type);
    }
    let mut request = request
        .body(axum::body::Body::from(body.unwrap_or_default()))
        .unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [10, 0, 0, 1],
            40_000,
        ))));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .map(|value| value.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        content_type,
        String::from_utf8(body.to_vec()).unwrap(),
    )
}

/// A GET of `path` bearing `token`: the status and the body as JSON.
pub(crate) async fn get_json(
    app: axum::Router,
    path: &str,
    token: &BearerToken,
) -> (axum::http::StatusCode, Value) {
    let (status, text) = get_text(app, path, token).await;
    (status, serde_json::from_str(&text).unwrap())
}
