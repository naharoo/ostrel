//! The one client of the Admin API every command of the binary that reaches a cluster goes through.

use serde_json::Value;

use crate::terminal;
use crate::token::{SERVER_VAR, Token};

/// The control plane a command reaches: the `--server` flag, or else what `OSTREL_CONTROL_URL` holds.
pub fn server_from(
    flag: Option<&str>,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<String> {
    flag.map(str::to_owned)
        .or_else(|| env(SERVER_VAR).and_then(|value| value.into_string().ok()))
        .filter(|server| !server.is_empty())
}

/// Whether a secret may go to `url`: it is https, or it is this machine.
pub(crate) fn is_secure(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "https" => true,
        "http" => parsed.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
        }),
        _ => false,
    }
}

/// The host (with its port) a redirect points at, read against the URL that was asked.
pub(crate) fn redirect_host(asked: &str, headers: &reqwest::header::HeaderMap) -> Option<String> {
    let location = headers.get(reqwest::header::LOCATION)?.to_str().ok()?;
    let target = reqwest::Url::parse(asked).ok()?.join(location).ok()?;
    let host = target.host_str()?;
    Some(match target.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// The most bytes of an answer, of a control plane or of an issuer, that is read.
pub(crate) const ANSWER_LIMIT: usize = 1 << 20;

/// Why the body of an answer was not read.
pub(crate) enum BodyError {
    Unreachable,
    TooLarge,
}

/// The body of `answered`, read up to [`ANSWER_LIMIT`] bytes.
pub(crate) async fn read_bounded(mut answered: reqwest::Response) -> Result<Vec<u8>, BodyError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = answered
        .chunk()
        .await
        .map_err(|_cause| BodyError::Unreachable)?
    {
        if bytes.len() + chunk.len() > ANSWER_LIMIT {
            return Err(BodyError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The verbs the Admin API is called with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Delete,
}

/// What the control plane answered: the status and the JSON it carried. A problem is an answer too; what
/// it means is for the command to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

/// Why a request got no answer to read.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the server `{server}` is not an http or https URL")]
    BadServer { server: String },
    #[error(
        "the server `{}` is not https and not on this machine: refusing to send the token over a connection others can read; give --insecure-http to allow it",
        terminal::safe(server)
    )]
    Insecure { server: String },
    #[error(
        "the control plane answered {status} and redirects to `{}`: a redirect is not followed, so the token goes nowhere else",
        terminal::safe(host)
    )]
    Redirected { status: u16, host: String },
    #[error("the control plane at `{url}` cannot be reached")]
    Unreachable { url: String },
    #[error("the control plane at `{url}` answered more than {ANSWER_LIMIT} bytes")]
    TooLarge { url: String },
    #[error(
        "the control plane answered {status} without JSON: {}",
        terminal::bounded(body)
    )]
    NotJson { status: u16, body: String },
}

/// A control plane and the token presented to it.
#[derive(Debug)]
pub struct ControlClient {
    base: String,
    token: Token,
    http: reqwest::Client,
}

impl ControlClient {
    /// # Errors
    ///
    /// [`ClientError::BadServer`] when `server` is not an `http://` or `https://` URL.
    pub fn new(server: &str, token: Token) -> Result<Self, ClientError> {
        Self::connect(server, token, false)
    }

    /// A client for `server`; `allow_plain_http` lets the token go over `http://` to a host that is not this
    /// machine.
    ///
    /// # Errors
    ///
    /// [`ClientError::BadServer`] when `server` is not an `http://` or `https://` URL, and
    /// [`ClientError::Insecure`] when it is `http://` to another machine and `allow_plain_http` is false.
    pub fn connect(
        server: &str,
        token: Token,
        allow_plain_http: bool,
    ) -> Result<Self, ClientError> {
        let named = server.starts_with("http://") || server.starts_with("https://");
        if !named {
            return Err(ClientError::BadServer {
                server: server.to_owned(),
            });
        }
        if !allow_plain_http && !is_secure(server) {
            return Err(ClientError::Insecure {
                server: server.to_owned(),
            });
        }
        Ok(Self {
            base: server.trim_end_matches('/').to_owned(),
            token,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
        })
    }

    /// Sends one request and reads its answer.
    ///
    /// # Errors
    ///
    /// [`ClientError::Unreachable`] when no answer arrives, [`ClientError::NotJson`] when the answer holds
    /// no JSON.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Reply, ClientError> {
        let url = format!("{}{path}", self.base);
        let verb = match method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Delete => reqwest::Method::DELETE,
        };
        let mut request = self
            .http
            .request(verb, &url)
            .bearer_auth(self.token.bearer());
        if !query.is_empty() {
            request = request.query(query);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let unreachable = |_cause: reqwest::Error| ClientError::Unreachable { url: url.clone() };
        let answered = request.send().await.map_err(unreachable)?;
        let status = answered.status().as_u16();
        if answered.status().is_redirection()
            && let Some(host) = redirect_host(&url, answered.headers())
        {
            return Err(ClientError::Redirected { status, host });
        }
        let bytes = read_bounded(answered)
            .await
            .map_err(|failed| match failed {
                BodyError::Unreachable => ClientError::Unreachable { url: url.clone() },
                BodyError::TooLarge => ClientError::TooLarge { url: url.clone() },
            })?;
        serde_json::from_slice(&bytes)
            .map(|body| Reply { status, body })
            .map_err(|_not_json| ClientError::NotJson {
                status,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            })
    }
}

#[cfg(test)]
#[path = "control_client_test.rs"]
mod control_client_test;
