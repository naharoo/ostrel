//! What a node does when it is asked to stop, in the order the cluster needs it done.

use std::future::Future;
use std::time::Duration;

use ostrel_core::node_lease::NodeLease;
use ostrel_edge_grpc::gateway::drain::Drain;
use tokio::sync::watch;
use tokio::task::JoinSet;

use super::readiness::{Readiness, ReadinessCheck};

/// One group of a node's tasks, with the switch that asks them all to stop.
pub struct Switch {
    stop: watch::Sender<bool>,
    tasks: JoinSet<()>,
}

impl Switch {
    pub fn new() -> Self {
        Self {
            stop: watch::Sender::new(false),
            tasks: JoinSet::new(),
        }
    }

    /// Resolves once the switch is flipped, which is what every loop of the group selects on.
    pub fn signal(&self) -> impl Future<Output = ()> + Send + 'static {
        self.stopper().signal()
    }

    /// The switch as a loop watches it, which holds no borrow of the switch itself.
    pub fn stopper(&self) -> Stopper {
        Stopper {
            flipped: self.stop.subscribe(),
        }
    }

    /// Runs `task` as part of the group.
    pub fn run(&mut self, task: impl Future<Output = ()> + Send + 'static) {
        drop(self.tasks.spawn(task));
    }

    /// Asks every task of the group to stop. They finish what they are doing; [`Switch::joined`] waits.
    fn flip(&self) {
        let _was = self.stop.send_replace(true);
    }

    /// Flips the switch and waits for every task of the group, however long they take. The ops port stops
    /// this way, after the drain, because nothing is waiting for it any more.
    pub async fn flip_and_join(self) {
        self.flip();
        let _in_time = self.joined(Duration::MAX).await;
    }

    /// Waits for every task of the group, at most `within`; answers whether the wait ran out. A task still
    /// running then is abandoned, which is what `within` is for.
    async fn joined(mut self, within: Duration) -> bool {
        tokio::time::timeout(within, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await
        .is_err()
    }
}

/// One switch as the loops it stops watch it. A loop whose switch is gone is gone with it, so it stops too.
#[derive(Clone)]
pub struct Stopper {
    flipped: watch::Receiver<bool>,
}

impl Stopper {
    /// Resolves once the switch is flipped.
    pub fn signal(self) -> impl Future<Output = ()> + Send + 'static {
        let mut flipped = self.flipped;
        async move {
            while !*flipped.borrow_and_update() {
                if flipped.changed().await.is_err() {
                    return;
                }
            }
        }
    }
}

impl Default for Switch {
    fn default() -> Self {
        Self::new()
    }
}

/// One step of a drain, in the order a drain takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStep {
    MarkedNotReady,
    StoppedAcceptingConnections,
    MovedCallStreams,
    /// Waited for the open connections to close; `timed_out` when `node.drain_timeout` ran out first.
    WaitedForConnections {
        timed_out: bool,
    },
    StoppedHousekeeping,
    /// Gave the node's lease up, so the cluster does not wait it out.
    LeftTheCluster {
        given_up: bool,
    },
}

/// The node that is draining: what it must stop, in the places it is held.
pub struct DrainOf<'a> {
    pub readiness: &'a Readiness,
    /// The switch the call streams of the gRPC edge watch, which moves every one of them elsewhere.
    pub streams: &'a Drain,
    /// The tasks that serve the data Listeners: flipping their switch stops them accepting, and they end
    /// once the connections they still hold are closed.
    pub listeners: Switch,
    /// The reapers, sweepers and polling loops.
    pub housekeeping: Switch,
    pub lease: &'a NodeLease<'a>,
    /// `node.drain_timeout`: how long the open connections are given to close.
    pub timeout: Duration,
}

/// Drains the node and answers the steps it took.
///
/// Marking the node not ready comes first, so that the cluster stops sending it calls while it still serves
/// what it has. Housekeeping outlives the connections on purpose: a call still in flight needs its reapers.
/// The lease is given up last, so that nothing the node still did looks like the work of one that left.
pub async fn drain(node: DrainOf<'_>) -> Vec<DrainStep> {
    let DrainOf {
        readiness,
        streams,
        listeners,
        housekeeping,
        lease,
        timeout,
    } = node;
    readiness.withdraw(ReadinessCheck::NotDraining);
    let mut steps = vec![DrainStep::MarkedNotReady];
    listeners.flip();
    steps.push(DrainStep::StoppedAcceptingConnections);
    streams.start();
    steps.push(DrainStep::MovedCallStreams);
    let timed_out = listeners.joined(timeout).await;
    if timed_out {
        tracing::warn!("the drain timeout ran out with connections still open");
    }
    steps.push(DrainStep::WaitedForConnections { timed_out });
    housekeeping.flip();
    if housekeeping.joined(timeout).await {
        tracing::warn!("the housekeeping of a draining node did not stop in time");
    }
    steps.push(DrainStep::StoppedHousekeeping);
    let given_up = match lease.leave().await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "a draining node could not give its lease up");
            false
        }
    };
    steps.push(DrainStep::LeftTheCluster { given_up });
    steps
}

#[cfg(test)]
#[path = "drain_test.rs"]
mod drain_test;
