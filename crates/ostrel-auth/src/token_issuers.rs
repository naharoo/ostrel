//! Token issuers: the external OIDC issuers whose bearer tokens User and Control auth accept, and the mapping of
//! a verified token's claims to Attributes.

use std::fmt;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use ostrel_config::TokenIssuer;
use serde_json::{Map, Value};

use crate::cel::{
    AttributeValue, Attributes, CelCompiler, CelEnvironment, Claims, CompileError,
    CompiledExpression, Variables,
};
use crate::client::{FetchKeySet, JwksCache, JwksCacheError, JwksRefreshPolicy};
use crate::jwt::{
    ClaimError, ClaimRules, JwsAlgorithm, JwsError, KeySet, UnverifiedJws, VerifiedJws,
};
use crate::untrusted::Untrusted;
use crate::verified_cache::VerifiedCache;

/// The validated `iss`, set on every token's attributes.
pub const ISSUER_ATTRIBUTE: &str = "issuer";
/// The configured name of the issuer, set on every token's attributes.
pub const ISSUER_NAME_ATTRIBUTE: &str = "issuer_name";

/// A bearer token as a request presents it. Its `Debug` output is redacted.
pub struct BearerToken(String);

/// The trusted issuers of one surface, each verifying its own tokens with its own keys.
pub struct TokenIssuers {
    issuers: Vec<TrustedTokenIssuer>,
    verified: VerifiedCache<Attributes>,
    key_changes: Arc<AtomicU64>,
    #[cfg(test)]
    signature_checks: AtomicUsize,
}

struct TrustedTokenIssuer {
    name: String,
    issuer: String,
    audiences: Vec<String>,
    algorithms: Vec<JwsAlgorithm>,
    clock_skew: Duration,
    attributes: Vec<(String, CompiledExpression<AttributeValue>)>,
    required_attributes: Vec<String>,
    keys: Arc<JwksCache>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenIssuersSetupError {
    #[error("two token issuers trust issuer `{issuer}`")]
    DuplicateIssuer { issuer: String },
    #[error("token issuer `{issuer_name}` lists no audiences, so it would accept no token")]
    NoAudiences { issuer_name: String },
    #[error("token issuer `{issuer_name}` lists no algorithms, so it would accept no token")]
    NoAlgorithms { issuer_name: String },
    #[error(
        "token issuer `{issuer_name}` maps attribute `{attribute}`, which is set automatically"
    )]
    ReservedAttribute {
        issuer_name: String,
        attribute: String,
    },
    #[error("attribute `{attribute}` of token issuer `{issuer_name}` does not compile: {source}")]
    InvalidAttribute {
        issuer_name: String,
        attribute: String,
        source: CompileError,
    },
}

/// Why a bearer token is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IssuedTokenError {
    #[error(transparent)]
    Jws(#[from] JwsError),
    #[error("the token has no `iss`")]
    MissingIssuer,
    #[error("no token issuer trusts issuer {}", Untrusted::new(issuer))]
    UnknownIssuer { issuer: String },
    #[error(transparent)]
    Keys(JwksCacheError),
    #[error(transparent)]
    Claims(ClaimError),
    #[error("the token maps to no `{attribute}` attribute, which is required")]
    MissingRequiredAttribute { attribute: String },
}

impl BearerToken {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for BearerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BearerToken(<redacted>)")
    }
}

impl TokenIssuers {
    /// Compiles every issuer's attribute mapping and pairs it with the function that fetches the issuer's keys.
    pub fn new(
        issuers: Vec<(TokenIssuer, FetchKeySet)>,
        compiler: &CelCompiler,
        refresh_policy: JwksRefreshPolicy,
    ) -> Result<Self, TokenIssuersSetupError> {
        let key_changes = Arc::new(AtomicU64::new(0));
        let mut trusted: Vec<TrustedTokenIssuer> = Vec::with_capacity(issuers.len());
        for (issuer, fetch) in issuers {
            if trusted.iter().any(|known| known.issuer == issuer.issuer) {
                return Err(TokenIssuersSetupError::DuplicateIssuer {
                    issuer: issuer.issuer,
                });
            }
            trusted.push(TrustedTokenIssuer::new(
                issuer,
                fetch,
                compiler,
                refresh_policy,
                &key_changes,
            )?);
        }
        Ok(Self::of(trusted, key_changes))
    }

    /// Issuers that trust nobody: every token is refused as from an unknown issuer.
    pub fn none() -> Self {
        Self::of(Vec::new(), Arc::default())
    }

    fn of(issuers: Vec<TrustedTokenIssuer>, key_changes: Arc<AtomicU64>) -> Self {
        Self {
            issuers,
            verified: VerifiedCache::new(0),
            key_changes,
            #[cfg(test)]
            signature_checks: AtomicUsize::new(0),
        }
    }

    /// Keeps the attributes of the tokens whose signature verified, at most `capacity` of them, each no longer
    /// than its token lives and only while the keys it was verified under are the keys held.
    #[must_use]
    pub fn with_verified_cache(mut self, capacity: usize) -> Self {
        self.verified = VerifiedCache::new(capacity);
        self
    }

    #[cfg(test)]
    fn signature_checks(&self) -> usize {
        self.signature_checks.load(Ordering::SeqCst)
    }

    /// The key-set caches of every issuer, named by the issuer, for a warm-up.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        self.issuers
            .iter()
            .map(|issuer| (issuer.issuer.clone(), Arc::clone(&issuer.keys)))
            .collect()
    }

    /// The issuer, as configured, whose `iss` the claims of `token` name, or none where the token names none or
    /// an issuer that is not trusted. Nothing about the token is verified.
    pub fn trusted_issuer_of(&self, token: &BearerToken) -> Option<&str> {
        let jws = UnverifiedJws::parse(token.expose()).ok()?;
        let iss = jws.issuer()?;
        self.issuers
            .iter()
            .find(|issuer| issuer.issuer == iss)
            .map(|issuer| issuer.issuer.as_str())
    }

    /// The attributes the mapping of the configured issuer that the `iss` of `claims` names makes of them, or
    /// none where `claims` name no configured issuer. The claims are taken as they are: no signature, audience
    /// or time claim is checked and no key is fetched, so only a dev node may call this, on the claims of a
    /// token nobody verified.
    pub fn attributes_as_claimed(
        &self,
        claims: &Map<String, Value>,
    ) -> Option<Result<Attributes, IssuedTokenError>> {
        let iss = claims.get("iss")?.as_str()?;
        let issuer = self.issuers.iter().find(|issuer| issuer.issuer == iss)?;
        Some(issuer.attributes(claims.clone()))
    }

    /// Verifies `token` with the issuer its `iss` names and returns its attributes.
    pub async fn verify(
        &self,
        token: &BearerToken,
        now: SystemTime,
    ) -> Result<Attributes, IssuedTokenError> {
        let generation = self.key_generation();
        if let Some(kept) = self.verified.get(token.expose(), generation, now) {
            return Ok(kept);
        }
        let jws = UnverifiedJws::parse(token.expose())?;
        let iss = jws.issuer().ok_or(IssuedTokenError::MissingIssuer)?;
        let issuer = self
            .issuers
            .iter()
            .find(|issuer| issuer.issuer == iss)
            .ok_or_else(|| IssuedTokenError::UnknownIssuer {
                issuer: iss.to_owned(),
            })?;
        #[cfg(test)]
        self.signature_checks.fetch_add(1, Ordering::SeqCst);
        let (verified, keys) = issuer.signed(jws, now).await?;
        let expires_at = issuer.check_claims(&verified, now)?;
        let attributes = issuer.attributes(verified.claims)?;
        if let Some(held) = issuer.keys.generation_if_held(&keys) {
            self.verified
                .insert(token.expose(), attributes.clone(), held, expires_at, now);
        }
        Ok(attributes)
    }

    /// Moves whenever the keys of any issuer change, read once, so an entry verified under an earlier value is
    /// dropped.
    fn key_generation(&self) -> u64 {
        self.key_changes.load(Ordering::SeqCst)
    }

    /// Verifies the ID token a login got from the issuer configured as `issuer_name`: signed by its keys, issued
    /// by it, and issued to `audience` (the client id of the login) instead of the audiences the issuer lists
    /// for bearer tokens. Returns its attributes and the nonce it carries, which the caller checks against its
    /// login.
    pub async fn verify_id_token(
        &self,
        issuer_name: &str,
        token: &BearerToken,
        audience: &str,
        now: SystemTime,
    ) -> Result<IdToken, IssuedTokenError> {
        let issuer = self
            .issuers
            .iter()
            .find(|issuer| issuer.name == issuer_name)
            .ok_or_else(|| IssuedTokenError::UnknownIssuer {
                issuer: issuer_name.to_owned(),
            })?;
        let jws = UnverifiedJws::parse(token.expose())?;
        let (verified, _keys) = issuer.signed(jws, now).await?;
        ClaimRules {
            issuer: &issuer.issuer,
            audience,
            clock_skew: issuer.clock_skew,
            issued_at_leeway: Duration::ZERO,
        }
        .check(&verified.claims, now)
        .map_err(IssuedTokenError::Claims)?;
        let nonce = verified
            .claims
            .get("nonce")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(IdToken {
            attributes: issuer.attributes(verified.claims)?,
            nonce,
        })
    }
}

/// A verified ID token: what the issuer's mapping makes of its claims, and its nonce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdToken {
    pub attributes: Attributes,
    pub nonce: Option<String>,
}

impl TrustedTokenIssuer {
    fn new(
        issuer: TokenIssuer,
        fetch: FetchKeySet,
        compiler: &CelCompiler,
        refresh_policy: JwksRefreshPolicy,
        key_changes: &Arc<AtomicU64>,
    ) -> Result<Self, TokenIssuersSetupError> {
        let issuer_name = issuer.name;
        if issuer.audiences.is_empty() {
            return Err(TokenIssuersSetupError::NoAudiences { issuer_name });
        }
        if issuer.algorithms.is_empty() {
            return Err(TokenIssuersSetupError::NoAlgorithms { issuer_name });
        }
        let mut attributes = Vec::with_capacity(issuer.attributes.len());
        for (attribute, expression) in issuer.attributes {
            if [ISSUER_ATTRIBUTE, ISSUER_NAME_ATTRIBUTE].contains(&attribute.as_str()) {
                return Err(TokenIssuersSetupError::ReservedAttribute {
                    issuer_name,
                    attribute,
                });
            }
            match compiler
                .compile_config_expression(CelEnvironment::AttributeMapping, expression.as_str())
            {
                Ok(mapping) => attributes.push((attribute, mapping)),
                Err(source) => {
                    return Err(TokenIssuersSetupError::InvalidAttribute {
                        issuer_name,
                        attribute,
                        source,
                    });
                }
            }
        }
        Ok(Self {
            name: issuer_name,
            issuer: issuer.issuer,
            audiences: issuer.audiences,
            algorithms: issuer
                .algorithms
                .into_iter()
                .map(JwsAlgorithm::from)
                .collect(),
            clock_skew: issuer.clock_skew.into(),
            attributes,
            required_attributes: issuer.required_attributes,
            keys: Arc::new(
                JwksCache::new(fetch, refresh_policy)
                    .counting_changes_into(Arc::clone(key_changes)),
            ),
        })
    }

    /// `jws` once its algorithm is one the issuer accepts and its signature verifies under the issuer's keys.
    async fn signed(
        &self,
        jws: UnverifiedJws,
        now: SystemTime,
    ) -> Result<(VerifiedJws, Arc<KeySet>), IssuedTokenError> {
        jws.algorithm(&self.algorithms)?;
        let keys = self
            .keys
            .key_set(jws.key_id(), now)
            .await
            .map_err(IssuedTokenError::Keys)?;
        let verified = jws.verify(&self.algorithms, &keys)?;
        Ok((verified, keys))
    }

    /// The registered claims must hold for at least one of the issuer's audiences.
    fn check_claims(
        &self,
        verified: &VerifiedJws,
        now: SystemTime,
    ) -> Result<SystemTime, IssuedTokenError> {
        let mut outcome = Err(ClaimError::AudienceMismatch);
        for audience in &self.audiences {
            outcome = ClaimRules {
                issuer: &self.issuer,
                audience,
                clock_skew: self.clock_skew,
                issued_at_leeway: Duration::ZERO,
            }
            .check(&verified.claims, now);
            if outcome != Err(ClaimError::AudienceMismatch) {
                break;
            }
        }
        outcome.map_err(IssuedTokenError::Claims)
    }

    /// Evaluates every mapping; one that fails leaves its attribute absent.
    fn attributes(&self, claims: Map<String, Value>) -> Result<Attributes, IssuedTokenError> {
        let claims = Claims::new(claims);
        let variables = Variables::Claims { claims: &claims };
        let mut attributes: Attributes = self
            .attributes
            .iter()
            .filter_map(|(name, expression)| {
                expression
                    .evaluate(&variables)
                    .ok()
                    .map(|value| (name.clone(), value))
            })
            .collect();
        attributes.insert(
            ISSUER_ATTRIBUTE.to_owned(),
            AttributeValue::String(self.issuer.clone()),
        );
        attributes.insert(
            ISSUER_NAME_ATTRIBUTE.to_owned(),
            AttributeValue::String(self.name.clone()),
        );
        if let Some(missing) = self
            .required_attributes
            .iter()
            .find(|required| attributes.get(required).is_none())
        {
            return Err(IssuedTokenError::MissingRequiredAttribute {
                attribute: missing.clone(),
            });
        }
        Ok(attributes)
    }
}

#[cfg(test)]
#[path = "token_issuers_test.rs"]
mod token_issuers_test;
