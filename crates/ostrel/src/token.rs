//! Where the control plane's bearer token comes from.

use ostrel_config::SecretSource;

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
    fn token(&self) -> Option<Token>;
}

/// The token the process's environment holds under [`TOKEN_VAR`].
pub struct EnvironmentToken<'a> {
    secrets: &'a SecretSource<'a>,
}

impl<'a> EnvironmentToken<'a> {
    pub fn new(secrets: &'a SecretSource<'a>) -> Self {
        Self { secrets }
    }
}

impl TokenSource for EnvironmentToken<'_> {
    fn token(&self) -> Option<Token> {
        (self.secrets.env_var)(TOKEN_VAR)
            .and_then(|value| value.into_string().ok())
            .filter(|text| !text.is_empty())
            .map(Token::new)
    }
}

#[cfg(test)]
#[path = "token_test.rs"]
mod token_test;
