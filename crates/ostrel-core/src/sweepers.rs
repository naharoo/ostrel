//! The sweepers of one node: the deletions that keep a Backend from holding records nothing reads any more.

use std::fmt::Display;
use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::{Capabilities, SweepKind};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_config::HousekeepingConfig;

#[cfg(test)]
use crate::armed_waits::SWEEPER_LABEL;
use crate::armed_waits::{announced, sweeper_label};
use crate::jitter::{IntervalJitter, wait_a_jittered};

/// The record families the core loop's calls leave behind: a terminal call and the result it kept once their
/// retention has passed, the registrations and nodes whose leases ran out, the Dedup Records and the answers to
/// duplicates whose window or deadline has passed, and the rate keys that can no longer throttle and the
/// concurrency slots of calls that ended, the stream channels of calls that ended, the audit events whose
/// retention has passed, and the contract revisions beyond the retained count whose bound has passed.
///
/// DEKs arrive with the milestone that creates them.
pub const SWEPT: [SweepKind; 9] = [
    SweepKind::Calls,
    SweepKind::Results,
    SweepKind::Registrations,
    SweepKind::Nodes,
    SweepKind::Dedup,
    SweepKind::Quotas,
    SweepKind::Streams,
    SweepKind::Audit,
    SweepKind::Revisions,
];

/// How much longer a node waits between sweeps on a Backend that expires its own records.
pub const NATIVE_EXPIRY_FACTOR: u32 = 10;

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

    /// Sweeps every record family of the core loop, one after another, until `stop` resolves. The first wait
    /// comes before the first pass, so the nodes of a cluster that started together do not all sweep at once.
    /// A node runs [`Self::run_kind_until`] for each family instead; this is the loop the sweeper tests drive.
    #[cfg(test)]
    pub(crate) async fn run_until(&self, stop: impl Future<Output = ()>) {
        self.run_families_until(&SWEEPER_LABEL, &SWEPT, stop).await;
    }

    /// Sweeps one record family, on its own interval and jitter draw, until `stop` resolves. A node runs one of
    /// these for each family on a task of its own, so a family whose sweep is slow keeps no other from being
    /// swept.
    pub async fn run_kind_until(&self, kind: SweepKind, stop: impl Future<Output = ()>) {
        self.run_families_until(&sweeper_label(kind), &[kind], stop)
            .await;
    }

    async fn run_families_until(
        &self,
        label: &(dyn Display + Sync),
        families: &[SweepKind],
        stop: impl Future<Output = ()>,
    ) {
        let mut stop = std::pin::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => return,
                () = announced(label, wait_a_jittered(self.clock, self.interval, &self.jitter)) => {}
            }
            let pass = self.sweep_all(families).await;
            tracing::debug!(?pass, "a sweep deleted what nothing reads any more");
        }
    }

    /// Deletes up to a batch of expired records of every family the core loop leaves behind.
    pub async fn pass(&self) -> SweepPass {
        self.sweep_all(&SWEPT).await
    }

    async fn sweep_all(&self, families: &[SweepKind]) -> SweepPass {
        let mut deleted = 0_u64;
        let mut failed = Vec::new();
        for kind in families.iter().copied() {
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
