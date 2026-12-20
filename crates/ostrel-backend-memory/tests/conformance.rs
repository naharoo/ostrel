//! Runs the Backend conformance suite against the in-memory Backend.

use std::future::ready;
use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::CallId;

struct MemoryBackendFactory;

impl BackendFactory for MemoryBackendFactory {
    type Backend = MemoryBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<MemoryBackend, BoxError>> + Send {
        ready(Ok(
            MemoryBackend::new(clock).with_retention(CONFORMANCE_RETENTION)
        ))
    }

    fn lose_call(
        &self,
        backend: &MemoryBackend,
        call_id: &CallId,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(backend.lose_call(call_id).map_err(BoxError::from))
    }

    fn forget_status_facts(
        &self,
        _backend: &MemoryBackend,
        _call_id: &CallId,
        _facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        ready(Ok(()))
    }
}

ostrel_backend::run_conformance!(MemoryBackendFactory);
