use std::error::Error as _;
use std::future::ready;
use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;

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

// Expands to the one catalogue test the recording Backend can pass, the way an adapter's tests invoke the macro.
crate::run_conformance!(RecordingFactory; f1_now_is_monotonic_non_decreasing);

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
    assert_eq!(
        error.source().map(ToString::to_string),
        Some("cannot advance by 1ns: backend time has whole microseconds only".to_owned())
    );
}

#[test]
fn a_missing_notification_fails_a_conformance_test_saying_how_long_it_waited() {
    let error = ConformanceError::NoEvent {
        waited: Duration::from_secs(5),
    };

    assert_eq!(error.to_string(), "no notification arrived within 5s");
}

#[test]
fn an_ended_subscription_fails_a_conformance_test() {
    assert_eq!(
        ConformanceError::SubscriptionEnded.to_string(),
        "the subscription ended"
    );
}

#[test]
fn a_scenario_that_cannot_be_set_up_fails_saying_which_step() {
    let error = ConformanceError::Setup {
        what: "the responder claims the queued call",
    };

    assert_eq!(
        error.to_string(),
        "the scenario could not be set up: the responder claims the queued call"
    );
}
