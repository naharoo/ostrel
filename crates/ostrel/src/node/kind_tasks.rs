//! The reaper and sweeper kinds of a node, each on a task of its own, restarted if it panics.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::Clock;
use ostrel_core::metrics::Metrics;
use tokio::sync::Notify;
use tokio::task::{Id, JoinSet};

use super::StartupAbort;
use super::drain::Stopper;
use super::readiness::{Readiness, ReadinessCheck};
use super::startup::Started;

/// How many times one kind may be started again inside [`RESTART_WINDOW`]. A kind that panicked once is a call
/// that never times out or a record family nothing sweeps until it runs again, so it is started again; a kind
/// that fails at every start is a defect no restart repairs, and the node says so rather than loop on it.
pub(super) const RESTARTS_WITHIN_WINDOW: usize = 5;

/// How long a restart counts against its kind.
pub(super) const RESTART_WINDOW: Duration = Duration::from_mins(1);

/// What the kinds report of themselves: the node's metrics, and which kind was given up first, so the node can
/// end itself over it.
pub(super) struct KindsReport {
    metrics: Arc<Metrics>,
    first_given_up: Mutex<Option<String>>,
    given_up: Notify,
}

impl KindsReport {
    pub(super) fn new(metrics: Arc<Metrics>) -> Self {
        Self {
            metrics,
            first_given_up: Mutex::default(),
            given_up: Notify::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    fn restarted(&self, kind: &str) {
        self.metrics.housekeeping_restarted(kind);
    }

    fn gave_up(&self, kind: &str) {
        self.metrics.housekeeping_given_up(kind);
        let mut first = self
            .first_given_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if first.is_none() {
            *first = Some(kind.to_owned());
        }
        drop(first);
        self.given_up.notify_one();
    }

    /// The first kind given up so far, if any.
    pub(super) fn first_given_up_now(&self) -> Option<String> {
        self.first_given_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits until the node is asked to stop or a kind was given up, and says which came first. A kind given up
    /// by the time both are there is what ends the node: the stop was asked of a node that cannot repair itself.
    pub(super) async fn until_ending(&self, shutdown: impl Future<Output = ()>) -> Ending {
        tokio::select! {
            biased;
            kind = self.first_given_up() => {
                tracing::error!(kind, "this node drains and ends: a housekeeping loop was given up");
                Ending::GivenUp { kind }
            }
            () = shutdown => Ending::Stopped,
        }
    }

    /// Waits until a kind was given up, and names the first that was.
    pub(super) async fn first_given_up(&self) -> String {
        loop {
            let mut notified = std::pin::pin!(self.given_up.notified());
            notified.as_mut().enable();
            if let Some(kind) = self.first_given_up_now() {
                return kind;
            }
            notified.await;
        }
    }
}

/// What ended the serving of a node.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ending {
    /// The node was asked to stop.
    Stopped,
    /// A housekeeping kind was given up, which no restart repairs.
    GivenUp { kind: String },
}

impl Ending {
    /// How the node ends once it has drained: a kind given up while it drained for a stop does not turn that stop
    /// into an abort.
    pub(super) fn result(self) -> Result<Started, StartupAbort> {
        match self {
            Self::Stopped => Ok(Started::Ran),
            Self::GivenUp { kind } => Err(StartupAbort::HousekeepingGivenUp { kind }),
        }
    }
}

type Starting = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One kind's loop, which can be started again after it panics.
pub(super) struct KindLoop {
    name: String,
    start: Box<dyn Fn() -> Starting + Send + Sync>,
}

impl KindLoop {
    pub(super) fn new<F>(
        name: impl Into<String>,
        start: impl Fn() -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        Self {
            name: name.into(),
            start: Box::new(move || Box::pin(start())),
        }
    }
}

/// Runs every kind on a task of its own until `stop` is flipped and each has ended, which is when this answers.
/// A pass a kind has in flight when `stop` is flipped is finished by its own task. A kind that panics is logged
/// with its name and started again, and the others are never touched; one that panics more than
/// [`RESTARTS_WITHIN_WINDOW`] times within [`RESTART_WINDOW`], or ends before `stop` was flipped, is not started
/// again and makes the node not ready. Dropping this future aborts every task.
pub(super) async fn run_kinds(
    kinds: Vec<KindLoop>,
    stop: Stopper,
    readiness: Arc<Readiness>,
    clock: &dyn Clock,
    report: &KindsReport,
) {
    let mut tasks = JoinSet::new();
    let mut running: HashMap<Id, usize> = HashMap::new();
    let mut restarts: Vec<VecDeque<Duration>> = kinds.iter().map(|_| VecDeque::new()).collect();
    for (index, kind) in kinds.iter().enumerate() {
        report.metrics.housekeeping_kind_known(&kind.name);
        let _ = running.insert(tasks.spawn((kind.start)()).id(), index);
    }
    stop.kinds_are_running();
    let mut abandoned = std::pin::pin!(stop.abandoned());
    loop {
        let ended = tokio::select! {
            ended = tasks.join_next_with_id() => ended,
            () = &mut abandoned => {
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
                stop.kinds_are_gone();
                return;
            }
        };
        let Some(ended) = ended else {
            return;
        };
        let (id, outcome) = match ended {
            Ok((id, ())) => (id, Ok(())),
            Err(error) => (error.id(), Err(error)),
        };
        let Some(index) = running.remove(&id) else {
            continue;
        };
        let Some(kind) = kinds.get(index) else {
            continue;
        };
        match outcome {
            Ok(()) if stop.is_flipped() => {}
            Ok(()) => {
                tracing::error!(
                    kind = kind.name,
                    "a loop of this node ended while the node serves"
                );
                report.gave_up(&kind.name);
                readiness.withdraw(ReadinessCheck::TasksRunning);
            }
            Err(error) if error.is_cancelled() => {}
            Err(_panicked) if stop.is_flipped() => {
                tracing::error!(
                    kind = kind.name,
                    "a loop of this node panicked while the node stops"
                );
            }
            Err(_panicked) => {
                let recent = restarts.get_mut(index);
                let again = recent.is_some_and(|recent| may_restart(recent, clock.monotonic_now()));
                if again {
                    tracing::error!(
                        kind = kind.name,
                        "a loop of this node panicked; it is started again"
                    );
                    report.restarted(&kind.name);
                    let _ = running.insert(tasks.spawn((kind.start)()).id(), index);
                } else {
                    tracing::error!(
                        kind = kind.name,
                        "a loop of this node panicked too often; it is not started again"
                    );
                    report.gave_up(&kind.name);
                    readiness.withdraw(ReadinessCheck::TasksRunning);
                }
            }
        }
    }
}

/// Records a restart at `now`, a reading of the node's monotonic clock, and answers whether the kind may be started: the restarts of the window before
/// it, this one included, stay within the bound.
fn may_restart(recent: &mut VecDeque<Duration>, now: Duration) -> bool {
    while recent
        .front()
        .is_some_and(|at| now.saturating_sub(*at) >= RESTART_WINDOW)
    {
        let _ = recent.pop_front();
    }
    if recent.len() >= RESTARTS_WITHIN_WINDOW {
        return false;
    }
    recent.push_back(now);
    true
}

#[cfg(test)]
#[path = "kind_tasks_test.rs"]
mod kind_tasks_test;
