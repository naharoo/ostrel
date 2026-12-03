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
    (MemoryBackend::new(Arc::<ManualClock>::clone(&clock)), clock)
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
async fn takes_any_clock_behind_the_clock_port() {
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new(ts(1_000)));

    let backend = MemoryBackend::new(clock);

    assert_eq!(backend.now().await.unwrap(), ts(1_000));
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
async fn only_the_methods_not_implemented_yet_fail_as_internal_errors_naming_them() {
    let (backend, _clock) = manual_clock_backend();
    let implemented = [
        "now",
        "layout_version",
        "migrate",
        "put_revision",
        "delete_contract",
        "contracts",
        "revision",
        "revisions",
        "node_heartbeat",
        "node_leave",
        "nodes",
        "register",
        "renew",
        "deregister",
        "members",
        "registrations",
        "claim_expired",
        "subscribe",
    ];

    let called = call_every_method(&backend).await;

    for call in &called {
        let not_implemented = call.result.as_ref().err().and_then(not_implemented_method);
        let expected = (!implemented.contains(&call.method)).then_some(call.method);
        assert_eq!(not_implemented, expected, "{call:?}");
    }
    assert_eq!(called.len() - implemented.len(), 24);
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

#[tokio::test]
async fn claiming_a_batch_of_no_expired_entries_is_an_invalid_argument() {
    let (backend, _clock) = manual_clock_backend();

    let error = backend
        .claim_expired(ExpiryKind::NodeLease, 0, Duration::from_secs(30))
        .await
        .unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a claim of expired entries needs a batch of at least one"),
        "{error:?}"
    );
}

#[tokio::test]
async fn claiming_expired_entries_for_no_time_is_an_invalid_argument() {
    let (backend, _clock) = manual_clock_backend();

    let error = backend
        .claim_expired(ExpiryKind::NodeLease, 1, Duration::ZERO)
        .await
        .unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a ttl must be longer than zero"),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_claimed_node_lease_reappears_once_its_claim_ends() {
    let (backend, clock) = manual_clock_backend();
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: ts(1_000),
    };
    backend
        .node_heartbeat(&node, Duration::from_micros(10))
        .await
        .unwrap();
    clock.advance(Duration::from_micros(10)).unwrap();
    backend
        .claim_expired(ExpiryKind::NodeLease, 1, Duration::from_micros(5))
        .await
        .unwrap();

    clock.advance(Duration::from_micros(4)).unwrap();
    let hidden = backend
        .claim_expired(ExpiryKind::NodeLease, 1, Duration::from_micros(5))
        .await
        .unwrap();
    clock.advance(Duration::from_micros(1)).unwrap();
    let reappeared = backend
        .claim_expired(ExpiryKind::NodeLease, 1, Duration::from_micros(5))
        .await
        .unwrap();

    assert_eq!(hidden, Vec::new());
    assert_eq!(reappeared.len(), 1);
}
