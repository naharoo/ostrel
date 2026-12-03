use std::error::Error as _;
use std::future::ready;
use std::sync::Arc;
use std::time::Duration;

use ostrel_proto::identifiers::Ts;

use super::*;
use crate::conformance::recording_backend::RecordingBackend;
use crate::{BoxError, ManualClock, ManualClockError};

struct RecordingFactory;

impl BackendFactory for RecordingFactory {
    type Backend = RecordingBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<RecordingBackend, BoxError>> + Send {
        ready(Ok(RecordingBackend::new(clock)))
    }
}

// Expands to the catalogue's tests run against the recording Backend, the way an adapter's tests invoke it.
crate::run_conformance!(RecordingFactory);

#[test]
fn a_backend_error_fails_a_conformance_test_with_that_error() {
    let error = ConformanceError::from(BackendError::Invalid {
        detail: "bad".to_owned(),
    });

    assert_eq!(
        error.to_string(),
        "backend rejected the request as invalid: bad"
    );
}

#[test]
fn a_clock_error_fails_a_conformance_test_with_that_error() {
    let clock_error = ManualClockError::Backwards {
        current: Ts::try_from(2).unwrap(),
        requested: Ts::try_from(1).unwrap(),
    };

    let error = ConformanceError::from(clock_error);

    assert_eq!(error.to_string(), clock_error.to_string());
}

#[test]
fn a_factory_error_keeps_its_cause() {
    let error = ConformanceError::Factory {
        source: Box::new(ManualClockError::NotWholeMicroseconds {
            by: Duration::from_nanos(1),
        }),
    };

    assert_eq!(error.to_string(), "the backend factory failed");
    assert!(error.source().is_some());
}
