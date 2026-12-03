use std::time::SystemTime;

use serde_json::Value;

use super::access_token::{
    AccessTokenError, AccessTokens, AuthenticatedClient, IssueError, IssuedAccessToken,
};
use super::federation::{Federation, FederationError};
use super::registry::{ClientLookupError, ClientRegistry};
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
    /// issues an access token.
    pub async fn issue_token(
        &self,
        request: &TokenRequest,
        now: SystemTime,
    ) -> Result<IssuedAccessToken, TokenEndpointError> {
        let client = match request.client_authentication()? {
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
        };
        Ok(self.tokens.issue(client, now)?)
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
        }
    }
}

#[cfg(test)]
#[path = "client_auth_test.rs"]
mod client_auth_test;
