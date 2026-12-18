//! The authorization code flow with PKCE (RFC 7636) for an issuer that has no device authorization grant: the
//! person signs in in a browser, and the code comes back to a port of this machine that only the loopback address
//! reaches (RFC 8252).

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom as _, SystemRandom};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::{Issued, LoginError, Polled, exchange, say};
use crate::io::Io;
use crate::terminal;

const CALLBACK_PATH: &str = "/callback";
const CALLBACK_WAIT: Duration = Duration::from_mins(5);
const REQUEST_HEAD_LIMIT: usize = 8 * 1024;
/// How long one connection may take to send its request line and read the answer.
const CONNECTION_WAIT: Duration = Duration::from_secs(10);
const STRAY_REQUESTS: usize = 20;
const SECRET_BYTES: usize = 32;
const AUTHORIZATION_CODE: &str = "authorization_code";

/// What opens an address in the person's browser: the system's launcher, and a recorder in tests. The address
/// is also printed, so a launcher that cannot open it loses nothing.
pub(crate) trait Browser: Sync {
    fn open(&self, url: &str);
}

/// The launcher of the system the CLI runs on.
pub(crate) struct SystemBrowser;

impl Browser for SystemBrowser {
    fn open(&self, url: &str) {
        let launcher = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        match std::process::Command::new(launcher)
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_launched) => {}
            Err(failed) => tracing::warn!("no browser could be opened with `{launcher}`: {failed}"),
        }
    }
}

/// What the authorization request asks.
pub(super) struct Request<'a> {
    pub(super) authorization_endpoint: &'a str,
    pub(super) token_endpoint: &'a str,
    pub(super) client_id: &'a str,
    pub(super) scope: &'a str,
    pub(super) audience: Option<&'a str>,
}

/// What the issuer sent the browser back with.
enum Callback {
    Code(String),
    Error(String),
    /// A request for the callback with no code and no error.
    Nothing,
    /// A request for the callback whose state is not the one this login sent.
    StateMismatch,
}

fn random_text() -> Result<String, LoginError> {
    let mut bytes = [0_u8; SECRET_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_unavailable| LoginError::NoRandomness)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn value_of<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, value)| value.as_str())
}

/// The query of a request target, decoded.
fn query_pairs(target: &str) -> Vec<(String, String)> {
    reqwest::Url::parse(&format!("http://127.0.0.1{target}")).map_or_else(
        |_malformed| Vec::new(),
        |url| {
            url.query_pairs()
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect()
        },
    )
}

fn authorization_url(
    request: &Request<'_>,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
) -> Result<String, LoginError> {
    let mut url = reqwest::Url::parse(request.authorization_endpoint).map_err(|_malformed| {
        LoginError::BadAuthorizationEndpoint {
            url: request.authorization_endpoint.to_owned(),
        }
    })?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", request.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", request.scope)
            .append_pair("state", state)
            .append_pair("code_challenge", challenge)
            .append_pair("code_challenge_method", "S256");
        if let Some(audience) = request.audience {
            query.append_pair("audience", audience);
        }
    }
    Ok(url.into())
}

/// Reads the head of one request and answers it. A request for the callback path gives what it carries; any other
/// path is answered 404 and gives nothing, as does a request that cannot be read.
async fn serve(stream: TcpStream, state: &str) -> Option<Callback> {
    let mut reader = BufReader::new(stream.take(REQUEST_HEAD_LIMIT as u64));
    let mut line = String::new();
    let read = reader.read_line(&mut line).await.ok()?;
    if read == 0 || !line.ends_with('\n') {
        return None;
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    let path = target.split_once('?').map_or(target, |(path, _query)| path);
    let callback = method == "GET" && path == CALLBACK_PATH;
    let (status, body) = if callback {
        ("200 OK", PAGE)
    } else {
        ("404 Not Found", "")
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let stream = reader.get_mut().get_mut();
    if stream.write_all(response.as_bytes()).await.is_ok() {
        let closed = stream.shutdown().await;
        if closed.is_err() {
            tracing::debug!("the connection of the callback was already closed");
        }
    }
    if !callback {
        return None;
    }
    let pairs = query_pairs(target);
    if value_of(&pairs, "state") != Some(state) {
        return Some(Callback::StateMismatch);
    }
    if let Some(error) = value_of(&pairs, "error") {
        return Some(Callback::Error(error.to_owned()));
    }
    Some(
        value_of(&pairs, "code")
            .filter(|code| !code.is_empty())
            .map_or(Callback::Nothing, |code| Callback::Code(code.to_owned())),
    )
}

const PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>Ostrel</title><p>You can close this tab and return to the terminal.</p>";

/// Waits for the callback on `listener`: the one request of the callback path, within the time the login is given.
async fn await_callback(listener: &TcpListener, state: &str) -> Result<Callback, LoginError> {
    let waiting = async {
        for _ in 0..STRAY_REQUESTS {
            let Ok((stream, _peer)) = listener.accept().await else {
                continue;
            };
            if let Ok(Some(callback)) =
                tokio::time::timeout(CONNECTION_WAIT, serve(stream, state)).await
            {
                return Ok(callback);
            }
        }
        Err(LoginError::NoCallback)
    };
    tokio::time::timeout(CALLBACK_WAIT, waiting)
        .await
        .map_err(|_elapsed| LoginError::CallbackTimedOut)?
}

/// Logs in through the browser: the address is opened and printed, the code received on a loopback port and
/// exchanged with the verifier.
pub(super) async fn log_in(
    http: &reqwest::Client,
    request: &Request<'_>,
    io: &mut Io<'_>,
    browser: &dyn Browser,
) -> Result<Issued, LoginError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(LoginError::NoLoopback)?;
    let port = listener
        .local_addr()
        .map_err(LoginError::NoLoopback)?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
    let verifier = random_text()?;
    let state = random_text()?;
    let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
    let url = authorization_url(request, &redirect_uri, &state, &challenge)?;
    say(
        io,
        &format!(
            "Opening a browser to log in. If it does not open, open this address:\n{}\n",
            terminal::safe(&url)
        ),
    );
    browser.open(&url);
    let code = match await_callback(&listener, &state).await? {
        Callback::Code(code) => code,
        Callback::StateMismatch => return Err(LoginError::StateMismatch),
        Callback::Error(error) if error == "access_denied" => return Err(LoginError::Denied),
        Callback::Error(error) => return Err(LoginError::Refused { error }),
        Callback::Nothing => return Err(LoginError::NoCode),
    };
    let form = [
        ("grant_type", AUTHORIZATION_CODE),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", request.client_id),
        ("code_verifier", verifier.as_str()),
    ];
    match exchange(http, request.token_endpoint, &form).await? {
        Polled::Issued(issued) => Ok(issued),
        Polled::Pending | Polled::SlowDown => Err(LoginError::Refused {
            error: "unexpected_answer".to_owned(),
        }),
        Polled::Refused(error) => Err(LoginError::Refused { error }),
    }
}

#[cfg(test)]
#[path = "pkce_test.rs"]
mod pkce_test;
