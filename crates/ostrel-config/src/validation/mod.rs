//! Structural validation: the rules of the cluster config that span fields or sections, checked over a
//! parsed [`ClusterConfig`] without I/O. CEL compilation and secret resolution are not part of it.

mod auth;
mod backend;
mod control;
mod crypto;
mod groups;
mod listeners;
pub use listeners::{SEALED_PAYLOAD_OVERHEAD_BYTES, least_message_bytes};
mod observability;
mod quotas;
mod timing;

pub use auth::{
    MAX_TOKEN_BURST, MAX_TOKEN_BURST_SECONDS, MAX_TOKEN_CACHE_CAPACITY, MAX_TOKEN_RATE_PER_SECOND,
    token_limit_violations,
};
pub use backend::MAX_POSTGRES_LISTEN_CONNECTIONS;
pub use control::redirect_path_is_servable;

use std::collections::HashMap;
use std::fmt;

/// What the `by` of a call's cancel begins with when an operator of the control plane made the cancel, and so
/// what no Client id may begin with.
pub const OPERATOR_BY_PREFIX: &str = "control:";

use crate::{
    BackendKind, ClusterConfig, ConfigDuration, DekScope, KeyProviderKind, ListenerKind, QuotaKind,
    RedisMode,
};

/// Every structural violation of one cluster config, in file order. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigViolations(Vec<Violation>);

impl ConfigViolations {
    pub fn violations(&self) -> &[Violation] {
        &self.0
    }
}

impl fmt::Display for ConfigViolations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.0.len();
        write!(f, "{count} structural violations in the cluster config:")?;
        for violation in &self.0 {
            write!(f, "\n  {violation}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigViolations {}

/// One broken rule, at the config key it concerns, e.g. `listeners[1].bind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    key: String,
    kind: ViolationKind,
}

impl Violation {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn kind(&self) -> &ViolationKind {
        &self.kind
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}`: {}", self.key, self.kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ViolationKind {
    #[error("must not be empty")]
    Empty,
    #[error("must be greater than zero")]
    NotPositive,
    #[error("must be at most {limit}")]
    TooLarge { limit: u64 },
    #[error(
        "must be at least {least} bytes: the larger of `caps.max_request_bytes` and `caps.max_response_bytes`, the framing of a message, a sealed payload's envelope, the names of an op, the bounded fields of a call, and `metadata.max_total_bytes` with the framing of its `metadata.max_entries` entries"
    )]
    TooSmallForCaps { least: u64 },
    #[error(
        "is too long for a contract deletion across {shards} shards: its closures last up to 2 x (shards x (ops + 2) + 1) command timeouts, with at most 32 ops, and that must not pass {limit_secs} seconds"
    )]
    TooLongForContractDeletion { shards: u16, limit_secs: u64 },
    #[error("must be between 0 and 1")]
    NotARatio,
    #[error("must be lowercase")]
    NotLowercase,
    #[error(
        "must be a plain Postgres identifier: lowercase ASCII letters, digits and underscores, beginning with a letter or an underscore, at most 63 bytes, and not beginning with `pg_`"
    )]
    InvalidIdentifier,
    #[error("must be an absolute http:// or https:// URL")]
    InvalidUrl,
    #[error(
        "is plain http on an address that is not this machine: the session cookie would travel in the clear and carry neither `Secure` nor the `__Host-` prefix; use https"
    )]
    PlainHttpOffThisMachine,
    #[error(
        "is not a path the UI can take as its callback: it must begin with `/ui/`, hold no `{{`, `}}`, `*`, `?` or `#`, and not be a page, an action or an asset the UI serves already"
    )]
    UnservableRedirectPath,
    #[error(
        "must not carry credentials (`user:password@`): a secret is read from an `_env` or `_file` key, and a URL that is not one is shown in the effective config"
    )]
    CarriesCredentials,
    #[error(
        "names a value that is never logged: a name ending in payload, token, secret, password, authorization, bearer, credentials, api_key or private_key"
    )]
    NeverLogged,
    #[error(
        "must not begin with `{prefix}`, which names an operator of the control plane in the `by` of a call's cancel"
    )]
    ReservedPrefix { prefix: &'static str },
    #[error("duplicates `{first_key}`")]
    Duplicate { first_key: String },
    #[error("overlaps the address of `{other_key}`")]
    BindConflict { other_key: String },
    #[error("{heartbeat_interval} is more than a third of `responders.lease_ttl` ({lease_ttl})")]
    HeartbeatTooLong {
        heartbeat_interval: ConfigDuration,
        lease_ttl: ConfigDuration,
    },
    #[error(
        "{grace} is not less than `node.drain_timeout` ({drain_timeout}): the streams of a draining node would be ended only when its connections are cut"
    )]
    StreamDrainGraceTooLong {
        grace: ConfigDuration,
        drain_timeout: ConfigDuration,
    },
    #[error(
        "{interval} is more than {ceiling}: a caller reads a longer keepalive interval as {ceiling} and breaks the stream after three keepalives missed"
    )]
    KeepaliveTooLong {
        interval: ConfigDuration,
        ceiling: ConfigDuration,
    },
    #[error("required when {when}")]
    Required { when: Condition },
    #[error("not allowed when {when}")]
    NotAllowed { when: Condition },
    #[error("needs the `{section}` section, which the config does not have")]
    NeedsSection { section: &'static str },
    #[error(
        "no caller could authenticate: set `accept_user_auth` or `require_client_auth` on the listener"
    )]
    NothingCouldAuthenticate,
    #[error("label `{label}` is served by no listener")]
    UnservedLabel { label: String },
    #[error("`{name}` names no entry of `{target}`")]
    UnknownReference { name: String, target: &'static str },
}

/// The setting that makes a key required or not allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    BackendKindIs(BackendKind),
    RedisModeIs(RedisMode),
    RedisShardModeIs(RedisMode),
    RedisShardTlsDisabled,
    RedisTlsDisabled,
    PostgresTlsDisabled,
    PostgresNotificationsDisabled,
    ListenerKindIs(ListenerKind),
    UiEnabled,
    QuotaKindIs(QuotaKind),
    KeyProviderIs(KeyProviderKind),
    DekScopeIs(DekScope),
}

impl fmt::Display for Condition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BackendKindIs(kind) => write!(f, "`backend.kind` is {kind}"),
            Self::RedisModeIs(mode) => write!(f, "`backend.redis.mode` is {mode}"),
            Self::RedisShardModeIs(mode) => write!(f, "the shard's mode is {mode}"),
            Self::RedisShardTlsDisabled => f.write_str("the shard's `tls.enabled` is false"),
            Self::RedisTlsDisabled => f.write_str("`backend.redis.tls.enabled` is false"),
            Self::PostgresTlsDisabled => f.write_str("`backend.postgres.tls.enabled` is false"),
            Self::PostgresNotificationsDisabled => {
                f.write_str("`backend.postgres.notifications.enabled` is false")
            }
            Self::ListenerKindIs(kind) => write!(f, "the listener's `kind` is {kind}"),
            Self::UiEnabled => f.write_str(
                "`control.ui.enabled` is true, which is its default: set it to false to serve no UI",
            ),
            Self::QuotaKindIs(kind) => write!(f, "the quota's `kind` is {kind}"),
            Self::KeyProviderIs(provider) => {
                write!(f, "`crypto.payload_encryption.provider` is {provider}")
            }
            Self::DekScopeIs(scope) => write!(
                f,
                "`crypto.payload_encryption.aws_kms.dek_scope` is {scope}"
            ),
        }
    }
}

/// How a node reads the user tokens its listeners accept, which decides whether the config must name the
/// issuers that verify them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserTokens {
    /// Verified by the issuers of `auth.user`: a listener that takes user auth alone needs one.
    VerifiedByIssuers,
    /// Read for their claims as they are, as a dev node does: no issuer is trusted and none is needed.
    ReadUnverified,
}

impl ClusterConfig {
    /// Checks every structural rule and reports all violations together. CEL expressions are not
    /// compiled and secret references are not resolved here.
    pub fn validate(&self) -> Result<(), ConfigViolations> {
        self.validate_for(UserTokens::VerifiedByIssuers)
    }

    /// [`Self::validate`] for a node that reads user tokens as `user_tokens` says.
    pub fn validate_for(&self, user_tokens: UserTokens) -> Result<(), ConfigViolations> {
        let mut report = Report::default();
        report.non_empty("cluster.name", &self.cluster.name);
        timing::check_node(&self.node, &mut report);
        backend::check(&self.backend, &mut report);
        listeners::check_listeners(self, user_tokens, &mut report);
        listeners::check_client_auth_section(self, &mut report);
        control::check(self, user_tokens, &mut report);
        timing::check_responders(&self.responders, &mut report);
        listeners::check_default_expose(self, &mut report);
        groups::check(&self.groups, &mut report);
        observability::check_metadata(&self.metadata, &mut report);
        auth::check(&self.auth, &mut report);
        quotas::check(&self.quotas, &mut report);
        crypto::check(&self.crypto.payload_encryption, &mut report);
        observability::check_observability(&self.observability, &mut report);
        timing::check_housekeeping(&self.housekeeping, &mut report);
        timing::check_retention(&self.audit, &self.registry, &mut report);
        report.into_result()
    }
}

#[derive(Default)]
struct Report(Vec<Violation>);

impl Report {
    fn push(&mut self, key: impl Into<String>, kind: ViolationKind) {
        self.0.push(Violation {
            key: key.into(),
            kind,
        });
    }

    fn non_empty(&mut self, key: impl Into<String>, value: &str) {
        if value.is_empty() {
            self.push(key, ViolationKind::Empty);
        }
    }

    fn positive(&mut self, key: impl Into<String>, value: impl Into<u64>) {
        if value.into() == 0 {
            self.push(key, ViolationKind::NotPositive);
        }
    }

    fn positive_duration(&mut self, key: impl Into<String>, value: ConfigDuration) {
        if value.is_zero() {
            self.push(key, ViolationKind::NotPositive);
        }
    }

    fn http_url(&mut self, key: impl Into<String>, value: &str) {
        let key = key.into();
        if is_http_url(value) {
            self.no_credentials(key, value);
        } else {
            self.push(key, ViolationKind::InvalidUrl);
        }
    }

    fn no_credentials(&mut self, key: impl Into<String>, value: &str) {
        if carries_credentials(value) {
            self.push(key, ViolationKind::CarriesCredentials);
        }
    }

    fn no_credentials_if_set(&mut self, key: impl Into<String>, value: Option<&String>) {
        if let Some(value) = value {
            self.no_credentials(key, value);
        }
    }

    fn non_empty_list<T>(&mut self, key: impl Into<String>, values: &[T]) {
        if values.is_empty() {
            self.push(key, ViolationKind::Empty);
        }
    }

    fn into_result(self) -> Result<(), ConfigViolations> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ConfigViolations(self.0))
        }
    }
}

/// Names that must be non-empty and unique within one list; remembers where each was first used.
#[derive(Default)]
struct UniqueNames<'a>(HashMap<&'a str, String>);

impl<'a> UniqueNames<'a> {
    fn check(&mut self, report: &mut Report, key: String, name: &'a str) {
        if name.is_empty() {
            report.push(key, ViolationKind::Empty);
            return;
        }
        match self.0.get(name) {
            Some(first_key) => report.push(
                key,
                ViolationKind::Duplicate {
                    first_key: first_key.clone(),
                },
            ),
            None => {
                self.0.insert(name, key);
            }
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// Whether the authority of a URL holds `userinfo@`; a value without `://` has no authority.
fn carries_credentials(value: &str) -> bool {
    value.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

/// An absolute `http://` or `https://` URL with a non-empty authority and no whitespace.
fn is_http_url(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty() && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
#[path = "credentials_test.rs"]
mod credentials_test;

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
