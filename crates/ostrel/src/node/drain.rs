//! What a node does when it is asked to stop, in the order the cluster needs it done.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::{Backend, Clock};
use ostrel_core::armed_waits::{READY_GRACE_LABEL, announced};
use ostrel_core::drain::Drain;
use ostrel_core::node_clock::wait_on;
use ostrel_core::node_lease::NodeLease;
use ostrel_core::stream_end::interrupt_streams_after;
use ostrel_gateway_proto::identifiers::NodeId;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::readiness::{Readiness, ReadinessCheck};
use super::serving::Connections;
use super::startup::leave;
use crate::node::writes_end::writes_ended;
use crate::telemetry::node_spans::NodeSpans;
use crate::telemetry::span_export::Flushed;

/// One group of a node's tasks, with the switch that asks them all to stop.
pub struct Switch {
    stop: watch::Sender<bool>,
    kinds: Arc<watch::Sender<KindTasks>>,
    tasks: JoinSet<()>,
    /// Told when a task of the group ends while the node serves.
    watcher: Option<Arc<Readiness>>,
}

impl Switch {
    pub fn new() -> Self {
        Self {
            stop: watch::Sender::new(false),
            kinds: Arc::new(watch::Sender::new(KindTasks::Absent)),
            tasks: JoinSet::new(),
            watcher: None,
        }
    }

    /// A group whose task that ends or panics before the switch is flipped makes the node not ready.
    pub fn watched_by(readiness: Arc<Readiness>) -> Self {
        Self {
            watcher: Some(readiness),
            ..Self::new()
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
            kinds: Arc::clone(&self.kinds),
        }
    }

    /// Runs `task` as part of the group. A task that ends or panics before the switch is flipped is logged at
    /// `error` with its `name` when it happens, not when the group is joined.
    pub fn run(&mut self, name: &'static str, task: impl Future<Output = ()> + Send + 'static) {
        let flipped = self.stop.subscribe();
        let watcher = self.watcher.clone();
        drop(self.tasks.spawn(async move {
            let mut running = AbortOnDrop(tokio::spawn(task));
            match (&mut running.0).await {
                Ok(()) if *flipped.borrow() => {}
                Ok(()) => {
                    tracing::error!(
                        task = name,
                        "a task of this node ended while the node serves"
                    );
                    withdraw_tasks_check(watcher.as_deref());
                }
                Err(error) if error.is_panic() => {
                    tracing::error!(task = name, "a task of this node panicked");
                    withdraw_tasks_check(watcher.as_deref());
                }
                Err(_aborted) => {}
            }
        }));
    }

    /// Asks every task of the group to stop. They finish what they are doing; [`Switch::joined`] waits.
    pub(super) fn flip(&self) {
        let _was = self.stop.send_replace(true);
    }

    /// Flips the switch and waits for the group's tasks for at most `grace`, and never past `ends_by`. If they
    /// are still running then, every connection of `connections` is cut and the node says how many, and the
    /// tasks are abandoned.
    pub(super) async fn stopped_within(
        mut self,
        grace: Duration,
        ends_by: Instant,
        connections: &Connections,
    ) {
        self.flip();
        let now = Instant::now();
        let within = grace.min(ends_by.saturating_duration_since(now));
        if self.joined(within).await {
            cut_and_say(connections, Bound::ShutdownGrace);
        }
    }

    /// Waits for every task of the group, at most `within`; answers whether the wait ran out. A task still
    /// running then is abandoned, which is what `within` is for.
    async fn joined(&mut self, within: Duration) -> bool {
        tokio::time::timeout(within, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await
        .is_err()
    }
}

/// The time that ran out and made the node cut what was still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    DrainTimeout,
    ShutdownGrace,
}

impl std::fmt::Display for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::DrainTimeout => "drain timeout",
            Self::ShutdownGrace => "shutdown grace",
        })
    }
}

fn cut_and_say(connections: &Connections, bound: Bound) {
    let cut = connections.cut();
    if cut > 0 {
        tracing::warn!(
            cut,
            "this node cut the connections still open when the {bound} ran out"
        );
    }
}

fn withdraw_tasks_check(readiness: Option<&Readiness>) {
    if let Some(readiness) = readiness {
        readiness.withdraw(ReadinessCheck::TasksRunning);
    }
}

/// A spawned task that stops with whoever waits for it.
pub(super) struct AbortOnDrop<T>(pub(super) tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Where the tasks of the reaper and sweeper kinds stand when the drain gives up on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KindTasks {
    /// No kind runs on this switch.
    Absent,
    Running,
    /// The drain gave up waiting for them: they are to be aborted now.
    Abandoned,
    /// They were aborted and have ended.
    Gone,
}

/// One switch as the loops it stops watch it. A loop whose switch is gone is gone with it, so it stops too.
#[derive(Clone)]
pub struct Stopper {
    flipped: watch::Receiver<bool>,
    kinds: Arc<watch::Sender<KindTasks>>,
}

impl Stopper {
    /// Whether the switch was flipped.
    pub(super) fn is_flipped(&self) -> bool {
        *self.flipped.borrow()
    }

    /// Resolves once the drain has given up on the tasks of the kinds, which then abort themselves.
    pub(super) fn abandoned(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut kinds = self.kinds.subscribe();
        async move {
            while matches!(
                *kinds.borrow_and_update(),
                KindTasks::Absent | KindTasks::Running
            ) {
                if kinds.changed().await.is_err() {
                    return;
                }
            }
        }
    }

    /// Says that the tasks of the kinds are running.
    pub(super) fn kinds_are_running(&self) {
        let _was = self.kinds.send_replace(KindTasks::Running);
    }

    /// Says that the tasks of the kinds were aborted and have ended.
    pub(super) fn kinds_are_gone(&self) {
        let _was = self.kinds.send_replace(KindTasks::Gone);
    }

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

/// The loops of a node that serves and the switch that stops them. They are polled by whoever holds them, on
/// the task they run on, so a node's reapers, sweepers and lease heartbeat go on for as long as the holder
/// waits, and the holder is the node's run until shutdown and its drain after.
pub struct Housekeeping<'a, L> {
    switch: Switch,
    loops: Pin<&'a mut L>,
    ended: bool,
}

impl<'a, L: Future<Output = ()>> Housekeeping<'a, L> {
    pub fn new(switch: Switch, loops: Pin<&'a mut L>) -> Self {
        Self {
            switch,
            loops,
            ended: false,
        }
    }

    /// Completes `work` while the loops run, and answers what it answered. Loops that end before the switch is
    /// flipped end the node's housekeeping on their own, which is said once; `work` is awaited to its end all
    /// the same.
    pub async fn alongside<T>(&mut self, work: impl Future<Output = T>) -> T {
        let mut work = std::pin::pin!(work);
        loop {
            if self.ended {
                return work.await;
            }
            tokio::select! {
                answer = &mut work => return answer,
                () = self.loops.as_mut() => {
                    self.ended = true;
                    if !*self.switch.stop.borrow() {
                        tracing::error!("this node's housekeeping stopped on its own");
                    }
                }
            }
        }
    }

    /// Flips the switch and waits for the loops to end, until `deadline`; answers whether they did. Loops
    /// that did not are abandoned: the tasks of the reaper and sweeper kinds are aborted and awaited, so
    /// that no pass of theirs goes on after this answers.
    async fn stopped_by(&mut self, deadline: Instant) -> bool {
        self.switch.flip();
        if self.ended {
            return true;
        }
        let ended = tokio::time::timeout_at(deadline, self.loops.as_mut())
            .await
            .is_ok();
        self.ended = ended;
        if !ended {
            self.abort_the_kinds().await;
        }
        ended
    }

    async fn abort_the_kinds(&mut self) {
        if *self.switch.kinds.borrow() == KindTasks::Absent {
            return;
        }
        let mut gone = self.switch.kinds.subscribe();
        let _was = self.switch.kinds.send_replace(KindTasks::Abandoned);
        let mut aborted = std::pin::pin!(async {
            while *gone.borrow_and_update() != KindTasks::Gone {
                if gone.changed().await.is_err() {
                    return;
                }
            }
        });
        let unfinished = tokio::time::timeout(KINDS_ABORT_GRACE, async {
            tokio::select! {
                () = &mut aborted => {}
                () = self.loops.as_mut() => self.ended = true,
            }
        })
        .await
        .is_err();
        if unfinished {
            tracing::warn!("the tasks of the housekeeping kinds did not end once aborted");
        }
    }
}

/// How long the drain waits for the tasks of the kinds to end once they are aborted, which they do at their
/// next await.
const KINDS_ABORT_GRACE: Duration = Duration::from_secs(1);

/// One step of a drain, in the order a drain takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStep {
    MarkedNotReady,
    /// Went on accepting connections for `node.ready_grace`; a drain with no ready grace has no such step.
    AcceptedForReadyGrace,
    StoppedAcceptingConnections,
    MovedCallStreams,
    /// Waited for the open connections to close; `timed_out` when `node.drain_timeout` ran out first.
    WaitedForConnections {
        timed_out: bool,
    },
    /// The reapers, sweepers and polling loops ended, after the connections had closed or the drain timeout
    /// had run out.
    StoppedHousekeeping,
    /// The housekeeping loops were still running when the drain timeout ran out, so the tasks of its reaper
    /// and sweeper kinds were aborted and awaited before anything after this step, the lease's release included.
    AbandonedHousekeeping,
    /// Exported the spans still queued, while the lease was given up; `timed_out` when the collector had not
    /// taken them within the flush slice.
    FlushedSpans {
        timed_out: bool,
    },
    /// Gave the node's lease up, so the cluster does not wait it out.
    LeftTheCluster {
        given_up: bool,
    },
}

/// How a draining node ends the streaming calls it holds.
pub struct StreamsEnd<'a> {
    pub backend: &'a dyn Backend,
    /// The node's local clock, which the grace is waited on.
    pub clock: &'a dyn Clock,
    pub node_id: NodeId,
    /// `node.stream_drain_grace`.
    pub grace: Duration,
}

/// The node that is draining: what it must stop, in the places it is held.
pub struct DrainOf<'a, 'b, L, W> {
    pub readiness: &'a Readiness,
    /// The switch the call streams of the gRPC edge watch, which moves every one of them elsewhere.
    pub streams: &'a Drain,
    /// The tasks that serve the data Listeners: flipping their switch stops them accepting, and they end
    /// once the connections they still hold are closed.
    pub listeners: Switch,
    /// The connections the Listeners and the control port hold, which are cut when the drain timeout runs out.
    pub(super) connections: &'a Connections,
    /// The reapers, sweepers, lease heartbeat and polling loops, which run until the connections are gone.
    pub housekeeping: &'a mut Housekeeping<'b, L>,
    pub lease: &'a NodeLease<'a>,
    /// What ends the streams this node holds once `node.stream_drain_grace` has passed.
    pub streams_end: StreamsEnd<'a>,
    /// The spans of the calls that ended, which are exported before the node leaves.
    pub spans: &'a NodeSpans,
    /// Completes once no write of the control port is running: a write may end a call, whose span is queued
    /// only then, so the drain waits for it (for at most half of the time left) before it flushes the spans.
    pub writes_idle: W,
    /// `node.ready_grace`: how long the node goes on accepting after it is marked not ready.
    pub ready_grace: Duration,
    /// `node.drain_timeout`: how long the drain waits for the connections.
    pub timeout: Duration,
    /// When the shutdown ends, `node.ready_grace` plus `node.drain_timeout` plus `node.shutdown_grace` after it began: the housekeeping
    /// may still take to stop and the lease to be given up until then, and the drain ends no later, whatever it
    /// waits for. The node computes it once, for everything that stops with it.
    pub ends_by: Instant,
}

/// Waits for the connections as [`Switch::joined`] does, and meanwhile ends the node's streams when their grace
/// has passed. A node whose connections close first has no stream left to end, and does not wait for the grace.
async fn joined_while_streams_end(
    listeners: &mut Switch,
    timeout: Duration,
    streams_end: StreamsEnd<'_>,
) -> bool {
    let mut ending = std::pin::pin!(interrupt_streams_after(
        streams_end.backend,
        streams_end.clock,
        &streams_end.node_id,
        streams_end.grace,
    ));
    let mut joined = std::pin::pin!(listeners.joined(timeout));
    let mut ended = false;
    loop {
        tokio::select! {
            timed_out = &mut joined => return timed_out,
            interrupted = &mut ending, if !ended => {
                ended = true;
                match interrupted {
                    Ok(interrupted) => tracing::info!(
                        streams = interrupted.applied,
                        "this node ended the streams it held when their drain grace passed"
                    ),
                    Err(error) => tracing::warn!(
                        %error,
                        "this node could not end its streams; the cluster ends them once its lease is given up"
                    ),
                }
            }
        }
    }
}

/// Drains the node and answers the steps it took.
///
/// Marking the node not ready comes first, so that the cluster stops sending it calls while it still serves
/// what it has. Housekeeping runs until the connections are gone, because a call still in flight needs its
/// reapers and the lease must not lapse while the node serves; then it is stopped, and only then is the lease
/// given up, so that nothing the node still did looks like the work of one that left. The connections and
/// the housekeeping share one `node.drain_timeout`. The writes of the control port that still run end next, then
/// the spans their calls and the calls before them ended are exported while the lease is given up, and the audit
/// log is finished by the node afterwards.
pub async fn drain<L: Future<Output = ()>, W: Future<Output = ()>>(
    node: DrainOf<'_, '_, L, W>,
) -> Vec<DrainStep> {
    let DrainOf {
        readiness,
        streams,
        mut listeners,
        connections,
        housekeeping,
        lease,
        streams_end,
        spans,
        writes_idle,
        ready_grace,
        timeout,
        ends_by,
    } = node;
    readiness.withdraw(ReadinessCheck::NotDraining);
    let mut steps = vec![DrainStep::MarkedNotReady];
    if !ready_grace.is_zero() {
        housekeeping
            .alongside(announced(
                &READY_GRACE_LABEL,
                wait_on(streams_end.clock, ready_grace),
            ))
            .await;
        steps.push(DrainStep::AcceptedForReadyGrace);
    }
    listeners.flip();
    steps.push(DrainStep::StoppedAcceptingConnections);
    streams.start();
    steps.push(DrainStep::MovedCallStreams);
    let timed_out = housekeeping
        .alongside(joined_while_streams_end(
            &mut listeners,
            timeout,
            streams_end,
        ))
        .await;
    if timed_out {
        cut_and_say(connections, Bound::DrainTimeout);
        let closed = housekeeping
            .alongside(tokio::time::timeout_at(ends_by, connections.none_open()))
            .await;
        if closed.is_err() {
            tracing::warn!(
                open = connections.open(),
                "connections of this node were still open when its shutdown ended"
            );
        }
    }
    drop(listeners);
    steps.push(DrainStep::WaitedForConnections { timed_out });
    if housekeeping.stopped_by(ends_by).await {
        steps.push(DrainStep::StoppedHousekeeping);
    } else {
        tracing::warn!("the housekeeping of a draining node did not stop in time");
        steps.push(DrainStep::AbandonedHousekeeping);
    }
    writes_ended(writes_idle, ends_by).await;
    let (left, flushed) = tokio::join!(
        tokio::time::timeout_at(ends_by, leave(lease)),
        spans.flush_by(ends_by)
    );
    let timed_out = flushed == Flushed::TimedOut;
    if flushed != Flushed::Done {
        tracing::warn!(
            lost = spans.unexported(),
            "spans of this node were not exported before its flush ended; they are lost"
        );
    }
    steps.push(DrainStep::FlushedSpans { timed_out });
    let given_up = match left {
        Ok(given_up) => given_up,
        Err(_unanswered) => {
            tracing::warn!(
                "this node did not give its lease up in time; the cluster waits it out instead"
            );
            false
        }
    };
    steps.push(DrainStep::LeftTheCluster { given_up });
    steps
}

#[cfg(test)]
#[path = "drain_test.rs"]
mod drain_test;
