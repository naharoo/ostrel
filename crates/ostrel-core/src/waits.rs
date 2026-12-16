//! The waiting a listener is handed, which the composition root binds to the node's clock.

use std::fmt::Display;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// A wait that ends once its time has passed on the clock it was made on.
pub type Sleeping = Pin<Box<dyn Future<Output = ()> + Send>>;

type Instances = Arc<dyn Fn(String) -> Wait + Send + Sync>;

/// A way of waiting: sleeping for a duration on one clock.
///
/// A sleep ends at the instant it was asked for plus the duration, which is the instant the sleep is made and not
/// the first time it is polled: a loop that makes its next sleep before it handles what woke it waits for the
/// interval from the wake, not from the end of the handling.
#[derive(Clone)]
pub struct Wait {
    sleep: Arc<dyn Fn(Duration) -> Sleeping + Send + Sync>,
    instances: Option<Instances>,
}

impl Wait {
    pub fn new(sleep: impl Fn(Duration) -> Sleeping + Send + Sync + 'static) -> Self {
        Self {
            sleep: Arc::new(sleep),
            instances: None,
        }
    }

    /// This wait, which also hands each loop instance a wait of its own through `make`, given the id of the
    /// instance. The wait `make` returns lives as long as the instance does.
    #[must_use]
    pub fn with_instances(mut self, make: impl Fn(String) -> Wait + Send + Sync + 'static) -> Self {
        self.instances = Some(Arc::new(make));
        self
    }

    /// The wait of one loop instance, such as one call stream, named by `id`: the node can tell the instances
    /// of a loop apart, and learns when one ends by the wait being dropped.
    #[must_use]
    pub fn for_instance(&self, id: impl Display) -> Wait {
        match &self.instances {
            Some(make) => make(id.to_string()),
            None => self.clone(),
        }
    }

    /// A wait on the runtime's timer, which a runtime with paused time moves by itself.
    pub fn on_runtime() -> Self {
        Self::new(|after| Box::pin(tokio::time::sleep(after)))
    }

    pub fn sleep(&self, after: Duration) -> Sleeping {
        (self.sleep)(after)
    }
}

/// The loops of a listener that wait, each on its own wait so that the node can tell them apart.
#[derive(Clone)]
pub struct Waits {
    /// Between the `Keepalive` frames of an open call stream.
    pub keepalive: Wait,
    /// Between the claims of an open Session.
    pub claim: Wait,
    /// The longest a Session lets one heartbeat step wait for the Backend, one wait for each step.
    pub heartbeat_deadline: Wait,
    /// Between the reads of a call a stream waits on, when the call said when to look again.
    pub attachment_poll: Wait,
    /// Between the reads of the channels of a stream, by the conversation that forwards them, which the
    /// notifications of the Backend wake sooner.
    pub stream_poll: Wait,
    /// Held, as an instance named by the call, by a call stream for exactly as long as its watch of the call holds
    /// a live subscription: no sleep is asked of it, and a node on a test clock reads its instances as the marks of
    /// the watches that can wake their party. None where no mark is kept.
    pub call_watch: Option<Wait>,
}

impl Waits {
    pub fn on_runtime() -> Self {
        Self {
            keepalive: Wait::on_runtime(),
            claim: Wait::on_runtime(),
            heartbeat_deadline: Wait::on_runtime(),
            attachment_poll: Wait::on_runtime(),
            stream_poll: Wait::on_runtime(),
            call_watch: Some(Wait::on_runtime()),
        }
    }
}
