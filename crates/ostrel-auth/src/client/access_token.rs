use std::fmt;
use std::time::{Duration, SystemTime};

use ostrel_config::ClientAuthConfig;
use serde_json::{Map, Value, json};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

use super::random::RandomSource;
use super::registry::{ClientLookupError, ClientRegistry, RegisteredClient};
use super::signing_keys::{SigningKeySet, TokenSigningAlgorithm};
use crate::cel::ClientIdentity;
use crate::jwt::{ClaimError, ClaimRules, JwsError, UnverifiedJws, encode};
use crate::verified_cache::VerifiedCache;

/// The `typ` of issued access tokens (RFC 9068).
const ACCESS_TOKEN_TYPE: &str = "at+jwt";
/// The media-type spelling of the same `typ`, which validation also accepts.
const ACCESS_TOKEN_MEDIA_TYPE: &str = "application/at+jwt";
/// `auth.client` configures no skew for Ostrel's own tokens; this is the default skew of every other issuer.
const ACCESS_TOKEN_CLOCK_SKEW: Duration = Duration::from_secs(30);
const JTI_LENGTH: usize = 16;

/// The `iss`, `aud` and lifetime of issued access tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessTokenSettings {
    issuer: String,
    audience: String,
    token_ttl_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccessTokenSettingsError {
    #[error("auth.client.token_ttl must be greater than zero")]
    ZeroTokenTtl,
    #[error("auth.client.token_ttl must be whole seconds, got {token_ttl:?}")]
    TokenTtlNotWholeSeconds { token_ttl: Duration },
}

/// Issues and validates Ostrel's access tokens with one signing key set.
#[derive(Debug)]
pub struct AccessTokens {
    settings: AccessTokenSettings,
    keys: SigningKeySet,
    verified: VerifiedCache<(String, SystemTime)>,
    #[cfg(test)]
    signature_checks: AtomicUsize,
}

/// A bearer access token. Its `Debug` output is redacted.
pub struct AccessToken(String);

#[derive(Debug)]
pub struct IssuedAccessToken {
    pub token: AccessToken,
    pub expires_in: Duration,
    pub expires_at: SystemTime,
}

/// The Client a valid access token belongs to, with its current registry labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedClient {
    pub identity: ClientIdentity,
    pub expires_at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IssueError {
    #[error("client `{client_id}` is disabled")]
    ClientDisabled { client_id: String },
    #[error("the clock is before the Unix epoch")]
    ClockBeforeEpoch,
    #[error("the token would expire beyond the representable time")]
    ExpiryOutOfRange,
    #[error("signing the access token failed")]
    Signing,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccessTokenError {
    #[error(transparent)]
    Jws(#[from] JwsError),
    #[error("the token's typ is {found:?}, not at+jwt")]
    WrongTokenType { found: Option<String> },
    #[error(transparent)]
    Claims(#[from] ClaimError),
    #[error("the token has no string client_id claim")]
    MissingClientId,
    #[error("the token's sub is not its client_id")]
    SubjectMismatch,
    #[error(transparent)]
    Client(#[from] ClientLookupError),
}

impl AccessTokenSettings {
    pub fn new(
        issuer: String,
        audience: String,
        token_ttl: Duration,
    ) -> Result<Self, AccessTokenSettingsError> {
        if token_ttl.is_zero() {
            return Err(AccessTokenSettingsError::ZeroTokenTtl);
        }
        if token_ttl.subsec_nanos() != 0 {
            return Err(AccessTokenSettingsError::TokenTtlNotWholeSeconds { token_ttl });
        }
        Ok(Self {
            issuer,
            audience,
            token_ttl_seconds: token_ttl.as_secs(),
        })
    }

    /// The audience defaults to the cluster name.
    pub fn from_config(
        config: &ClientAuthConfig,
        cluster_name: &str,
    ) -> Result<Self, AccessTokenSettingsError> {
        Self::new(
            config.issuer.clone(),
            config.audience(cluster_name).to_owned(),
            config.token_ttl.into(),
        )
    }
}

impl AccessTokens {
    pub fn new(settings: AccessTokenSettings, keys: SigningKeySet) -> Self {
        Self {
            settings,
            keys,
            verified: VerifiedCache::new(0),
            #[cfg(test)]
            signature_checks: AtomicUsize::new(0),
        }
    }

    /// Keeps the tokens whose signature verified, at most `capacity` of them and each no longer than its expiry,
    /// so that a token presented again is not verified again. The keys never change while the tokens live, so a
    /// rotation of them is a new set of tokens and an empty cache.
    #[must_use]
    pub fn with_verified_cache(mut self, capacity: usize) -> Self {
        self.verified = VerifiedCache::new(capacity);
        self
    }

    #[cfg(test)]
    fn signature_checks(&self) -> usize {
        self.signature_checks.load(Ordering::SeqCst)
    }

    /// The JWKS document of the signing keys.
    pub fn jwks(&self) -> Value {
        self.keys.jwks()
    }

    /// Issues an RFC 9068 access token for an enabled Client, valid from the start of the current second and
    /// expiring `token_ttl` after the next whole second, so that it lives at least as long as `expires_in`
    /// says.
    pub fn issue(
        &self,
        client: &RegisteredClient,
        now: SystemTime,
    ) -> Result<IssuedAccessToken, IssueError> {
        self.issue_with(&RandomSource::SYSTEM, client, now)
    }

    /// Issues an access token, taking the token id's randomness from `random`.
    fn issue_with(
        &self,
        random: &RandomSource<'_>,
        client: &RegisteredClient,
        now: SystemTime,
    ) -> Result<IssuedAccessToken, IssueError> {
        if !client.is_enabled() {
            return Err(IssueError::ClientDisabled {
                client_id: client.id().to_owned(),
            });
        }
        let since_epoch = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_before_epoch| IssueError::ClockBeforeEpoch)?;
        let issued_at = since_epoch.as_secs();
        let first_whole_second_after_now = issued_at + u64::from(since_epoch.subsec_nanos() > 0);
        let expires = first_whole_second_after_now
            .checked_add(self.settings.token_ttl_seconds)
            .ok_or(IssueError::ExpiryOutOfRange)?;
        let expires_at = SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs(expires))
            .ok_or(IssueError::ExpiryOutOfRange)?;
        let claims: Map<String, Value> = [
            ("iss", Value::from(self.settings.issuer.as_str())),
            ("sub", client.id().into()),
            ("client_id", client.id().into()),
            ("aud", self.settings.audience.as_str().into()),
            ("iat", issued_at.into()),
            ("nbf", issued_at.into()),
            ("exp", expires.into()),
            ("jti", token_id(random)?.into()),
            ("ostrel_labels", json!(client.labels())),
        ]
        .into_iter()
        .map(|(claim, value)| (claim.to_owned(), value))
        .collect();
        let token = self
            .keys
            .sign(Some(ACCESS_TOKEN_TYPE), &claims)
            .map_err(|_failed| IssueError::Signing)?;
        Ok(IssuedAccessToken {
            token: AccessToken(token),
            expires_in: Duration::from_secs(self.settings.token_ttl_seconds),
            expires_at,
        })
    }

    /// Verifies signature, `typ`, `iss`, `aud` and time claims, then requires the Client to be registered and
    /// enabled now: a Client disabled since issuance is refused even with an unexpired token.
    pub fn validate(
        &self,
        token: &str,
        registry: &ClientRegistry,
        now: SystemTime,
    ) -> Result<AuthenticatedClient, AccessTokenError> {
        let (client_id, expires_at) = self.verified(token, now)?;
        let client = registry.enabled_client(&client_id)?;
        Ok(AuthenticatedClient {
            identity: client.identity(),
            expires_at,
        })
    }

    /// Verifies a token as [`AccessTokens::validate`] does and trusts its `client_id` without a registry, which
    /// holds no labels for it.
    pub fn validate_unregistered(
        &self,
        token: &str,
        now: SystemTime,
    ) -> Result<AuthenticatedClient, AccessTokenError> {
        let (client_id, expires_at) = self.verified(token, now)?;
        Ok(AuthenticatedClient {
            identity: RegisteredClient::anyone(&client_id).identity(),
            expires_at,
        })
    }

    /// The `client_id` of a token this key set signed, and the instant it expires at.
    fn verified(
        &self,
        token: &str,
        now: SystemTime,
    ) -> Result<(String, SystemTime), AccessTokenError> {
        if let Some(kept) = self.verified.get(token, 0, now) {
            return Ok(kept);
        }
        let verified = self.verify_signature_and_claims(token, now)?;
        self.verified
            .insert(token, verified.clone(), 0, verified.1, now);
        Ok(verified)
    }

    fn verify_signature_and_claims(
        &self,
        token: &str,
        now: SystemTime,
    ) -> Result<(String, SystemTime), AccessTokenError> {
        #[cfg(test)]
        self.signature_checks.fetch_add(1, Ordering::SeqCst);
        let verified = UnverifiedJws::parse(token)?.verify(
            &[
                TokenSigningAlgorithm::EdDsa.jws(),
                TokenSigningAlgorithm::Es256.jws(),
            ],
            self.keys.verification_keys(),
        )?;
        if !verified
            .token_type
            .as_deref()
            .is_some_and(is_access_token_type)
        {
            return Err(AccessTokenError::WrongTokenType {
                found: verified.token_type,
            });
        }
        let expires_at = ClaimRules {
            issuer: &self.settings.issuer,
            audience: &self.settings.audience,
            clock_skew: ACCESS_TOKEN_CLOCK_SKEW,
            issued_at_leeway: Duration::ZERO,
        }
        .check(&verified.claims, now)?;
        let client_id =
            text_claim(&verified.claims, "client_id").ok_or(AccessTokenError::MissingClientId)?;
        if text_claim(&verified.claims, "sub") != Some(client_id) {
            return Err(AccessTokenError::SubjectMismatch);
        }
        Ok((client_id.to_owned(), expires_at))
    }
}

fn is_access_token_type(token_type: &str) -> bool {
    token_type.eq_ignore_ascii_case(ACCESS_TOKEN_TYPE)
        || token_type.eq_ignore_ascii_case(ACCESS_TOKEN_MEDIA_TYPE)
}

fn text_claim<'a>(claims: &'a Map<String, Value>, claim: &str) -> Option<&'a str> {
    claims.get(claim).and_then(Value::as_str)
}

fn token_id(random: &RandomSource<'_>) -> Result<String, IssueError> {
    let mut bytes = [0u8; JTI_LENGTH];
    (random.fill)(&mut bytes).map_err(|_unavailable| IssueError::Signing)?;
    Ok(encode(&bytes))
}

impl AccessToken {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[cfg(test)]
#[path = "access_token_test.rs"]
mod access_token_test;
