use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::Mutex as TestMutex;
use std::time::Duration;

use ostrel_backend::conformance::call_every_method;
use ostrel_backend::types::{
    DedupRecordState, QuotaCheck, ResolveReason, ResolveTarget, Retention, RevisionWrite, Seq,
    StreamDirection, SweepKind, Target, Transition,
};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_proto::identifiers::{AttemptNumber, Branch, ContractPackage};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use super::*;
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

    fn sleep_until(&self, _until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(std::future::pending())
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
    let beyond_the_core_loop = ["put_dek", "dek"];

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
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            0,
            Duration::from_secs(30),
        )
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
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            1,
            Duration::ZERO,
        )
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
        counts: None,
        lease_ends_at: None,
    };
    backend
        .node_heartbeat(&node, Duration::from_micros(10))
        .await
        .unwrap();
    clock.advance(Duration::from_micros(10)).unwrap();
    backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            1,
            Duration::from_micros(5),
        )
        .await
        .unwrap();

    clock.advance(Duration::from_micros(4)).unwrap();
    let hidden = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            1,
            Duration::from_micros(5),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_micros(1)).unwrap();
    let reappeared = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::NodeLease,
            1,
            Duration::from_micros(5),
        )
        .await
        .unwrap();

    assert_eq!(hidden, Vec::new());
    assert_eq!(reappeared.len(), 1);
}

#[tokio::test]
async fn a_dispatch_to_the_unassigned_queue_is_applied() {
    let (backend, _clock) = manual_clock_backend();
    let call = new_call(&create(), ts(5_000));
    backend.admit(call.clone()).await.unwrap();
    let spec = DispatchSpec {
        target: Target::Unassigned {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            allowed_groups: None,
        },
        ..dispatch_to("default", ts(3_000))
    };

    let dispatched = backend.dispatch(&call.call_id, spec).await.unwrap();

    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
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
async fn resolving_the_stream_of_a_call_nobody_admitted_is_stale() {
    let (backend, _clock) = manual_clock_backend();

    let resolved = backend
        .resolve(Resolve {
            reason: ResolveReason::StreamIdle,
            target: ResolveTarget::Call(CallId::generate()),
            next: Next::Final,
        })
        .await;

    assert_eq!(resolved.unwrap(), Transition::Stale);
}

#[tokio::test]
async fn cancelling_by_a_key_nobody_claimed_finds_no_call() {
    let (backend, _clock) = manual_clock_backend();

    let cancelled = backend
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
        .unwrap();

    assert_eq!(cancelled, CancelResult::NotFound);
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
        matches!(&answer, Admission::Throttled { quota, .. } if quota == "per-client"),
        "{answer:?}"
    );
    assert_eq!(backend.call(&second.call_id).await.unwrap(), None);
}

fn streaming_call(idle_timeout_ms: u64, result_retention_ms: u64) -> NewCall {
    let mut call = new_call(&create(), ts(5_000));
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    let policy = call.record.policy.as_mut().unwrap();
    policy.result_retention_ms = result_retention_ms;
    policy.stream = Some(policy_snapshot::Stream {
        window_items: 8,
        window_bytes: 4096,
        max_item_bytes: 1024,
        max_items: None,
        idle_timeout_ms,
        validate_items: true,
    });
    call
}

fn up(call: &NewCall) -> StreamRef {
    StreamRef {
        call_id: call.call_id,
        direction: StreamDirection::Up,
    }
}

fn item(seq: u64, text: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: bytes::Bytes::from_static(text.as_bytes()),
    }
}

fn cancel_of(call: &NewCall) -> (CallSelector, CancelRequest) {
    (
        CallSelector::CallId(call.call_id),
        CancelRequest {
            reason: "stop".to_owned(),
            by: "client-a".to_owned(),
        },
    )
}

#[tokio::test]
async fn a_read_trims_the_entries_before_its_seq_and_the_last_entry_stays_a_duplicate() {
    let (backend, _clock) = manual_clock_backend();
    let call = streaming_call(30_000, 1_000_000);
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 4, 100).await.unwrap();
    for (seq, text) in [(1, "a"), (2, "b"), (3, "c"), (4, "d")] {
        backend.append(&up(&call), item(seq, text)).await.unwrap();
    }
    let state = backend.stream_state(&up(&call)).await.unwrap();

    assert_eq!(
        backend.read(&up(&call), 3, 10).await.unwrap(),
        vec![item(3, "c"), item(4, "d")]
    );
    assert_eq!(
        backend.read(&up(&call), 1, 10).await.unwrap(),
        vec![item(3, "c"), item(4, "d")],
        "what a read passed is trimmed"
    );
    assert_eq!(
        backend.read(&up(&call), 5, 10).await.unwrap(),
        Vec::new(),
        "a read past the last entry trims every entry"
    );
    assert_eq!(
        backend.append(&up(&call), item(4, "d")).await.unwrap(),
        AppendResult::Duplicate,
        "the last entry is a duplicate though it was trimmed"
    );
    assert_eq!(
        backend.append(&up(&call), item(4, "other")).await.unwrap(),
        AppendResult::SeqConflict,
        "and another payload of its seq is a conflict"
    );
    assert_eq!(
        backend.stream_state(&up(&call)).await.unwrap(),
        state,
        "trimming changes no count"
    );
}

#[tokio::test]
async fn the_channels_of_a_call_that_is_gone_are_swept_at_once_and_its_state_is_invalid() {
    let (backend, _clock) = manual_clock_backend();
    let call = streaming_call(30_000, 0);
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 1, 10).await.unwrap();
    backend.append(&up(&call), item(1, "a")).await.unwrap();
    let (selector, request) = cancel_of(&call);
    backend.cancel(selector, request).await.unwrap();

    assert_eq!(backend.call(&call.call_id).await.unwrap(), None);
    assert!(
        matches!(
            backend.stream_state(&up(&call)).await,
            Err(BackendError::Invalid { .. })
        ),
        "a call that is gone has no channel to read"
    );
    assert_eq!(
        backend.sweep(SweepKind::Streams, 10).await.unwrap(),
        1,
        "the channel of a call nobody can read any more is deleted at once, not a minute after"
    );
    assert_eq!(backend.sweep(SweepKind::Streams, 10).await.unwrap(), 0);
}

#[tokio::test]
async fn a_policy_without_an_idle_timeout_gives_an_append_no_idle_entry() {
    let (backend, clock) = manual_clock_backend();
    let call = streaming_call(0, 1_000_000);
    backend.admit(call.clone()).await.unwrap();
    backend.grant(&up(&call), 1, 10).await.unwrap();

    assert_eq!(
        backend.append(&up(&call), item(1, "a")).await.unwrap(),
        AppendResult::Ok
    );

    clock.advance(Duration::from_hours(24)).unwrap();
    assert_eq!(
        backend
            .claim_expired(
                ClaimId::generate(),
                ExpiryKind::StreamIdle,
                10,
                Duration::from_secs(30)
            )
            .await
            .unwrap(),
        Vec::new(),
        "a call with no idle timeout never goes idle"
    );
}

#[tokio::test]
async fn a_revision_sweep_keeps_the_count_and_the_age_the_backend_was_given() {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let backend = MemoryBackend::new(Arc::<ManualClock>::clone(&clock)).with_retention(Retention {
        revisions: NonZeroU32::MIN,
        revision_age: Duration::from_micros(500),
        ..Retention::default()
    });
    let orders: ContractPackage = "acme.orders.v1".parse().unwrap();
    for (seq, content) in [(0, "one"), (1, "two")] {
        backend
            .put_revision(revision_write(&orders, content), Seq::from(seq))
            .await
            .unwrap();
        clock.advance(Duration::from_micros(100)).unwrap();
    }

    assert_eq!(backend.sweep(SweepKind::Revisions, 10).await.unwrap(), 0);
    clock.advance(Duration::from_micros(400)).unwrap();
    assert_eq!(backend.sweep(SweepKind::Revisions, 10).await.unwrap(), 1);
    assert_eq!(backend.revisions(&orders).await.unwrap().len(), 1);
}

fn revision_write(package: &ContractPackage, content: &'static str) -> RevisionWrite {
    let digest = if content == "one" { "1" } else { "2" };
    RevisionWrite {
        package: package.clone(),
        content_hash: format!("sha256:{digest:0>64}").parse().unwrap(),
        descriptor_set: bytes::Bytes::from_static(content.as_bytes()),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: String::new(),
    }
}
