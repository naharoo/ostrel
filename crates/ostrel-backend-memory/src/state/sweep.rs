use std::num::NonZeroU32;

use ostrel_backend::BackendError;
use ostrel_backend::types::{Channel, Event, SweepKind};
use ostrel_proto::identifiers::Ts;

use super::State;
use crate::error::{MemoryBackendError, UnsupportedFeature};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SweepError {
    #[error("sweeping needs {feature}, which the memory backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
}

impl From<SweepError> for BackendError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::Unsupported { feature } => {
                MemoryBackendError::Unsupported { feature }.into()
            }
        }
    }
}

impl State {
    /// Deletes up to `batch` records of `kind` that have expired by `now`; how many it deleted. Deleting is only
    /// an optimisation, as every read already treats an expired record as absent.
    ///
    /// The in-memory Backend never holds stream channels, as it refuses the calls that would create them, and does not store DEKs or audit events yet, so those kinds have nothing to delete. Revision retention is a registry setting it is never given, so it refuses to sweep revisions.
    pub(crate) fn sweep(
        &mut self,
        kind: SweepKind,
        batch: NonZeroU32,
        now: Ts,
    ) -> Result<u64, SweepError> {
        match kind {
            SweepKind::Calls => Ok(self.calls.sweep(now, batch)),
            SweepKind::Results => Ok(self.calls.sweep_results(now, batch)),
            SweepKind::Registrations => Ok(self.sweep_registrations(batch, now)),
            SweepKind::Nodes => Ok(self.nodes.sweep(now, batch)),
            SweepKind::Revisions => Err(SweepError::Unsupported {
                feature: UnsupportedFeature::RevisionRetention,
            }),
            SweepKind::Dedup => Ok(self.dedup.sweep(now, batch)),
            SweepKind::Quotas => {
                let calls = &self.calls;
                Ok(self
                    .quotas
                    .sweep(now, batch, |call_id| calls.holds_slot(call_id, now)))
            }
            SweepKind::Streams | SweepKind::Deks | SweepKind::Audit => Ok(0),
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
