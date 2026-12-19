use std::num::NonZeroU32;

use ostrel_backend::types::{Channel, Event, SweepKind};
use ostrel_gateway_proto::identifiers::Ts;

use super::State;

impl State {
    /// Deletes up to `batch` records of `kind` that have expired by `now`; how many it deleted. Deleting is only
    /// an optimisation, as every read already treats an expired record as absent.
    ///
    /// The in-memory Backend drops expired DEKs whenever one is put, so that kind has nothing to sweep.
    pub(crate) fn sweep(&mut self, kind: SweepKind, batch: NonZeroU32, now: Ts) -> u64 {
        match kind {
            SweepKind::Calls => self.calls.sweep(now, batch),
            SweepKind::Results => self.calls.sweep_results(now, batch),
            SweepKind::Registrations => self.sweep_registrations(batch, now),
            SweepKind::Nodes => self.nodes.sweep(now, batch),
            SweepKind::Revisions => count(self.contracts.sweep(now, batch_size(batch))),
            SweepKind::Dedup => {
                let calls = &self.calls;
                self.dedup
                    .sweep(now, batch, |held| calls.live(held, now).is_some())
            }
            SweepKind::Quotas => {
                let calls = &self.calls;
                self.quotas
                    .sweep(now, batch, |call_id| calls.holds_slot(call_id, now))
            }
            SweepKind::Streams => self.sweep_streams(now, batch),
            SweepKind::Audit => self.audit.sweep(now, batch),
            SweepKind::Deks => 0,
        }
    }

    /// An expired registration left its ops' membership when its lease ended, which nobody was told; the sweep
    /// that deletes it publishes the change.
    fn sweep_registrations(&mut self, batch: NonZeroU32, now: Ts) -> u64 {
        let swept = self.membership.sweep(now, batch);
        for registration in &swept {
            for op in &registration.ops {
                self.notifications.publish(
                    &Channel::Membership,
                    &Event::MembershipChanged { op: op.clone() },
                );
            }
        }
        count(swept.len())
    }
}

/// How many records a sweep of `batch` may delete.
pub(super) fn batch_size(batch: NonZeroU32) -> usize {
    usize::try_from(batch.get()).unwrap_or(usize::MAX)
}

/// The number of records a sweep deleted, as the Backend reports it.
pub(super) fn count(deleted: usize) -> u64 {
    u64::try_from(deleted).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "sweep_test.rs"]
mod sweep_test;
