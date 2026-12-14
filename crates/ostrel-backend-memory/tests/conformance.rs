//! Runs the Backend conformance suite against the in-memory Backend.

use std::future::ready;
use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION};
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_memory::MemoryBackend;

struct MemoryBackendFactory;

impl BackendFactory for MemoryBackendFactory {
    type Backend = MemoryBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<MemoryBackend, BoxError>> + Send {
        ready(Ok(
            MemoryBackend::new(clock).with_retention(CONFORMANCE_RETENTION),
        ))
    }
}

ostrel_backend::run_conformance!(MemoryBackendFactory);
