//! A bare HTTP/2 client that speaks the gRPC framing, for the tests of the scripted node and for the driver that
//! proves the runner before a real SDK is put to it.

use std::collections::BTreeMap;
use std::io;

use bytes::Bytes;
use h2::client::{ResponseFuture, SendRequest};
use h2::{RecvStream, SendStream};
use http::{Request, StatusCode};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

use crate::grpc::{self, Decoder};
use crate::rpc::Rpc;

/// What went wrong on the client's side of an exchange.
#[derive(Debug, thiserror::Error)]
pub enum RawError {
    #[error("the connection failed: {0}")]
    Io(#[from] io::Error),
    #[error("http/2 failed: {0}")]
    H2(#[from] h2::Error),
    #[error("the request is no request: {0}")]
    Request(#[from] http::Error),
    #[error("gRPC failed: {0}")]
    Grpc(#[from] grpc::GrpcError),
}

/// One connection to a node.
pub struct RawClient {
    requests: SendRequest<Bytes>,
    driver: JoinHandle<Result<(), h2::Error>>,
}

/// What the node answered before its first message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub status: StatusCode,
    pub headers: BTreeMap<String, String>,
}

/// One exchange: the stream a client opened and what it reads from it.
pub struct RawStream {
    send: SendStream<Bytes>,
    response: Option<ResponseFuture>,
    body: Option<RecvStream>,
    decoder: Decoder,
}

impl RawClient {
    /// Connects to `address` (`host:port`) and starts the HTTP/2 handshake.
    pub async fn connect(address: &str) -> Result<Self, RawError> {
        let tcp = TcpStream::connect(address).await?;
        let (requests, connection) = h2::client::handshake(tcp).await?;
        Ok(Self {
            requests,
            driver: tokio::spawn(connection),
        })
    }

    /// Opens a stream for `rpc` with `headers` beside the pseudo-headers and the gRPC ones.
    pub async fn open(
        &mut self,
        rpc: Rpc,
        headers: &[(&str, &str)],
    ) -> Result<RawStream, RawError> {
        let mut request = Request::post(format!("http://node/ostrel.gateway.v1.Gateway/{rpc}"))
            .header("content-type", "application/grpc")
            .header("te", "trailers");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let ready = self.requests.clone().ready().await?;
        self.requests = ready;
        let (response, send) = self.requests.send_request(request.body(())?, false)?;
        Ok(RawStream {
            send,
            response: Some(response),
            body: None,
            decoder: Decoder::default(),
        })
    }

    /// Closes the connection at once, which streams still open on it see as the end of their connection.
    pub fn close(self) {
        self.driver.abort();
    }

    /// Ends when the connection does, with why it ended.
    pub async fn closed(self) -> Result<(), h2::Error> {
        match self.driver.await {
            Ok(ended) => ended,
            Err(_joined) => Err(h2::Error::from(h2::Reason::INTERNAL_ERROR)),
        }
    }
}

impl RawStream {
    /// Sends one message, and ends the stream after it if `last`.
    pub fn send_message(&mut self, message: &[u8], last: bool) -> Result<(), RawError> {
        self.send.send_data(grpc::frame(message), last)?;
        Ok(())
    }

    /// Ends the stream without a message.
    pub fn half_close(&mut self) -> Result<(), RawError> {
        self.send.send_data(Bytes::new(), true)?;
        Ok(())
    }

    /// Resets the stream.
    pub fn reset(&mut self, reason: h2::Reason) {
        self.send.send_reset(reason);
    }

    /// The head of the answer.
    pub async fn head(&mut self) -> Result<Head, RawError> {
        let response = match self.response.take() {
            Some(response) => response.await?,
            None => {
                return Err(RawError::Io(io::Error::other("the head was read already")));
            }
        };
        let (parts, body) = response.into_parts();
        self.body = Some(body);
        Ok(Head {
            status: parts.status,
            headers: flatten(&parts.headers),
        })
    }

    /// The next message of the answer, or none once its data ended.
    pub async fn next_message(&mut self) -> Result<Option<Bytes>, RawError> {
        loop {
            let Some(body) = self.body.as_mut() else {
                return Err(RawError::Io(io::Error::other("the head was not read")));
            };
            match body.data().await {
                Some(chunk) => {
                    let chunk = chunk?;
                    body.flow_control().release_capacity(chunk.len())?;
                    let mut messages = self.decoder.push(&chunk)?;
                    if !messages.is_empty() {
                        return Ok(Some(messages.remove(0)));
                    }
                }
                None => return Ok(None),
            }
        }
    }

    /// The trailers of the answer, once its data ended.
    pub async fn trailers(&mut self) -> Result<BTreeMap<String, String>, RawError> {
        let Some(body) = self.body.as_mut() else {
            return Err(RawError::Io(io::Error::other("the head was not read")));
        };
        let trailers = body.trailers().await?;
        Ok(trailers.map_or_else(BTreeMap::new, |map| flatten(&map)))
    }
}

fn flatten(headers: &http::HeaderMap) -> BTreeMap<String, String> {
    let mut flat = BTreeMap::new();
    for (name, value) in headers {
        flat.entry(name.as_str().to_owned())
            .and_modify(|joined: &mut String| {
                joined.push_str(", ");
                joined.push_str(&String::from_utf8_lossy(value.as_bytes()));
            })
            .or_insert_with(|| String::from_utf8_lossy(value.as_bytes()).into_owned());
    }
    flat
}

/// Posts `form` to `path` of the HTTP/1.1 endpoint at `address` (`host:port`) and reads the status and the
/// body of the answer, which carries a `content-length`.
pub async fn post_form(address: &str, path: &str, form: &str) -> Result<(u16, String), RawError> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut tcp = TcpStream::connect(address).await?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nhost: {address}\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\n\r\n{form}",
        form.len()
    );
    tcp.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let read = tcp.read(&mut chunk).await?;
        if read == 0 {
            return Err(RawError::Io(io::Error::other("the answer ended early")));
        }
        answer.extend_from_slice(chunk.get(..read).unwrap_or_default());
        let text = String::from_utf8_lossy(&answer).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if body.len() >= length {
            let status = head
                .split_whitespace()
                .nth(1)
                .and_then(|status| status.parse().ok())
                .unwrap_or(0);
            return Ok((status, body.to_owned()));
        }
    }
}
