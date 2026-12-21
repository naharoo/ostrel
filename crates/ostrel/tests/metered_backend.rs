//! The conformance suite run against the metered Backend over the in-memory one: wrapping a Backend in what
//! measures it leaves every guarantee of the port as it was.

use std::sync::{Arc, Mutex, PoisonError};

use ostrel::node::metered_backend::MeteredBackend;
use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{Backend as _, BoxError, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::NodeId;

/// Keeps every memory Backend the factory wrapped, so that a test can lose a call in the one that holds it behind
/// the metering, whatever the number of Backends the test made.
struct MeteredMemoryBackendFactory {
    memories: Mutex<Vec<&'static MemoryBackend>>,
}

impl BackendFactory for MeteredMemoryBackendFactory {
    type Backend = MeteredBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<MeteredBackend, BoxError>> + Send {
        let memory: &'static MemoryBackend = Box::leak(Box::new(
            MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>)
                .with_retention(CONFORMANCE_RETENTION),
        ));
        self.memories
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(memory);
        async move {
            let node_clock: &'static NodeClock = Box::leak(Box::new(
                NodeClock::sync(clock as Arc<dyn Clock>, memory).await?,
            ));
            let metrics = Arc::new(Metrics::new(
                NodeId::generate(),
                true,
                &BuildInfo {
                    version: "test",
                    protocol: "test",
                },
            ));
            Ok(MeteredBackend::new(memory, node_clock, metrics))
        }
    }

    async fn lose_call(&self, _backend: &MeteredBackend, call_id: &CallId) -> Result<(), BoxError> {
        let memories = self
            .memories
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for memory in memories {
            if memory.call(call_id).await?.is_some() {
                return memory.lose_call(call_id).map_err(BoxError::from);
            }
        }
        Err("no Backend the factory made holds the call".into())
    }

    fn forget_status_facts(
        &self,
        _backend: &MeteredBackend,
        _call_id: &CallId,
        _facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(Ok(()))
    }
}

ostrel_backend::run_conformance!(MeteredMemoryBackendFactory {
    memories: Mutex::new(Vec::new())
});
