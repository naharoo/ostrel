//! Runs the Backend conformance suite against the in-memory Backend.

use std::sync::Arc;

use ostrel_backend::conformance::BackendFactory;
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_memory::MemoryBackend;

struct MemoryBackendFactory;

impl BackendFactory for MemoryBackendFactory {
    type Backend = MemoryBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<MemoryBackend, BoxError> {
        Ok(MemoryBackend::new(clock))
    }
}

ostrel_backend::run_conformance!(MemoryBackendFactory);
