use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::access_token::{
    AccessTokenError, AccessTokens, AuthenticatedClient, IssueError, IssuedAccessToken,
};
use super::federation::{Federation, FederationError};
use super::rate_limit::RateLimited;
use super::registry::{ClientLookupError, ClientRegistry, RegisteredClient};
use super::token_endpoint_limits::TokenEndpointLimits;
use super::token_request::{ClientAuthentication, OAuthError, TokenRequest, TokenRequestError};

/// Client auth as the token endpoint, the JWKS route and the data plane use it: one registry, one signing key set
/// and the federation entries, all fixed until the next restart.
#[derive(Debug)]
pub struct ClientAuth {
    registry: ClientRegistry,
    tokens: AccessTokens,
    federation: Federation,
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
    Issue(#[from] IssueError),
    #[error(transparent)]
    RateLimited(#[from] RateLimited),
}

impl ClientAuth {
    pub fn new(registry: ClientRegistry, tokens: AccessTokens, federation: Federation) -> Self {
        Self {
            registry,
            tokens,
            federation,
        }
    }

    /// Answers a client credentials request: authenticates the Client by its secret or a federated assertion and
    /// issues an access token. The `client_id` the request claims is rate limited before any credential is
    /// checked; an assertion that claims none is limited by the Client it maps to, once authenticated.
    #[expect(
        clippy::result_large_err,
        reason = "the refusal names the CEL error that caused it"
    )]
    pub async fn issue_token(
        &self,
        request: &TokenRequest,
        limits: &TokenEndpointLimits,
        now: SystemTime,
    ) -> Result<IssuedAccessToken, TokenEndpointError> {
        let authentication = request.client_authentication()?;
        let claimed = authentication.claimed_client_id();
        if let Some(client_id) = claimed {
            limits.admit_client(client_id, now)?;
        }
        let client = self.authenticate(authentication, now).await?;
        if claimed.is_none() {
            limits.admit_client(client.id(), now)?;
        }
        Ok(self.tokens.issue(client, now)?)
    }

    #[expect(
        clippy::result_large_err,
        reason = "the refusal names the CEL error that caused it"
    )]
    async fn authenticate(
        &self,
        authentication: ClientAuthentication<'_>,
        now: SystemTime,
    ) -> Result<&RegisteredClient, TokenEndpointError> {
        Ok(match authentication {
            ClientAuthentication::ClientSecret { client_id, secret } => {
                self.registry.authenticate_with_secret(client_id, secret)?
            }
            ClientAuthentication::Assertion {
                assertion,
                client_id,
            } => {
                self.federation
                    .authenticate(assertion, client_id, &self.registry, now)
                    .await?
            }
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
        self.tokens.validate(token, &self.registry, now)
    }
}

impl TokenEndpointError {
    pub fn oauth_error(&self) -> OAuthError {
        match self {
            Self::Request(error) => error.oauth_error(),
            Self::Client(_)
            | Self::Federation(_)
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
            Self::Request(_) | Self::Client(_) | Self::Federation(_) | Self::Issue(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "client_auth_test.rs"]
mod client_auth_test;
