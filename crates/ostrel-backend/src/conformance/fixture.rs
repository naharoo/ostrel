use std::sync::Arc;

use ostrel_values::Ts;

use super::{BackendFactory, ConformanceError, Faults, FaultyBackend};
use crate::{Backend, ManualClock};

/// What one conformance test runs against: a new Backend from the factory, wrapped for fault injection, and
/// the clock that is its time.
pub struct ConformanceFixture<B> {
    backend: FaultyBackend<B>,
    clock: Arc<ManualClock>,
}

impl<B: Backend> ConformanceFixture<B> {
    pub async fn new<F>(factory: &F) -> Result<Self, ConformanceError>
    where
        F: BackendFactory<Backend = B>,
    {
        let clock = Arc::new(ManualClock::new(conformance_start()));
        Self::around(factory.create(Arc::clone(&clock)).await, clock, factory)
    }

    /// Like [`Self::new`], with a Backend whose storage was never set up.
    pub async fn unmigrated<F>(factory: &F) -> Result<Self, ConformanceError>
    where
        F: BackendFactory<Backend = B>,
    {
        let clock = Arc::new(ManualClock::new(conformance_start()));
        Self::around(
            factory.create_unmigrated(Arc::clone(&clock)).await,
            clock,
            factory,
        )
    }

    fn around<F: BackendFactory<Backend = B>>(
        created: Result<B, crate::BoxError>,
        clock: Arc<ManualClock>,
        factory: &F,
    ) -> Result<Self, ConformanceError> {
        let backend = created.map_err(|source| ConformanceError::Factory { source })?;
        let backend = FaultyBackend::new(backend);
        if factory.clocks_apart() {
            backend.faults().follow_stamped_times();
        }
        Ok(Self { backend, clock })
    }

    pub fn backend(&self) -> &FaultyBackend<B> {
        &self.backend
    }

    pub fn clock(&self) -> &ManualClock {
        &self.clock
    }

    pub fn faults(&self) -> &Faults {
        self.backend.faults()
    }
}

/// Where every fixture clock starts: 2026-01-01T00:00:00Z. A fixed, realistic time keeps tests deterministic
/// and away from the zero timestamp.
#[expect(
    clippy::expect_used,
    reason = "a fixed time in 2026 is within the backend time range"
)]
pub fn conformance_start() -> Ts {
    Ts::try_from(1_767_225_600_000_000).expect("2026-01-01T00:00:00Z is a valid backend time")
}

#[cfg(test)]
#[path = "fixture_test.rs"]
mod fixture_test;
