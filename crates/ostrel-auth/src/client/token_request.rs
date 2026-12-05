use super::federation::ClientAssertion;
use super::secret::ClientSecret;

pub(crate) const CLIENT_CREDENTIALS_GRANT: &str = "client_credentials";
const JWT_BEARER_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// The parameters of a token endpoint request, as the listener decoded them from the form body and the
/// `Authorization: Basic` header.
#[derive(Debug, Default)]
pub struct TokenRequest {
    pub grant_type: Option<String>,
    pub scope: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<ClientSecret>,
    pub client_assertion_type: Option<String>,
    pub client_assertion: Option<ClientAssertion>,
    /// `client_secret_basic`, already base64- and form-decoded.
    pub basic_credentials: Option<BasicCredentials>,
}

#[derive(Debug)]
pub struct BasicCredentials {
    pub client_id: String,
    pub client_secret: ClientSecret,
}

/// How the request authenticates its Client.
#[derive(Debug)]
pub enum ClientAuthentication<'a> {
    ClientSecret {
        client_id: &'a str,
        secret: &'a ClientSecret,
    },
    Assertion {
        assertion: &'a ClientAssertion,
        /// The `client_id` parameter, which must equal the client the assertion maps to.
        client_id: Option<&'a str>,
    },
}

/// Why a token request is malformed or unsupported, before any credential is checked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenRequestError {
    #[error("grant_type is missing")]
    MissingGrantType,
    #[error("grant type `{grant_type}` is not supported; only client_credentials is")]
    UnsupportedGrantType { grant_type: String },
    #[error("no scopes are defined")]
    ScopeNotSupported,
    #[error("the request does not authenticate a client")]
    NoClientAuthentication,
    #[error("the request authenticates its client in more than one way")]
    MultipleClientAuthentications,
    #[error("client_secret needs client_id")]
    MissingClientId,
    #[error("client_id differs from the client of the Basic credentials")]
    ClientIdMismatch,
    #[error("client_assertion needs client_assertion_type")]
    MissingAssertionType,
    #[error("client_assertion_type needs client_assertion")]
    MissingAssertion,
    #[error("client assertion type `{assertion_type}` is not supported")]
    UnsupportedAssertionType { assertion_type: String },
}

/// The RFC 6749 error codes the token endpoint answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthError {
    InvalidRequest,
    InvalidClient,
    UnsupportedGrantType,
    InvalidScope,
    ServerError,
    /// Not an RFC 6749 token endpoint code: the authorization endpoint's code for a server too busy to answer,
    /// used for requests over the token endpoint's rate limits.
    TemporarilyUnavailable,
}

impl TokenRequest {
    /// Checks the grant type and scope, then finds the one way the request authenticates its Client.
    pub fn client_authentication(&self) -> Result<ClientAuthentication<'_>, TokenRequestError> {
        self.check_grant_and_scope()?;
        let assertion_sent =
            self.client_assertion.is_some() || self.client_assertion_type.is_some();
        let methods = [
            self.basic_credentials.is_some(),
            self.client_secret.is_some(),
            assertion_sent,
        ];
        match methods.iter().filter(|sent| **sent).count() {
            0 => return Err(TokenRequestError::NoClientAuthentication),
            1 => {}
            _ => return Err(TokenRequestError::MultipleClientAuthentications),
        }
        if let Some(basic) = &self.basic_credentials {
            return self.basic_authentication(basic);
        }
        if let Some(secret) = &self.client_secret {
            let client_id = self
                .client_id
                .as_deref()
                .ok_or(TokenRequestError::MissingClientId)?;
            return Ok(ClientAuthentication::ClientSecret { client_id, secret });
        }
        self.assertion_authentication()
    }

    /// The `client_id` the request names, for an auth that checks no credential: the grant type and scope
    /// rules hold, and a request that names no Client, or two different ones, is refused.
    pub fn open_client_id(&self) -> Result<&str, TokenRequestError> {
        self.check_grant_and_scope()?;
        let client_id = match &self.basic_credentials {
            Some(basic) => match self.client_id.as_deref() {
                Some(posted) if posted != basic.client_id => {
                    return Err(TokenRequestError::ClientIdMismatch);
                }
                _ => Some(basic.client_id.as_str()),
            },
            None => self.client_id.as_deref(),
        };
        client_id
            .filter(|client_id| !client_id.is_empty())
            .ok_or(TokenRequestError::MissingClientId)
    }

    fn check_grant_and_scope(&self) -> Result<(), TokenRequestError> {
        let grant_type = self
            .grant_type
            .as_deref()
            .ok_or(TokenRequestError::MissingGrantType)?;
        if grant_type != CLIENT_CREDENTIALS_GRANT {
            return Err(TokenRequestError::UnsupportedGrantType {
                grant_type: grant_type.to_owned(),
            });
        }
        if self
            .scope
            .as_deref()
            .is_some_and(|scope| !scope.trim().is_empty())
        {
            return Err(TokenRequestError::ScopeNotSupported);
        }
        Ok(())
    }

    fn basic_authentication<'a>(
        &'a self,
        basic: &'a BasicCredentials,
    ) -> Result<ClientAuthentication<'a>, TokenRequestError> {
        if self
            .client_id
            .as_ref()
            .is_some_and(|client_id| *client_id != basic.client_id)
        {
            return Err(TokenRequestError::ClientIdMismatch);
        }
        Ok(ClientAuthentication::ClientSecret {
            client_id: &basic.client_id,
            secret: &basic.client_secret,
        })
    }

    fn assertion_authentication(&self) -> Result<ClientAuthentication<'_>, TokenRequestError> {
        let assertion_type = self
            .client_assertion_type
            .as_deref()
            .ok_or(TokenRequestError::MissingAssertionType)?;
        let assertion = self
            .client_assertion
            .as_ref()
            .ok_or(TokenRequestError::MissingAssertion)?;
        if assertion_type != JWT_BEARER_ASSERTION_TYPE {
            return Err(TokenRequestError::UnsupportedAssertionType {
                assertion_type: assertion_type.to_owned(),
            });
        }
        Ok(ClientAuthentication::Assertion {
            assertion,
            client_id: self.client_id.as_deref(),
        })
    }
}

impl<'a> ClientAuthentication<'a> {
    /// The `client_id` the request names before any credential is checked: the Basic or posted one, or the
    /// `client_id` parameter sent with an assertion.
    pub fn claimed_client_id(&self) -> Option<&'a str> {
        match self {
            Self::ClientSecret { client_id, .. } => Some(client_id),
            Self::Assertion { client_id, .. } => *client_id,
        }
    }
}

impl TokenRequestError {
    pub fn oauth_error(&self) -> OAuthError {
        match self {
            Self::UnsupportedGrantType { .. } => OAuthError::UnsupportedGrantType,
            Self::ScopeNotSupported => OAuthError::InvalidScope,
            Self::NoClientAuthentication => OAuthError::InvalidClient,
            Self::MissingGrantType
            | Self::MultipleClientAuthentications
            | Self::MissingClientId
            | Self::ClientIdMismatch
            | Self::MissingAssertionType
            | Self::MissingAssertion
            | Self::UnsupportedAssertionType { .. } => OAuthError::InvalidRequest,
        }
    }
}

impl OAuthError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidClient => "invalid_client",
            Self::UnsupportedGrantType => "unsupported_grant_type",
            Self::InvalidScope => "invalid_scope",
            Self::ServerError => "server_error",
            Self::TemporarilyUnavailable => "temporarily_unavailable",
        }
    }
}

#[cfg(test)]
#[path = "token_request_test.rs"]
mod token_request_test;
