//! What a node takes while it starts, which it gives back if the start does not end in a running node, and
//! how a stop asked for during the start is noticed.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Waker};

use std::sync::Arc;

use ostrel_core::audit::AuditLog;
use ostrel_core::node_lease::NodeLease;
use tracing::Instrument as _;
use tracing::instrument::WithSubscriber as _;

use super::StartupAbort;

/// How a start that did not abort ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Started {
    /// The node was ready, served, and drained when it was asked to stop.
    Ran,
    /// The node was asked to stop before it was ready, and stopped at the next step of its start.
    Stopped,
}

/// The steps of a start at which it looks whether a stop was asked for, in the order it takes them. Each names
/// what the start does next, so a stop at a step has taken nothing of it. A step after the last one that
/// reads no shutdown is a drain's, not a start's. Public only for `Embedding::stopping_at`, and hidden with it.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartStep {
    Config,
    ClientAuth,
    Backend,
    Lease,
    Contracts,
    Housekeeping,
    Ops,
    Control,
    Listener,
    /// The last step: the control and data ports are bound and begin to listen next, and from there on a
    /// shutdown is a drain.
    Listening,
}

impl StartStep {
    /// Every step, in the order a start takes them.
    pub const ALL: [Self; 10] = [
        Self::Config,
        Self::ClientAuth,
        Self::Backend,
        Self::Lease,
        Self::Contracts,
        Self::Housekeeping,
        Self::Ops,
        Self::Control,
        Self::Listener,
        Self::Listening,
    ];
}

/// Where a start looks whether it was asked to stop: at every step, by the shutdown it was given, and at the
/// one step an embedding named, whatever the shutdown says.
pub(super) struct Checkpoints<'a, Shutdown> {
    shutdown: Pin<&'a mut Shutdown>,
    stop_at: Option<StartStep>,
}

impl<'a, Shutdown: Future<Output = ()>> Checkpoints<'a, Shutdown> {
    pub(super) fn new(shutdown: Pin<&'a mut Shutdown>, stop_at: Option<StartStep>) -> Self {
        Self { shutdown, stop_at }
    }

    /// Whether the start stops at `step`.
    pub(super) fn stop_at(&mut self, step: StartStep) -> bool {
        self.stop_at == Some(step) || asked_for(&mut self.shutdown)
    }

    /// The shutdown, for the node that is ready to wait for it.
    pub(super) fn into_shutdown(self) -> Pin<&'a mut Shutdown> {
        self.shutdown
    }
}

/// Whether the shutdown has been asked for, without waiting for it. A shutdown that is not yet asked for
/// is polled again by whoever waits for it next, which registers that waiter's own waker.
fn asked_for(shutdown: &mut Pin<&mut impl Future<Output = ()>>) -> bool {
    shutdown
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready()
}

/// How long a start that ends before the node runs waits for the records it queued to be appended, on the
/// node's own timers, before it reports them as not stored.
const AUDIT_GIVE_UP_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// What a starting node has taken from its cluster and must give back unless it ran. A start that is dropped
/// or panics before it ended gives it back on the runtime it runs on, best effort, logging to the logger of
/// the code that dropped it: where no runtime is running, where the runtime ends before the leave ran, or
/// where the process dies, the lease expires instead.
#[derive(Default)]
pub(super) struct Taken {
    lease: Option<&'static NodeLease<'static>>,
    audit: Option<Arc<AuditLog>>,
}

impl Taken {
    pub(super) fn nothing() -> Self {
        Self::default()
    }

    /// Notes the lease the node is about to take, so that a start that ends after any part of it was written
    /// gives it up.
    pub(super) fn lease(&mut self, lease: &'static NodeLease<'static>) {
        self.lease = Some(lease);
    }

    /// Notes the audit log the node built, so that a start that ends before the node runs still has the
    /// records it queued appended, or reported as not stored.
    pub(super) fn audit(&mut self, audit: Arc<AuditLog>) {
        self.audit = Some(audit);
    }

    /// The node runs, and its drain gives up what it took.
    pub(super) fn handed_to_drain(&mut self) {
        self.lease = None;
    }

    /// Gives the lease back. The guard stays armed until the leave has answered, so that a start dropped
    /// during it gives the lease back from its drop.
    async fn give_back(mut self) {
        if let Some(lease) = self.lease {
            leave(lease).await;
            self.lease = None;
        }
        if let Some(audit) = self.audit.take() {
            audit.finish(tokio::time::sleep(AUDIT_GIVE_UP_AFTER)).await;
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                drop(runtime.spawn(leave(lease).in_current_span().with_current_subscriber()));
            }
            Err(_no_runtime) => {
                tracing::warn!(
                    "a start ended where no runtime runs, so its lease is left to expire"
                );
            }
        }
    }
}

/// Gives the lease up, and says in the log whether the node did, in the same words for a start that did not
/// run and for a drain.
pub(super) async fn leave(lease: &NodeLease<'_>) -> bool {
    match lease.leave().await {
        Ok(()) => {
            tracing::info!("this node gave its lease up");
            true
        }
        Err(error) => {
            tracing::warn!(%error, "this node could not give its lease up");
            false
        }
    }
}

/// The end of a start: whatever the node took is given back unless it ran, and the abort that ended the start
/// is the one reported however the giving back went.
pub(super) async fn ended(
    taken: Taken,
    outcome: Result<Started, StartupAbort>,
) -> Result<(), StartupAbort> {
    match outcome {
        Ok(Started::Ran) => Ok(()),
        Ok(Started::Stopped) => {
            taken.give_back().await;
            tracing::info!("this node was stopped while it started");
            Ok(())
        }
        Err(abort) => {
            taken.give_back().await;
            Err(abort)
        }
    }
}

#[cfg(test)]
#[path = "startup_test.rs"]
mod startup_test;
