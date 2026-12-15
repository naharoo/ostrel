//! Where the control plane's bearer token comes from.

use ostrel_config::SecretSource;

use crate::credentials::{CredentialError, CredentialStore};

/// The environment variable the control plane's bearer token is read from. It is never a flag, so that it
/// stays out of shell histories and out of the process listing of the machine the CLI runs on.
pub const TOKEN_VAR: &str = "OSTREL_TOKEN";

/// The environment variable that names the control plane when no `--server` flag does.
pub const SERVER_VAR: &str = "OSTREL_CONTROL_URL";

/// A bearer token. It prints as nothing, so that no error, log line or `Debug` of what holds it can leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The text a request presents; the only place it leaves the type.
    pub fn bearer(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// What a command asks for the token it presents.
pub trait TokenSource {
    /// # Errors
    ///
    /// The source holds a token it refuses to give: an expired login, or a cache others can read.
    fn token(&self) -> Result<Option<Token>, CredentialError>;
}

/// The token the process's environment holds under [`TOKEN_VAR`].
pub(crate) struct EnvironmentToken<'a> {
    secrets: &'a SecretSource<'a>,
}

impl<'a> EnvironmentToken<'a> {
    pub(crate) fn new(secrets: &'a SecretSource<'a>) -> Self {
        Self { secrets }
    }
}

impl EnvironmentToken<'_> {
    /// The token the environment holds, if it holds one.
    pub(crate) fn value(&self) -> Option<Token> {
        (self.secrets.env_var)(TOKEN_VAR)
            .and_then(|value| value.into_string().ok())
            .filter(|text| !text.is_empty())
            .map(Token::new)
    }
}

impl TokenSource for EnvironmentToken<'_> {
    fn token(&self) -> Result<Option<Token>, CredentialError> {
        Ok(self.value())
    }
}

/// The token a login left in the credentials file for one control plane.
pub(crate) struct CachedToken<'a> {
    secrets: &'a SecretSource<'a>,
    server: &'a str,
    now_unix: i64,
}

impl<'a> CachedToken<'a> {
    pub(crate) fn new(secrets: &'a SecretSource<'a>, server: &'a str, now_unix: i64) -> Self {
        Self {
            secrets,
            server,
            now_unix,
        }
    }
}

impl TokenSource for CachedToken<'_> {
    fn token(&self) -> Result<Option<Token>, CredentialError> {
        let store = match CredentialStore::in_environment(self.secrets.env_var) {
            Ok(store) => store,
            Err(CredentialError::NoHome) => return Ok(None),
            Err(other) => return Err(other),
        };
        match store.find(self.server)? {
            Some(login) if login.is_expired(self.now_unix) => Err(CredentialError::Expired {
                server: self.server.to_owned(),
            }),
            Some(login) => Ok(Some(login.access)),
            None => Ok(None),
        }
    }
}

/// Where a token was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Environment,
    Cache,
}

impl Origin {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::Cache => "cache",
        }
    }
}

/// A token and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub token: Token,
    pub origin: Origin,
}

/// The token a command presents: the environment's, else the cache's. The cache is not read when the
/// environment has one.
pub(crate) struct TokenChain<'a> {
    environment: EnvironmentToken<'a>,
    cache: CachedToken<'a>,
}

impl<'a> TokenChain<'a> {
    pub(crate) fn new(secrets: &'a SecretSource<'a>, server: &'a str, now_unix: i64) -> Self {
        Self {
            environment: EnvironmentToken::new(secrets),
            cache: CachedToken::new(secrets, server, now_unix),
        }
    }

    /// # Errors
    ///
    /// The cache refuses to give its token.
    pub(crate) fn found(&self) -> Result<Option<Found>, CredentialError> {
        if let Some(token) = self.environment.value() {
            return Ok(Some(Found {
                token,
                origin: Origin::Environment,
            }));
        }
        Ok(self.cache.token()?.map(|token| Found {
            token,
            origin: Origin::Cache,
        }))
    }
}

impl TokenSource for TokenChain<'_> {
    fn token(&self) -> Result<Option<Token>, CredentialError> {
        Ok(self.found()?.map(|found| found.token))
    }
}

#[cfg(test)]
#[path = "token_test.rs"]
mod token_test;
