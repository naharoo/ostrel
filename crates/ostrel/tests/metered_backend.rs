//! The conformance suite run against the metered Backend over the in-memory one: wrapping a Backend in what
//! measures it leaves every guarantee of the port as it was.

use std::sync::{Arc, Mutex, PoisonError};

use ostrel::node::metered_backend::MeteredBackend;
use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION};
use ostrel_backend::{BoxError, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_proto::identifiers::{CallId, NodeId};

/// Keeps the memory Backend each fixture wraps, so that a test can lose a call in it behind the metering: the
/// suite makes one Backend per factory.
struct MeteredMemoryBackendFactory {
    memory: Mutex<Option<&'static MemoryBackend>>,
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
        *self.memory.lock().unwrap_or_else(PoisonError::into_inner) = Some(memory);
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

    fn lose_call(
        &self,
        _backend: &MeteredBackend,
        call_id: &CallId,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let memory = *self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let lost = match memory {
            Some(memory) => memory.lose_call(call_id).map_err(BoxError::from),
            None => Err("no Backend was made".into()),
        };
        std::future::ready(lost)
    }
}

ostrel_backend::run_conformance!(MeteredMemoryBackendFactory {
    memory: Mutex::new(None)
});
