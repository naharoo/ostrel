use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::access_token::{
    AccessTokenError, AccessTokens, AuthenticatedClient, IssueError, IssuedAccessToken,
};
use super::federation::{Federation, FederationError};
use super::jwks_cache::JwksCache;
use super::private_key_jwt::{PrivateKeyJwt, PrivateKeyJwtError, VerifiedAssertion};
use super::rate_limit::RateLimited;
use super::registry::{ClientLookupError, ClientRegistry, ClientSummary, RegisteredClient};
use super::token_endpoint_limits::TokenEndpointLimits;
use super::token_request::{ClientAuthentication, OAuthError, TokenRequest, TokenRequestError};

/// The id of the Client a caller without a token is admitted as by an open auth.
const TOKENLESS_CLIENT_ID: &str = "dev";
/// How long a caller without a token stays authenticated: its Session has no token to renew, so it must outlast
/// any process.
const TOKENLESS_LIFETIME: Duration = Duration::from_hours(100 * 365 * 24);

/// Client auth as the token endpoint, the JWKS route and the data plane use it: one registry, one signing key set
/// and the federation entries, all fixed until the next restart.
#[derive(Debug)]
pub struct ClientAuth {
    clients: Clients,
    tokens: AccessTokens,
    private_key_jwt: Option<PrivateKeyJwt>,
}

/// Who may obtain and present a token.
#[derive(Debug)]
enum Clients {
    Registered {
        registry: ClientRegistry,
        federation: Federation,
    },
    /// Every `client_id` may obtain a token with no credential, and a caller with no token at all is admitted.
    Anyone,
}

/// A Client a credential authenticated.
enum Authenticated<'r, 's> {
    Settled(&'r RegisteredClient),
    /// A verified assertion whose `jti` is not used up yet.
    AwaitingReplayCheck {
        verifier: &'s PrivateKeyJwt,
        verified: VerifiedAssertion<'r>,
    },
}

impl<'r> Authenticated<'r, '_> {
    fn client(&self) -> &'r RegisteredClient {
        match self {
            Self::Settled(client) => client,
            Self::AwaitingReplayCheck { verified, .. } => verified.client(),
        }
    }
}

/// Why the token endpoint refuses a request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenEndpointError {
    #[error(transparent)]
    Request(#[from] TokenRequestError),
    #[error(transparent)]
    Client(#[from] ClientLookupError),
    #[error(transparent)]
    Federation(#[from] FederationError),
    #[error(transparent)]
    PrivateKeyJwt(#[from] PrivateKeyJwtError),
    #[error(transparent)]
    Issue(#[from] IssueError),
    #[error(transparent)]
    RateLimited(#[from] RateLimited),
}

impl ClientAuth {
    pub fn new(registry: ClientRegistry, tokens: AccessTokens, federation: Federation) -> Self {
        Self {
            clients: Clients::Registered {
                registry,
                federation,
            },
            tokens,
            private_key_jwt: None,
        }
    }

    /// Lets Clients that registered public keys authenticate with an assertion they sign: without it, an assertion
    /// is only ever a federated one.
    #[must_use]
    pub fn with_private_key_jwt(self, private_key_jwt: PrivateKeyJwt) -> Self {
        Self {
            private_key_jwt: Some(private_key_jwt),
            ..self
        }
    }

    /// The key-set caches of the Clients with a `jwks_uri`, named by the Client, for a warm-up; none where the
    /// method is not turned on.
    pub fn private_key_jwt_warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        self.private_key_jwt
            .as_ref()
            .map_or_else(Vec::new, PrivateKeyJwt::warmup_targets)
    }

    /// The summary of every registered Client; an auth that admits anyone registers none.
    pub fn client_summaries(&self) -> Vec<ClientSummary> {
        match &self.clients {
            Clients::Registered { registry, .. } => registry.summaries(),
            Clients::Anyone => Vec::new(),
        }
    }

    /// The digest of every registered Client's entry, by id, which the config hash covers.
    pub fn client_digests(&self) -> std::collections::BTreeMap<String, String> {
        match &self.clients {
            Clients::Registered { registry, .. } => registry.digests(),
            Clients::Anyone => std::collections::BTreeMap::new(),
        }
    }

    /// An auth that admits every Client: any `client_id` obtains a token with no credential, and a caller with no
    /// token at all is admitted as the Client `dev`. Tokens are still signed, so a forged one is refused.
    ///
    /// Nothing but a node that is meant to have no client auth may be given this.
    pub fn open_to_anyone(tokens: AccessTokens) -> Self {
        Self {
            clients: Clients::Anyone,
            tokens,
            private_key_jwt: None,
        }
    }

    /// Answers a client credentials request: authenticates the Client by its secret or a federated assertion and
    /// issues an access token. The Client the credential authenticates is rate limited
    /// once it is: a refused credential spends no Client's bucket, whatever `client_id` it claims. Only a request
    /// that presents no credential, of an auth that admits anyone, is limited by the `client_id` it claims.
    pub async fn issue_token(
        &self,
        request: &TokenRequest,
        limits: &TokenEndpointLimits,
        now: SystemTime,
    ) -> Result<IssuedAccessToken, TokenEndpointError> {
        self.issue_token_on(request, limits, now, now, None).await
    }

    /// As [`Self::issue_token`], with the limits decided at `limited_at` instead of `now`: a reading of a clock that
    /// never steps back, where `now` is the wall time the token's lifetime is made of. A host's wall clock that
    /// steps back would otherwise hold a spent bucket from refilling for as long as the step was long.
    /// `arrived_at` is the URL of the token endpoint as the listener that took the request serves it, if it knows.
    pub async fn issue_token_on(
        &self,
        request: &TokenRequest,
        limits: &TokenEndpointLimits,
        now: SystemTime,
        limited_at: SystemTime,
        arrived_at: Option<&str>,
    ) -> Result<IssuedAccessToken, TokenEndpointError> {
        let (registry, federation) = match &self.clients {
            Clients::Registered {
                registry,
                federation,
            } => (registry, federation),
            Clients::Anyone => {
                let client_id = request.open_client_id()?;
                limits.admit_client(client_id, limited_at)?;
                return Ok(self
                    .tokens
                    .issue(&RegisteredClient::anyone(client_id), now)?);
            }
        };
        let authentication = request.client_authentication()?;
        let authenticated = self
            .authenticate(registry, federation, authentication, arrived_at, now)
            .await?;
        limits.admit_client(authenticated.client().id(), limited_at)?;
        let client = match authenticated {
            Authenticated::Settled(client) => client,
            Authenticated::AwaitingReplayCheck { verifier, verified } => {
                verifier.admit(&verified, now)?
            }
        };
        Ok(self.tokens.issue(client, now)?)
    }

    /// Authenticates the credential. A `private_key_jwt` assertion is not yet used up: that is done after the
    /// Client's bucket is spent, so an assertion refused for a limit may be sent again.
    async fn authenticate<'r, 's>(
        &'s self,
        registry: &'r ClientRegistry,
        federation: &Federation,
        authentication: ClientAuthentication<'_>,
        arrived_at: Option<&str>,
        now: SystemTime,
    ) -> Result<Authenticated<'r, 's>, TokenEndpointError> {
        Ok(match authentication {
            ClientAuthentication::ClientSecret { client_id, secret } => {
                Authenticated::Settled(registry.authenticate_with_secret(client_id, secret)?)
            }
            ClientAuthentication::Assertion {
                assertion,
                client_id,
            } => match &self.private_key_jwt {
                Some(verifier) if !federation.trusts_issuer_of(assertion) => {
                    Authenticated::AwaitingReplayCheck {
                        verified: verifier
                            .verify(assertion, client_id, registry, arrived_at, now)
                            .await?,
                        verifier,
                    }
                }
                Some(_) | None => Authenticated::Settled(
                    federation
                        .authenticate(assertion, client_id, registry, now)
                        .await?,
                ),
            },
        })
    }

    /// The document served at `/.well-known/jwks.json`.
    pub fn jwks(&self) -> Value {
        self.tokens.jwks()
    }

    pub fn validate_access_token(
        &self,
        token: &str,
        now: SystemTime,
    ) -> Result<AuthenticatedClient, AccessTokenError> {
        match &self.clients {
            Clients::Registered { registry, .. } => self.tokens.validate(token, registry, now),
            Clients::Anyone => self.tokens.validate_unregistered(token, now),
        }
    }

    /// The Client a caller that presents no token is admitted as, if this auth admits one.
    pub fn tokenless_client(&self, now: SystemTime) -> Option<AuthenticatedClient> {
        match &self.clients {
            Clients::Registered { .. } => None,
            Clients::Anyone => Some(AuthenticatedClient {
                identity: RegisteredClient::anyone(TOKENLESS_CLIENT_ID).identity(),
                expires_at: now.checked_add(TOKENLESS_LIFETIME)?,
            }),
        }
    }
}

impl TokenEndpointError {
    pub fn oauth_error(&self) -> OAuthError {
        match self {
            Self::Request(error) => error.oauth_error(),
            Self::PrivateKeyJwt(error) if error.is_overload() => OAuthError::TemporarilyUnavailable,
            Self::Client(_)
            | Self::Federation(_)
            | Self::PrivateKeyJwt(_)
            | Self::Issue(IssueError::ClientDisabled { .. }) => OAuthError::InvalidClient,
            Self::Issue(
                IssueError::ClockBeforeEpoch | IssueError::ExpiryOutOfRange | IssueError::Signing,
            ) => OAuthError::ServerError,
            Self::RateLimited(_) => OAuthError::TemporarilyUnavailable,
        }
    }

    /// How long a rate-limited request should wait before it is sent again.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited(limited) => Some(limited.retry_after),
            Self::Request(_)
            | Self::Client(_)
            | Self::Federation(_)
            | Self::PrivateKeyJwt(_)
            | Self::Issue(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "client_auth_test.rs"]
mod client_auth_test;
