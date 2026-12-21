//! Seams for a test that has to break a connection of a client at a moment no network gives on demand. They
//! exist only in a build with the `test-hooks` feature, and are not part of the API: they change without notice.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::sync::watch;

/// A connection the client has just made, before the request that asked for it is written on it.
pub struct DialedConnection {
    closed: watch::Receiver<bool>,
}

impl DialedConnection {
    pub(crate) fn new(closed: watch::Receiver<bool>) -> Self {
        Self { closed }
    }

    /// Answers once the client has seen the connection close, at once if it has: after it, the request that
    /// asked for the connection finds it closed before it writes a byte.
    pub async fn until_closed(&self) {
        let mut closed = self.closed.clone();
        let _seen = closed.wait_for(|closed| *closed).await;
    }
}

/// What a client runs after each connection it dials and before it writes the first request on it; the request
/// waits for it to answer.
pub type AfterDial =
    Arc<dyn Fn(DialedConnection) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
