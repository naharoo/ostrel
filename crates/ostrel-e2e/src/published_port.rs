//! A published port of a container, taken as open when the service behind it answers a request.
//!
//! The container's ready line says the service listens inside the container; the host reaches it through a
//! forwarder, which can open the published port later than that and can accept a connection and close it before
//! the service has been asked anything. A connect therefore proves the forwarder and never the service.

use std::time::Duration;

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
pub async fn until_answers_ping(
    container: &str,
    address: &str,
    bounds: Bounds,
) -> Result<(), Unanswering> {
    TcpStream::connect(address)
        .await
        .map(drop)
        .map_err(|error| Unanswering {
            container: container.to_owned(),
            address: address.to_owned(),
            within: bounds.within,
            last: error.to_string(),
        })
}

#[cfg(test)]
#[path = "published_port_test.rs"]
mod published_port_test;
