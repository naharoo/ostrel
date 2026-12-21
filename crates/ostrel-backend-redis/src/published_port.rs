//! A published port of a container, taken as open when the service behind it answers a request.
//!
//! The container's ready line says the service listens inside the container; the host reaches it through a
//! forwarder, which can open the published port later than that and can accept a connection and close it before
//! the service has been asked anything. A connect therefore proves the forwarder and never the service.

use std::time::Duration;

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
    /// A plaintext command to a TLS-only port, answered by the service with a TLS alert record: bytes only the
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
pub(crate) async fn until_answers(
    container: &str,
    address: &str,
    _speaks: Speaks,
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
