use std::future::ready;
use std::sync::Arc;

use super::*;
use crate::conformance::recording_backend::RecordingBackend;
use crate::{BoxError, ManualClock};

struct InjectedClockFactory;

impl BackendFactory for InjectedClockFactory {
    type Backend = RecordingBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<RecordingBackend, BoxError>> + Send {
        ready(Ok(RecordingBackend::new(clock)))
    }
}

/// Creates Backends whose time stands still at the conformance start, whatever the injected clock says.
struct FrozenClockFactory;

impl BackendFactory for FrozenClockFactory {
    type Backend = RecordingBackend;

    fn create(
        &self,
        _clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<RecordingBackend, BoxError>> + Send {
        ready(Ok(RecordingBackend::new(Arc::new(ManualClock::new(
            conformance_start(),
        )))))
    }
}

#[tokio::test]
async fn f1_passes_for_a_backend_that_follows_the_injected_clock() {
    f1_now_is_monotonic_non_decreasing(&InjectedClockFactory)
        .await
        .unwrap();
}

#[tokio::test]
#[should_panic(expected = "backend time follows the injected clock")]
async fn f1_fails_for_a_backend_that_ignores_the_injected_clock() {
    f1_now_is_monotonic_non_decreasing(&FrozenClockFactory)
        .await
        .unwrap();
}
