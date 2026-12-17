//! The UI's login: the OIDC authorization code flow with PKCE (S256), `state` and `nonce`, with Ostrel as the
//! relying party. Nothing here keeps state: what a callback is checked against travels in a [`PendingLogin`]
//! cookie, and the ID token is verified by the control issuers like any other token.

use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use ring::digest::{SHA256, digest};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;

use super::session::PendingLogin;

/// The place a login returns to when it asks for none that is a path of the UI.
const UI_HOME: &str = "/ui/";
const MAX_RETURN_BYTES: usize = 512;
const RANDOM_BYTES: usize = 32;

/// `auth.control.ui`, as the login reads it.
#[derive(Clone, PartialEq, Eq)]
pub struct UiLoginSettings {
    /// The configured name of the control issuer the UI signs in with.
    pub issuer_name: String,
    pub client_id: String,
    /// A confidential client's secret; a public client has none.
    pub client_secret: Option<String>,
    pub scopes: Vec<String>,
    /// `control.public_url` and `auth.control.ui.redirect_path`, the address the issuer sends the person back to.
    pub redirect_url: String,
}

impl std::fmt::Debug for UiLoginSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UiLoginSettings")
            .field("issuer_name", &self.issuer_name)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[redacted]"),
            )
            .field("scopes", &self.scopes)
            .field("redirect_url", &self.redirect_url)
            .finish()
    }
}

/// The two endpoints of the issuer a login uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub authorization: String,
    pub token: String,
}

/// Why an issuer's discovery document cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    #[error("the discovery document names the issuer `{found}`, not the one asked")]
    IssuerMismatch { found: String },
    #[error("the discovery document has no string `{name}`")]
    Missing { name: &'static str },
    #[error("`{name}` is `{url}`, which is neither https nor on this machine")]
    NotSecure { name: &'static str, url: String },
}

/// A login begun: where to send the person, and what to keep until they return.
#[derive(Clone, PartialEq, Eq)]
pub struct Begun {
    pub url: String,
    pub pending: PendingLogin,
}

impl std::fmt::Debug for Begun {
    /// The URL carries the state and the nonce of the login, so it is not printed.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Begun")
            .field("url", &"[redacted]")
            .field("pending", &self.pending)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BeginError {
    #[error("the system random number generator failed")]
    RandomUnavailable,
    #[error("the issuer's authorization endpoint is not a URL")]
    BadEndpoint,
}

/// The query of a request to the callback address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// Why a callback is not the answer to the login begun.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallbackRefused {
    #[error("the response does not carry the state of the login")]
    StateMismatch,
    #[error("the issuer refused the login: {error}")]
    IssuerRefused {
        error: String,
        description: Option<String>,
    },
    #[error("the response carries no code")]
    MissingCode,
    #[error("the ID token does not carry the nonce of the login")]
    NonceMismatch,
}

/// The S256 challenge of a PKCE verifier.
pub fn code_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()))
}

/// Starts a login that ends at `window` after `now` and returns to `return_to` when it is a path of the UI.
pub fn begin(
    settings: &UiLoginSettings,
    endpoints: &Endpoints,
    return_to: &str,
    now: SystemTime,
    window: Duration,
) -> Result<Begun, BeginError> {
    let pending = PendingLogin {
        state: random_token()?,
        nonce: random_token()?,
        verifier: random_token()?,
        return_to: return_path(Some(return_to)),
        expires: now + window,
    };
    let mut url = Url::parse(&endpoints.authorization).map_err(|_error| BeginError::BadEndpoint)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &settings.client_id)
        .append_pair("redirect_uri", &settings.redirect_url)
        .append_pair("scope", &settings.scopes.join(" "))
        .append_pair("state", &pending.state)
        .append_pair("nonce", &pending.nonce)
        .append_pair("code_challenge", &code_challenge(&pending.verifier))
        .append_pair("code_challenge_method", "S256");
    Ok(Begun {
        url: url.into(),
        pending,
    })
}

/// `candidate` when it is a path of the UI a person may be sent to, and the UI's home otherwise: nothing that
/// leaves the UI, names another host, breaks a header or climbs out of the path.
pub fn return_path(candidate: Option<&str>) -> String {
    candidate
        .filter(|path| is_ui_path(path))
        .unwrap_or(UI_HOME)
        .to_owned()
}

fn is_ui_path(path: &str) -> bool {
    let printable = path
        .bytes()
        .all(|byte| (0x21..=0x7e).contains(&byte) && byte != b'\\');
    let location = path.split(['?', '#']).next().unwrap_or(path);
    path.len() <= MAX_RETURN_BYTES
        && path.starts_with(UI_HOME)
        && printable
        && !location.split('/').any(|segment| segment == "..")
}

/// The code of a callback that answers `pending`, or why it does not.
pub fn accept_callback(
    pending: &PendingLogin,
    query: &CallbackQuery,
) -> Result<String, CallbackRefused> {
    let state_matches = query
        .state
        .as_deref()
        .is_some_and(|state| same(state, &pending.state));
    if !state_matches {
        return Err(CallbackRefused::StateMismatch);
    }
    if let Some(error) = &query.error {
        return Err(CallbackRefused::IssuerRefused {
            error: error.clone(),
            description: query.error_description.clone(),
        });
    }
    match query.code.as_deref() {
        Some(code) if !code.is_empty() => Ok(code.to_owned()),
        Some(_) | None => Err(CallbackRefused::MissingCode),
    }
}

/// Whether the nonce an ID token carries is the one the login asked for.
pub fn check_nonce(pending: &PendingLogin, nonce: Option<&str>) -> Result<(), CallbackRefused> {
    match nonce {
        Some(nonce) if same(nonce, &pending.nonce) => Ok(()),
        Some(_) | None => Err(CallbackRefused::NonceMismatch),
    }
}

/// Whether two secrets are equal, compared through their tags so that the time taken does not tell how much of
/// `given` was right.
fn same(given: &str, expected: &str) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"ostrel ui login comparison");
    hmac::verify(
        &key,
        given.as_bytes(),
        hmac::sign(&key, expected.as_bytes()).as_ref(),
    )
    .is_ok()
}

fn random_token() -> Result<String, BeginError> {
    let mut bytes = [0_u8; RANDOM_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_unspecified| BeginError::RandomUnavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Endpoints {
    /// The endpoints of `issuer`'s discovery document, which must name that issuer and must offer both endpoints
    /// over https or on this machine.
    pub fn from_discovery(issuer: &str, document: &Value) -> Result<Self, DiscoveryError> {
        let found = text(document, "issuer")?;
        if found != issuer {
            return Err(DiscoveryError::IssuerMismatch {
                found: found.to_owned(),
            });
        }
        let authorization = text(document, "authorization_endpoint")?;
        let token = text(document, "token_endpoint")?;
        require_secure("authorization_endpoint", authorization)?;
        require_secure("token_endpoint", token)?;
        Ok(Self {
            authorization: authorization.to_owned(),
            token: token.to_owned(),
        })
    }
}

fn text<'a>(document: &'a Value, name: &'static str) -> Result<&'a str, DiscoveryError> {
    document
        .get(name)
        .and_then(Value::as_str)
        .ok_or(DiscoveryError::Missing { name })
}

/// Whether `url` is https or on this machine: a secret and a person's login never cross a network in the clear.
pub fn require_secure(name: &'static str, url: &str) -> Result<(), DiscoveryError> {
    let secure = Url::parse(url).is_ok_and(|parsed| match parsed.scheme() {
        "https" => true,
        "http" => parsed.host_str().is_some_and(is_this_machine),
        _other => false,
    });
    if secure {
        Ok(())
    } else {
        Err(DiscoveryError::NotSecure {
            name,
            url: url.to_owned(),
        })
    }
}

fn is_this_machine(host: &str) -> bool {
    let address = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || address
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Why the issuer could not be asked, or did not answer as a login needs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeError {
    #[error("cannot reach `{url}`")]
    Unreachable { url: String },
    #[error("`{url}` answered {status}")]
    Status { url: String, status: u16 },
    #[error("the issuer refused the code: {error}")]
    Refused { error: String },
    #[error("`{url}` did not answer with what a login needs")]
    Malformed { url: String },
    #[error(transparent)]
    Discovery(#[from] DiscoveryError),
}

/// Asks an issuer for its endpoints and for the ID token of a code.
pub struct UiLoginClient {
    http: reqwest::Client,
}

const DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

impl UiLoginClient {
    pub fn new(timeout: Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .use_rustls_tls()
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    /// The endpoints of `issuer`, from its discovery document.
    pub async fn discover(&self, issuer: &str) -> Result<Endpoints, ExchangeError> {
        require_secure("issuer", issuer)?;
        let url = format!("{}{DISCOVERY_PATH}", issuer.trim_end_matches('/'));
        let response = self.http.get(&url).send().await;
        let body = Self::body(&url, response).await?;
        let document: Value = serde_json::from_slice(&body)
            .map_err(|_error| ExchangeError::Malformed { url: url.clone() })?;
        Ok(Endpoints::from_discovery(issuer, &document)?)
    }

    /// The ID token the issuer gives for `code`, proved by the PKCE `verifier`. A client with a secret
    /// authenticates with it, as `client_secret_basic`.
    pub async fn exchange_code(
        &self,
        settings: &UiLoginSettings,
        endpoints: &Endpoints,
        code: &str,
        verifier: &str,
    ) -> Result<String, ExchangeError> {
        let url = &endpoints.token;
        let mut request = self.http.post(url).form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", settings.redirect_url.as_str()),
            ("code_verifier", verifier),
            ("client_id", settings.client_id.as_str()),
        ]);
        if let Some(secret) = &settings.client_secret {
            request = request.basic_auth(&settings.client_id, Some(secret));
        }
        let response = request.send().await;
        let body = Self::body(url, response).await?;
        let answer: Value = serde_json::from_slice(&body)
            .map_err(|_error| ExchangeError::Malformed { url: url.clone() })?;
        answer
            .get("id_token")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ExchangeError::Malformed { url: url.clone() })
    }

    async fn body(
        url: &str,
        response: Result<reqwest::Response, reqwest::Error>,
    ) -> Result<Vec<u8>, ExchangeError> {
        let unreachable = || ExchangeError::Unreachable {
            url: url.to_owned(),
        };
        let response = response.map_err(|_error| unreachable())?;
        let status = response.status();
        let body = response.bytes().await.map_err(|_error| unreachable())?;
        if status.is_success() {
            return Ok(body.to_vec());
        }
        let refused = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|answer| answer.get("error")?.as_str().map(str::to_owned));
        Err(match refused {
            Some(error) => ExchangeError::Refused { error },
            None => ExchangeError::Status {
                url: url.to_owned(),
                status: status.as_u16(),
            },
        })
    }
}

#[cfg(test)]
#[path = "ui_login_test.rs"]
mod ui_login_test;
