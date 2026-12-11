//! The waiting the Gateway service is handed, which the composition root binds to the node's clock.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// A wait that ends once its time has passed on the clock it was made on.
pub type Sleeping = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A way of waiting: sleeping for a duration on one clock.
#[derive(Clone)]
pub struct Wait(Arc<dyn Fn(Duration) -> Sleeping + Send + Sync>);

impl Wait {
    pub fn new(sleep: impl Fn(Duration) -> Sleeping + Send + Sync + 'static) -> Self {
        Self(Arc::new(sleep))
    }

    /// A wait on the runtime's timer, which a runtime with paused time moves by itself.
    pub fn on_runtime() -> Self {
        Self::new(|after| Box::pin(tokio::time::sleep(after)))
    }

    pub fn sleep(&self, after: Duration) -> Sleeping {
        (self.0)(after)
    }
}

/// The loops of the Gateway service that wait, each on its own wait so that the node can tell them apart.
#[derive(Clone)]
pub struct Waits {
    /// Between the `Keepalive` frames of an open call stream.
    pub keepalive: Wait,
    /// Between the claims of an open Session.
    pub claim: Wait,
    /// Between the reads of a call a stream waits on, when the call said when to look again.
    pub attachment_poll: Wait,
}

impl Waits {
    pub fn on_runtime() -> Self {
        Self {
            keepalive: Wait::on_runtime(),
            claim: Wait::on_runtime(),
            attachment_poll: Wait::on_runtime(),
        }
    }
}
