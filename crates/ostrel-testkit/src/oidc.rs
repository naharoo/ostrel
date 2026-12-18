//! A fake OIDC issuer for tests of the UI's login: discovery, a key set, an authorization endpoint that
//! signs in a configured user without a form, and a token endpoint that enforces what a real issuer does and a
//! relying party depends on: one registered client and redirect address, PKCE (S256), codes good once, and the
//! client's secret. It signs ID tokens with Ed25519 and can be made to issue them for another audience, with
//! another nonce or at another time, and to refuse the next token request.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const KEY_ID: &str = "fake-oidc-1";
const ID_TOKEN_LIFETIME: Duration = Duration::from_secs(300);

/// The one client the issuer knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcClient {
    pub client_id: String,
    /// A confidential client's secret, sent as `client_secret_basic`; a public client has none and names itself in
    /// the body.
    pub client_secret: Option<String>,
    /// The only address the issuer sends a person back to.
    pub redirect_uri: String,
}

/// A request the authorization endpoint served, with its query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationRequest {
    pub query: BTreeMap<String, String>,
}

/// A request the token endpoint served, with its form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRequest {
    pub form: BTreeMap<String, String>,
}

/// A request the revocation endpoint served, with its form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationRequest {
    pub form: BTreeMap<String, String>,
}

struct IssuedCode {
    challenge: String,
    nonce: Option<String>,
    redirect_uri: String,
    claims: Map<String, Value>,
    spent: bool,
}

/// What nonce an ID token carries.
enum NonceOverride {
    /// The one of the authorization request.
    AsRequested,
    Omitted,
    Is(String),
}

struct State {
    client: OidcClient,
    now: SystemTime,
    keys: Ed25519KeyPair,
    user: Option<Map<String, Value>>,
    audience: Option<String>,
    /// Whether the access token is the signed token of the ID token rather than an opaque one.
    access_is_signed: bool,
    nonce: NonceOverride,
    refuse_next: Option<&'static str>,
    refuse_next_revocation: Option<u16>,
    codes: HashMap<String, IssuedCode>,
    authorizations: Vec<AuthorizationRequest>,
    tokens: Vec<TokenRequest>,
    revocations: Vec<RevocationRequest>,
    base: String,
}

type Shared = Arc<Mutex<State>>;

fn locked(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running fake issuer. It stops when dropped.
pub struct FakeOidcIssuer {
    address: SocketAddr,
    state: Shared,
    task: JoinHandle<()>,
}

impl FakeOidcIssuer {
    /// An issuer on a loopback port that knows `client` and dates its tokens `now`.
    #[expect(
        clippy::expect_used,
        reason = "a test harness that cannot bind a loopback port or make a key cannot run any scenario"
    )]
    pub async fn start(client: OidcClient, now: SystemTime) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port is free");
        let address = listener
            .local_addr()
            .expect("a bound socket has an address");
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .expect("the system generates a key");
        let keys = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("a generated key parses");
        let state: Shared = Arc::new(Mutex::new(State {
            client,
            now,
            keys,
            user: None,
            audience: None,
            access_is_signed: false,
            nonce: NonceOverride::AsRequested,
            refuse_next: None,
            refuse_next_revocation: None,
            codes: HashMap::new(),
            authorizations: Vec::new(),
            tokens: Vec::new(),
            revocations: Vec::new(),
            base: format!("http://{address}"),
        }));
        let served = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&served)));
            }
        });
        Self {
            address,
            state,
            task,
        }
    }

    /// The issuer's name and base URL.
    pub fn issuer(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The person the authorization endpoint signs in from now on: the claims of the ID token, `sub` among them.
    pub fn sign_in_as(&self, claims: &Value) {
        locked(&self.state).user = claims.as_object().cloned();
    }

    /// Nobody is signed in: the authorization endpoint answers `access_denied`.
    pub fn sign_in_nobody(&self) {
        locked(&self.state).user = None;
    }

    /// ID tokens are issued for `audience` instead of the client.
    pub fn issue_for_audience(&self, audience: &str) {
        locked(&self.state).audience = Some(audience.to_owned());
    }

    /// The access token the token endpoint gives is a signed token with the claims of the ID token, as an issuer
    /// that issues JWT access tokens gives, so that a resource server can verify it.
    pub fn issue_signed_access_tokens(&self) {
        locked(&self.state).access_is_signed = true;
    }

    /// ID tokens carry `nonce` instead of the one of the request, or none.
    pub fn issue_nonce(&self, nonce: Option<&str>) {
        locked(&self.state).nonce = nonce.map_or(NonceOverride::Omitted, |nonce| {
            NonceOverride::Is(nonce.to_owned())
        });
    }

    /// The clock tokens are dated by.
    pub fn set_now(&self, now: SystemTime) {
        locked(&self.state).now = now;
    }

    /// The next token request, whatever it carries and without spending its code, is answered 400 with `error`.
    pub fn refuse_next_token_request(&self, error: &'static str) {
        locked(&self.state).refuse_next = Some(error);
    }

    /// The next revocation request, whatever it carries, is answered with `status`.
    pub fn refuse_next_revocation(&self, status: u16) {
        locked(&self.state).refuse_next_revocation = Some(status);
    }

    /// The requests the revocation endpoint served, in order.
    pub fn revocation_requests(&self) -> Vec<RevocationRequest> {
        locked(&self.state).revocations.clone()
    }

    /// What a browser sent to `authorization_url` would be redirected to, without the browser: the address to
    /// return to with a code and the state, or with an error. Empty where the issuer would show an error page
    /// instead of redirecting. The request is recorded as one the endpoint served.
    pub fn sign_in(&self, authorization_url: &str) -> String {
        let target = authorization_url
            .split_once("/authorize")
            .map_or("", |(_base, rest)| rest);
        let query = target.strip_prefix('?').unwrap_or("");
        let request = Request {
            method: "GET".to_owned(),
            path: "/authorize".to_owned(),
            query: parse_pairs(query),
            authorization: None,
            body: Vec::new(),
        };
        let reply = authorize(&mut locked(&self.state), &request);
        reply.location.unwrap_or_default()
    }

    /// The requests the authorization endpoint served, in order.
    pub fn authorization_requests(&self) -> Vec<AuthorizationRequest> {
        locked(&self.state).authorizations.clone()
    }

    /// The requests the token endpoint served, in order.
    pub fn token_requests(&self) -> Vec<TokenRequest> {
        locked(&self.state).tokens.clone()
    }
}

impl Drop for FakeOidcIssuer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `text` with everything but the unreserved characters percent-encoded.
pub fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(hex_digit(byte >> 4));
            encoded.push(hex_digit(byte & 0x0f));
        }
    }
    encoded
}

fn hex_digit(nibble: u8) -> char {
    char::from_digit(u32::from(nibble), 16).map_or('0', |digit| digit.to_ascii_uppercase())
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let escaped = (byte == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (byte, escaped) {
            (_, Some(value)) => {
                decoded.push(value);
                at += 3;
            }
            (b'+', None) => {
                decoded.push(b' ');
                at += 1;
            }
            (other, None) => {
                decoded.push(other);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The decoded parameters of the query of `url`.
pub fn query_of(url: &str) -> BTreeMap<String, String> {
    url.split_once('?')
        .map(|(_before, query)| query.split('#').next().unwrap_or(query))
        .map_or_else(BTreeMap::new, parse_pairs)
}

fn parse_pairs(text: &str) -> BTreeMap<String, String> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect()
}

struct Request {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    authorization: Option<String>,
    body: Vec<u8>,
}

struct Reply {
    status: u16,
    location: Option<String>,
    content_type: &'static str,
    body: String,
}

impl Reply {
    fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            location: None,
            content_type: "application/json",
            body: body.to_string(),
        }
    }

    fn redirect(location: String) -> Self {
        Self {
            status: 302,
            location: Some(location),
            content_type: "text/plain",
            body: String::new(),
        }
    }

    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            location: None,
            content_type: "text/plain",
            body: body.to_owned(),
        }
    }

    fn oauth_error(status: u16, error: &str) -> Self {
        Self::json(status, &json!({ "error": error }))
    }
}

async fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let (path, query) = target
        .split_once('?')
        .map_or((target.as_str(), ""), |(path, query)| (path, query));
    let (path, query) = (path.to_owned(), parse_pairs(query));
    let mut length = 0_usize;
    let mut authorization = None;
    loop {
        line.clear();
        reader.read_line(&mut line).await.ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().ok()?,
            "authorization" => authorization = Some(value.to_owned()),
            _other => {}
        }
    }
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body).await.ok()?;
    Some(Request {
        method,
        path,
        query,
        authorization,
        body,
    })
}

async fn serve(stream: TcpStream, state: Shared) {
    let mut reader = BufReader::new(stream);
    let Some(request) = read_request(&mut reader).await else {
        return;
    };
    let reply = answer(&state, &request);
    let location = reply
        .location
        .map_or_else(String::new, |location| format!("Location: {location}\r\n"));
    let response = format!(
        "HTTP/1.1 {} FAKE\r\nContent-Type: {}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.status,
        reply.content_type,
        reply.body.len(),
        reply.body
    );
    let stream = reader.get_mut();
    if stream.write_all(response.as_bytes()).await.is_ok() {
        let _closed = stream.shutdown().await;
    }
}

fn answer(state: &Shared, request: &Request) -> Reply {
    let mut state = locked(state);
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/.well-known/openid-configuration") => discovery(&state),
        ("GET", "/jwks.json") => key_set(&state),
        ("GET", "/authorize") => authorize(&mut state, request),
        ("POST", "/token") => token(&mut state, request),
        ("POST", "/revoke") => revoke(&mut state, request),
        _other => Reply::text(404, "the fake issuer does not serve this path"),
    }
}

fn discovery(state: &State) -> Reply {
    let base = &state.base;
    Reply::json(
        200,
        &json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "revocation_endpoint": format!("{base}/revoke"),
            "jwks_uri": format!("{base}/jwks.json"),
            "response_types_supported": ["code"],
            "id_token_signing_alg_values_supported": ["EdDSA"],
            "code_challenge_methods_supported": ["S256"],
        }),
    )
}

fn key_set(state: &State) -> Reply {
    Reply::json(
        200,
        &json!({"keys": [{
            "kty": "OKP",
            "crv": "Ed25519",
            "alg": "EdDSA",
            "use": "sig",
            "kid": KEY_ID,
            "x": URL_SAFE_NO_PAD.encode(state.keys.public_key().as_ref()),
        }]}),
    )
}

fn back_to(redirect_uri: &str, mut params: Vec<(&str, String)>, state: Option<&String>) -> Reply {
    if let Some(state) = state {
        params.push(("state", state.clone()));
    }
    let query: Vec<String> = params
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect();
    Reply::redirect(format!("{redirect_uri}?{}", query.join("&")))
}

fn authorize(state: &mut State, request: &Request) -> Reply {
    state.authorizations.push(AuthorizationRequest {
        query: request.query.clone(),
    });
    let query = &request.query;
    let known = query.get("client_id") == Some(&state.client.client_id)
        && query
            .get("redirect_uri")
            .is_some_and(|asked| redirect_allowed(&state.client.redirect_uri, asked));
    if !known {
        return Reply::text(400, "the client or its redirect address is not registered");
    }
    let redirect_uri = query.get("redirect_uri").cloned().unwrap_or_default();
    let asked = query.get("state");
    let invalid = |reason: &str| {
        back_to(
            &redirect_uri,
            vec![
                ("error", "invalid_request".to_owned()),
                ("error_description", reason.to_owned()),
            ],
            asked,
        )
    };
    if query.get("response_type").map(String::as_str) != Some("code") {
        return invalid("response_type must be code");
    }
    if asked.is_none_or(String::is_empty) {
        return invalid("state is required");
    }
    let Some(challenge) = query.get("code_challenge").filter(|c| !c.is_empty()) else {
        return invalid("a PKCE code_challenge is required");
    };
    if query.get("code_challenge_method").map(String::as_str) != Some("S256") {
        return invalid("code_challenge_method must be S256");
    }
    let Some(user) = state.user.clone() else {
        return back_to(
            &redirect_uri,
            vec![("error", "access_denied".to_owned())],
            asked,
        );
    };
    let mut raw = [0_u8; 16];
    if SystemRandom::new().fill(&mut raw).is_err() {
        return Reply::text(500, "no random bytes");
    }
    let code = URL_SAFE_NO_PAD.encode(raw);
    state.codes.insert(
        code.clone(),
        IssuedCode {
            challenge: challenge.clone(),
            nonce: query.get("nonce").cloned(),
            redirect_uri: redirect_uri.clone(),
            claims: user,
            spent: false,
        },
    );
    back_to(&redirect_uri, vec![("code", code)], asked)
}

/// Whether a person may be sent back to `asked` by a client registered on `registered`: exactly there, or, for a
/// loopback address registered without a port, to any port of it, which is how a program on the person's machine
/// receives the code (RFC 8252).
fn redirect_allowed(registered: &str, asked: &str) -> bool {
    if registered == asked {
        return true;
    }
    let Some(path) = registered.strip_prefix("http://127.0.0.1") else {
        return false;
    };
    if !path.starts_with('/') {
        return false;
    }
    asked
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(port, rest)| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && format!("/{rest}") == path
        })
}

fn revoke(state: &mut State, request: &Request) -> Reply {
    let form = parse_pairs(&String::from_utf8_lossy(&request.body));
    state
        .revocations
        .push(RevocationRequest { form: form.clone() });
    if let Some(status) = state.refuse_next_revocation.take() {
        return Reply::text(status, "the fake issuer was told to refuse this revocation");
    }
    if form.get("client_id") != Some(&state.client.client_id) {
        return Reply::oauth_error(401, "invalid_client");
    }
    Reply::json(200, &json!({}))
}

fn client_is_authentic(state: &State, request: &Request, form: &BTreeMap<String, String>) -> bool {
    match &state.client.client_secret {
        Some(secret) => request
            .authorization
            .as_deref()
            .and_then(|header| header.strip_prefix("Basic "))
            .and_then(|encoded| STANDARD.decode(encoded).ok())
            .and_then(|decoded| String::from_utf8(decoded).ok())
            .is_some_and(|credentials| {
                credentials == format!("{}:{secret}", state.client.client_id)
            }),
        None => form.get("client_id") == Some(&state.client.client_id),
    }
}

fn token(state: &mut State, request: &Request) -> Reply {
    let form = parse_pairs(&String::from_utf8_lossy(&request.body));
    state.tokens.push(TokenRequest { form: form.clone() });
    if let Some(error) = state.refuse_next.take() {
        return Reply::oauth_error(400, error);
    }
    if !client_is_authentic(state, request, &form) {
        return Reply::oauth_error(401, "invalid_client");
    }
    if form.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return Reply::oauth_error(400, "unsupported_grant_type");
    }
    let refused = || Reply::oauth_error(400, "invalid_grant");
    let Some(code) = form
        .get("code")
        .and_then(|code| state.codes.get_mut(code))
        .filter(|issued| !issued.spent)
    else {
        return refused();
    };
    code.spent = true;
    let verifier = form.get("code_verifier").map_or("", String::as_str);
    let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
    if form.get("redirect_uri") != Some(&code.redirect_uri) || challenge != code.challenge {
        return refused();
    }
    let (claims, nonce) = (code.claims.clone(), code.nonce.clone());
    let id_token = sign_id_token(state, claims, nonce);
    let access_token = if state.access_is_signed {
        id_token.clone()
    } else {
        "fake-access-token".to_owned()
    };
    Reply::json(
        200,
        &json!({
            "access_token": access_token,
            "refresh_token": "fake-refresh-token",
            "token_type": "Bearer",
            "expires_in": ID_TOKEN_LIFETIME.as_secs(),
            "id_token": id_token,
        }),
    )
}

fn sign_id_token(
    state: &State,
    mut claims: Map<String, Value>,
    asked_nonce: Option<String>,
) -> String {
    let issued_at = state
        .now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    claims.insert("iss".to_owned(), json!(state.base));
    claims.insert(
        "aud".to_owned(),
        json!(
            state
                .audience
                .clone()
                .unwrap_or_else(|| state.client.client_id.clone())
        ),
    );
    claims.insert("iat".to_owned(), json!(issued_at));
    claims.insert(
        "exp".to_owned(),
        json!(issued_at + ID_TOKEN_LIFETIME.as_secs()),
    );
    let nonce = match &state.nonce {
        NonceOverride::AsRequested => asked_nonce,
        NonceOverride::Omitted => None,
        NonceOverride::Is(nonce) => Some(nonce.clone()),
    };
    if let Some(nonce) = nonce {
        claims.insert("nonce".to_owned(), json!(nonce));
    }
    let header = json!({"alg": "EdDSA", "kid": KEY_ID, "typ": "JWT"});
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(Value::Object(claims).to_string())
    );
    let signature = state.keys.sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.as_ref())
    )
}

#[cfg(test)]
#[path = "oidc_test.rs"]
mod oidc_test;
