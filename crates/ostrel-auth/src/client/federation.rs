use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ostrel_config::FederationEntry;

use super::jwks_cache::{FetchKeySet, JwksCache, JwksCacheError, JwksRefreshPolicy};
use super::registry::{ClientLookupError, ClientRegistry, RegisteredClient};
use crate::cel::{
    CelCompiler, CelEnvironment, Claims, CompileError, CompiledExpression, EvaluationError,
    Variables,
};
use crate::jwt::{ClaimError, ClaimRules, DEFAULT_ACCEPTED_ALGORITHMS, JwsError, UnverifiedJws};

/// A client assertion: an external JWT presented at the token endpoint. Its `Debug` output is redacted.
pub struct ClientAssertion(String);

/// The trusted external issuers of client assertions, each mapping its verified claims to a registered Client.
#[derive(Debug)]
pub struct Federation {
    entries: Vec<TrustedIssuer>,
}

struct TrustedIssuer {
    name: String,
    issuer: String,
    audience: String,
    clock_skew: Duration,
    condition: Option<CompiledExpression<bool>>,
    client_id: CompiledExpression<String>,
    keys: Arc<JwksCache>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FederationSetupError {
    #[error("two federation entries trust issuer `{issuer}`")]
    DuplicateIssuer { issuer: String },
    #[error("the condition of federation entry `{entry}` does not compile: {source}")]
    InvalidCondition { entry: String, source: CompileError },
    #[error("the client_id expression of federation entry `{entry}` does not compile: {source}")]
    InvalidClientIdExpression { entry: String, source: CompileError },
}

/// Why a client assertion is refused. Every variant is `invalid_client` at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FederationError {
    #[error(transparent)]
    Jws(#[from] JwsError),
    #[error("the assertion has no `iss`")]
    MissingIssuer,
    #[error("no federation entry trusts issuer `{issuer}`")]
    UnknownIssuer { issuer: String },
    #[error(transparent)]
    Keys(JwksCacheError),
    #[error(transparent)]
    Claims(ClaimError),
    #[error("the assertion does not meet the condition of federation entry `{entry}`")]
    ConditionNotMet { entry: String },
    #[error("the condition of federation entry `{entry}` failed: {source}")]
    ConditionFailed {
        entry: String,
        source: EvaluationError,
    },
    #[error("the client_id expression of federation entry `{entry}` failed: {source}")]
    ClientIdFailed {
        entry: String,
        source: EvaluationError,
    },
    #[error("the request names client `{requested}`, the assertion maps to `{mapped}`")]
    ClientIdMismatch { requested: String, mapped: String },
    #[error(transparent)]
    Client(ClientLookupError),
}

impl ClientAssertion {
    pub fn new(assertion: String) -> Self {
        Self(assertion)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Federation {
    /// Compiles every entry's `condition` and `client_id` and pairs it with the function that fetches its issuer's
    /// keys.
    pub fn new(
        entries: Vec<(FederationEntry, FetchKeySet)>,
        compiler: &CelCompiler,
        refresh_policy: JwksRefreshPolicy,
    ) -> Result<Self, FederationSetupError> {
        let mut trusted: Vec<TrustedIssuer> = Vec::with_capacity(entries.len());
        for (entry, fetch) in entries {
            if trusted.iter().any(|known| known.issuer == entry.issuer) {
                return Err(FederationSetupError::DuplicateIssuer {
                    issuer: entry.issuer,
                });
            }
            let condition = entry
                .condition
                .as_ref()
                .map(|condition| {
                    compiler.compile_config_expression(
                        CelEnvironment::FederationCondition,
                        condition.as_str(),
                    )
                })
                .transpose()
                .map_err(|source| FederationSetupError::InvalidCondition {
                    entry: entry.name.clone(),
                    source,
                })?;
            let client_id = compiler
                .compile_config_expression(
                    CelEnvironment::FederationClientId,
                    entry.client_id.as_str(),
                )
                .map_err(|source| FederationSetupError::InvalidClientIdExpression {
                    entry: entry.name.clone(),
                    source,
                })?;
            trusted.push(TrustedIssuer {
                name: entry.name,
                issuer: entry.issuer,
                audience: entry.audience,
                clock_skew: entry.clock_skew.into(),
                condition,
                client_id,
                keys: Arc::new(JwksCache::new(fetch, refresh_policy)),
            });
        }
        Ok(Self { entries: trusted })
    }

    /// The key-set caches of every entry, named by the issuer, for a warm-up.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        self.entries
            .iter()
            .map(|entry| (entry.issuer.clone(), Arc::clone(&entry.keys)))
            .collect()
    }

    /// Whether an entry trusts the issuer the assertion names, so the assertion is a federated one.
    pub fn trusts_issuer_of(&self, assertion: &ClientAssertion) -> bool {
        UnverifiedJws::parse(assertion.expose())
            .ok()
            .and_then(|jws| jws.issuer().map(str::to_owned))
            .is_some_and(|issuer| self.entries.iter().any(|entry| entry.issuer == issuer))
    }

    /// Verifies the assertion against the entry trusting its issuer, maps it to a client id and returns that Client
    /// if it is registered, enabled, lists the entry and equals the requested `client_id` when one was sent.
    pub async fn authenticate<'r>(
        &self,
        assertion: &ClientAssertion,
        requested_client_id: Option<&str>,
        registry: &'r ClientRegistry,
        now: SystemTime,
    ) -> Result<&'r RegisteredClient, FederationError> {
        let jws = UnverifiedJws::parse(assertion.expose())?;
        let issuer = jws.issuer().ok_or(FederationError::MissingIssuer)?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.issuer == issuer)
            .ok_or_else(|| FederationError::UnknownIssuer {
                issuer: issuer.to_owned(),
            })?;
        jws.algorithm(&DEFAULT_ACCEPTED_ALGORITHMS)?;
        let keys = entry
            .keys
            .key_set(jws.key_id(), now)
            .await
            .map_err(FederationError::Keys)?;
        let verified = jws.verify(&DEFAULT_ACCEPTED_ALGORITHMS, &keys)?;
        ClaimRules {
            issuer: &entry.issuer,
            audience: &entry.audience,
            clock_skew: entry.clock_skew,
            issued_at_leeway: Duration::ZERO,
        }
        .check(&verified.claims, now)
        .map_err(FederationError::Claims)?;
        let mapped = entry.map_claims(&Claims::new(verified.claims))?;
        if let Some(requested) = requested_client_id
            && requested != mapped
        {
            return Err(FederationError::ClientIdMismatch {
                requested: requested.to_owned(),
                mapped,
            });
        }
        registry
            .federated_client(&mapped, &entry.name)
            .map_err(FederationError::Client)
    }
}

impl TrustedIssuer {
    fn map_claims(&self, claims: &Claims) -> Result<String, FederationError> {
        let variables = Variables::Claims { claims };
        if let Some(condition) = &self.condition {
            let met = condition.evaluate(&variables).map_err(|source| {
                FederationError::ConditionFailed {
                    entry: self.name.clone(),
                    source,
                }
            })?;
            if !met {
                return Err(FederationError::ConditionNotMet {
                    entry: self.name.clone(),
                });
            }
        }
        self.client_id
            .evaluate(&variables)
            .map_err(|source| FederationError::ClientIdFailed {
                entry: self.name.clone(),
                source,
            })
    }
}

impl fmt::Debug for TrustedIssuer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrustedIssuer")
            .field("name", &self.name)
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ClientAssertion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClientAssertion(<redacted>)")
    }
}

#[cfg(test)]
#[path = "federation_test.rs"]
mod federation_test;
