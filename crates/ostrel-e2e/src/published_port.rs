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
pub struct Bounds {
    pub within: Duration,
    pub attempt: Duration,
}

impl Bounds {
    /// What a harness container is given to answer once it said it is ready.
    pub const READY: Self = Self {
        within: crate::wait::GRACE,
        attempt: Duration::from_secs(1),
    };
}

/// A published port that never answered.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "the container {container} did not answer PING at {address} within {within:?}; the last attempt: {last}"
)]
pub struct Unanswering {
    pub container: String,
    pub address: String,
    pub within: Duration,
    pub last: String,
}

/// Answers once the Redis protocol server of `container`, published at `address`, has answered `PING` there.
///
/// Each attempt is a connection of its own and is bounded; the attempts are bounded as a whole by
/// `bounds.within`.
pub async fn until_answers_ping(
    container: &str,
    address: &str,
    bounds: Bounds,
) -> Result<(), Unanswering> {
    let mut last = String::from("no attempt finished");
    let looking = async {
        loop {
            match tokio::time::timeout(bounds.attempt, ping(address)).await {
                Ok(Ok(())) => return,
                Ok(Err(found)) => last = found,
                Err(_elapsed) => last = format!("no answer within {:?}", bounds.attempt),
            }
            tokio::time::sleep(crate::wait::POLL_INTERVAL).await;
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

const PONG: &[u8; 7] = b"+PONG\r\n";

async fn ping(address: &str) -> Result<(), String> {
    let mut stream = TcpStream::connect(address)
        .await
        .map_err(|error| format!("the connection failed: {error}"))?;
    stream
        .write_all(b"PING\r\n")
        .await
        .map_err(|error| format!("the command was not written: {error}"))?;
    let mut answer = [0_u8; PONG.len()];
    match stream.read_exact(&mut answer).await {
        Ok(_read) if &answer == PONG => Ok(()),
        Ok(_read) => Err(format!(
            "answered {:?}",
            String::from_utf8_lossy(&answer)
        )),
        Err(error) => Err(format!("closed before answering: {error}")),
    }
}

#[cfg(test)]
#[path = "published_port_test.rs"]
mod published_port_test;
