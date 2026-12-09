//! The sweepers of one node: the deletions that keep a Backend from holding records nothing reads any more.

use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::{Capabilities, SweepKind};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_config::HousekeepingConfig;

use crate::jitter::{IntervalJitter, jittered};
use crate::node_clock::instant_after;

/// The record families the core loop's calls leave behind: a terminal call and the result it kept once their
/// retention has passed, the registrations and nodes whose leases ran out, the Dedup Records and the answers to
/// duplicates whose window or deadline has passed, and the rate keys that can no longer throttle and the
/// concurrency slots of calls that ended.
///
/// Stream channels, DEKs and audit events arrive with the milestones that create them. Revisions are not
/// swept at all: `sweep` is not given the retention they would be measured against, and both Backends refuse
/// the kind.
pub const SWEPT: [SweepKind; 6] = [
    SweepKind::Calls,
    SweepKind::Results,
    SweepKind::Registrations,
    SweepKind::Nodes,
    SweepKind::Dedup,
    SweepKind::Quotas,
];

/// How much longer a node waits between sweeps on a Backend that expires its own records.
const NATIVE_EXPIRY_FACTOR: u32 = 10;

/// What one pass of the sweepers deleted, and the record families it could not sweep. A failure is reported
/// rather than returned, because the kinds of one pass are independent: one that fails must not keep the
/// others from being swept, and the next pass sweeps what this one left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepPass {
    pub deleted: u64,
    pub failed: Vec<SweepKind>,
}

/// How often a node sweeps: `housekeeping.sweep_interval`, or ten times that where the Backend expires its own
/// records. Deleting is only an optimisation — every read already treats a record past its `expires_at` as
/// absent — so on such a Backend a node sweeps only to collect what native expiry does not reach, and
/// sweeping as often would be work for nothing.
pub fn sweep_interval(capabilities: &Capabilities, housekeeping: &HousekeepingConfig) -> Duration {
    let interval = housekeeping.sweep_interval.as_duration();
    if capabilities.native_expiry {
        interval.saturating_mul(NATIVE_EXPIRY_FACTOR)
    } else {
        interval
    }
}

/// The sweepers of one node. Sweeping is idempotent and needs no coordination, so every node of a cluster
/// sweeps on its own schedule and two that sweep at once delete each record once.
pub struct Sweepers<'a> {
    backend: &'a dyn Backend,
    clock: &'a dyn Clock,
    batch: u32,
    interval: Duration,
    jitter: IntervalJitter<'a>,
}

impl<'a> Sweepers<'a> {
    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a dyn Clock,
        housekeeping: &HousekeepingConfig,
        jitter: IntervalJitter<'a>,
    ) -> Self {
        Self {
            backend,
            clock,
            batch: housekeeping.sweep_batch,
            interval: sweep_interval(backend.capabilities(), housekeeping),
            jitter,
        }
    }

    /// Sweeps every record family of the core loop until `stop` resolves, waiting on the node's local clock; a
    /// wait that would end past the largest time there is ends the sweeper. The first wait comes before the
    /// first pass, so the nodes of a cluster that started together do not all sweep at once.
    pub async fn run_until(&self, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        loop {
            let Some(sweep_at) =
                instant_after(self.clock.now(), jittered(self.interval, &self.jitter))
            else {
                return;
            };
            tokio::select! {
                () = &mut stop => return,
                () = self.clock.sleep_until(sweep_at) => {}
            }
            let pass = self.pass().await;
            tracing::debug!(?pass, "a sweep deleted what nothing reads any more");
        }
    }

    /// Deletes up to a batch of expired records of every family the core loop leaves behind.
    pub async fn pass(&self) -> SweepPass {
        let mut deleted = 0_u64;
        let mut failed = Vec::new();
        for kind in SWEPT {
            match self.sweep(kind).await {
                Ok(swept) => deleted = deleted.saturating_add(swept),
                Err(error) => {
                    failed.push(kind);
                    tracing::warn!(%error, ?kind, "a sweep failed; the next one deletes what it left");
                }
            }
        }
        SweepPass { deleted, failed }
    }

    /// Deletes up to a batch of expired records of one family; how many it deleted.
    async fn sweep(&self, kind: SweepKind) -> Result<u64, BackendError> {
        self.backend.sweep(kind, self.batch).await
    }
}

#[cfg(test)]
#[path = "sweepers_test.rs"]
mod sweepers_test;
