//! What a node takes while it starts, which it gives back if the start does not end in a running node, and
//! how a stop asked for during the start is noticed.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Waker};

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

/// Whether the shutdown has been asked for, without waiting for it. A shutdown that is not yet asked for
/// is polled again by whoever waits for it next, which registers that waiter's own waker.
pub(super) fn asked_for(shutdown: &mut Pin<&mut impl Future<Output = ()>>) -> bool {
    shutdown
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready()
}

/// What a starting node has taken from its cluster and must give back unless it ran. A start that is dropped
/// or panics before it ended gives it back on the runtime it runs on, best effort, logging to the logger of
/// the code that dropped it: where no runtime is running, where the runtime ends before the leave ran, or
/// where the process dies, the lease expires instead.
#[derive(Default)]
pub(super) struct Taken {
    lease: Option<&'static NodeLease<'static>>,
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
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let Some(lease) = self.lease.take() else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                drop(runtime.spawn(leave(lease).in_current_span().with_current_subscriber()))
            }
            Err(_no_runtime) => {
                tracing::warn!(
                    "a start ended where no runtime runs, so its lease is left to expire"
                );
            }
        }
    }
}

async fn leave(lease: &NodeLease<'_>) {
    match lease.leave().await {
        Ok(()) => tracing::info!("this node gave its lease up"),
        Err(error) => {
            tracing::warn!(%error, "a node that did not run could not give its lease up");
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
