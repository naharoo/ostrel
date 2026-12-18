use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::federation::ClientAssertion;
use super::jti_cache::{JtiCache, JtiRefusal};
use super::jwks_cache::{FetchKeySet, JwksCache, JwksCacheError, JwksRefreshPolicy};
use super::jwks_fetcher::JwksFetcherBuildError;
use super::registry::{ClientLookupError, ClientRegistry, PrivateKeyJwtKeys, RegisteredClient};
use crate::jwt::{
    ClaimError, ClaimRules, DEFAULT_ACCEPTED_ALGORITHMS, JwsError, KeySet, UnverifiedJws,
};

/// How far ahead of the node's clock an assertion's `iat` may be: a third-party signer's clock is never exactly
/// the node's, and the assertion is not otherwise trusted for it (`exp` and `nbf` have no leeway).
const ISSUED_AT_LEEWAY: Duration = Duration::from_secs(10);

/// The furthest ahead an assertion's `exp` may be.
const MAX_ASSERTION_LIFETIME: Duration = Duration::from_mins(5);

/// Verifies `private_key_jwt` client assertions: signed by a key the Client registered, with the Client as both
/// issuer and subject, for this token endpoint or issuer, short-lived and never presented before.
#[derive(Debug)]
pub struct PrivateKeyJwt {
    token_endpoint: String,
    issuer: String,
    keys: BTreeMap<String, ClientKeys>,
    pub(super) jtis: JtiCache,
}

/// An assertion every check but the replay check passed: its `jti` is not remembered yet.
#[derive(Debug)]
pub struct VerifiedAssertion<'r> {
    client: &'r RegisteredClient,
    jti: String,
    expires_at: SystemTime,
}

impl<'r> VerifiedAssertion<'r> {
    pub fn client(&self) -> &'r RegisteredClient {
        self.client
    }
}

enum ClientKeys {
    Inline(Arc<KeySet>),
    Remote(Arc<JwksCache>),
}

impl std::fmt::Debug for ClientKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inline(_) => f.write_str("Inline"),
            Self::Remote(_) => f.write_str("Remote"),
        }
    }
}

/// Why a `private_key_jwt` assertion is refused. Every variant but one is `invalid_client` at the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrivateKeyJwtError {
    #[error(transparent)]
    Jws(#[from] JwsError),
    #[error("the assertion has no `iss`")]
    MissingIssuer,
    #[error(transparent)]
    Client(ClientLookupError),
    #[error(transparent)]
    Keys(JwksCacheError),
    #[error("the `sub` of the assertion is not its `iss`")]
    SubjectMismatch,
    #[error(transparent)]
    Claims(ClaimError),
    #[error("the assertion expires more than five minutes from now")]
    LifetimeTooLong,
    #[error("the assertion has no `jti`")]
    MissingJti,
    #[error("the request names client `{requested}`, the assertion is by `{found}`")]
    RequestedClientMismatch { requested: String, found: String },
    #[error("the assertion was presented before")]
    Replayed,
    #[error("the node holds as many live assertions as it may")]
    ReplayCacheFull,
}

impl PrivateKeyJwtError {
    /// Whether the node, not the assertion, is why it is refused: the same Client may try again with a new assertion.
    pub fn is_overload(&self) -> bool {
        matches!(self, Self::ReplayCacheFull)
    }
}

impl PrivateKeyJwt {
    /// Pairs every `private_key_jwt` Client of the registry with its keys: the inline set, or a cache fed by the
    /// fetch function `fetch_for` makes for the Client's `jwks_uri`, or fails with what it failed with.
    pub fn new(
        token_endpoint: String,
        issuer: String,
        registry: &ClientRegistry,
        mut fetch_for: impl FnMut(&str) -> Result<FetchKeySet, JwksFetcherBuildError>,
        refresh_policy: JwksRefreshPolicy,
    ) -> Result<Self, JwksFetcherBuildError> {
        let keys = registry
            .private_key_clients()
            .map(|(client_id, keys)| {
                let keys = match keys {
                    PrivateKeyJwtKeys::Inline(set) => ClientKeys::Inline(Arc::clone(set)),
                    PrivateKeyJwtKeys::Uri(uri) => ClientKeys::Remote(Arc::new(JwksCache::new(
                        fetch_for(uri)?,
                        refresh_policy,
                    ))),
                };
                Ok((client_id.to_owned(), keys))
            })
            .collect::<Result<_, JwksFetcherBuildError>>()?;
        Ok(Self {
            token_endpoint,
            issuer,
            keys,
            jtis: JtiCache::new(),
        })
    }

    /// The same verifier remembering `capacity` live assertions at most, instead of [`JTI_CACHE_CAPACITY`](super::JTI_CACHE_CAPACITY).
    #[must_use]
    pub fn with_replay_capacity(self, capacity: usize) -> Self {
        Self {
            jtis: JtiCache::with_capacity(capacity),
            ..self
        }
    }

    /// The key-set caches of the Clients with a `jwks_uri`, named by the Client, for a warm-up.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        self.keys
            .iter()
            .filter_map(|(client_id, keys)| match keys {
                ClientKeys::Remote(cache) => Some((client_id.clone(), Arc::clone(cache))),
                ClientKeys::Inline(_) => None,
            })
            .collect()
    }

    /// Verifies the assertion without using its `jti` up: [`Self::admit`] does, once the request is known to be
    /// served, so an assertion refused for a limit may be sent again.
    pub async fn verify<'r>(
        &self,
        assertion: &ClientAssertion,
        requested_client_id: Option<&str>,
        registry: &'r ClientRegistry,
        arrived_at: Option<&str>,
        now: SystemTime,
    ) -> Result<VerifiedAssertion<'r>, PrivateKeyJwtError> {
        let jws = UnverifiedJws::parse(assertion.expose())?;
        let client_id = jws
            .issuer()
            .ok_or(PrivateKeyJwtError::MissingIssuer)?
            .to_owned();
        let client = registry
            .private_key_client(&client_id)
            .map_err(PrivateKeyJwtError::Client)?;
        jws.algorithm(&DEFAULT_ACCEPTED_ALGORITHMS)?;
        let keys = self.key_set(&client_id, jws.key_id(), now).await?;
        let verified = jws.verify(&DEFAULT_ACCEPTED_ALGORITHMS, &keys)?;
        if verified.claims.get("sub").and_then(Value::as_str) != Some(client_id.as_str()) {
            return Err(PrivateKeyJwtError::SubjectMismatch);
        }
        let expires_at = self.check_claims(&client_id, &verified.claims, arrived_at, now)?;
        if expires_at > now + MAX_ASSERTION_LIFETIME {
            return Err(PrivateKeyJwtError::LifetimeTooLong);
        }
        let jti = verified
            .claims
            .get("jti")
            .and_then(Value::as_str)
            .filter(|jti| !jti.is_empty())
            .ok_or(PrivateKeyJwtError::MissingJti)?
            .to_owned();
        if let Some(requested) = requested_client_id
            && requested != client_id
        {
            return Err(PrivateKeyJwtError::RequestedClientMismatch {
                requested: requested.to_owned(),
                found: client_id,
            });
        }
        Ok(VerifiedAssertion {
            client,
            jti,
            expires_at,
        })
    }

    /// Remembers the `jti` of a verified assertion until its expiry, in one step that checks and inserts, so two
    /// presentations at once admit one. Returns the Client that signed it.
    pub fn admit<'r>(
        &self,
        verified: &VerifiedAssertion<'r>,
        now: SystemTime,
    ) -> Result<&'r RegisteredClient, PrivateKeyJwtError> {
        self.jtis
            .admit(
                verified.client.id(),
                &verified.jti,
                verified.expires_at,
                now,
            )
            .map_err(|refusal| match refusal {
                JtiRefusal::Replayed => PrivateKeyJwtError::Replayed,
                JtiRefusal::Full => PrivateKeyJwtError::ReplayCacheFull,
            })?;
        Ok(verified.client)
    }

    /// `iss`, `aud` (the token endpoint, the issuer or the URL the request arrived at), `exp`, `nbf` and `iat`,
    /// with no clock skew but a leeway of `iat` alone: an assertion is signed by the Client for this request, so no
    /// expiry is stretched.
    fn check_claims(
        &self,
        client_id: &str,
        claims: &serde_json::Map<String, Value>,
        arrived_at: Option<&str>,
        now: SystemTime,
    ) -> Result<SystemTime, PrivateKeyJwtError> {
        let rules = |audience| ClaimRules {
            issuer: client_id,
            audience,
            clock_skew: Duration::ZERO,
            issued_at_leeway: ISSUED_AT_LEEWAY,
        };
        let audiences = [self.token_endpoint.as_str(), self.issuer.as_str()]
            .into_iter()
            .chain(arrived_at);
        let mut outcome = Err(ClaimError::AudienceMismatch);
        for audience in audiences {
            outcome = rules(audience).check(claims, now);
            if outcome != Err(ClaimError::AudienceMismatch) {
                break;
            }
        }
        outcome.map_err(PrivateKeyJwtError::Claims)
    }

    async fn key_set(
        &self,
        client_id: &str,
        kid: Option<&str>,
        now: SystemTime,
    ) -> Result<Arc<KeySet>, PrivateKeyJwtError> {
        match self.keys.get(client_id) {
            Some(ClientKeys::Inline(set)) => Ok(Arc::clone(set)),
            Some(ClientKeys::Remote(cache)) => cache
                .key_set(kid, now)
                .await
                .map_err(PrivateKeyJwtError::Keys),
            None => Err(PrivateKeyJwtError::Keys(JwksCacheError::KeysUnavailable)),
        }
    }
}

#[cfg(test)]
#[path = "private_key_jwt_test.rs"]
mod private_key_jwt_test;
