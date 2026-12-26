//! The options a scenario sets on the config of a cluster, without writing YAML.
//!
//! The defaults are the cluster every test has always started: one client with a secret, one active signing
//! key, every call and serve allowed, and one control principal that every valid token reaches as admin.

use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_auth::client::{
    ClientSecret, KeygenError, SigningKeyStatus, TokenSigningAlgorithm, generate_signing_key,
    hash_client_secret,
};
use ostrel_gateway_proto::ostrel::Jitter;
use serde_json::{Value, json};

use crate::node_config::{CLIENT_ID, CLIENT_SECRET, CLIENT_SECRET_HASH, Timing};

/// The subject of the control tokens a cluster signs for its tests. It always holds the admin role.
pub const ADMIN_SUBJECT: &str = "e2e-admin";

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
const FIRST_KEY_ID: &str = "sk-1";
const CLIENT_KEY_ID: &str = "client-key-1";

/// Why the options a scenario asked for do not make a cluster.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OptionsError {
    #[error("`{setting}` is a setting of a cluster on Redis, and this cluster is on Postgres")]
    RedisSettingOnPostgres { setting: &'static str },
    #[error("the secret of client `{client}` is empty")]
    EmptyClientSecret { client: String },
    #[error("the secret of client `{client}` cannot be hashed")]
    SecretNotHashed { client: String },
    #[error("a cluster with no client has nobody to call it")]
    NoClients,
    #[error("client `{client}` is listed twice")]
    DuplicateClient { client: String },
    #[error("client `{client}` has no secret and is not federated, so it cannot authenticate")]
    ClientWithoutMethod { client: String },
    #[error("client `{client}` is federated, and the cluster trusts no federated issuer")]
    FederatedClientWithoutFederation { client: String },
    #[error("no client lists the federation `{federation}`")]
    FederationWithoutClient { federation: String },
    #[error("the federation `{federation}` names no issuer yet: bind it to one first")]
    FederationNotBound { federation: String },
    #[error("the authz rule `{rule}` is empty")]
    EmptyAuthzRule { rule: &'static str },
    #[error("a token that lives no time at all cannot be used")]
    ZeroTokenTtl,
    #[error("the signing key cannot be generated: {0}")]
    KeyNotGenerated(KeygenError),
    #[error("no signing key is active, so nothing signs")]
    NoActiveSigningKey,
    #[error("more than one signing key is active")]
    SeveralActiveSigningKeys,
    #[error("the signing key `{kid}` is listed twice")]
    DuplicateSigningKey { kid: String },
    #[error("the control principal `{subject}` is listed twice")]
    DuplicateControlPrincipal { subject: String },
    #[error("the cluster's own admin cannot hold a lesser role: its pushes would be refused")]
    AdminDemoted,
    #[error("the limit `{limit}` is zero, which no payload fits")]
    ZeroLimit { limit: &'static str },
    #[error(
        "a heartbeat every {heartbeat_interval:?} is more than a third of a lease of {lease_ttl:?}"
    )]
    HeartbeatTooLong {
        heartbeat_interval: Duration,
        lease_ttl: Duration,
    },
    #[error("the interval `{name}` is zero")]
    ZeroInterval { name: &'static str },
    #[error("a group limit of zero lets no attempt run, which the Backend refuses as invalid")]
    ZeroGroupLimit,
    #[error("a retry that allows no attempt makes no call at all")]
    RetryWithoutAttempts,
    #[error("a cluster that retries throttled calls names them in the retry it already has")]
    RetryThrottledBesideARetry,
    #[error("a backoff multiplier below one makes the delays shrink")]
    BackoffMultiplierBelowOne,
    #[error("a backoff of at most {max:?} cannot start at {initial:?}")]
    BackoffEndsBeforeItStarts { initial: Duration, max: Duration },
}

/// A client of the registry, and how it authenticates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSpec {
    pub id: String,
    /// The secret, which a scenario hands the SDK; the config holds only its hash.
    pub secret: Option<String>,
    pub secret_hash: Option<String>,
    /// Whether the client authenticates with an assertion of the federated issuer.
    pub federated: bool,
    /// The public key (a JWK) whose private half the client signs its assertions with, when it authenticates
    /// with `private_key_jwt`.
    pub public_key: Option<Value>,
    /// The labels the registry gives the client, which the default tenant expression reads.
    pub labels: Vec<(String, String)>,
}

/// The private JWK, as text, and the public JWK of the key pair a `private_key_jwt` client of a scenario signs
/// with; both name themselves `client-key-1`.
pub fn client_key_pair() -> (String, Value) {
    let public =
        json!({"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "kid": CLIENT_KEY_ID});
    let mut private = public.clone();
    if let Some(members) = private.as_object_mut() {
        members.insert("d".to_owned(), json!(P256_D));
    }
    (private.to_string(), public)
}

impl ClientSpec {
    /// A client that authenticates with `secret`, whose argon2id hash the config carries.
    pub fn with_secret(id: &str, secret: &str) -> Result<Self, OptionsError> {
        if secret.is_empty() {
            return Err(OptionsError::EmptyClientSecret {
                client: id.to_owned(),
            });
        }
        let hash =
            hash_client_secret(&ClientSecret::new(secret.to_owned())).map_err(|_unhashable| {
                OptionsError::SecretNotHashed {
                    client: id.to_owned(),
                }
            })?;
        Ok(Self {
            id: id.to_owned(),
            secret: Some(secret.to_owned()),
            secret_hash: Some(hash.to_string()),
            federated: false,
            public_key: None,
            labels: Vec::new(),
        })
    }

    /// A client that authenticates with `private_key_jwt`, whose assertions `public_key` verifies, and with
    /// nothing else.
    pub fn with_public_key(id: &str, public_key: Value) -> Self {
        Self {
            id: id.to_owned(),
            secret: None,
            secret_hash: None,
            federated: false,
            public_key: Some(public_key),
            labels: Vec::new(),
        }
    }

    /// A client that authenticates with an assertion of the federated issuer, and with nothing else.
    pub fn federated(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            secret: None,
            secret_hash: None,
            federated: true,
            public_key: None,
            labels: Vec::new(),
        }
    }

    /// The client with the registry label `name` set to `value`.
    #[must_use]
    pub fn labelled(mut self, name: &str, value: &str) -> Self {
        self.labels.push((name.to_owned(), value.to_owned()));
        self
    }

    fn registered() -> Self {
        Self {
            id: CLIENT_ID.to_owned(),
            secret: Some(CLIENT_SECRET.to_owned()),
            secret_hash: Some(CLIENT_SECRET_HASH.to_owned()),
            federated: false,
            public_key: None,
            labels: Vec::new(),
        }
    }
}

/// The CEL rules that decide who may call, serve and cancel the ops whose contract sets none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authz {
    pub call: String,
    pub serve: String,
    /// Unset leaves the rule the config defaults to.
    pub cancel: Option<String>,
}

impl Default for Authz {
    fn default() -> Self {
        Self {
            call: "true".to_owned(),
            serve: "true".to_owned(),
            cancel: None,
        }
    }
}

impl Authz {
    /// A rule that holds for the clients named and for nobody else.
    pub fn clients_only(ids: &[&str]) -> String {
        format!(
            "client.id in [{}]",
            ids.iter()
                .map(|id| cel_string(id))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Whether a signing key signs tokens, or only verifies those a key before it signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    Active,
    VerifyOnly,
}

impl KeyStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::VerifyOnly => "verify_only",
        }
    }
}

/// A key of the signing keys document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningKey {
    pub kid: String,
    pub status: KeyStatus,
    jwk: Value,
}

impl SigningKey {
    /// The key every cluster signs with.
    pub fn first(status: KeyStatus) -> Self {
        Self {
            kid: FIRST_KEY_ID.to_owned(),
            status,
            jwk: json!({"kty": "EC", "crv": "P-256", "x": P256_X, "y": P256_Y, "d": P256_D}),
        }
    }

    /// A key of its own, made when it is asked for.
    pub fn generated(status: KeyStatus) -> Result<Self, OptionsError> {
        let made = generate_signing_key(
            TokenSigningAlgorithm::Es256,
            match status {
                KeyStatus::Active => SigningKeyStatus::Active,
                KeyStatus::VerifyOnly => SigningKeyStatus::VerifyOnly,
            },
        )
        .map_err(OptionsError::KeyNotGenerated)?;
        let entry: Value = serde_json::from_str(&made.to_json()).unwrap_or(Value::Null);
        Ok(Self {
            kid: made.kid().to_owned(),
            status,
            jwk: entry.get("jwk").cloned().unwrap_or(Value::Null),
        })
    }

    #[must_use]
    pub fn with_status(&self, status: KeyStatus) -> Self {
        Self {
            status,
            ..self.clone()
        }
    }

    /// The public half of the key as an entry of a JWKS: what a verifier of the tokens it signs is given.
    pub fn public_jwk(&self) -> Value {
        let mut jwk = self.jwk.clone();
        if let Some(members) = jwk.as_object_mut() {
            members.remove("d");
            members.insert("kid".to_owned(), json!(self.kid));
            members.insert("alg".to_owned(), json!("ES256"));
            members.insert("use".to_owned(), json!("sig"));
        }
        jwk
    }

    /// The entry of the document: a key that only verifies carries its public part alone.
    fn entry(&self) -> Value {
        let mut jwk = self.jwk.clone();
        if self.status == KeyStatus::VerifyOnly
            && let Some(members) = jwk.as_object_mut()
        {
            members.remove("d");
        }
        json!({"kid": self.kid, "status": self.status.name(), "jwk": jwk})
    }
}

/// An external issuer of client assertions the cluster trusts, which maps the subject of an assertion to a
/// client id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Federation {
    pub name: String,
    pub audience: String,
    issuer: String,
    jwks_uri: String,
}

impl Federation {
    pub fn of(name: &str, audience: &str) -> Self {
        Self {
            name: name.to_owned(),
            audience: audience.to_owned(),
            issuer: String::new(),
            jwks_uri: String::new(),
        }
    }

    /// Names the issuer, which a cluster starts for it and learns the address of only then.
    pub fn bind(&mut self, issuer: &str, jwks_uri: &str) {
        issuer.clone_into(&mut self.issuer);
        jwks_uri.clone_into(&mut self.jwks_uri);
    }

    fn is_bound(&self) -> bool {
        !self.issuer.is_empty() && !self.jwks_uri.is_empty()
    }
}

/// What a principal of the control port may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRole {
    Viewer,
    Operator,
    Admin,
}

/// A subject of control tokens, and the role it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlPrincipal {
    pub subject: String,
    pub role: ControlRole,
}

impl ControlPrincipal {
    pub fn new(subject: &str, role: ControlRole) -> Self {
        Self {
            subject: subject.to_owned(),
            role,
        }
    }
}

/// The payload limits every op of the cluster gets, in bytes. Unset leaves the config's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    pub max_request_bytes: Option<u64>,
    pub max_response_bytes: Option<u64>,
}

/// The hard upper bounds of the cluster that an op breaks by asking for more, which the node reads at start.
/// Unset leaves the config's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    pub max_timeout: Option<Duration>,
    pub max_retry_attempts: Option<u32>,
}

/// The retry every op of the cluster gets that sets none. It names no `retry_on`: a condition that only an
/// at-least-once op may retry on would make the registry refuse every other op, so the ops that retry say
/// what they retry on in their contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetrySpec {
    /// The attempts a call may make in total, the first included.
    pub max_attempts: u32,
    pub initial: Duration,
    /// A whole number, which is all the scenarios use.
    pub multiplier: u32,
    pub max: Duration,
    pub jitter: Jitter,
    /// Unset leaves the config's own.
    pub max_redeliveries: Option<u32>,
    /// Unset leaves the config's own.
    pub prefer_different_responder: Option<bool>,
}

impl RetrySpec {
    fn validate(&self) -> Result<(), OptionsError> {
        if self.max_attempts == 0 {
            return Err(OptionsError::RetryWithoutAttempts);
        }
        if self.initial.is_zero() {
            return Err(OptionsError::ZeroInterval {
                name: "retry_backoff_initial",
            });
        }
        if self.multiplier == 0 {
            return Err(OptionsError::BackoffMultiplierBelowOne);
        }
        if self.max < self.initial {
            return Err(OptionsError::BackoffEndsBeforeItStarts {
                initial: self.initial,
                max: self.max,
            });
        }
        Ok(())
    }

    fn lines(&self, yaml: &mut String) {
        push_line(yaml, 4, "retry:");
        push_line(yaml, 6, &format!("max_attempts: {}", self.max_attempts));
        push_line(yaml, 6, "backoff:");
        push_line(yaml, 8, &format!("initial: {}ms", self.initial.as_millis()));
        push_line(yaml, 8, &format!("multiplier: {}.0", self.multiplier));
        push_line(yaml, 8, &format!("max: {}ms", self.max.as_millis()));
        push_line(yaml, 8, &format!("jitter: {}", self.jitter.as_str_name()));
        if let Some(prefer) = self.prefer_different_responder {
            push_line(yaml, 6, &format!("prefer_different_responder: {prefer}"));
        }
        if let Some(redeliveries) = self.max_redeliveries {
            push_line(yaml, 4, &format!("max_redeliveries: {redeliveries}"));
        }
    }
}

/// The lifetime of the access tokens of a cluster on a manual clock that sets none, longer than any sum of
/// advances of a scenario: a token that expires by the advances of the clock is a scenario about tokens, and
/// names its lifetime itself.
pub const TOKENS_OUT_OF_REACH_OF_THE_CLOCK: Duration = Duration::from_hours(12);

/// The instance preference of the cluster defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePreferenceOption {
    pub labels: Vec<(String, String)>,
    pub wait: Duration,
}

impl InstancePreferenceOption {
    /// The `group_selection` block of the op policy these options describe.
    fn lines(&self, yaml: &mut String) {
        push_line(yaml, 4, "group_selection:");
        push_line(yaml, 6, "prefer_instance_labels:");
        for (name, value) in &self.labels {
            push_line(
                yaml,
                8,
                &format!("{}: {}", yaml_string(name), yaml_string(value)),
            );
        }
        push_line(
            yaml,
            6,
            &format!("prefer_instance_wait: {}ms", self.wait.as_millis()),
        );
    }
}

/// What a scenario sets on the config of a cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOptions {
    pub clients: Vec<ClientSpec>,
    pub authz: Authz,
    /// The lifetime of the access tokens. Unset, a cluster on a manual clock gets
    /// [`TOKENS_OUT_OF_REACH_OF_THE_CLOCK`] and any other the config's own.
    pub token_ttl: Option<Duration>,
    /// The steady rate of the token endpoint's limits. Unset leaves the config's own.
    pub token_rate_per_second: Option<u32>,
    /// How many token requests the endpoint admits at one instant. Unset leaves the config's own.
    pub token_burst: Option<u32>,
    /// The token endpoint the config names, which the audience of a `private_key_jwt` assertion must be. Unset
    /// leaves the config's own.
    pub token_endpoint: Option<String>,
    pub signing_keys: Vec<SigningKey>,
    pub federation: Option<Federation>,
    /// Principals besides the cluster's own admin. With none, every valid control token is an admin's.
    pub control_principals: Vec<ControlPrincipal>,
    pub limits: Limits,
    pub caps: Caps,
    /// Whether the nodes and the Backend read a clock that stands still until the scenario moves it, not Redis
    /// time.
    pub manual_clock: bool,
    /// The timeout of every op that sets none, which is also the longest a caller can give a call. Unset
    /// leaves the config's own.
    pub op_timeout: Option<Duration>,
    /// How long an attempt of every op that sets none may run before it is told to stop. Unset leaves the
    /// config's own, which sets none.
    pub attempt_timeout: Option<Duration>,
    /// How long an attempt of every op that sets none may go without reporting progress before it is told to
    /// stop. Unset leaves the config's own, which asks for none.
    pub progress_interval: Option<Duration>,
    /// The largest result a Dedup Record keeps for every op that sets none, so that a duplicate of a larger one
    /// is told its result expired. Unset leaves the config's own.
    pub max_cached_result_bytes: Option<u64>,
    /// The CEL expression that computes the dedup scope of every op that sets none, so that callers of different
    /// clients can share a key. Unset leaves the config's own, which is each caller's own scope.
    pub idempotency_scope: Option<String>,
    /// The retry of every op that sets none. Unset leaves the config's own, which retries nothing.
    pub retry: Option<RetrySpec>,
    /// How long a call waits for a responder where no group is usable, for every op that sets none. Unset
    /// leaves the config's own, which waits for nothing.
    pub wait_for_responder: Option<Duration>,
    /// How many attempts of one op run at once in one group, for every op that sets none. Unset leaves the
    /// config's own, which is no limit.
    pub group_max_in_flight: Option<u32>,
    /// The instance labels every op that sets none prefers its claimer to carry, and how long a registration
    /// without them waits. Unset leaves the config's own, which prefers none.
    pub instance_preference: Option<InstancePreferenceOption>,
    /// Whether every op that sets no `retry_on` retries a `THROTTLED` admission, up to ten attempts half a second
    /// apart.
    /// It cannot be set beside `retry`, which has its own `retry` block.
    pub retry_throttled: bool,
    /// The attempts those ops may make when `retry_throttled` is set.
    pub retry_throttled_attempts: u32,
    /// Whether every op that sets none encrypts its payloads at rest.
    pub encrypt_payloads: bool,
    /// How long the record of a finished call is kept, for every op that sets none, and the cap that allows it.
    /// Unset leaves the config's own.
    pub result_retention: Option<Duration>,
}

impl Default for ConfigOptions {
    fn default() -> Self {
        Self {
            clients: vec![ClientSpec::registered()],
            authz: Authz::default(),
            token_ttl: None,
            token_rate_per_second: None,
            token_burst: None,
            token_endpoint: None,
            signing_keys: vec![SigningKey::first(KeyStatus::Active)],
            federation: None,
            control_principals: Vec::new(),
            limits: Limits::default(),
            caps: Caps::default(),
            manual_clock: false,
            op_timeout: None,
            attempt_timeout: None,
            progress_interval: None,
            max_cached_result_bytes: None,
            idempotency_scope: None,
            retry: None,
            wait_for_responder: None,
            group_max_in_flight: None,
            instance_preference: None,
            retry_throttled: false,
            retry_throttled_attempts: 10,
            encrypt_payloads: false,
            result_retention: None,
        }
    }
}

impl ConfigOptions {
    /// Refuses a combination that cannot make a cluster, before any node is started on it.
    pub fn validate(&self, timing: &Timing) -> Result<(), OptionsError> {
        self.validate_clients()?;
        self.validate_authz()?;
        if self.token_ttl == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroTokenTtl);
        }
        self.validate_signing_keys()?;
        self.validate_control_principals()?;
        if self.retry_throttled && self.retry.is_some() {
            return Err(OptionsError::RetryThrottledBesideARetry);
        }
        for (limit, bytes) in [
            ("max_request_bytes", self.limits.max_request_bytes),
            ("max_response_bytes", self.limits.max_response_bytes),
            ("max_cached_result_bytes", self.max_cached_result_bytes),
        ] {
            if bytes == Some(0) {
                return Err(OptionsError::ZeroLimit { limit });
            }
        }
        if self.group_max_in_flight == Some(0) {
            return Err(OptionsError::ZeroGroupLimit);
        }
        if self.caps.max_timeout == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval {
                name: "max_timeout",
            });
        }
        if self.caps.max_retry_attempts == Some(0) {
            return Err(OptionsError::ZeroLimit {
                limit: "max_retry_attempts",
            });
        }
        if self.op_timeout == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval { name: "op_timeout" });
        }
        if self.result_retention == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval {
                name: "result_retention",
            });
        }
        if self.attempt_timeout == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval {
                name: "attempt_timeout",
            });
        }
        if self.progress_interval == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval {
                name: "progress_interval",
            });
        }
        if let Some(retry) = &self.retry {
            retry.validate()?;
        }
        validate_timing(timing)
    }

    fn validate_clients(&self) -> Result<(), OptionsError> {
        if self.clients.is_empty() {
            return Err(OptionsError::NoClients);
        }
        let mut seen = BTreeSet::new();
        for client in &self.clients {
            if !seen.insert(client.id.as_str()) {
                return Err(OptionsError::DuplicateClient {
                    client: client.id.clone(),
                });
            }
            if client.secret_hash.is_none() && !client.federated && client.public_key.is_none() {
                return Err(OptionsError::ClientWithoutMethod {
                    client: client.id.clone(),
                });
            }
        }
        match &self.federation {
            Some(federation) if !federation.is_bound() => Err(OptionsError::FederationNotBound {
                federation: federation.name.clone(),
            }),
            Some(federation) if !self.clients.iter().any(|client| client.federated) => {
                Err(OptionsError::FederationWithoutClient {
                    federation: federation.name.clone(),
                })
            }
            Some(_federation) => Ok(()),
            None => self
                .clients
                .iter()
                .find(|client| client.federated)
                .map_or(Ok(()), |client| {
                    Err(OptionsError::FederatedClientWithoutFederation {
                        client: client.id.clone(),
                    })
                }),
        }
    }

    fn validate_authz(&self) -> Result<(), OptionsError> {
        for (rule, text) in [
            ("call", Some(&self.authz.call)),
            ("serve", Some(&self.authz.serve)),
            ("cancel", self.authz.cancel.as_ref()),
        ] {
            if text.is_some_and(String::is_empty) {
                return Err(OptionsError::EmptyAuthzRule { rule });
            }
        }
        Ok(())
    }

    fn validate_signing_keys(&self) -> Result<(), OptionsError> {
        let mut seen = BTreeSet::new();
        for key in &self.signing_keys {
            if !seen.insert(key.kid.as_str()) {
                return Err(OptionsError::DuplicateSigningKey {
                    kid: key.kid.clone(),
                });
            }
        }
        match self
            .signing_keys
            .iter()
            .filter(|key| key.status == KeyStatus::Active)
            .count()
        {
            0 => Err(OptionsError::NoActiveSigningKey),
            1 => Ok(()),
            _several => Err(OptionsError::SeveralActiveSigningKeys),
        }
    }

    fn validate_control_principals(&self) -> Result<(), OptionsError> {
        let mut seen = BTreeSet::new();
        for principal in &self.control_principals {
            if !seen.insert(principal.subject.as_str()) {
                return Err(OptionsError::DuplicateControlPrincipal {
                    subject: principal.subject.clone(),
                });
            }
            if principal.subject == ADMIN_SUBJECT && principal.role != ControlRole::Admin {
                return Err(OptionsError::AdminDemoted);
            }
        }
        Ok(())
    }

    /// The signing keys document every node of the cluster reads.
    pub fn signing_keys_json(&self) -> String {
        json!({"keys": self.signing_keys.iter().map(SigningKey::entry).collect::<Vec<_>>()})
            .to_string()
    }

    /// The lifetime the nodes issue tokens for: the scenario's, or on a manual clock the one no jump reaches.
    fn effective_token_ttl(&self) -> Option<Duration> {
        self.token_ttl.or_else(|| {
            self.manual_clock
                .then_some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK)
        })
    }

    /// The lines of `auth.client` after its `issuer`, indented as they sit in the file.
    pub(crate) fn client_lines(&self, signing_keys_env: &str) -> String {
        let mut yaml = String::new();
        if let Some(ttl) = self.effective_token_ttl() {
            push_line(&mut yaml, 4, &format!("token_ttl: {}ms", ttl.as_millis()));
        }
        if let Some(rate) = self.token_rate_per_second {
            push_line(&mut yaml, 4, &format!("token_rate_per_second: {rate}"));
        }
        if let Some(burst) = self.token_burst {
            push_line(&mut yaml, 4, &format!("token_burst: {burst}"));
        }
        if let Some(endpoint) = &self.token_endpoint {
            push_line(&mut yaml, 4, &format!("token_endpoint: {endpoint}"));
        }
        push_line(
            &mut yaml,
            4,
            &format!("signing_keys_env: {signing_keys_env}"),
        );
        if let Some(federation) = &self.federation {
            push_line(&mut yaml, 4, "federation:");
            push_line(&mut yaml, 6, &format!("- name: {}", federation.name));
            push_line(&mut yaml, 8, &format!("issuer: {}", federation.issuer));
            push_line(&mut yaml, 8, &format!("jwks_uri: {}", federation.jwks_uri));
            push_line(&mut yaml, 8, &format!("audience: {}", federation.audience));
            push_line(&mut yaml, 8, "client_id: claims.sub");
        }
        push_line(&mut yaml, 4, "clients:");
        for client in &self.clients {
            push_line(&mut yaml, 6, &format!("- id: {}", client.id));
            if !client.labels.is_empty() {
                push_line(&mut yaml, 8, "labels:");
                for (name, value) in &client.labels {
                    push_line(&mut yaml, 10, &format!("{name}: {}", cel_string(value)));
                }
            }
            push_line(&mut yaml, 8, "methods:");
            if client.federated
                && let Some(federation) = &self.federation
            {
                push_line(&mut yaml, 10, &format!("federation: [{}]", federation.name));
            }
            if let Some(public_key) = &client.public_key {
                push_line(&mut yaml, 10, "private_key_jwt:");
                push_line(
                    &mut yaml,
                    12,
                    &format!("jwks: {}", json!({"keys": [public_key]})),
                );
            }
            if let Some(hash) = &client.secret_hash {
                push_line(&mut yaml, 10, "client_secret:");
                push_line(&mut yaml, 12, &format!("hash: '{hash}'"));
            }
        }
        yaml
    }

    /// The lines of `auth.control.roles`.
    pub(crate) fn role_lines(&self) -> String {
        let mut yaml = String::new();
        if self.control_principals.is_empty() {
            push_line(&mut yaml, 6, "admin: 'true'");
            return yaml;
        }
        for (role, name) in [
            (ControlRole::Admin, "admin"),
            (ControlRole::Operator, "operator"),
            (ControlRole::Viewer, "viewer"),
        ] {
            let mut subjects: Vec<&str> = Vec::new();
            if role == ControlRole::Admin {
                subjects.push(ADMIN_SUBJECT);
            }
            subjects.extend(
                self.control_principals
                    .iter()
                    .filter(|principal| principal.role == role)
                    .map(|principal| principal.subject.as_str()),
            );
            if !subjects.is_empty() {
                let rule = format!(
                    "control.subject in [{}]",
                    subjects
                        .iter()
                        .map(|subject| cel_string(subject))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                push_line(&mut yaml, 6, &format!("{name}: {}", yaml_string(&rule)));
            }
        }
        yaml
    }

    /// The lines of `auth.authz`.
    pub(crate) fn authz_lines(&self) -> String {
        let mut yaml = String::new();
        push_line(
            &mut yaml,
            4,
            &format!("default_call: {}", yaml_string(&self.authz.call)),
        );
        push_line(
            &mut yaml,
            4,
            &format!("default_serve: {}", yaml_string(&self.authz.serve)),
        );
        if let Some(cancel) = &self.authz.cancel {
            push_line(
                &mut yaml,
                4,
                &format!("default_cancel: {}", yaml_string(cancel)),
            );
        }
        yaml
    }

    /// The `caps` section, or nothing when no cap is set.
    pub(crate) fn caps_section(&self) -> String {
        let mut yaml = String::new();
        if self.caps == Caps::default() && self.result_retention.is_none() {
            return yaml;
        }
        push_line(&mut yaml, 0, "caps:");
        if let Some(retention) = self.result_retention {
            push_line(
                &mut yaml,
                2,
                &format!("max_result_retention: {}ms", retention.as_millis()),
            );
        }
        if let Some(timeout) = self.caps.max_timeout {
            push_line(
                &mut yaml,
                2,
                &format!("max_timeout: {}ms", timeout.as_millis()),
            );
        }
        if let Some(attempts) = self.caps.max_retry_attempts {
            push_line(&mut yaml, 2, &format!("max_retry_attempts: {attempts}"));
        }
        yaml
    }

    /// The `defaults` section the payload limits are in, or nothing when no limit is set.
    pub(crate) fn defaults_section(&self) -> String {
        let limits = [
            ("max_request_bytes", self.limits.max_request_bytes),
            ("max_response_bytes", self.limits.max_response_bytes),
        ];
        if limits.iter().all(|(_name, bytes)| bytes.is_none())
            && self.op_timeout.is_none()
            && self.attempt_timeout.is_none()
            && self.progress_interval.is_none()
            && self.max_cached_result_bytes.is_none()
            && self.idempotency_scope.is_none()
            && self.retry.is_none()
            && self.wait_for_responder.is_none()
            && self.group_max_in_flight.is_none()
            && self.instance_preference.is_none()
            && self.result_retention.is_none()
            && !self.retry_throttled
            && !self.encrypt_payloads
        {
            return String::new();
        }
        let mut yaml = String::from("defaults:\n  op_policy:\n");
        if let Some(timeout) = self.op_timeout {
            push_line(&mut yaml, 4, &format!("timeout: {}ms", timeout.as_millis()));
        }
        if let Some(timeout) = self.attempt_timeout {
            push_line(
                &mut yaml,
                4,
                &format!("attempt_timeout: {}ms", timeout.as_millis()),
            );
        }
        if let Some(interval) = self.progress_interval {
            push_line(
                &mut yaml,
                4,
                &format!("progress_interval: {}ms", interval.as_millis()),
            );
        }
        for (name, bytes) in limits {
            if let Some(bytes) = bytes {
                push_line(&mut yaml, 4, &format!("{name}: {bytes}"));
            }
        }
        if self.max_cached_result_bytes.is_some() || self.idempotency_scope.is_some() {
            push_line(&mut yaml, 4, "idempotency:");
        }
        if let Some(bytes) = self.max_cached_result_bytes {
            push_line(&mut yaml, 6, &format!("max_cached_result_bytes: {bytes}"));
        }
        if let Some(scope) = &self.idempotency_scope {
            push_line(&mut yaml, 6, &format!("scope: {}", yaml_string(scope)));
        }
        if let Some(wait) = self.wait_for_responder {
            push_line(
                &mut yaml,
                4,
                &format!("wait_for_responder: {}ms", wait.as_millis()),
            );
        }
        if let Some(limit) = self.group_max_in_flight {
            push_line(&mut yaml, 4, &format!("group_max_in_flight: {limit}"));
        }
        if let Some(retention) = self.result_retention {
            push_line(
                &mut yaml,
                4,
                &format!("result_retention: {}ms", retention.as_millis()),
            );
        }
        if self.encrypt_payloads {
            push_line(&mut yaml, 4, "encrypt_payloads: true");
        }
        if let Some(preference) = &self.instance_preference {
            preference.lines(&mut yaml);
        }
        if let Some(retry) = &self.retry {
            retry.lines(&mut yaml);
        }
        if self.retry_throttled {
            push_line(&mut yaml, 4, "retry:");
            push_line(
                &mut yaml,
                6,
                &format!("max_attempts: {}", self.retry_throttled_attempts),
            );
            push_line(&mut yaml, 6, "backoff:");
            push_line(&mut yaml, 8, "initial: 500ms");
            push_line(&mut yaml, 8, "multiplier: 1.0");
            push_line(&mut yaml, 8, "max: 500ms");
            push_line(&mut yaml, 8, "jitter: NONE");
            push_line(&mut yaml, 6, "retry_on: [THROTTLED]");
        }
        yaml
    }
}

fn validate_timing(timing: &Timing) -> Result<(), OptionsError> {
    let intervals = [
        ("heartbeat_interval", Some(timing.heartbeat_interval)),
        ("lease_ttl", Some(timing.lease_ttl)),
        ("reaper_interval", Some(timing.reaper_interval)),
        ("poll_interval", Some(timing.poll_interval)),
        (
            "contracts_poll_interval",
            Some(timing.contracts_poll_interval),
        ),
        ("sweep_interval", Some(timing.sweep_interval)),
        (
            "invoke_keepalive_interval",
            Some(timing.invoke_keepalive_interval),
        ),
        ("wait_recheck_interval", timing.wait_recheck_interval),
    ];
    for (name, interval) in intervals {
        if interval == Some(Duration::ZERO) {
            return Err(OptionsError::ZeroInterval { name });
        }
    }
    let heartbeats_fit_in_lease = timing
        .heartbeat_interval
        .checked_mul(3)
        .is_some_and(|heartbeats| heartbeats <= timing.lease_ttl);
    if heartbeats_fit_in_lease {
        Ok(())
    } else {
        Err(OptionsError::HeartbeatTooLong {
            heartbeat_interval: timing.heartbeat_interval,
            lease_ttl: timing.lease_ttl,
        })
    }
}

fn push_line(yaml: &mut String, indent: usize, line: &str) {
    yaml.extend([" ".repeat(indent).as_str(), line, "\n"]);
}

/// A CEL string literal.
fn cel_string(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// A YAML single-quoted scalar.
fn yaml_string(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(test)]
#[path = "config_options_test.rs"]
mod config_options_test;
