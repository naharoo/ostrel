//! The connection under the Gateway stubs, which the sdk owns so that it can tell a request that never left it.

use std::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use hyper::client::conn::http2::SendRequest;
use rustls::ClientConfig;

use crate::config::Endpoint;

/// One HTTP/2 connection to a node, as the requests of the stubs are sent on it.
pub(crate) type Sender = SendRequest<tonic::body::Body>;

type Driven = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Where the tasks that drive a connection run: the runtime's own, or, in a test, wherever the test decides.
#[derive(Clone)]
pub(crate) struct Runner(Arc<dyn Fn(Driven) + Send + Sync>);

impl Runner {
    pub(crate) fn tokio() -> Self {
        Self(Arc::new(|driven| drop(tokio::spawn(driven))))
    }

    #[cfg(test)]
    pub(crate) fn new(run: impl Fn(Driven) + Send + Sync + 'static) -> Self {
        Self(Arc::new(run))
    }
}

impl<F> hyper::rt::Executor<F> for Runner
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, task: F) {
        (self.0)(Box::pin(async move {
            drop(task.await);
        }));
    }
}

/// What failed before a byte of a request was written: the request may be sent again, on any connection, without
/// the node having run it.
#[derive(Debug, thiserror::Error)]
#[error("the request was never written: {reason}")]
pub(crate) struct Unwritten {
    reason: &'static str,
    #[source]
    cause: Option<Box<dyn Error + Send + Sync>>,
}

impl Unwritten {
    fn because(reason: &'static str) -> Self {
        Self {
            reason,
            cause: None,
        }
    }
}

/// The authority a TLS gateway's certificate cannot be verified against.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct TlsUnusable(pub(crate) String);

/// The TLS configuration of a client that verifies a gateway against `authority`, a PEM file's contents, or against
/// the system roots where none is named.
pub(crate) fn client_config(authority: Option<&[u8]>) -> Result<Arc<ClientConfig>, TlsUnusable> {
    let _ = authority;
    Err(TlsUnusable("no configuration is made yet".to_owned()))
}

/// Makes connections to one node address.
#[derive(Clone)]
pub(crate) struct Dialer {
    endpoint: Endpoint,
    tls: Option<Arc<ClientConfig>>,
    connect: Duration,
    runner: Runner,
}

impl Dialer {
    pub(crate) fn new(
        endpoint: &Endpoint,
        tls: Option<Arc<ClientConfig>>,
        connect: Duration,
        runner: Runner,
    ) -> Self {
        Self {
            endpoint: endpoint.clone(),
            tls,
            connect,
            runner,
        }
    }

    #[cfg(test)]
    pub(crate) fn connect_bound(&self) -> Duration {
        self.connect
    }

    /// A new connection to the node the endpoint resolves to now.
    pub(crate) async fn dial(&self) -> Result<Sender, Unwritten> {
        let _ = (&self.endpoint, &self.tls, self.connect, &self.runner);
        Err(Unwritten::because("connections are not made yet"))
    }
}
