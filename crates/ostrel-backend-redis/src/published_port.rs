//! A published port of a container, taken as open when the service behind it answers a request.
//!
//! The container's ready line says the service listens inside the container; the host reaches it through a
//! forwarder, which can open the published port later than that and can accept a connection and close it before
//! the service has been asked anything. A connect therefore proves the forwarder and never the service.

use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// How long the port is given, and how long each attempt at it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub(crate) within: Duration,
    pub(crate) attempt: Duration,
}

impl Bounds {
    /// What a container is given to answer once it said it is ready.
    pub(crate) const READY: Self = Self {
        within: Duration::from_secs(10),
        attempt: Duration::from_secs(1),
    };
}

/// What the service is asked, and what it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Speaks {
    /// `PING`, answered `+PONG`.
    Plain,
    /// A malformed handshake sent to a TLS-only port, answered by the service with a TLS alert record: bytes only the
    /// service sends, whatever certificate the client would have to present.
    Tls,
}

/// A published port that never answered.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "the container {container} did not answer at {address} within {within:?}; the last attempt: {last}"
)]
pub(crate) struct Unanswering {
    pub(crate) container: String,
    pub(crate) address: String,
    pub(crate) within: Duration,
    pub(crate) last: String,
}

/// Answers once `container`, published at `address`, has answered as a service that `speaks`.
///
/// Each attempt is a connection of its own and is bounded; the attempts are bounded as a whole by
/// `bounds.within`.
pub(crate) async fn until_answers(
    container: &str,
    address: &str,
    speaks: Speaks,
    bounds: Bounds,
) -> Result<(), Unanswering> {
    let mut last = String::from("no attempt finished");
    let looking = async {
        loop {
            match tokio::time::timeout(bounds.attempt, ask(address, speaks)).await {
                Ok(Ok(())) => return,
                Ok(Err(found)) => last = found,
                Err(_elapsed) => last = format!("no answer within {:?}", bounds.attempt),
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    };
    tokio::time::timeout(bounds.within, looking)
        .await
        .map_err(|_elapsed| Unanswering {
            container: container.to_owned(),
            address: address.to_owned(),
            within: bounds.within,
            last,
        })
}

/// How often the port is asked again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A handshake record whose `ClientHello` is one byte long: OpenSSL, in Redis and in Valkey alike, answers it with an
/// alert, where a plaintext command is answered by Redis with an alert and by Valkey with a silent close.
const MALFORMED_CLIENT_HELLO: &[u8] = &[0x16, 3, 1, 0, 5, 1, 0, 0, 1, 0];

const PONG: &[u8; 7] = b"+PONG\r\n";

/// The first byte of a TLS alert record.
const TLS_ALERT: u8 = 0x15;

async fn ask(address: &str, speaks: Speaks) -> Result<(), String> {
    let mut stream = TcpStream::connect(address)
        .await
        .map_err(|error| format!("the connection failed: {error}"))?;
    let command: &[u8] = match speaks {
        Speaks::Plain => b"PING\r\n",
        Speaks::Tls => MALFORMED_CLIENT_HELLO,
    };
    stream
        .write_all(command)
        .await
        .map_err(|error| format!("the command was not written: {error}"))?;
    let mut answer = vec![
        0_u8;
        if speaks == Speaks::Plain {
            PONG.len()
        } else {
            1
        }
    ];
    let read = stream.read_exact(&mut answer).await;
    match (speaks, read) {
        (Speaks::Plain, Ok(_read)) if answer == PONG => Ok(()),
        (Speaks::Tls, Ok(_read)) if answer.first() == Some(&TLS_ALERT) => Ok(()),
        (_speaks, Ok(_read)) => Err(format!("answered {:?}", String::from_utf8_lossy(&answer))),
        (_speaks, Err(error)) => Err(format!("closed before answering: {error}")),
    }
}
