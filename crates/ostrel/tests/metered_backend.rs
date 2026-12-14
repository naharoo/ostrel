//! The conformance suite run against the metered Backend over the in-memory one: wrapping a Backend in what
//! measures it leaves every guarantee of the port as it was.

use std::sync::Arc;

use ostrel::node::metered_backend::MeteredBackend;
use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION};
use ostrel_backend::{BoxError, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_proto::identifiers::NodeId;

struct MeteredMemoryBackendFactory;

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
}

ostrel_backend::run_conformance!(MeteredMemoryBackendFactory);
