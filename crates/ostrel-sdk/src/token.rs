//! The access token every RPC of a client carries: fetched from the token endpoint before the first RPC, and
//! renewed once two thirds of its lifetime have passed.

use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use crate::config::{ClientId, Credentials, Endpoint};
use crate::gateway::WallClock;
use crate::time::{Moment, Time};

/// The only grant Ostrel's token endpoint serves.
const CLIENT_CREDENTIALS: &str = "client_credentials";
/// The assertion type of a client assertion a trusted external issuer signed (RFC 7523).
const JWT_BEARER: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

const GRANT_TYPE: &str = "grant_type";
const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
const CLIENT_ASSERTION: &str = "client_assertion";
const CLIENT_ASSERTION_TYPE: &str = "client_assertion_type";

/// The statuses a token endpoint reports a refused grant with (RFC 6749).
const REFUSALS: [u16; 2] = [400, 401];
const ISSUED: u16 = 200;
/// The first status a token endpoint answers with when it failed on its side.
const SERVER_ERRORS: u16 = 500;

/// The access token a client authenticates its RPCs with. Never printed, so no value formatted for a log can
/// carry it.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The token the endpoint issued, which it answered as text.
    pub(crate) fn issued(token: String) -> Self {
        Self(token)
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

/// The form fields of a client credentials grant, in the order the endpoint reads them. The values are the
/// client's credentials, so only the field names are printed.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenForm(Vec<(&'static str, String)>);

impl TokenForm {
    pub fn fields(&self) -> &[(&'static str, String)] {
        &self.0
    }

    /// The grant of a client that presents an assertion a platform projected for it.
    pub(crate) fn federated(assertion: String, client_id: Option<&ClientId>) -> Self {
        let mut fields = vec![
            (GRANT_TYPE, CLIENT_CREDENTIALS.to_owned()),
            (CLIENT_ASSERTION_TYPE, JWT_BEARER.to_owned()),
            (CLIENT_ASSERTION, assertion),
        ];
        if let Some(client_id) = client_id {
            fields.push((CLIENT_ID, client_id.as_str().to_owned()));
        }
        Self(fields)
    }

    /// The grant of a client that presents an assertion it signed itself.
    pub(crate) fn private_key_jwt(assertion: String, client_id: &ClientId) -> Self {
        Self(vec![
            (GRANT_TYPE, CLIENT_CREDENTIALS.to_owned()),
            (CLIENT_ASSERTION_TYPE, JWT_BEARER.to_owned()),
            (CLIENT_ASSERTION, assertion),
            (CLIENT_ID, client_id.as_str().to_owned()),
        ])
    }

    /// The grant of a client that presents its own secret.
    pub(crate) fn client_secret(client_id: &ClientId, secret: &str) -> Self {
        Self(vec![
            (GRANT_TYPE, CLIENT_CREDENTIALS.to_owned()),
            (CLIENT_ID, client_id.as_str().to_owned()),
            (CLIENT_SECRET, secret.to_owned()),
        ])
    }
}

impl fmt::Debug for TokenForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TokenForm")
            .field(
                &self
                    .0
                    .iter()
                    .map(|(name, _secret)| name)
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// What the token endpoint answered one grant with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointAnswer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Reads a file; `tokio::fs::read` in production.
pub type ReadFile =
    Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = io::Result<Vec<u8>>> + Send>> + Send + Sync>;

/// Posts one client credentials grant to the token endpoint; an HTTP client in production.
pub type AskForToken = Arc<
    dyn Fn(TokenForm) -> Pin<Box<dyn Future<Output = Result<EndpointAnswer, TokenError>> + Send>>
        + Send
        + Sync,
>;

/// Where a client's access tokens come from: the file its assertion is projected into, and the token
/// endpoint that exchanges a grant for a token.
#[derive(Clone)]
pub struct TokenSource {
    pub read_file: ReadFile,
    pub ask: AskForToken,
}

/// Why a client has no access token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TokenError {
    #[error("cannot read the client assertion from `{}`: {}", path.display(), io::Error::from(*kind))]
    AssertionUnreadable { path: PathBuf, kind: io::ErrorKind },
    #[error("the client assertion in `{}` is not text", path.display())]
    AssertionNotText { path: PathBuf },
    #[error("the client assertion in `{}` is empty", path.display())]
    AssertionEmpty { path: PathBuf },
    #[error("the client signs its assertions for a token endpoint, and was told none")]
    NoAudience,
    #[error("the token endpoint cannot be reached: {detail}")]
    EndpointUnreachable { detail: String },
    #[error("the token endpoint refused the client's credentials: {detail}")]
    Refused { detail: String },
    #[error("the token endpoint answered {status}, which is no token response")]
    UnexpectedStatus { status: u16 },
    #[error("the token endpoint's answer is no token response: {0}")]
    Malformed(MalformedTokenResponse),
}

impl TokenError {
    /// Whether asking the token endpoint again may be answered differently: it could not be reached, or it
    /// failed on its side.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::EndpointUnreachable { .. } => true,
            Self::UnexpectedStatus { status } => *status >= SERVER_ERRORS,
            Self::AssertionUnreadable { .. }
            | Self::AssertionNotText { .. }
            | Self::AssertionEmpty { .. }
            | Self::NoAudience
            | Self::Refused { .. }
            | Self::Malformed(_) => false,
        }
    }

    /// The endpoint could not be reached at all. The cause is kept as its text, since the error travels
    /// through the plain function that asks the endpoint.
    pub fn endpoint_unreachable(cause: impl fmt::Display) -> Self {
        Self::EndpointUnreachable {
            detail: cause.to_string(),
        }
    }
}

/// Why the token endpoint's answer is no token response. It never quotes the answer: an answer that carries
/// a token must not reach an error a caller logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MalformedTokenResponse {
    #[error("it cannot be read as one")]
    Unreadable,
    #[error("it names no access token")]
    NoAccessToken,
    #[error("its access token is empty")]
    EmptyAccessToken,
    #[error("it says nothing about how long its token lives, so the sdk cannot renew it")]
    NoLifetime,
    #[error("its access token lives for no time at all")]
    ZeroLifetime,
}

/// The point in a token's life at which it is renewed: two thirds of its lifetime, dividing before
/// multiplying so that no lifetime overflows.
fn renew_after(lifetime: Duration) -> Duration {
    lifetime / 3 * 2
}

/// The access tokens of one client, with the rules of when a new one is fetched.
pub struct ClientTokens {
    credentials: Credentials,
    source: TokenSource,
    clock: RenewalClock,
    token_endpoint: Option<Endpoint>,
    held: Mutex<Option<HeldToken>>,
}

/// What the renewal of a token is measured by.
enum RenewalClock {
    /// A wall clock the caller supplies.
    Given(WallClock),
    /// A time source's monotonic reading, as the wall time it started at plus what it has counted since.
    Counted {
        time: Time,
        wall: SystemTime,
        started: Moment,
    },
}

impl RenewalClock {
    /// `time`'s monotonic reading, read as the wall time it reads now plus what it has counted since, so that a
    /// wall clock that steps cannot move it.
    fn counted(time: &Time) -> Self {
        Self::Counted {
            wall: time.wall(),
            started: time.now(),
            time: time.clone(),
        }
    }

    fn now(&self) -> SystemTime {
        match self {
            Self::Given(now) => now(),
            Self::Counted {
                time,
                wall,
                started,
            } => *wall + time.now().saturating_duration_since(*started),
        }
    }
}

struct HeldToken {
    token: AccessToken,
    renew_at: SystemTime,
}

impl ClientTokens {
    /// The tokens of a client whose renewal is measured by `time`: by the wall reading it was given, and otherwise
    /// by the wall time it reads now plus what its monotonic reading counts from now, which no step of the wall
    /// clock moves.
    pub fn new(credentials: Credentials, source: TokenSource, time: &Time) -> Self {
        let clock = match time.given_wall() {
            Some(wall) => RenewalClock::Given(Arc::clone(wall)),
            None => RenewalClock::counted(time),
        };
        Self {
            credentials,
            source,
            clock,
            token_endpoint: None,
            held: Mutex::new(None),
        }
    }

    /// The tokens of a client that signs its own assertions, which name the token endpoint they are for.
    #[must_use]
    pub fn with_token_endpoint(self, token_endpoint: Endpoint) -> Self {
        Self {
            token_endpoint: Some(token_endpoint),
            ..self
        }
    }

    /// The token the next RPC carries: the held one until its renewal point, a freshly fetched one after
    /// that. Two callers that race on a renewal both fetch, which costs one grant and keeps the lock off the
    /// fetch.
    pub async fn token(&self) -> Result<AccessToken, TokenError> {
        if let Some(held) = self.held().as_ref()
            && self.clock.now() < held.renew_at
        {
            return Ok(held.token.clone());
        }
        let (token, lifetime) = self.fetch().await?;
        *self.held() = Some(HeldToken {
            token: token.clone(),
            renew_at: self.clock.now() + renew_after(lifetime),
        });
        Ok(token)
    }

    /// Drops the held token, so the next ask fetches one. The gateway answering `UNAUTHENTICATED` is the one
    /// reason to renew a token the sdk still considers fresh.
    pub fn renew(&self) {
        *self.held() = None;
    }

    /// The critical sections below never panic, so a poisoned lock still holds a usable token.
    fn held(&self) -> std::sync::MutexGuard<'_, Option<HeldToken>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn fetch(&self) -> Result<(AccessToken, Duration), TokenError> {
        let form = self.grant().await?;
        let answer = (self.source.ask)(form).await?;
        issued_token(&answer)
    }

    /// The grant the client's credentials produce. A federated client's assertion is read here rather than
    /// kept, because the platform projecting it replaces the file before it expires.
    async fn grant(&self) -> Result<TokenForm, TokenError> {
        match &self.credentials {
            Credentials::Federation {
                assertion_file,
                client_id,
            } => {
                let assertion = self.assertion(assertion_file.clone()).await?;
                Ok(TokenForm::federated(assertion, client_id.as_ref()))
            }
            Credentials::ClientSecret { client_id, secret } => {
                Ok(TokenForm::client_secret(client_id, secret.expose()))
            }
            Credentials::PrivateKeyJwt { client_id, key } => {
                let token_endpoint = self.token_endpoint.as_ref().ok_or(TokenError::NoAudience)?;
                let jti = uuid::Uuid::new_v4().to_string();
                let assertion = key.assertion(client_id, token_endpoint, self.clock.now(), &jti);
                Ok(TokenForm::private_key_jwt(assertion, client_id))
            }
        }
    }

    async fn assertion(&self, path: PathBuf) -> Result<String, TokenError> {
        let contents = (self.source.read_file)(path.clone())
            .await
            .map_err(|error| TokenError::AssertionUnreadable {
                path: path.clone(),
                kind: error.kind(),
            })?;
        let assertion = String::from_utf8(contents)
            .map_err(|_not_text| TokenError::AssertionNotText { path: path.clone() })?;
        if assertion.trim().is_empty() {
            return Err(TokenError::AssertionEmpty { path });
        }
        Ok(assertion.trim().to_owned())
    }
}

/// What the endpoint's answer issued: the token and how long it lives.
fn issued_token(answer: &EndpointAnswer) -> Result<(AccessToken, Duration), TokenError> {
    if REFUSALS.contains(&answer.status) {
        return Err(
            refusal(&answer.body).unwrap_or(TokenError::UnexpectedStatus {
                status: answer.status,
            }),
        );
    }
    if answer.status != ISSUED {
        return Err(TokenError::UnexpectedStatus {
            status: answer.status,
        });
    }
    let body: TokenResponseBody = serde_json::from_slice(&answer.body)
        .map_err(|_unreadable| TokenError::Malformed(MalformedTokenResponse::Unreadable))?;
    let token = body
        .access_token
        .ok_or(TokenError::Malformed(MalformedTokenResponse::NoAccessToken))?;
    if token.is_empty() {
        return Err(TokenError::Malformed(
            MalformedTokenResponse::EmptyAccessToken,
        ));
    }
    let lifetime = body
        .expires_in
        .ok_or(TokenError::Malformed(MalformedTokenResponse::NoLifetime))?;
    if lifetime == 0 {
        return Err(TokenError::Malformed(MalformedTokenResponse::ZeroLifetime));
    }
    Ok((AccessToken::issued(token), Duration::from_secs(lifetime)))
}

/// The refusal an RFC 6749 error response reports, or nothing when the body is not one.
fn refusal(body: &[u8]) -> Option<TokenError> {
    let refused: ErrorResponseBody = serde_json::from_slice(body).ok()?;
    let error = refused.error?;
    let detail = match refused.error_description {
        Some(description) if !description.is_empty() => format!("{error}: {description}"),
        Some(_) | None => error,
    };
    Some(TokenError::Refused { detail })
}

#[derive(serde::Deserialize)]
struct TokenResponseBody {
    access_token: Option<String>,
    expires_in: Option<u64>,
}

#[derive(serde::Deserialize)]
struct ErrorResponseBody {
    error: Option<String>,
    error_description: Option<String>,
}

#[cfg(test)]
#[path = "token_test.rs"]
mod token_test;
