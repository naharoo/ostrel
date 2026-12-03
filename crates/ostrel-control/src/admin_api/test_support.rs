//! Tokens, principals and scripted pipeline calls shared by the Admin API tests.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{FetchKeySet, JwksFetchError, JwksRefreshPolicy, KeySetFetch};
use ostrel_auth::control::{ControlAuth, ControlPrincipal};
use ostrel_auth::jwt::KeySet;
use ostrel_auth::token_issuers::{BearerToken, TokenIssuers};
use ostrel_config::{CelExpression, ConfigDuration, ControlRoles, SigningAlgorithm, TokenIssuer};
use ostrel_proto::canonical_descriptor_set::ContentHash;
use ostrel_registry::pipeline::{
    CheckReport, PipelineError, PushReport, PushRequest, RevisionChange, RevisionNumber,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use tracing::Dispatch;
use tracing::dispatcher::DefaultGuard;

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
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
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

/// A token whose subject holds the viewer role only.
pub(crate) fn viewer_token() -> BearerToken {
    token("ann", Some("ann@acme.com"), Some(&[]))
}

/// A token whose subject holds no role at all.
pub(crate) fn roleless_token() -> BearerToken {
    token("sam", None, Some(&[]))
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

/// The log output a tracing subscriber writes for the current thread.
#[derive(Clone)]
pub(crate) struct CapturedLog {
    buffer: Arc<Mutex<Vec<u8>>>,
    dispatch: Arc<Dispatch>,
}

impl Default for CapturedLog {
    fn default() -> Self {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let writer = LogWriter(buffer.clone());
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        Self {
            buffer,
            dispatch: Arc::new(Dispatch::new(subscriber)),
        }
    }
}

impl CapturedLog {
    /// The log output written so far.
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.buffer.lock().unwrap().clone()).unwrap()
    }

    /// Makes this log the one the current thread writes to, until the guard is dropped.
    pub(crate) fn guard(&self) -> DefaultGuard {
        tracing::dispatcher::set_default(self.dispatch.as_ref())
    }
}

#[derive(Clone)]
struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The attributes of a principal, as a map.
pub(crate) fn attributes_of(principal: &ControlPrincipal) -> BTreeMap<String, Value> {
    principal
        .control
        .iter()
        .map(|(name, value)| {
            let value = match value {
                ostrel_auth::cel::AttributeValue::String(text) => json!(text),
                ostrel_auth::cel::AttributeValue::StringList(texts) => json!(texts),
                ostrel_auth::cel::AttributeValue::Bool(flag) => json!(flag),
                ostrel_auth::cel::AttributeValue::Int(number) => json!(number),
            };
            (name.clone(), value)
        })
        .collect()
}

/// The fetch function of a key set that is not there.
pub(crate) fn missing_keys() -> FetchKeySet {
    Arc::new(|| {
        let missing: KeySetFetch = Box::pin(async move {
            Err(JwksFetchError::Status {
                url: "https://login.acme.com/jwks".to_owned(),
                status: 404,
            })
        });
        missing
    })
}
