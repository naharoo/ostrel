//! `ostrel ctl login`: the device authorization grant against the issuer the control plane names, and the
//! refresh of a login that has expired.

use std::time::Duration;

use ostrel_backend::Clock;
use serde_json::Value;

use super::error::CtlError;
use super::time::unix_seconds;
use crate::control_client::{ANSWER_LIMIT, BodyError, is_secure, read_bounded, redirect_host};
use crate::credentials::{Credential, CredentialError, CredentialStore, RefreshToken};
use crate::io::Io;
use crate::terminal;
use crate::token::{EnvironmentToken, Token};

mod pkce;
mod revoke;

pub(crate) use pkce::{Browser, SystemBrowser};
pub(crate) use revoke::{Revocation, revoke};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const REFRESH_GRANT: &str = "refresh_token";
const DEFAULT_SCOPE: &str = "openid";
const LOGIN_ANSWER: &str = "login discovery";
const CONFIGURATION_ANSWER: &str = "configuration";
const DEVICE_ANSWER: &str = "device authorization";
const TOKEN_ANSWER: &str = "token";
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);
const SLOWER_BY: Duration = Duration::from_secs(5);
const SHORTEST_INTERVAL: Duration = Duration::from_secs(1);
const REQUEST_LIMIT: Duration = Duration::from_secs(30);

/// What a login waits with between two polls: the runtime's timer, and a recorder in tests.
#[async_trait::async_trait]
pub(crate) trait Sleeper: Sync {
    async fn sleep(&self, duration: Duration);
}

/// The runtime's timer.
pub(super) struct TokioSleeper;

#[async_trait::async_trait]
impl Sleeper for TokioSleeper {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// The device code a login polls with. It prints as nothing.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DeviceCode(String);

impl DeviceCode {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceCode(<redacted>)")
    }
}

/// Why a login or a refresh did not give a token.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LoginError {
    #[error(
        "the endpoint `{}` is not https and not on this machine: refusing to log in over a connection others can read; give --insecure-http to allow it",
        terminal::safe(url)
    )]
    Insecure { url: String },
    #[error("the issuer at `{}` cannot be reached", terminal::safe(url))]
    Unreachable { url: String },
    #[error(
        "the issuer at `{}` redirects to `{}`: a redirect is not followed, so nothing is sent there",
        terminal::safe(url),
        terminal::safe(host)
    )]
    Redirected { url: String, host: String },
    #[error(
        "the issuer at `{}` answered more than {ANSWER_LIMIT} bytes",
        terminal::safe(url)
    )]
    TooLarge { url: String },
    #[error(
        "the issuer at `{}` answered {status} without JSON",
        terminal::safe(url)
    )]
    NotJson { url: String, status: u16 },
    #[error(
        "the issuer at `{}` names another issuer in its configuration, `{}`: nothing is sent to it",
        terminal::safe(asked),
        terminal::safe(named)
    )]
    IssuerMismatch { asked: String, named: String },
    #[error(
        "the issuer at `{}` answered {status} to the request for its configuration",
        terminal::safe(url)
    )]
    ConfigurationRefused { url: String, status: u16 },
    #[error(
        "the login to `{server}` was issued by `{}`, which the server no longer names (it names `{}`): run `ostrel ctl login`",
        terminal::safe(issued_by),
        terminal::safe(named)
    )]
    IssuerChanged {
        server: String,
        issued_by: String,
        named: String,
    },
    #[error(
        "the issuer `{}` offers neither a device authorization grant nor an authorization endpoint: use `OSTREL_TOKEN`",
        terminal::safe(issuer)
    )]
    NoLoginGrant { issuer: String },
    #[error("a port on the loopback address of this machine cannot be listened on: {0}")]
    NoLoopback(#[source] std::io::Error),
    #[error(
        "the issuer names `{}` as its authorization endpoint, which is not an address",
        terminal::safe(url)
    )]
    BadAuthorizationEndpoint { url: String },
    #[error("the system gave no random bytes for the login")]
    NoRandomness,
    #[error(
        "the browser did not come back within the time a login is given: run `ostrel ctl login` again"
    )]
    CallbackTimedOut,
    #[error(
        "the callback address received only requests for other paths: run `ostrel ctl login` again"
    )]
    NoCallback,
    #[error("the browser came back with a state this login did not send: nothing was exchanged")]
    StateMismatch,
    #[error("the browser came back with no code and no error")]
    NoCode,
    #[error(
        "the login to `{server}` was forgotten on this machine, but its refresh token was not revoked at the issuer ({reason}): it stays valid there until it expires or is revoked another way"
    )]
    NotRevoked { server: String, reason: String },
    #[error("the issuer `{}` names no token endpoint", terminal::safe(issuer))]
    NoTokenEndpoint { issuer: String },
    #[error(
        "the issuer issued a `{}` token: only Bearer tokens are accepted",
        terminal::safe(kind)
    )]
    NotBearer { kind: String },
    #[error(
        "the issuer asks for a wait of {interval} s between polls but its device code lives {lives} s: the login cannot be completed"
    )]
    IntervalTooLong { interval: u64, lives: u64 },
    #[error("the issuer's {answer} answer has no `{field}`")]
    Missing {
        answer: &'static str,
        field: &'static str,
    },
    #[error("the issuer refused the device authorization: {}", reason(error, description.as_deref()))]
    DeviceRefused {
        error: String,
        description: Option<String>,
    },
    #[error("the login was denied at the issuer")]
    Denied,
    #[error("the device code expired before the login was approved: run `ostrel ctl login` again")]
    Expired,
    #[error("the issuer refused the login: {}", terminal::safe(error))]
    Refused { error: String },
    #[error(
        "the login to `{server}` could not be refreshed ({}): run `ostrel ctl login`",
        terminal::safe(error)
    )]
    RefreshFailed { server: String, error: String },
}

fn reason(error: &str, description: Option<&str>) -> String {
    let error = terminal::safe(error);
    description.map_or_else(
        || error.clone(),
        |description| format!("{error} ({})", terminal::safe(description)),
    )
}

fn secure(url: &str, allow_plain_http: bool) -> Result<(), LoginError> {
    if allow_plain_http || is_secure(url) {
        Ok(())
    } else {
        Err(LoginError::Insecure {
            url: url.to_owned(),
        })
    }
}

/// What a control plane and its issuer say about logging in.
struct Provider {
    issuer: String,
    client_id: String,
    scope: String,
    audience: Option<String>,
    device_endpoint: Option<String>,
    authorization_endpoint: Option<String>,
    token_endpoint: Option<String>,
    revocation_endpoint: Option<String>,
}

fn text(document: &Value, answer: &'static str, field: &'static str) -> Result<String, LoginError> {
    optional_text(document, field).ok_or(LoginError::Missing { answer, field })
}

fn optional_text(document: &Value, field: &str) -> Option<String> {
    document
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn seconds(document: &Value, answer: &'static str, field: &'static str) -> Result<u64, LoginError> {
    document
        .get(field)
        .and_then(Value::as_u64)
        .ok_or(LoginError::Missing { answer, field })
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_LIMIT)
        .build()
        .unwrap_or_default()
}

/// What an answer was: its status and its JSON.
struct Document {
    status: u16,
    body: Value,
}

async fn read(pending: reqwest::RequestBuilder, url: &str) -> Result<Document, LoginError> {
    let unreachable = |_cause: reqwest::Error| LoginError::Unreachable {
        url: url.to_owned(),
    };
    let answered = pending.send().await.map_err(unreachable)?;
    let status = answered.status().as_u16();
    if answered.status().is_redirection()
        && let Some(host) = redirect_host(url, answered.headers())
    {
        return Err(LoginError::Redirected {
            url: url.to_owned(),
            host,
        });
    }
    let bytes = read_bounded(answered)
        .await
        .map_err(|failed| match failed {
            BodyError::Unreachable => LoginError::Unreachable {
                url: url.to_owned(),
            },
            BodyError::TooLarge => LoginError::TooLarge {
                url: url.to_owned(),
            },
        })?;
    serde_json::from_slice(&bytes)
        .map(|body| Document { status, body })
        .map_err(|_not_json| LoginError::NotJson {
            url: url.to_owned(),
            status,
        })
}

/// The issuer and the client id the control plane at `server` names.
async fn named_by(
    http: &reqwest::Client,
    server: &str,
    allow_plain_http: bool,
) -> Result<Named, CtlError> {
    secure(server, allow_plain_http)?;
    let login_url = format!("{}/api/v1/login", server.trim_end_matches('/'));
    let login = read(http.get(&login_url), &login_url).await?;
    if login.status >= 400 {
        return Err(CtlError::from_answer(login.status, &login.body));
    }
    let issuer = text(&login.body, LOGIN_ANSWER, "issuer")?;
    let client_id = text(&login.body, LOGIN_ANSWER, "clientId")?;
    let scope = match login.body.get("scopes") {
        None => DEFAULT_SCOPE.to_owned(),
        Some(listed) => listed
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()
                    .map(|scopes| scopes.join(" "))
            })
            .ok_or(LoginError::Missing {
                answer: LOGIN_ANSWER,
                field: "scopes",
            })?,
    };
    let audience = match login.body.get("audience") {
        None => None,
        Some(Value::String(audience)) => Some(audience.clone()),
        Some(_other) => {
            return Err(LoginError::Missing {
                answer: LOGIN_ANSWER,
                field: "audience",
            }
            .into());
        }
    };
    Ok(Named {
        issuer,
        client_id,
        scope,
        audience,
    })
}

/// What the control plane names for a login.
struct Named {
    issuer: String,
    client_id: String,
    scope: String,
    audience: Option<String>,
}

/// What the issuer says about itself: its endpoints.
async fn configure(
    http: &reqwest::Client,
    issuer: String,
    client_id: String,
    scope: String,
    audience: Option<String>,
    allow_plain_http: bool,
) -> Result<Provider, CtlError> {
    secure(&issuer, allow_plain_http)?;
    let configuration_url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let configuration = read(http.get(&configuration_url), &configuration_url).await?;
    if !(200..300).contains(&configuration.status) {
        return Err(LoginError::ConfigurationRefused {
            url: configuration_url,
            status: configuration.status,
        }
        .into());
    }
    let named = text(&configuration.body, CONFIGURATION_ANSWER, "issuer")?;
    if named != issuer {
        return Err(LoginError::IssuerMismatch {
            asked: issuer,
            named,
        }
        .into());
    }
    Ok(Provider {
        issuer,
        client_id,
        scope,
        audience,
        device_endpoint: optional_text(&configuration.body, "device_authorization_endpoint"),
        authorization_endpoint: optional_text(&configuration.body, "authorization_endpoint"),
        token_endpoint: optional_text(&configuration.body, "token_endpoint"),
        revocation_endpoint: optional_text(&configuration.body, "revocation_endpoint"),
    })
}

struct DeviceAuthorization {
    device_code: DeviceCode,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: Duration,
    interval: Duration,
}

async fn authorize_device(
    http: &reqwest::Client,
    endpoint: &str,
    client_id: &str,
    scope: &str,
    audience: Option<&str>,
) -> Result<DeviceAuthorization, LoginError> {
    let mut form = vec![("client_id", client_id), ("scope", scope)];
    if let Some(audience) = audience {
        form.push(("audience", audience));
    }
    let answered = read(http.post(endpoint).form(&form), endpoint).await?;
    if answered.status >= 400 {
        return Err(LoginError::DeviceRefused {
            error: optional_text(&answered.body, "error").unwrap_or_else(|| "unknown".to_owned()),
            description: optional_text(&answered.body, "error_description"),
        });
    }
    let interval = answered
        .body
        .get("interval")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_INTERVAL, Duration::from_secs);
    Ok(DeviceAuthorization {
        device_code: DeviceCode::new(text(&answered.body, DEVICE_ANSWER, "device_code")?),
        user_code: text(&answered.body, DEVICE_ANSWER, "user_code")?,
        verification_uri: text(&answered.body, DEVICE_ANSWER, "verification_uri")?,
        verification_uri_complete: optional_text(&answered.body, "verification_uri_complete"),
        expires_in: Duration::from_secs(seconds(&answered.body, DEVICE_ANSWER, "expires_in")?),
        interval: interval.max(SHORTEST_INTERVAL),
    })
}

/// What the issuer gave in exchange for a grant.
struct Issued {
    access: Token,
    expires_in: Option<u64>,
    refresh: Option<RefreshToken>,
}

enum Polled {
    Issued(Issued),
    Pending,
    SlowDown,
    Refused(String),
}

async fn exchange(
    http: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<Polled, LoginError> {
    let answered = read(http.post(endpoint).form(form), endpoint).await?;
    if answered.body.get("access_token").is_none() || answered.status >= 400 {
        let error = optional_text(&answered.body, "error").unwrap_or_else(|| "unknown".to_owned());
        return Ok(match error.as_str() {
            "authorization_pending" => Polled::Pending,
            "slow_down" => Polled::SlowDown,
            _ => Polled::Refused(error),
        });
    }
    let kind = text(&answered.body, TOKEN_ANSWER, "token_type")?;
    if !kind.eq_ignore_ascii_case("Bearer") {
        return Err(LoginError::NotBearer { kind });
    }
    Ok(Polled::Issued(Issued {
        access: Token::new(text(&answered.body, TOKEN_ANSWER, "access_token")?),
        expires_in: answered.body.get("expires_in").and_then(Value::as_u64),
        refresh: optional_text(&answered.body, "refresh_token").map(RefreshToken::new),
    }))
}

/// Polls until the person approves, denies, or the device code runs out. Every poll is preceded by the
/// wait the issuer asked for; the waits add up to the code's life.
async fn await_approval(
    http: &reqwest::Client,
    sleeper: &dyn Sleeper,
    token_endpoint: &str,
    client_id: &str,
    device: &DeviceAuthorization,
) -> Result<Issued, LoginError> {
    if device.interval > device.expires_in {
        return Err(LoginError::IntervalTooLong {
            interval: device.interval.as_secs(),
            lives: device.expires_in.as_secs(),
        });
    }
    let mut interval = device.interval;
    let mut waited = Duration::ZERO;
    let form = [
        ("grant_type", DEVICE_GRANT),
        ("device_code", device.device_code.0.as_str()),
        ("client_id", client_id),
    ];
    loop {
        if waited.saturating_add(interval) > device.expires_in {
            return Err(LoginError::Expired);
        }
        sleeper.sleep(interval).await;
        waited = waited.saturating_add(interval);
        match exchange(http, token_endpoint, &form).await? {
            Polled::Issued(issued) => return Ok(issued),
            Polled::Pending => {}
            Polled::SlowDown => interval = interval.saturating_add(SLOWER_BY),
            Polled::Refused(error) => {
                return Err(match error.as_str() {
                    "access_denied" => LoginError::Denied,
                    "expired_token" => LoginError::Expired,
                    _ => LoginError::Refused { error },
                });
            }
        }
    }
}

fn credential_of(
    issued: Issued,
    now_unix: i64,
    issued_by: &str,
    kept: Option<RefreshToken>,
) -> Credential {
    Credential {
        access: issued.access,
        expires_at_unix: issued
            .expires_in
            .map(|seconds| now_unix.saturating_add(i64::try_from(seconds).unwrap_or(i64::MAX))),
        issuer: issued_by.to_owned(),
        refresh: issued.refresh.or(kept),
    }
}

/// Logs in to `server`; the text for the output stream is what it answers. The device authorization grant is
/// used where the issuer offers it, the authorization code flow with PKCE in a browser where it does not.
pub(crate) async fn login(
    server: &str,
    allow_plain_http: bool,
    io: &mut Io<'_>,
    clock: &dyn Clock,
    sleeper: &dyn Sleeper,
    browser: &dyn Browser,
) -> Result<String, CtlError> {
    let store = CredentialStore::in_environment(io.secrets.env_var)?;
    store.find(server)?;
    let http = client();
    let named = named_by(&http, server, allow_plain_http).await?;
    let provider = configure(
        &http,
        named.issuer,
        named.client_id,
        named.scope,
        named.audience,
        allow_plain_http,
    )
    .await?;
    let token_endpoint =
        provider
            .token_endpoint
            .as_deref()
            .ok_or_else(|| LoginError::NoTokenEndpoint {
                issuer: provider.issuer.clone(),
            })?;
    secure(token_endpoint, allow_plain_http)?;
    let grant = match (
        provider.device_endpoint.as_deref(),
        provider.authorization_endpoint.as_deref(),
    ) {
        (Some(device), _) => Grant::Device(device),
        (None, Some(authorization)) => Grant::Code(authorization),
        (None, None) => {
            return Err(LoginError::NoLoginGrant {
                issuer: provider.issuer.clone(),
            }
            .into());
        }
    };
    let (Grant::Device(endpoint) | Grant::Code(endpoint)) = grant;
    secure(endpoint, allow_plain_http)?;
    say(
        io,
        &format!(
            "Logging in to {} through {}\n",
            terminal::safe(server),
            terminal::safe(&provider.issuer)
        ),
    );
    let issued = match grant {
        Grant::Device(device_endpoint) => {
            let device = authorize_device(
                &http,
                device_endpoint,
                &provider.client_id,
                &provider.scope,
                provider.audience.as_deref(),
            )
            .await?;
            announce(io, &device);
            await_approval(&http, sleeper, token_endpoint, &provider.client_id, &device).await?
        }
        Grant::Code(authorization_endpoint) => {
            pkce::log_in(
                &http,
                &pkce::Request {
                    authorization_endpoint,
                    token_endpoint,
                    client_id: &provider.client_id,
                    scope: &provider.scope,
                    audience: provider.audience.as_deref(),
                },
                io,
                browser,
            )
            .await?
        }
    };
    store.put(
        server,
        &credential_of(issued, unix_seconds(clock), &provider.issuer, None),
    )?;
    Ok(format!("logged in to {server}\n"))
}

/// How a login is made: the endpoint of the grant the issuer offers.
#[derive(Clone, Copy)]
enum Grant<'a> {
    Device(&'a str),
    Code(&'a str),
}

fn announce(io: &mut Io<'_>, device: &DeviceAuthorization) {
    let mut lines = format!(
        "To log in, open {} and enter the code {}\n",
        terminal::safe(&device.verification_uri),
        terminal::safe(&device.user_code)
    );
    if let Some(complete) = &device.verification_uri_complete {
        lines = format!("{lines}Or open {}\n", terminal::safe(complete));
    }
    say(io, &lines);
}

fn say(io: &mut Io<'_>, lines: &str) {
    if io.err.write_all(lines.as_bytes()).is_err() {
        tracing::warn!("the instructions of the login could not be written to the error stream");
    }
}

/// Refreshes the cached login to `server` when it has expired and holds a refresh token, unless the
/// environment gives the token. A login that cannot be refreshed is left as it is.
pub(crate) async fn refresh_if_expired(
    server: &str,
    allow_plain_http: bool,
    io: &Io<'_>,
    clock: &dyn Clock,
) -> Result<(), CtlError> {
    if EnvironmentToken::new(&io.secrets).value().is_some() {
        return Ok(());
    }
    let store = match CredentialStore::in_environment(io.secrets.env_var) {
        Ok(store) => store,
        Err(CredentialError::NoHome) => return Ok(()),
        Err(other) => return Err(other.into()),
    };
    let now = unix_seconds(clock);
    let Some(login) = store.find(server)? else {
        return Ok(());
    };
    let (true, Some(refresh)) = (login.is_expired(now), login.refresh) else {
        return Ok(());
    };
    let http = client();
    let named = named_by(&http, server, allow_plain_http).await?;
    if named.issuer != login.issuer {
        return Err(LoginError::IssuerChanged {
            server: server.to_owned(),
            issued_by: login.issuer,
            named: named.issuer,
        }
        .into());
    }
    let provider = configure(
        &http,
        named.issuer,
        named.client_id,
        named.scope,
        named.audience,
        allow_plain_http,
    )
    .await?;
    let token_endpoint =
        provider
            .token_endpoint
            .as_deref()
            .ok_or_else(|| LoginError::NoTokenEndpoint {
                issuer: provider.issuer.clone(),
            })?;
    secure(token_endpoint, allow_plain_http)?;
    let form = [
        ("grant_type", REFRESH_GRANT),
        ("refresh_token", refresh.secret()),
        ("client_id", provider.client_id.as_str()),
    ];
    let failed = |error: String| LoginError::RefreshFailed {
        server: server.to_owned(),
        error,
    };
    let issued = match exchange(&http, token_endpoint, &form).await {
        Ok(Polled::Issued(issued)) => issued,
        Ok(Polled::Pending | Polled::SlowDown) => {
            return Err(failed("unexpected_answer".to_owned()).into());
        }
        Ok(Polled::Refused(error)) => return Err(failed(error).into()),
        Err(other) => return Err(other.into()),
    };
    store.put(
        server,
        &credential_of(issued, now, &provider.issuer, Some(refresh)),
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "login_test.rs"]
mod login_test;
