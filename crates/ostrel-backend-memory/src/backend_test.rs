use std::collections::VecDeque;
use std::sync::Mutex as TestMutex;
use std::time::Duration;

use ostrel_backend::conformance::call_every_method;
use ostrel_backend::{BackendError, ManualClock};

use super::*;

/// Replays scripted readings, standing in for a host clock that steps back.
struct ScriptedClock {
    readings: TestMutex<VecDeque<Ts>>,
}

impl ScriptedClock {
    fn new(readings: &[i64]) -> Self {
        Self {
            readings: TestMutex::new(readings.iter().map(|micros| ts(*micros)).collect()),
        }
    }
}

impl Clock for ScriptedClock {
    fn now(&self) -> Ts {
        self.readings.lock().unwrap().pop_front().unwrap()
    }
}

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn manual_clock_backend() -> (MemoryBackend, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    (MemoryBackend::new(Arc::clone(&clock)), clock)
}

fn not_implemented_method(error: &BackendError) -> Option<&'static str> {
    let BackendError::Internal { source } = error else {
        return None;
    };
    match source.downcast_ref::<MemoryBackendError>()? {
        MemoryBackendError::NotImplemented { method } => Some(method),
        MemoryBackendError::StatePoisoned => None,
    }
}

#[test]
fn declares_a_volatile_single_node_backend_with_notifications_and_without_native_expiry() {
    let (backend, _clock) = manual_clock_backend();

    assert_eq!(
        backend.capabilities(),
        &Capabilities {
            native_expiry: false,
            notifications: true,
            durable: false,
            multi_node: false,
            max_value_bytes: u64::MAX,
        }
    );
}

#[tokio::test]
async fn now_is_the_clock_time() {
    let (backend, _clock) = manual_clock_backend();

    assert_eq!(backend.now().await.unwrap(), ts(1_000));
}

#[tokio::test]
async fn now_follows_the_clock_forward() {
    let (backend, clock) = manual_clock_backend();
    backend.now().await.unwrap();

    clock.advance(Duration::from_micros(5)).unwrap();

    assert_eq!(backend.now().await.unwrap(), ts(1_005));
}

#[tokio::test]
async fn now_never_goes_back_when_the_clock_does() {
    let backend = MemoryBackend::new(Arc::new(ScriptedClock::new(&[10, 5, 12])));

    let readings = [
        backend.now().await.unwrap(),
        backend.now().await.unwrap(),
        backend.now().await.unwrap(),
    ];

    assert_eq!(readings, [ts(10), ts(10), ts(12)]);
}

#[tokio::test]
async fn every_method_not_implemented_yet_fails_as_an_internal_error_naming_it() {
    let (backend, _clock) = manual_clock_backend();
    let implemented = ["now"];

    let called = call_every_method(&backend).await;

    for call in called
        .iter()
        .filter(|call| !implemented.contains(&call.method))
    {
        let error = call.result.as_ref().unwrap_err();
        assert_eq!(
            not_implemented_method(error),
            Some(call.method),
            "{error:?}"
        );
    }
    assert_eq!(called.len() - implemented.len(), 41);
}

#[tokio::test]
async fn a_panic_while_holding_the_state_fails_later_methods_as_internal_errors() {
    let (backend, _clock) = manual_clock_backend();
    let backend = Arc::new(backend);
    let panicking = Arc::clone(&backend);
    std::thread::spawn(move || {
        let _held = panicking.state.lock();
        panic!("a transition panicked while holding the state");
    })
    .join()
    .unwrap_err();

    let error = backend.now().await.unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert!(matches!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(MemoryBackendError::StatePoisoned)
    ));
}
