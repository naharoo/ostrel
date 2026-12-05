use std::collections::VecDeque;
use std::sync::Mutex as TestMutex;
use std::time::Duration;

use std::collections::HashMap;

use ostrel_backend::conformance::call_every_method;
use ostrel_backend::types::{DedupRecordState, QuotaCheck, ResolveReason, ResolveTarget, Target};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_proto::identifiers::{AttemptNumber, Branch};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;

use super::*;
use crate::UnsupportedFeature;
use crate::state::test_support::{
    DEDUP_KEY, DEDUP_SCOPE, create, dispatch_to, idempotent_call, new_call,
};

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
        MemoryBackendError::Unsupported { .. } | MemoryBackendError::StatePoisoned => None,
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
async fn only_the_methods_beyond_the_core_loop_fail_as_not_implemented_naming_them() {
    let (backend, _clock) = manual_clock_backend();
    let beyond_the_core_loop = [
        "wait",
        "grant",
        "stream_state",
        "append",
        "read",
        "put_dek",
        "dek",
        "append_audit",
        "audit",
    ];

    let not_implemented: Vec<&str> = call_every_method(&backend)
        .await
        .iter()
        .filter_map(|call| call.result.as_ref().err().and_then(not_implemented_method))
        .collect();

    assert_eq!(not_implemented, beyond_the_core_loop);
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

fn unsupported_feature(error: &BackendError) -> Option<UnsupportedFeature> {
    let BackendError::Internal { source } = error else {
        return None;
    };
    match source.downcast_ref::<MemoryBackendError>()? {
        MemoryBackendError::Unsupported { feature } => Some(*feature),
        MemoryBackendError::NotImplemented { .. } | MemoryBackendError::StatePoisoned => None,
    }
}

#[tokio::test]
async fn admitting_a_call_beyond_the_core_loop_fails_naming_the_unsupported_feature() {
    let (backend, _clock) = manual_clock_backend();
    let call = || new_call(&create(), ts(5_000));
    let with_policy = |change: fn(&mut ostrel_proto::ostrel::internal::v1::PolicySnapshot)| {
        let mut call = call();
        change(call.record.policy.as_mut().unwrap());
        call
    };
    let beyond = [
        (
            with_policy(|policy| {
                policy.group_max_in_flight = Some(GroupLimits {
                    default_limit: None,
                    per_group: HashMap::from([("default".to_owned(), 1)]),
                });
            }),
            UnsupportedFeature::GroupMaxInFlight,
        ),
        (
            with_policy(|policy| policy.dispatch = Dispatch::Broadcast.into()),
            UnsupportedFeature::Broadcast,
        ),
    ];

    for (call, feature) in beyond {
        let error = backend.admit(call.clone()).await.unwrap_err();

        assert_eq!(unsupported_feature(&error), Some(feature), "{error:?}");
        assert_eq!(backend.call(&call.call_id).await.unwrap(), None);
    }
}

#[tokio::test]
async fn dispatching_beyond_the_core_loop_fails_naming_the_unsupported_feature() {
    let (backend, _clock) = manual_clock_backend();
    let call = new_call(&create(), ts(5_000));
    backend.admit(call.clone()).await.unwrap();
    let beyond = [
        (
            DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
                },
                ..dispatch_to("default", ts(3_000))
            },
            UnsupportedFeature::UnassignedQueue,
        ),
        (
            DispatchSpec {
                avoid_session: Some(SessionId::try_from("s0").unwrap()),
                ..dispatch_to("default", ts(3_000))
            },
            UnsupportedFeature::AvoidSession,
        ),
    ];

    for (spec, feature) in beyond {
        let error = backend.dispatch(&call.call_id, spec).await.unwrap_err();

        assert_eq!(unsupported_feature(&error), Some(feature), "{error:?}");
    }
}

#[tokio::test]
async fn sweeping_a_batch_of_no_records_is_an_invalid_argument() {
    let (backend, _clock) = manual_clock_backend();

    let error = backend.sweep(SweepKind::Calls, 0).await.unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a sweep needs a batch of at least one"),
        "{error:?}"
    );
}

#[tokio::test]
async fn sweeping_revisions_fails_naming_revision_retention() {
    let (backend, _clock) = manual_clock_backend();

    let error = backend.sweep(SweepKind::Revisions, 10).await.unwrap_err();

    assert_eq!(
        unsupported_feature(&error),
        Some(UnsupportedFeature::RevisionRetention)
    );
}

#[tokio::test]
async fn a_completed_call_is_read_at_backend_time_and_absent_once_expired() {
    let (backend, clock) = manual_clock_backend();
    let call = new_call(&create(), ts(5_000));
    backend.admit(call.clone()).await.unwrap();
    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .unwrap();
    let expires_at = backend
        .call(&call.call_id)
        .await
        .unwrap()
        .and_then(|record| record.expires_at)
        .unwrap();

    clock.set(expires_at).unwrap();

    assert_eq!(backend.call(&call.call_id).await.unwrap(), None);
    assert_eq!(backend.result(&call.call_id).await.unwrap(), None);
}

#[tokio::test]
async fn completing_resolving_and_cancelling_beyond_the_core_loop_fail_naming_the_unsupported_feature()
 {
    let (backend, _clock) = manual_clock_backend();
    let call_id = CallId::generate();
    let attempt_ref = AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    let retried = backend
        .complete(
            &attempt_ref,
            AttemptResult::Cancelled,
            Next::RetryAt(ts(2_000)),
        )
        .await
        .unwrap_err();
    let waited = backend
        .resolve(Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(call_id),
            next: Next::Final,
        })
        .await
        .unwrap_err();
    let by_key = backend
        .cancel(
            CallSelector::IdempotencyKey {
                op: create(),
                scope: "client-a".to_owned(),
                key: "order-42".to_owned(),
            },
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .unwrap_err();

    assert_eq!(
        unsupported_feature(&retried),
        Some(UnsupportedFeature::Retries)
    );
    assert_eq!(
        unsupported_feature(&waited),
        Some(UnsupportedFeature::Waiting)
    );
    assert_eq!(
        unsupported_feature(&by_key),
        Some(UnsupportedFeature::Dedup)
    );
}

#[tokio::test]
async fn an_unusable_progress_lease_is_an_invalid_argument() {
    let (backend, _clock) = manual_clock_backend();

    let error = backend
        .progress(&[AttemptProgress {
            attempt_ref: AttemptRef {
                call_id: CallId::generate(),
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            },
            session_id: SessionId::try_from("s1").unwrap(),
            node_id: NodeId::generate(),
            lease_ttl: Duration::ZERO,
            progress: None,
        }])
        .await
        .unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a ttl must be longer than zero"),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_dedup_record_is_read_by_its_op_scope_and_key() {
    let (backend, _clock) = manual_clock_backend();
    let call = idempotent_call(&create(), ts(5_000_000), 1);
    backend.admit(call.clone()).await.unwrap();

    let found = backend
        .dedup_record(&create(), DEDUP_SCOPE, DEDUP_KEY)
        .await
        .unwrap();
    let other_key = backend
        .dedup_record(&create(), DEDUP_SCOPE, "order-18")
        .await
        .unwrap();

    assert_eq!(
        found.map(|record| (record.call_id, record.state)),
        Some((call.call_id, DedupRecordState::InFlight))
    );
    assert_eq!(other_key, None);
}

#[tokio::test]
async fn an_admit_over_its_quota_is_throttled_and_makes_no_call() {
    let (backend, _clock) = manual_clock_backend();
    let quotas = || {
        vec![QuotaCheck::Rate {
            name: "per-client".to_owned(),
            key_hash: [4; 32],
            rate_per_second: 1.0,
            burst: 1,
        }]
    };
    let first = NewCall {
        quotas: quotas(),
        ..new_call(&create(), ts(5_000))
    };
    let second = NewCall {
        quotas: quotas(),
        ..new_call(&create(), ts(5_000))
    };
    backend.admit(first).await.unwrap();

    let answer = backend.admit(second.clone()).await.unwrap();

    assert!(
        matches!(&answer, ostrel_backend::types::Admission::Throttled { quota, .. } if quota == "per-client"),
        "{answer:?}"
    );
    assert_eq!(backend.call(&second.call_id).await.unwrap(), None);
}
