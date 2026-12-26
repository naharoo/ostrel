//! The fake Backend refuses every method the core's use cases do not need, loudly.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AppErrorBlob, AppendResult, AttemptProgress, AttemptResult, AttemptState,
    AuditEvent, AuditFilter, BranchRecord, CallFilter, CallSelector, CallState, CallSummary,
    CancelRequest, CancelResult, Capabilities, Channel, ClaimContinuation, ClaimId, ClaimRequest,
    Claimed, ClusterCounts, CollectRule, Completion, Cursor, DedupRecordState, DedupSpec,
    DispatchSpec, DispatchedClaim, Event, ExpiryKind, ExpirySubject, GroupInfo, Invocation,
    LeaseState, LedTo, Made, NewCall, Next, NodeInfo, NotClaimed, Page, Paged, QuotaCheck,
    RegFilter, RegRenewal, Registration, RegistrationInfo, Resolve, ResolveReason, ResolveTarget,
    RevisionNumber, RevisionWrite, SamplerLease, Seq, SessionId, StateFilter, StreamDirection,
    StreamItem, StreamRef, StreamState, SweepKind, Target, Transition, WrappedDek, quota_key_hash,
};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, Progress, TraceContext,
};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::{DekId, NodeId, Ts};

use super::{
    AdmitGate, AdmitReply, CompleteReply, FailingMethod, FakeBackend, FakeCall, TransitionReply,
    continuation_after, unclaimed,
};
use crate::test_support::reported;
use crate::test_support::{
    BACKEND_AHEAD, LOCAL_START_MICROS, ORDERS_CONTRACT, asking_node, backend_clock, event_now,
    next_event, orders_revision,
};

fn call_id() -> CallId {
    CallId::generate()
}

fn session_id() -> SessionId {
    SessionId::try_from("session-1").unwrap()
}

/// Backend time as the fake's clock reads it.
fn backend_now() -> Ts {
    backend_clock().now()
}

fn attempt_ref() -> AttemptRef {
    AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    }
}

fn page() -> Page {
    Page {
        after: None,
        limit: NonZeroU32::MIN,
    }
}

/// Asserts that the fake refuses the method loudly.
macro_rules! refuses {
    ($backend:expr, $method:ident ( $($argument:expr),* $(,)? ) ) => {{
        let refused = $backend.$method($($argument),*).await;
        assert!(
            matches!(refused, Err(BackendError::Internal { .. })),
            "{} must be refused",
            stringify!($method)
        );
    }};
}

#[tokio::test]
async fn every_method_the_fake_does_not_implement_is_refused() {
    let backend = FakeBackend::new(backend_clock());
    let package: ContractPackage = "acme.orders.v1".parse().unwrap();
    let write = RevisionWrite {
        package: package.clone(),
        content_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
            .parse()
            .unwrap(),
        descriptor_set: Bytes::new(),
        pushed_by: "orders-team".to_owned(),
        forced: false,
        change_summary: String::new(),
    };
    refuses!(backend, layout_version());
    refuses!(backend, migrate(1));
    refuses!(backend, put_revision(write, Seq::ZERO));
    refuses!(
        backend,
        delete_contract(&package, Seq::ZERO, &BTreeSet::new())
    );
    refuses!(backend, put_dek(WrappedDek::default()));
    refuses!(backend, dek(&DekId::generate()));
    refuses!(backend, audit(AuditFilter::default(), page()));
}

#[tokio::test]
async fn the_fake_names_the_method_it_refuses() {
    let backend = FakeBackend::new(backend_clock());

    let refused = backend.layout_version().await;

    assert!(
        matches!(
            &refused,
            Err(BackendError::Internal { source })
                if source.to_string().contains("layout_version")
        ),
        "{refused:?}"
    );
}

/// A node as its heartbeat reports it.
fn node_info() -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: "0.1.0".to_owned(),
        started_at: Ts::UNIX_EPOCH,
        counts: None,
        lease_ends_at: None,
    }
}

#[tokio::test]
async fn the_fake_lists_a_node_that_heartbeated_until_its_lease_runs_out() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let node = node_info();

    backend
        .node_heartbeat(&node, Duration::from_secs(15))
        .await
        .unwrap();

    assert_eq!(backend.nodes().await.unwrap(), vec![node.clone()]);
    clock.advance(Duration::from_secs(15)).unwrap();
    assert_eq!(backend.nodes().await.unwrap(), Vec::new());
}

#[tokio::test]
async fn the_fake_moves_the_lease_of_a_node_that_heartbeats_again() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let node = node_info();
    let ttl = Duration::from_secs(15);
    backend.node_heartbeat(&node, ttl).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();

    backend.node_heartbeat(&node, ttl).await.unwrap();

    let (_, due_at) = backend
        .expiry_entry(ExpiryKind::NodeLease, &ExpirySubject::Node(node.node_id))
        .expect("a node that heartbeated has a lease");
    assert_eq!(
        due_at.unix_micros(),
        clock.now().unix_micros() + 15_000_000,
        "the lease runs from the last heartbeat"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_heartbeat_whose_lease_leaves_the_backend_time_range() {
    let backend = FakeBackend::new(backend_clock());

    let refused = backend.node_heartbeat(&node_info(), Duration::MAX).await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_brings_the_lease_of_a_node_that_left_forward() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let node = node_info();
    backend
        .node_heartbeat(&node, Duration::from_secs(15))
        .await
        .unwrap();

    backend.node_leave(&node.node_id).await.unwrap();

    assert_eq!(backend.nodes().await.unwrap(), Vec::new());
    let (_, due_at) = backend
        .expiry_entry(ExpiryKind::NodeLease, &ExpirySubject::Node(node.node_id))
        .expect("the lease of a node that left is still claimable");
    assert_eq!(due_at, clock.now());
}

#[tokio::test]
async fn the_fake_lets_a_node_that_never_heartbeated_leave() {
    let backend = FakeBackend::new(backend_clock());

    backend.node_leave(&NodeId::generate()).await.unwrap();

    assert_eq!(backend.nodes().await.unwrap(), Vec::new());
}

#[tokio::test]
async fn the_fake_fails_the_heartbeats_and_the_acknowledgements_a_test_makes_fail() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::NodeHeartbeat, 1);
    backend.fail(FailingMethod::AckExpired, 1);

    let heartbeat = backend
        .node_heartbeat(&node_info(), Duration::from_secs(15))
        .await;
    let acknowledgement = backend
        .ack_expired(ExpiryKind::NodeLease, &unclaimed(), &[])
        .await;

    assert!(
        matches!(heartbeat, Err(BackendError::NotExecuted { .. })),
        "{heartbeat:?}"
    );
    assert!(
        matches!(acknowledgement, Err(BackendError::NotExecuted { .. })),
        "{acknowledgement:?}"
    );
    assert!(
        backend
            .node_heartbeat(&node_info(), Duration::from_secs(15))
            .await
            .is_ok(),
        "only the failures a test asked for"
    );
}

#[test]
fn the_fake_declares_its_capabilities() {
    let backend = FakeBackend::new(backend_clock());

    assert_eq!(
        backend.capabilities(),
        &Capabilities {
            native_expiry: false,
            notifications: false,
            durable: false,
            multi_node: false,
            max_value_bytes: 1024 * 1024,
        }
    );
}

/// A call the fake accepts, as the admission builds it.
fn admitted_call() -> NewCall {
    let call_id = call_id();
    NewCall {
        forwarded_token: None,
        call_id,
        op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: "acme.orders.v1.Orders/Create".to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 1,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                result_retention_ms: 3_600_000,
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: Ts::UNIX_EPOCH,
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

#[tokio::test]
async fn the_fake_admits_a_call_once_and_replays_the_admission() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();

    let first = backend.admit(call.clone()).await.unwrap();
    let replay = backend.admit(call.clone()).await.unwrap();

    assert_eq!(
        first,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New
        }
    );
    assert_eq!(
        replay,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        }
    );
    assert_eq!(backend.admitted().len(), 1);
}

#[tokio::test]
async fn a_held_admission_writes_nothing_until_its_gate_is_released_and_then_answers_as_scripted() {
    let backend = FakeBackend::new(backend_clock());
    let gate = Arc::new(AdmitGate::default());
    backend.script_admits([AdmitReply::Held {
        gate: Arc::clone(&gate),
        then: Box::new(AdmitReply::Apply),
    }]);
    let call = admitted_call();

    let (answer, written_while_held) = tokio::join!(backend.admit(call.clone()), async {
        gate.entered().await;
        let written = backend.admitted().len();
        gate.release();
        written
    });

    assert_eq!(written_while_held, 0);
    assert_eq!(
        answer.unwrap(),
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New
        }
    );
    assert_eq!(backend.admitted().len(), 1);
}

#[tokio::test]
async fn a_held_admission_answers_what_was_scripted_for_after_the_hold() {
    let backend = FakeBackend::new(backend_clock());
    let gate = Arc::new(AdmitGate::default());
    let refused = Admission::Throttled {
        quota: "q".to_owned(),
        retry_after: Duration::from_secs(1),
    };
    backend.script_admits([AdmitReply::Held {
        gate: Arc::clone(&gate),
        then: Box::new(AdmitReply::Answer(refused.clone())),
    }]);

    let (answer, ()) = tokio::join!(backend.admit(admitted_call()), async {
        gate.entered().await;
        gate.release();
    });

    assert_eq!(answer.unwrap(), refused);
    assert_eq!(backend.admitted().len(), 0);
}

#[tokio::test]
async fn a_held_read_of_a_call_answers_what_it_read_before_the_hold() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();
    backend.admit(call.clone()).await.unwrap();
    let gate = backend.hold_next_call_read();

    let (read, ()) = tokio::join!(backend.call(&call.call_id), async {
        gate.entered().await;
        backend
            .cancel(
                CallSelector::CallId(call.call_id),
                CancelRequest {
                    reason: "stop".to_owned(),
                    by: "client".to_owned(),
                },
            )
            .await
            .unwrap();
        gate.release();
    });
    let after = backend.call(&call.call_id).await.unwrap().unwrap();

    assert_eq!(read.unwrap().unwrap().state, CallState::Admitted);
    assert_eq!(after.state, CallState::Completed);
}

#[tokio::test]
async fn a_held_wait_applies_only_after_the_hold_is_released() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();
    backend.admit(call.clone()).await.unwrap();
    let gate = backend.hold_next_wait();
    let until = Ts::try_from(5_000_000).unwrap();

    let (waited, during) = tokio::join!(backend.wait_one(&call.call_id, until, None), async {
        gate.entered().await;
        let during = backend.state_of(&call.call_id);
        gate.release();
        during
    });

    assert!(matches!(waited.unwrap(), Transition::Applied(_)));
    assert_eq!(during, Some(CallState::Admitted));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Waiting));
}

#[tokio::test(start_paused = true)]
async fn a_delayed_admission_answers_after_its_delay_on_the_runtime_clock() {
    let backend = FakeBackend::new(backend_clock());
    backend.script_admits([AdmitReply::After {
        delay: Duration::from_millis(80),
        then: Box::new(AdmitReply::Apply),
    }]);
    let started = tokio::time::Instant::now();

    let answer = backend.admit(admitted_call()).await.unwrap();

    assert!(matches!(
        answer,
        Admission::Admitted {
            made: Made::New,
            ..
        }
    ));
    assert_eq!(started.elapsed(), Duration::from_millis(80));
}

#[tokio::test]
async fn the_fake_admits_calls_that_carry_quotas_and_keeps_them_without_enforcing_them() {
    let backend = FakeBackend::new(backend_clock());
    let quotas = vec![
        QuotaCheck::Concurrency {
            name: "per-client".to_owned(),
            key_hash: quota_key_hash("per-client", "orders-app"),
            max_in_flight: 1,
        },
        QuotaCheck::Rate {
            name: "per-tenant".to_owned(),
            key_hash: quota_key_hash("per-tenant", "acme"),
            rate_per_second: 1.0,
            burst: 1,
        },
    ];
    let first = NewCall {
        quotas: quotas.clone(),
        ..admitted_call()
    };
    let second = NewCall {
        quotas: quotas.clone(),
        ..admitted_call()
    };

    let answers = [
        backend.admit(first.clone()).await.unwrap(),
        backend.admit(second.clone()).await.unwrap(),
    ];

    assert_eq!(
        answers,
        [
            Admission::Admitted {
                call_id: first.call_id,
                made: Made::New
            },
            Admission::Admitted {
                call_id: second.call_id,
                made: Made::New
            },
        ]
    );
    assert_eq!(
        backend
            .admitted()
            .iter()
            .map(|(call, _)| call.quotas.clone())
            .collect::<Vec<_>>(),
        vec![quotas.clone(), quotas]
    );
}

#[tokio::test]
async fn the_fake_fails_the_node_reads_a_test_makes_fail_and_then_lists_the_nodes_again() {
    let backend = FakeBackend::new(backend_clock());
    backend
        .node_heartbeat(&node_info(), Duration::from_hours(1))
        .await
        .unwrap();
    backend.fail(FailingMethod::Nodes, 1);

    let failed = backend.nodes().await;
    let listed = backend.nodes().await.unwrap();

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(listed.len(), 1);
}

#[tokio::test]
async fn the_fake_refuses_a_call_id_another_call_was_admitted_for() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();
    backend.admit(call.clone()).await.unwrap();

    let reused = backend
        .admit(NewCall {
            deadline: Ts::try_from(1_000_000).unwrap(),
            ..call
        })
        .await;

    assert!(
        matches!(reused, Err(BackendError::Conflict { .. })),
        "{reused:?}"
    );
    assert_eq!(backend.admitted().len(), 1);
}

#[tokio::test]
async fn the_fake_refuses_a_call_its_record_contradicts() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();
    let other_call_id = call_id();
    let contradictions = [
        (
            "a record naming another call",
            CallRecordInit {
                call_id: other_call_id.to_string(),
                ..call.record.clone()
            },
        ),
        (
            "a record naming another op",
            CallRecordInit {
                op_id: "acme.orders.v1.Orders/Ship".to_owned(),
                ..call.record.clone()
            },
        ),
        (
            "a record of revision 0",
            CallRecordInit {
                revision: 0,
                ..call.record.clone()
            },
        ),
        (
            "a record without an exchange pattern",
            CallRecordInit {
                exchange_pattern: 0,
                ..call.record.clone()
            },
        ),
        (
            "a record without a policy snapshot",
            CallRecordInit {
                policy: None,
                ..call.record.clone()
            },
        ),
        (
            "a policy snapshot without a dispatch",
            CallRecordInit {
                policy: Some(PolicySnapshot::default()),
                ..call.record.clone()
            },
        ),
        (
            "a policy snapshot with a zero attempt timeout",
            CallRecordInit {
                policy: Some(PolicySnapshot {
                    dispatch: Dispatch::Unicast.into(),
                    attempt_timeout_ms: Some(0),
                    ..PolicySnapshot::default()
                }),
                ..call.record.clone()
            },
        ),
        (
            "a policy snapshot with a zero progress interval",
            CallRecordInit {
                policy: Some(PolicySnapshot {
                    dispatch: Dispatch::Unicast.into(),
                    progress_interval_ms: Some(0),
                    ..PolicySnapshot::default()
                }),
                ..call.record.clone()
            },
        ),
    ];

    for (what, record) in contradictions {
        let refused = backend
            .admit(NewCall {
                record,
                ..call.clone()
            })
            .await;

        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {refused:?}"
        );
    }
    assert_eq!(backend.admitted(), Vec::new());
}

#[tokio::test]
async fn the_fake_refuses_a_call_with_a_dispatch_grace_of_no_microsecond() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();

    let refused = backend
        .admit(NewCall {
            dispatch_grace: Duration::ZERO,
            ..call
        })
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

/// A call the fake accepts whose deadline is an hour after its admission.
fn dispatchable_call() -> NewCall {
    let call = admitted_call();
    NewCall {
        deadline: Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).unwrap(),
        ..call
    }
}

fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().unwrap(),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

fn spec(group: &str, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: group.parse().unwrap(),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: None,
    }
}

fn no_responders() -> Outcome {
    Outcome {
        code: OutcomeCode::NoResponders.into(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn the_fake_answers_the_membership_a_test_sets() {
    let backend = FakeBackend::new(backend_clock());
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    let other: OpId = "acme.orders.v1.Orders/Ship".parse().unwrap();
    backend.set_members(&op, vec![group("eu", 2, 7)]);

    assert_eq!(
        backend.members(&op, &asking_node()).await.unwrap(),
        vec![group("eu", 2, 7)]
    );
    assert_eq!(
        backend.members(&other, &asking_node()).await.unwrap(),
        Vec::new()
    );
}

#[tokio::test]
async fn the_fake_answers_the_memberships_a_test_scripts_one_per_read_before_the_one_it_set() {
    let backend = FakeBackend::new(backend_clock());
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    backend.set_members(&op, vec![group("eu", 2, 7)]);
    backend.script_members([vec![group("us", 1, 1)], Vec::new()]);

    assert_eq!(
        backend.members(&op, &asking_node()).await.unwrap(),
        vec![group("us", 1, 1)]
    );
    assert_eq!(
        backend.members(&op, &asking_node()).await.unwrap(),
        Vec::new()
    );
    assert_eq!(
        backend.members(&op, &asking_node()).await.unwrap(),
        vec![group("eu", 2, 7)]
    );
}

#[tokio::test]
async fn the_fake_fails_the_membership_reads_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    backend.set_members(&op, vec![group("eu", 2, 7)]);
    backend.fail(FailingMethod::Members, 1);

    let failed = backend.members(&op, &asking_node()).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        backend.members(&op, &asking_node()).await.unwrap(),
        vec![group("eu", 2, 7)]
    );
}

#[tokio::test]
async fn the_fake_fails_the_registration_listings_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());

    backend.fail(FailingMethod::Registrations, 1);
    let failed = backend.registrations(RegFilter::default(), page()).await;
    let listed = backend.registrations(RegFilter::default(), page()).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(listed.unwrap().items, Vec::new());
}

#[tokio::test]
async fn the_fake_queues_an_admitted_call_and_drops_its_dispatch_watchdog() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let expires_at = Ts::try_from(LOCAL_START_MICROS + 10_000_000).unwrap();

    let applied = backend
        .dispatch(&call.call_id, spec("eu", expires_at))
        .await
        .unwrap();

    assert!(matches!(applied, Transition::Applied(_)));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id)),
        None
    );
    let queued = backend.expiry_entry(
        ExpiryKind::Queue,
        &ExpirySubject::Attempt(AttemptRef {
            call_id: call.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        }),
    );
    assert_eq!(queued.map(|(_, due_at)| due_at), Some(expires_at));
}

#[tokio::test]
async fn the_fake_arms_the_dispatch_watchdog_at_the_dispatch_grace() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();

    backend.admit(call.clone()).await.unwrap();

    let admitted_at =
        Ts::try_from(LOCAL_START_MICROS + i64::try_from(BACKEND_AHEAD.as_micros()).unwrap())
            .unwrap();
    let watchdog = backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id));
    assert_eq!(
        watchdog.map(|(_, due_at)| due_at.unix_micros()),
        Some(admitted_at.unix_micros() + 5_000_000)
    );
    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::CallDeadline, &ExpirySubject::Call(call.call_id))
            .map(|(_, due_at)| due_at),
        Some(call.deadline)
    );
}

#[tokio::test]
async fn the_fake_dispatches_a_call_only_while_it_is_admitted() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let expires_at = Ts::try_from(LOCAL_START_MICROS + 10_000_000).unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", expires_at))
        .await
        .unwrap();

    let again = backend
        .dispatch(&call.call_id, spec("eu", expires_at))
        .await
        .unwrap();
    let unknown = backend
        .dispatch(&call_id(), spec("eu", expires_at))
        .await
        .unwrap();

    assert_eq!(again, Transition::Stale);
    assert_eq!(unknown, Transition::Stale);
}

#[tokio::test]
async fn the_fake_refuses_a_dispatch_to_anything_but_a_group_or_the_unassigned_queue_of_a_unicast_call()
 {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let refused = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: crate::test_support::branch_targets(vec!["eu".parse().unwrap()]),
                },
                ..spec("eu", call.deadline)
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "{refused:?}"
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

#[tokio::test]
async fn the_fake_refuses_a_broadcast_dispatch_with_a_collect_rule_of_a_unicast_call() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let refused = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: crate::test_support::branch_targets(vec!["eu".parse().unwrap()]),
                },
                collect: Some(CollectRule::All),
                ..spec("eu", call.deadline)
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "{refused:?}"
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
    assert_eq!(
        backend.take_calls().last(),
        Some(&FakeCall::Refused(
            "dispatch of a Broadcast to a call that is not one"
        ))
    );
}

#[tokio::test]
async fn the_fake_completes_a_call_whose_attempt_failed_before_any_claim() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let applied = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::Final,
        })
        .await
        .unwrap();

    assert!(matches!(applied, Transition::Applied(_)));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
    assert_eq!(backend.outcome_of(&call.call_id), Some(no_responders()));
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id)),
        None
    );
    assert_eq!(
        backend.expiry_entry(ExpiryKind::CallDeadline, &ExpirySubject::Call(call.call_id)),
        None
    );
}

fn unclaimed_failure(call_id: CallId, attempt: u32, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: no_responders(),
        },
        target: ResolveTarget::Unclaimed {
            call_id,
            attempt: AttemptNumber::try_from(attempt).unwrap(),
        },
        next,
    }
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_failure_of_an_attempt_that_is_not_the_current_one() {
    let time = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&time));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();
    backend
        .resolve(unclaimed_failure(call.call_id, 1, Next::RetryAt(retry_at)))
        .await
        .unwrap();

    for attempt in [1, 3] {
        for next in [Next::Final, Next::RetryAt(retry_at)] {
            assert_eq!(
                backend
                    .resolve(unclaimed_failure(call.call_id, attempt, next))
                    .await
                    .unwrap(),
                Transition::Stale,
                "attempt {attempt} while the current one is 2"
            );
        }
    }

    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Backoff));
    time.advance(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        backend
            .resolve(unclaimed_failure(call.call_id, 2, Next::Final))
            .await
            .unwrap(),
        Transition::Applied(_)
    ));
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_failure_at_or_after_the_deadline() {
    for past_deadline in [0, 1_000_000] {
        let time = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&time));
        let call = dispatchable_call();
        backend.admit(call.clone()).await.unwrap();
        let until_deadline =
            u64::try_from(call.deadline.unix_micros() - backend_now().unix_micros()).unwrap()
                + past_deadline;
        time.advance(Duration::from_micros(until_deadline)).unwrap();

        assert_eq!(
            backend
                .resolve(unclaimed_failure(call.call_id, 1, Next::Final))
                .await
                .unwrap(),
            Transition::Stale,
            "{past_deadline} µs past the deadline"
        );
        assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
    }
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_failure_of_a_queued_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();

    assert_eq!(
        backend
            .resolve(unclaimed_failure(call.call_id, 1, Next::Final))
            .await
            .unwrap(),
        Transition::Stale
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_failure_of_an_attempt_that_is_not_live() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let answered = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Attempt(AttemptRef {
                call_id: call.call_id,
                ..attempt_ref()
            }),
            next: Next::Final,
        })
        .await;

    assert_eq!(answered.unwrap(), Transition::Stale);
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

async fn claimed_unicast(backend: &FakeBackend) -> (NewCall, AttemptRef) {
    let (call, registration) = queued(backend, "eu").await;
    backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            4,
        ))
        .await
        .unwrap();
    let attempt = AttemptRef {
        call_id: call.call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    (call, attempt)
}

fn failing(outcome: Outcome, target: ResolveTarget) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail { outcome },
        target,
        next: Next::Final,
    }
}

#[tokio::test]
async fn the_fake_ends_a_live_attempt_and_its_call_with_a_failure_that_names_the_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = claimed_unicast(&backend).await;

    let ended = backend
        .resolve(failing(no_responders(), ResolveTarget::Attempt(attempt)))
        .await;

    assert!(matches!(ended, Ok(Transition::Applied(_))), "{ended:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
    assert_eq!(
        backend
            .outcome_of(&call.call_id)
            .map(|outcome| outcome.code()),
        Some(no_responders().code())
    );
    assert_eq!(
        backend
            .attempt_of(&call.call_id)
            .map(|attempt| attempt.ended_at.is_some()),
        Some(true),
        "the attempt ended with its call"
    );
}

#[tokio::test]
async fn the_fake_does_not_complete_a_call_with_a_live_attempt_on_a_failure_that_names_the_call() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = claimed_unicast(&backend).await;

    let answered = backend
        .resolve(failing(no_responders(), ResolveTarget::Call(call.call_id)))
        .await;

    assert!(
        matches!(answered, Ok(Transition::Applied(_))),
        "{answered:?}"
    );
    assert_eq!(
        backend.state_of(&call.call_id),
        Some(CallState::Running),
        "the call waits for its attempt, which is live"
    );
    assert_eq!(backend.outcome_of(&call.call_id), None);
    assert_eq!(
        backend
            .attempt_of(&call.call_id)
            .map(|attempt| attempt.stopping.is_some()),
        Some(true),
        "the live attempt is told to stop"
    );

    let ended = backend
        .resolve(failing(no_responders(), ResolveTarget::Attempt(attempt)))
        .await;

    assert!(matches!(ended, Ok(Transition::Applied(_))), "{ended:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
}

#[tokio::test]
async fn the_fake_ends_a_call_with_a_failure_that_names_the_call() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let ended = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Call(call.call_id),
            next: Next::Final,
        })
        .await;

    assert!(matches!(ended, Ok(Transition::Applied(_))), "{ended:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
    assert_eq!(backend.outcome_of(&call.call_id), Some(no_responders()));
}

fn call_of(client_id: &str, tenant: &str) -> NewCall {
    let mut call = dispatchable_call();
    call.record.client_id = client_id.to_owned();
    call.record.tenant = tenant.to_owned();
    call
}

fn ids(listed: &Paged<CallSummary>) -> Vec<CallId> {
    listed.items.iter().map(|summary| summary.call_id).collect()
}

fn page_of(after: Option<CallId>, limit: u32) -> Page {
    Page {
        after: after.map(|call_id| Cursor::try_from(call_id.to_string()).unwrap()),
        limit: NonZeroU32::new(limit).unwrap(),
    }
}

#[tokio::test]
async fn the_fake_pages_its_listing_of_calls_by_call_id() {
    let backend = FakeBackend::new(backend_clock());
    let mut admitted = Vec::new();
    for _ in 0..5 {
        let call = dispatchable_call();
        backend.admit(call.clone()).await.unwrap();
        admitted.push(call.call_id);
    }
    admitted.sort_by_key(ToString::to_string);

    let first = backend
        .calls(CallFilter::default(), page_of(None, 2))
        .await
        .unwrap();
    let second = backend
        .calls(CallFilter::default(), page_of(Some(admitted[1]), 2))
        .await
        .unwrap();
    let last = backend
        .calls(CallFilter::default(), page_of(Some(admitted[3]), 2))
        .await
        .unwrap();

    assert_eq!(
        (ids(&first), first.next),
        (
            admitted[..2].to_vec(),
            Some(Cursor::try_from(admitted[1].to_string()).unwrap())
        )
    );
    assert_eq!(
        (ids(&second), second.next),
        (
            admitted[2..4].to_vec(),
            Some(Cursor::try_from(admitted[3].to_string()).unwrap())
        )
    );
    assert_eq!((ids(&last), last.next), (admitted[4..].to_vec(), None));
    let exactly_full = backend
        .calls(CallFilter::default(), page_of(Some(admitted[0]), 4))
        .await
        .unwrap();
    assert_eq!(
        (ids(&exactly_full), exactly_full.next),
        (admitted[1..].to_vec(), None),
        "a page that holds the last call has no next page"
    );
}

#[tokio::test]
async fn the_fake_lists_the_calls_of_the_client_and_the_tenant_a_filter_names() {
    let backend = FakeBackend::new(backend_clock());
    let mine = call_of("client-a", "tenant-a");
    let other_client = call_of("client-b", "tenant-a");
    let other_tenant = call_of("client-a", "tenant-b");
    for call in [&mine, &other_client, &other_tenant] {
        backend.admit(call.clone()).await.unwrap();
    }
    let list = |client_id: Option<&str>, tenant: Option<&str>| {
        backend.calls(
            CallFilter {
                client_id: client_id.map(str::to_owned),
                tenant: tenant.map(str::to_owned),
                ..CallFilter::default()
            },
            page_of(None, 10),
        )
    };

    assert_eq!(
        ids(&list(Some("client-a"), Some("tenant-a")).await.unwrap()),
        vec![mine.call_id]
    );
    assert_eq!(
        ids(&list(Some("client-b"), None).await.unwrap()),
        vec![other_client.call_id]
    );
    assert_eq!(
        ids(&list(None, Some("tenant-b")).await.unwrap()),
        vec![other_tenant.call_id]
    );
}

#[tokio::test]
async fn the_fake_fails_a_listing_of_calls_as_never_sent_and_then_answers() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::Calls, 1);

    let failed = backend.calls(CallFilter::default(), page_of(None, 1)).await;
    let answered = backend.calls(CallFilter::default(), page_of(None, 1)).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(answered.is_ok());
}

#[tokio::test]
async fn the_fake_expires_a_queued_invocation_only_before_the_deadline() {
    let expiry = |call_id| Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: no_responders(),
        },
        target: ResolveTarget::Attempt(AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        }),
        next: Next::Final,
    };
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();

    let before = backend.resolve(expiry(call.call_id)).await.unwrap();
    clock.advance(Duration::from_secs(3_600)).unwrap();
    let after = backend.resolve(expiry(call.call_id)).await.unwrap();

    assert!(matches!(before, Transition::Applied(_)));
    assert_eq!(after, Transition::Stale);
}

#[tokio::test]
async fn the_fake_refuses_a_resolution_of_something_other_than_a_pre_claim_outcome() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let refusals = [
        (
            "an attempt that was lost",
            Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Call(call.call_id),
                next: Next::Final,
            },
        ),
        (
            "a continuation that stops an attempt",
            Resolve {
                reason: ResolveReason::Fail {
                    outcome: no_responders(),
                },
                target: ResolveTarget::Unclaimed {
                    call_id: call.call_id,
                    attempt: AttemptNumber::FIRST,
                },
                next: Next::StopAndRetryAt(call.deadline),
            },
        ),
        (
            "a pre-claim failure of a branch",
            Resolve {
                reason: ResolveReason::Fail {
                    outcome: no_responders(),
                },
                target: ResolveTarget::Branch {
                    call_id: call.call_id,
                    branch: Branch::Unicast,
                    attempt: AttemptNumber::FIRST,
                },
                next: Next::Final,
            },
        ),
    ];

    for (what, resolve) in refusals {
        let refused = backend.resolve(resolve).await;

        assert!(
            matches!(refused, Err(BackendError::Internal { .. })),
            "{what}: {refused:?}"
        );
    }
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

/// How long the claims of these tests hide an entry for.
const CLAIM_TTL: Duration = Duration::from_secs(30);

/// The result retention of the test calls, after which a terminal call is swept.
const RESULT_RETENTION: Duration = Duration::from_secs(3600);

/// A call the fake completed, with everything it keeps for the parties waiting on it.
async fn completed(backend: &FakeBackend) -> NewCall {
    let (call, attempt) = running(backend).await;
    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();
    call
}

#[tokio::test]
async fn the_fake_keeps_a_completed_call_for_its_result_retention() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let completed_at = clock.now();
    let call = completed(&backend).await;

    let record = backend
        .call(&call.call_id)
        .await
        .unwrap()
        .expect("the completed call still has a record");

    assert_eq!(
        record.expires_at.map(Ts::unix_micros),
        Some(completed_at.unix_micros() + 3_600_000_000),
    );
}

#[tokio::test]
async fn the_fake_sweeps_a_terminal_call_and_its_result_once_the_retention_has_passed() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = completed(&backend).await;

    let before = backend.sweep(SweepKind::Calls, 10).await.unwrap();
    clock.advance(RESULT_RETENTION).unwrap();
    let results = backend.sweep(SweepKind::Results, 10).await.unwrap();
    let calls = backend.sweep(SweepKind::Calls, 10).await.unwrap();
    let again = backend.sweep(SweepKind::Calls, 10).await.unwrap();

    assert_eq!(before, 0, "a call within its retention is kept");
    assert_eq!(results, 1);
    assert_eq!(calls, 1);
    assert_eq!(again, 0, "sweeping is idempotent");
    assert_eq!(backend.call(&call.call_id).await.unwrap(), None);
    assert_eq!(backend.result(&call.call_id).await.unwrap(), None);
}

#[tokio::test]
async fn the_fake_sweeps_at_most_a_batch_of_records() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    for _ in 0..2 {
        let call = dispatchable_call();
        backend.admit(call.clone()).await.unwrap();
        backend
            .resolve(Resolve {
                reason: ResolveReason::Fail {
                    outcome: no_responders(),
                },
                target: ResolveTarget::Unclaimed {
                    call_id: call.call_id,
                    attempt: AttemptNumber::FIRST,
                },
                next: Next::Final,
            })
            .await
            .unwrap();
    }
    clock.advance(RESULT_RETENTION).unwrap();

    let first = backend.sweep(SweepKind::Calls, 1).await.unwrap();
    let second = backend.sweep(SweepKind::Calls, 1).await.unwrap();

    assert_eq!((first, second), (1, 1));
}

#[tokio::test]
async fn the_fake_announces_the_membership_a_swept_registration_changed() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();

    let live = backend.sweep(SweepKind::Registrations, 10).await.unwrap();
    clock.advance(LEASE_TTL).unwrap();
    let expired = backend.sweep(SweepKind::Registrations, 10).await.unwrap();

    assert_eq!(live, 0);
    assert_eq!(expired, 1);
    assert_eq!(backend.registration(&registration.reg_id), None);
    assert_eq!(
        backend.published(),
        vec![(
            Channel::Membership,
            Event::MembershipChanged { op: create() }
        )],
        "the group lost the registration when its lease ended, which nobody was told"
    );
}

#[tokio::test]
async fn the_fake_sweeps_a_node_whose_lease_ran_out() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let node = node_info();
    backend
        .node_heartbeat(&node, Duration::from_secs(15))
        .await
        .unwrap();

    let live = backend.sweep(SweepKind::Nodes, 10).await.unwrap();
    clock.advance(Duration::from_secs(15)).unwrap();
    let dead = backend.sweep(SweepKind::Nodes, 10).await.unwrap();

    assert_eq!(live, 0);
    assert_eq!(dead, 1);
}

#[tokio::test]
async fn a_sweep_of_a_fake_that_holds_no_record_of_a_family_deletes_nothing() {
    let backend = FakeBackend::new(backend_clock());

    for kind in [
        SweepKind::Dedup,
        SweepKind::Streams,
        SweepKind::Deks,
        SweepKind::Audit,
        SweepKind::Quotas,
    ] {
        assert_eq!(backend.sweep(kind, 10).await.unwrap(), 0, "{kind:?}");
    }
}

#[tokio::test]
async fn the_fake_sweeps_no_revision_and_refuses_a_sweep_of_no_record() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::Sweep, 1);

    let failed = backend.sweep(SweepKind::Calls, 10).await;
    let revisions = backend.sweep(SweepKind::Revisions, 10).await;
    let batchless = backend.sweep(SweepKind::Calls, 0).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        revisions.unwrap(),
        0,
        "the fake keeps no revision to delete"
    );
    assert!(
        matches!(batchless, Err(BackendError::Invalid { .. })),
        "{batchless:?}"
    );
}

#[tokio::test]
async fn the_fake_claims_the_due_entries_of_one_kind_earliest_first() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let first = dispatchable_call();
    backend.admit(first.clone()).await.unwrap();
    clock.advance(Duration::from_secs(1)).unwrap();
    let second = dispatchable_call();
    backend.admit(second.clone()).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();

    let claimed = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(
        claimed
            .iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![
            ExpirySubject::Call(first.call_id),
            ExpirySubject::Call(second.call_id),
        ]
    );
    assert!(
        claimed
            .iter()
            .all(|entry| entry.kind() == ExpiryKind::Dispatch)
    );
}

#[tokio::test]
async fn the_fake_hides_a_claimed_entry_for_the_claim_ttl() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    let claimed = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    let while_hidden = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(CLAIM_TTL).unwrap();
    let after_the_claim_ttl = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
    assert_eq!(while_hidden, Vec::new());
    assert_eq!(
        after_the_claim_ttl, claimed,
        "an entry whose claimer never finished comes due again"
    );
}

#[tokio::test]
async fn the_fake_claims_at_most_a_batch_of_entries() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    backend.admit(dispatchable_call()).await.unwrap();
    backend.admit(dispatchable_call()).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();

    let claimed = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 1, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(claimed.len(), 1);
}

#[tokio::test]
async fn the_fake_claims_no_entry_that_is_not_due_and_none_of_another_kind() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    backend.admit(dispatchable_call()).await.unwrap();

    let dispatch = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    let queue = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(dispatch, Vec::new(), "the dispatch grace has not passed");
    assert_eq!(queue, Vec::new(), "no invocation was ever enqueued");
}

#[tokio::test]
async fn the_fake_refuses_a_claim_of_no_entry_and_one_that_cannot_be_hidden() {
    let backend = FakeBackend::new(backend_clock());

    let batchless = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 0, CLAIM_TTL)
        .await;
    let endless = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 1, Duration::MAX)
        .await;

    assert!(
        matches!(batchless, Err(BackendError::Invalid { .. })),
        "{batchless:?}"
    );
    assert!(
        matches!(endless, Err(BackendError::Invalid { .. })),
        "{endless:?}"
    );
}

#[tokio::test]
async fn the_fake_fails_the_claims_of_expired_entries_a_test_makes_fail() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::ClaimExpired, 1);

    let failed = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 1, CLAIM_TTL)
        .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 1, CLAIM_TTL)
            .await
            .is_ok()
    );
}

fn attempt_lost(attempt: &AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    }
}

#[tokio::test]
async fn the_fake_ends_an_attempt_whose_lease_ran_out_responder_lost() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running(&backend).await;
    clock.advance(LEASE_TTL).unwrap();

    let transition = backend.resolve(attempt_lost(&attempt)).await.unwrap();

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(
        backend.outcome_of(&call.call_id),
        Some(Outcome {
            code: OutcomeCode::ResponderLost.into(),
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: call.call_id.to_string(),
            ..Outcome::default()
        }),
        "whether the handler ran is not known"
    );
    assert_eq!(
        backend
            .attempt_of(&call.call_id)
            .expect("the call has an attempt")
            .outcome,
        Some(Outcome {
            code: OutcomeCode::ResponderLost.into(),
            executed: Executed::Unknown.into(),
            ..Outcome::default()
        }),
        "what the call knows about itself is not the attempt's"
    );
    assert_eq!(
        backend.expiry_entry(ExpiryKind::AttemptLease, &ExpirySubject::Attempt(attempt)),
        None,
        "the transition removes the entry itself"
    );
}

#[tokio::test]
async fn the_fake_completes_a_stopping_attempt_whose_lease_ran_out_with_the_pending_outcome() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "CALLER".to_owned(),
                by: "orders-app".to_owned(),
            },
        )
        .await
        .unwrap();
    clock.advance(LEASE_TTL).unwrap();

    let transition = backend.resolve(attempt_lost(&attempt)).await.unwrap();

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(
        backend
            .outcome_of(&call.call_id)
            .map(|outcome| outcome.code()),
        Some(OutcomeCode::Cancelled),
        "the first outcome decided for the call is the one every party gets"
    );
}

#[tokio::test]
async fn the_fake_keeps_an_attempt_whose_lease_has_not_run_out() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;

    let transition = backend.resolve(attempt_lost(&attempt)).await.unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
    assert!(
        backend
            .attempt_of(&call.call_id)
            .expect("the call has an attempt")
            .ended_at
            .is_none()
    );
}

#[tokio::test]
async fn the_fake_reports_the_lost_lease_of_an_attempt_it_does_not_hold_as_stale() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running(&backend).await;
    clock.advance(LEASE_TTL).unwrap();
    let another_attempt = AttemptRef {
        attempt: AttemptNumber::try_from(2).unwrap(),
        ..attempt.clone()
    };
    let broadcast_branch = AttemptRef {
        branch: "eu".parse().unwrap(),
        ..attempt
    };

    for unknown in [
        another_attempt,
        broadcast_branch,
        AttemptRef {
            call_id: call_id(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
    ] {
        let transition = backend.resolve(attempt_lost(&unknown)).await.unwrap();

        assert_eq!(transition, Transition::Stale, "{unknown:?}");
    }
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
}

#[tokio::test]
async fn the_fake_answers_the_transitions_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend.script_dispatches([TransitionReply::Stale, TransitionReply::NotExecuted]);
    backend.script_resolves([TransitionReply::Stale]);

    let stale = backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    let failed = backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await;
    let unresolved = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::Final,
        })
        .await
        .unwrap();

    assert_eq!(stale, Transition::Stale);
    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(unresolved, Transition::Stale);
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

#[tokio::test]
async fn the_fake_acknowledges_the_entries_a_reaper_names() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = with_a_minute(&clock);
    backend.admit(call.clone()).await.unwrap();
    let (watchdog, due_at) = backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id))
        .unwrap();
    clock.set(due_at).unwrap();
    let reaper = ClaimId::generate();
    backend
        .claim_expired(
            reaper.clone(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .unwrap();

    backend
        .ack_expired(
            ExpiryKind::CallDeadline,
            &reaper,
            std::slice::from_ref(&watchdog),
        )
        .await
        .unwrap();
    let kept = backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id));
    backend
        .ack_expired(ExpiryKind::Dispatch, &reaper, &[watchdog])
        .await
        .unwrap();

    assert!(kept.is_some(), "another kind's entry stays");
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id)),
        None
    );
}

#[tokio::test]
async fn the_fake_leaves_an_entry_nobody_claimed_when_it_is_acknowledged() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let (watchdog, due_at) = backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id))
        .unwrap();

    backend
        .ack_expired(ExpiryKind::Dispatch, &unclaimed(), &[watchdog])
        .await
        .unwrap();

    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id))
            .map(|(_, due)| due),
        Some(due_at),
        "no claim holds the entry, so no acknowledgement removes it, as on the adapters"
    );
}

#[tokio::test]
async fn the_fake_reads_the_record_of_a_call_it_admitted() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    let unknown = backend.call(&call_id()).await.unwrap();

    assert_eq!(record.init, call.record);
    assert_eq!(record.deadline, call.deadline);
    assert_eq!(record.state, CallState::Admitted);
    assert_eq!(record.branches.len(), 1);
    assert_eq!(record.branches[0].branch, Branch::Unicast);
    assert_eq!(record.branches[0].current_attempt, AttemptNumber::FIRST);
    assert_eq!(unknown, None);
}

#[tokio::test]
async fn the_fake_reads_the_revisions_it_stores() {
    let backend = FakeBackend::new(backend_clock());
    let revision = orders_revision(ORDERS_CONTRACT, 1);
    backend.store_revision(revision.clone());

    let stored = backend
        .revision(&revision.meta.package, revision.meta.revision)
        .await
        .unwrap();
    let unknown = backend
        .revision(&revision.meta.package, RevisionNumber::try_from(7).unwrap())
        .await
        .unwrap();

    assert_eq!(stored, Some(revision));
    assert_eq!(unknown, None);
}

#[tokio::test]
async fn the_fake_lists_the_metadata_of_the_revisions_it_stores_and_can_fail_the_listing() {
    let backend = FakeBackend::new(backend_clock());
    let (first, second) = (
        orders_revision(ORDERS_CONTRACT, 1),
        orders_revision(ORDERS_CONTRACT, 2),
    );
    backend.store_revision(first.clone());
    backend.store_revision(second.clone());
    let package = first.meta.package.clone();

    let listed = backend.revisions(&package).await.unwrap();
    let unknown = backend
        .revisions(&"acme.other.v1".parse().unwrap())
        .await
        .unwrap();
    backend.fail(FailingMethod::Revisions, 1);
    let failed = backend.revisions(&package).await;

    assert_eq!(listed, vec![first.meta, second.meta]);
    assert_eq!(unknown, Vec::new());
    assert!(matches!(failed, Err(BackendError::NotExecuted { .. })));
}

const LEASE_TTL: Duration = Duration::from_secs(30);

fn create() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

/// A registration of `ops` in `group` with `capacity`, bound to `session`.
fn registration(
    reg_id: RegId,
    session: &SessionId,
    group: &str,
    ops: Vec<OpId>,
    capacity: u32,
) -> Registration {
    Registration {
        reg_id,
        client_id: "orders-app".to_owned(),
        session_id: session.clone(),
        node_id: NodeId::generate(),
        group: group.parse().unwrap(),
        ops,
        capacity,
        labels: BTreeMap::new(),
        lease_ttl: LEASE_TTL,
        sdk: None,
    }
}

fn claim(reg_id: RegId, session: &SessionId, claim: &str, max: u32) -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::try_from(claim).unwrap(),
        reg_id,
        session_id: session.clone(),
        node_id: NodeId::generate(),
        max,
        lease_ttl: LEASE_TTL,
        continuation: None,
    }
}

/// A call queued in `group`, with the registration whose Session may claim it.
async fn queued(backend: &FakeBackend, group: &str) -> (NewCall, Registration) {
    let session = session_id();
    let registration = registration(RegId::generate(), &session, group, vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec(group, call.deadline))
        .await
        .unwrap();
    (call, registration)
}

#[tokio::test]
async fn the_fake_registers_a_registration_advertising_its_whole_capacity() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);

    let reg_id = backend.register(registration.clone()).await.unwrap();

    assert_eq!(reg_id, registration.reg_id);
    let (stored, credits, expires_at) = backend.registration(&reg_id).unwrap();
    assert_eq!(stored, registration);
    assert_eq!(credits, 4);
    assert_eq!(
        expires_at.unix_micros(),
        backend_now().unix_micros() + 30_000_000
    );
}

#[tokio::test]
async fn the_fake_rebinds_a_live_registration_and_keeps_its_advertised_credits() {
    let backend = FakeBackend::new(backend_clock());
    let reg_id = RegId::generate();
    let first = session_id();
    let second = SessionId::try_from("session-2").unwrap();
    backend
        .register(registration(reg_id, &first, "eu", vec![create()], 4))
        .await
        .unwrap();
    backend
        .renew(
            &first,
            &[RegRenewal {
                reg_id,
                advertised_credits: 1,
            }],
        )
        .await
        .unwrap();

    let rebound = registration(reg_id, &second, "eu", vec![create()], 8);
    backend.register(rebound.clone()).await.unwrap();

    let (stored, credits, _) = backend.registration(&reg_id).unwrap();
    assert_eq!(stored, rebound);
    assert_eq!(credits, 1);
}

#[tokio::test]
async fn the_fake_refuses_a_live_registration_redefined_with_another_group_or_other_ops() {
    let backend = FakeBackend::new(backend_clock());
    let reg_id = RegId::generate();
    let session = session_id();
    backend
        .register(registration(reg_id, &session, "eu", vec![create()], 4))
        .await
        .unwrap();

    let regrouped = backend
        .register(registration(reg_id, &session, "us", vec![create()], 4))
        .await;
    let reopped = backend
        .register(registration(
            reg_id,
            &session,
            "eu",
            vec!["acme.orders.v1.Orders/Lookup".parse().unwrap()],
            4,
        ))
        .await;

    assert!(
        matches!(regrouped, Err(BackendError::Conflict { .. })),
        "{regrouped:?}"
    );
    assert!(
        matches!(reopped, Err(BackendError::Conflict { .. })),
        "{reopped:?}"
    );
}

#[tokio::test]
async fn the_fake_refuses_another_clients_rebind_of_a_live_registration_and_changes_nothing() {
    let backend = FakeBackend::new(backend_clock());
    let reg_id = RegId::generate();
    let owners = session_id();
    let strangers = SessionId::try_from("session-2").unwrap();
    backend
        .register(registration(reg_id, &owners, "eu", vec![create()], 4))
        .await
        .unwrap();
    let before = backend.registration(&reg_id).unwrap();
    let taken = Registration {
        client_id: "billing-app".to_owned(),
        ..registration(reg_id, &strangers, "eu", vec![create()], 8)
    };

    let refused = backend.register(taken).await;

    assert!(
        matches!(refused, Err(BackendError::Conflict { .. })),
        "{refused:?}"
    );
    assert_eq!(backend.registration(&reg_id), Some(before));
}

#[tokio::test]
async fn the_fake_gives_a_registration_whose_lease_has_ended_to_whichever_client_registers_it() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let reg_id = RegId::generate();
    let owners = session_id();
    let strangers = SessionId::try_from("session-2").unwrap();
    backend
        .register(registration(reg_id, &owners, "eu", vec![create()], 4))
        .await
        .unwrap();
    clock.advance(LEASE_TTL).unwrap();
    let taken = Registration {
        client_id: "billing-app".to_owned(),
        ..registration(reg_id, &strangers, "eu", vec![create()], 8)
    };

    backend.register(taken.clone()).await.unwrap();

    let (stored, _, _) = backend.registration(&reg_id).unwrap();
    assert_eq!(stored, taken);
}

#[tokio::test]
async fn the_fake_refuses_a_registration_without_ops_or_with_a_repeated_op() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();

    let no_ops = backend
        .register(registration(
            RegId::generate(),
            &session,
            "eu",
            Vec::new(),
            4,
        ))
        .await;
    let repeated = backend
        .register(registration(
            RegId::generate(),
            &session,
            "eu",
            vec![create(), create()],
            4,
        ))
        .await;

    assert!(
        matches!(no_ops, Err(BackendError::Invalid { .. })),
        "{no_ops:?}"
    );
    assert!(
        matches!(repeated, Err(BackendError::Invalid { .. })),
        "{repeated:?}"
    );
}

#[tokio::test]
async fn the_fake_renews_only_the_registrations_the_renewing_session_holds() {
    let backend = FakeBackend::new(backend_clock());
    let held = RegId::generate();
    let foreign = RegId::generate();
    let session = session_id();
    let other = SessionId::try_from("session-2").unwrap();
    backend
        .register(registration(held, &session, "eu", vec![create()], 4))
        .await
        .unwrap();
    backend
        .register(registration(foreign, &other, "eu", vec![create()], 4))
        .await
        .unwrap();

    let leases = backend
        .renew(
            &session,
            &[
                RegRenewal {
                    reg_id: held,
                    advertised_credits: 2,
                },
                RegRenewal {
                    reg_id: foreign,
                    advertised_credits: 2,
                },
                RegRenewal {
                    reg_id: RegId::generate(),
                    advertised_credits: 2,
                },
            ],
        )
        .await
        .unwrap();

    let expires_at = Ts::try_from(backend_now().unix_micros() + 30_000_000).unwrap();
    assert_eq!(
        leases,
        vec![
            LeaseState::Ok { expires_at },
            LeaseState::Gone,
            LeaseState::Gone
        ]
    );
    assert_eq!(backend.registration(&held).unwrap().1, 2);
    assert_eq!(backend.registration(&foreign).unwrap().1, 4);
}

#[tokio::test]
async fn the_fake_makes_an_expired_registration_absent_to_every_read() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let reg_id = RegId::generate();
    let session = session_id();
    backend
        .register(registration(reg_id, &session, "eu", vec![create()], 4))
        .await
        .unwrap();

    clock.advance(LEASE_TTL).unwrap();

    assert_eq!(
        backend.members(&create(), &asking_node()).await.unwrap(),
        Vec::new()
    );
    assert_eq!(
        backend
            .renew(
                &session,
                &[RegRenewal {
                    reg_id,
                    advertised_credits: 2
                }]
            )
            .await
            .unwrap(),
        vec![LeaseState::Gone]
    );
}

#[tokio::test]
async fn the_fake_derives_the_membership_from_its_live_registrations() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let other = SessionId::try_from("session-2").unwrap();
    backend
        .register(registration(
            RegId::generate(),
            &session,
            "eu",
            vec![create()],
            4,
        ))
        .await
        .unwrap();
    backend
        .register(registration(
            RegId::generate(),
            &other,
            "eu",
            vec![create()],
            3,
        ))
        .await
        .unwrap();
    backend
        .register(registration(
            RegId::generate(),
            &other,
            "us",
            vec![create()],
            1,
        ))
        .await
        .unwrap();

    assert_eq!(
        backend.members(&create(), &asking_node()).await.unwrap(),
        vec![group("eu", 2, 7), group("us", 1, 1)]
    );
}

#[tokio::test]
async fn the_fake_forgets_a_deregistered_registration() {
    let backend = FakeBackend::new(backend_clock());
    let reg_id = RegId::generate();
    let session = session_id();
    backend
        .register(registration(reg_id, &session, "eu", vec![create()], 4))
        .await
        .unwrap();

    backend.deregister(&reg_id).await.unwrap();

    assert_eq!(backend.registration(&reg_id), None);
    assert_eq!(
        backend.members(&create(), &asking_node()).await.unwrap(),
        Vec::new()
    );
}

#[tokio::test]
async fn the_fake_claims_a_queued_invocation_of_the_registrations_group() {
    let backend = FakeBackend::new(backend_clock());
    let (call, registration) = queued(&backend, "eu").await;

    let invocations = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            4,
        ))
        .await
        .unwrap();

    let lease_expires_at = Ts::try_from(backend_now().unix_micros() + 30_000_000).unwrap();
    assert_eq!(
        invocations.invocations,
        vec![Invocation {
            forwarded_token: None,
            attempt_ref: AttemptRef {
                call_id: call.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            },
            op: call.op.clone(),
            revision: RevisionNumber::try_from(1).unwrap(),
            exchange_pattern: ExchangePattern::RequestResponse,
            deadline: call.deadline,
            idempotency_key: None,
            payload: Bytes::new(),
            metadata: Bytes::new(),
            forward: Bytes::new(),
            trace: TraceContext::default(),
            lease_expires_at,
            tenant: call.record.tenant.clone(),
            declared_errors: Vec::new(),
            progress_interval: None,
            attempt_deadline: None,
            attempt_span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN,),
            encrypt_payloads: false,
        }]
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
    assert_eq!(
        backend
            .attempt_of(&call.call_id)
            .map(|attempt| attempt.group),
        Some("eu".parse().unwrap())
    );
    let attempt = AttemptRef {
        call_id: call.call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone())),
        None
    );
    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::AttemptLease, &ExpirySubject::Attempt(attempt))
            .map(|(_, due_at)| due_at),
        Some(lease_expires_at)
    );
}

#[tokio::test]
async fn the_fake_replays_a_claim_by_its_claim_id() {
    let backend = FakeBackend::new(backend_clock());
    let (_, registration) = queued(&backend, "eu").await;
    let request = claim(registration.reg_id, &registration.session_id, "c-1", 4);

    let first = backend.claim_invocations(request.clone()).await.unwrap();
    let replay = backend.claim_invocations(request).await.unwrap();

    assert_eq!(first.invocations.len(), 1);
    assert_eq!(replay, first);
}

#[tokio::test]
async fn the_fake_refuses_a_continuation_with_text_after_its_position_and_writes_nothing() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, registration) = junk_ahead_of_one_claimable(&backend, &clock, 257).await;
    let first = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            2,
        ))
        .await
        .unwrap();
    let handed_out = first.continuation.expect("the first claim stopped");
    let extended = ClaimContinuation::try_from(format!("{handed_out}!")).unwrap();
    let sent = |continuation| ClaimRequest {
        continuation: Some(continuation),
        ..claim(registration.reg_id, &registration.session_id, "c-2", 2)
    };

    let refused = backend.claim_invocations(sent(extended)).await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
    assert!(
        backend.claim_invocations(sent(handed_out)).await.is_ok(),
        "the refused claim id is free"
    );
}

#[tokio::test]
async fn the_fake_answers_conflict_to_a_claim_id_sent_again_as_another_claim() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, registration) = junk_ahead_of_one_claimable(&backend, &clock, 257).await;
    let first = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            2,
        ))
        .await
        .unwrap();
    let carried = first.continuation.clone().expect("the first claim stopped");
    let sent = ClaimRequest {
        continuation: Some(carried.clone()),
        ..claim(registration.reg_id, &registration.session_id, "c-2", 2)
    };
    let answered = backend.claim_invocations(sent.clone()).await.unwrap();

    let another = [
        (
            "no continuation",
            ClaimRequest {
                continuation: None,
                ..sent.clone()
            },
        ),
        (
            "another continuation",
            ClaimRequest {
                continuation: Some(continuation_after(&registration.reg_id, CallId::generate())),
                ..sent.clone()
            },
        ),
        (
            "another max",
            ClaimRequest {
                max: 3,
                ..sent.clone()
            },
        ),
        (
            "another lease ttl",
            ClaimRequest {
                lease_ttl: LEASE_TTL + Duration::from_secs(1),
                ..sent.clone()
            },
        ),
    ];
    for (what, request) in another {
        let refused = backend.claim_invocations(request).await;
        assert!(
            matches!(refused, Err(BackendError::Conflict { .. })),
            "{what}: {refused:?}"
        );
    }
    assert_eq!(
        backend.claim_invocations(sent).await.unwrap(),
        answered,
        "the claim itself is still replayed"
    );
}

#[tokio::test]
async fn a_claim_the_fake_forgot_is_claimed_afresh_by_its_claim_id() {
    let backend = FakeBackend::new(backend_clock());
    let (_, registration) = queued(&backend, "eu").await;
    let request = claim(registration.reg_id, &registration.session_id, "c-1", 4);
    let first = backend.claim_invocations(request.clone()).await.unwrap();

    backend.forget_claim_replays();
    let again = backend.claim_invocations(request).await.unwrap();

    assert_eq!(first.invocations.len(), 1);
    assert_eq!(
        again,
        Claimed::default(),
        "the queue holds nothing more to claim"
    );
}

#[tokio::test]
async fn the_fake_claims_nothing_for_another_group_another_session_or_a_passed_queue_expiry() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, in_eu) = queued(&backend, "eu").await;
    let in_us = registration(
        RegId::generate(),
        &in_eu.session_id,
        "us",
        vec![create()],
        4,
    );
    backend.register(in_us.clone()).await.unwrap();

    let other_group = backend
        .claim_invocations(claim(in_us.reg_id, &in_us.session_id, "c-1", 4))
        .await
        .unwrap();
    let other_session = backend
        .claim_invocations(claim(
            in_eu.reg_id,
            &SessionId::try_from("session-2").unwrap(),
            "c-2",
            4,
        ))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3_600)).unwrap();
    let expired = backend
        .claim_invocations(claim(in_eu.reg_id, &in_eu.session_id, "c-3", 4))
        .await
        .unwrap();

    assert_eq!(other_group, Claimed::default());
    assert_eq!(other_session, Claimed::default());
    assert_eq!(expired, Claimed::default());
}

async fn queued_avoiding(backend: &FakeBackend, group: &str) -> (NewCall, Registration) {
    let session = session_id();
    let registration = registration(RegId::generate(), &session, group, vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                avoid_session: Some(session),
                ..spec(group, call.deadline)
            },
        )
        .await
        .unwrap();
    (call, registration)
}

#[tokio::test]
async fn the_fake_keeps_an_invocation_from_the_avoided_session_for_one_second_and_says_it_passed_over()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, avoided) = queued_avoiding(&backend, "eu").await;
    let claim_of = |id: &str| claim(avoided.reg_id, &avoided.session_id, id, 4);

    let at_once = backend.claim_invocations(claim_of("c-1")).await.unwrap();
    clock
        .advance(Duration::from_secs(1) - Duration::from_micros(1))
        .unwrap();
    let just_before = backend.claim_invocations(claim_of("c-2")).await.unwrap();
    clock.advance(Duration::from_micros(1)).unwrap();
    let after_a_second = backend.claim_invocations(claim_of("c-3")).await.unwrap();

    assert_eq!(
        (at_once.invocations.len(), at_once.passed_over),
        (0, true),
        "passed over at once"
    );
    assert_eq!(
        (just_before.invocations.len(), just_before.passed_over),
        (0, true),
        "and one microsecond before it is a second old"
    );
    assert_eq!(
        (
            after_a_second
                .invocations
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
            after_a_second.passed_over
        ),
        (vec![call.call_id], false),
        "taken once it is a second old, with nothing passed over"
    );
}

#[tokio::test]
async fn the_fake_gives_an_invocation_that_avoids_a_session_to_another_session_at_once() {
    let backend = FakeBackend::new(backend_clock());
    let (call, _) = queued_avoiding(&backend, "eu").await;
    let other_session = SessionId::try_from("session-2").unwrap();
    let other = registration(RegId::generate(), &other_session, "eu", vec![create()], 4);
    backend.register(other.clone()).await.unwrap();

    let claimed = backend
        .claim_invocations(claim(other.reg_id, &other_session, "c-1", 4))
        .await
        .unwrap();

    assert_eq!(
        (
            claimed
                .invocations
                .iter()
                .map(|invocation| invocation.attempt_ref.call_id)
                .collect::<Vec<_>>(),
            claimed.passed_over
        ),
        (vec![call.call_id], false)
    );
}

#[tokio::test]
async fn the_fake_replays_what_a_claim_passed_over() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, avoided) = queued_avoiding(&backend, "eu").await;
    let sent = claim(avoided.reg_id, &avoided.session_id, "c-1", 4);
    let first = backend.claim_invocations(sent.clone()).await.unwrap();
    clock.advance(Duration::from_secs(1)).unwrap();

    let again = backend.claim_invocations(sent).await.unwrap();

    assert_eq!((first.passed_over, again), (true, first));
}

#[tokio::test]
async fn the_fake_refuses_a_claim_of_no_invocation() {
    let backend = FakeBackend::new(backend_clock());
    let (_, registration) = queued(&backend, "eu").await;

    let refused = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            0,
        ))
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

/// A call whose attempt one responder claimed, with that attempt's ref.
async fn running(backend: &FakeBackend) -> (NewCall, AttemptRef) {
    let (call, registration) = queued(backend, "eu").await;
    let invocations = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            4,
        ))
        .await
        .unwrap();
    let attempt = invocations
        .invocations
        .first()
        .expect("the claim takes the queued invocation")
        .attempt_ref
        .clone();
    (call, attempt)
}

#[tokio::test]
async fn the_fake_completes_an_attempt_with_the_outcome_its_result_makes_of_it() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;

    let completion = backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
    assert_eq!(
        backend.attempt_of(&call.call_id).and_then(|a| a.outcome),
        Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            ..Outcome::default()
        })
    );
    assert_eq!(
        backend.expiry_entry(ExpiryKind::AttemptLease, &ExpirySubject::Attempt(attempt)),
        None
    );
}

#[tokio::test]
async fn the_fake_replays_an_exact_result_and_refuses_a_second_one() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;
    let result = AttemptResult::Ok {
        result: Bytes::from_static(b"done"),
    };
    backend
        .complete(&attempt, result.clone(), Next::Final)
        .await
        .unwrap();

    let replay = backend
        .complete(&attempt, result, Next::Final)
        .await
        .unwrap();
    let second = backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .unwrap();

    assert!(matches!(
        replay,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(second, Completion::AlreadyCompleted);
}

#[tokio::test]
async fn the_fake_reports_an_unknown_attempt_as_gone() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;
    let result = || AttemptResult::Cancelled;

    let unknown_call = backend
        .complete(&attempt_ref(), result(), Next::Final)
        .await
        .unwrap();
    let unknown_attempt = backend
        .complete(
            &AttemptRef {
                attempt: AttemptNumber::try_from(2).unwrap(),
                ..attempt.clone()
            },
            result(),
            Next::Final,
        )
        .await
        .unwrap();
    let unknown_branch = backend
        .complete(
            &AttemptRef {
                branch: "eu".parse().unwrap(),
                ..attempt
            },
            result(),
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(unknown_call, Completion::Gone);
    assert_eq!(unknown_attempt, Completion::Gone);
    assert_eq!(unknown_branch, Completion::Gone);
}

#[tokio::test]
async fn the_fake_refuses_a_completion_with_a_continuation_that_stops_an_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;

    let refused = backend
        .complete(
            &attempt,
            AttemptResult::Cancelled,
            Next::StopAndRetryAt(call.deadline),
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_declared_error_whose_blob_does_not_read() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;

    let refused = backend
        .complete(
            &attempt,
            AttemptResult::AppError {
                err: AppErrorBlob(Bytes::from_static(b"\xff\xff")),
                retryable: false,
            },
            Next::Final,
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_answers_the_completions_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;
    backend.script_completes(vec![
        CompleteReply::NotExecuted,
        CompleteReply::Internal,
        CompleteReply::Answer(Box::new(Completion::Gone)),
    ]);

    let not_executed = backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await;
    let internal = backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await;
    let answered = backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .unwrap();

    assert!(
        matches!(not_executed, Err(BackendError::NotExecuted { .. })),
        "{not_executed:?}"
    );
    assert!(
        matches!(internal, Err(BackendError::Internal { .. })),
        "{internal:?}"
    );
    assert_eq!(answered, Completion::Gone);
}

#[tokio::test]
async fn the_fake_renews_an_attempt_lease_and_rehomes_the_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    let session = SessionId::try_from("session-2").unwrap();
    let node = NodeId::generate();

    let states = backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt.clone(),
            session_id: session.clone(),
            node_id: node,
            lease_ttl: Duration::from_secs(60),
            progress: None,
        }])
        .await
        .unwrap();

    assert_eq!(states, vec![AttemptState::Running]);
    let record = backend.attempt_of(&call.call_id).unwrap();
    assert_eq!(record.session_id, session);
    assert_eq!(record.node_id, node);
    let lease_expires_at = Ts::try_from(backend_now().unix_micros() + 60_000_000).unwrap();
    assert_eq!(record.lease_expires_at, lease_expires_at);
    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::AttemptLease, &ExpirySubject::Attempt(attempt))
            .map(|(_, due_at)| due_at),
        Some(lease_expires_at)
    );
}

#[tokio::test]
async fn the_fake_reports_a_stopping_attempt_as_cancel_requested_and_an_ended_one_as_gone() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            cancel_request_by_caller(),
        )
        .await
        .unwrap();
    let heartbeat = |attempt: AttemptRef| AttemptProgress {
        attempt_ref: attempt,
        session_id: session_id(),
        node_id: NodeId::generate(),
        lease_ttl: LEASE_TTL,
        progress: None,
    };

    let stopping = backend
        .progress(&[heartbeat(attempt.clone())])
        .await
        .unwrap();
    backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .unwrap();
    let ended = backend
        .progress(&[heartbeat(attempt), heartbeat(attempt_ref())])
        .await
        .unwrap();

    assert_eq!(
        stopping,
        vec![AttemptState::CancelRequested {
            reason: "CALLER".to_owned()
        }]
    );
    assert_eq!(ended, vec![AttemptState::Gone, AttemptState::Gone]);
}

#[tokio::test]
async fn the_fake_claims_an_invocation_with_the_policy_fields_the_real_backends_give_it() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let mut call = dispatchable_call();
    call.record.tenant = "acme".to_owned();
    let policy = call.record.policy.as_mut().unwrap();
    policy.errors = vec!["acme.orders.v1.OutOfStock".to_owned()];
    policy.progress_interval_ms = Some(10_000);
    policy.attempt_timeout_ms = Some(20_000);
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim(registration.reg_id, &session, "c-1", 4))
        .await
        .unwrap();

    let invocation = claimed
        .invocations
        .first()
        .expect("the queued call is claimed");
    assert_eq!(invocation.tenant, "acme");
    assert_eq!(
        invocation.declared_errors,
        vec!["acme.orders.v1.OutOfStock".to_owned()]
    );
    assert_eq!(invocation.progress_interval, Some(Duration::from_secs(10)));
    assert_eq!(
        invocation.attempt_deadline,
        Some(Ts::try_from(backend_now().unix_micros() + 20_000_000).unwrap())
    );
}

async fn running_with_a_progress_interval(backend: &FakeBackend) -> (NewCall, AttemptRef) {
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let mut call = dispatchable_call();
    call.record.policy.as_mut().unwrap().progress_interval_ms = Some(10_000);
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    let invocations = backend
        .claim_invocations(claim(registration.reg_id, &session, "c-1", 4))
        .await
        .unwrap();
    let attempt = invocations.invocations.first().unwrap().attempt_ref.clone();
    (call, attempt)
}

fn progress_entry(backend: &FakeBackend, attempt: &AttemptRef) -> Option<i64> {
    backend
        .expiry_entry(
            ExpiryKind::Progress,
            &ExpirySubject::Attempt(attempt.clone()),
        )
        .map(|(_, due_at)| due_at.unix_micros())
}

fn heartbeat_of(attempt: &AttemptRef, progress: Option<Progress>) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: attempt.clone(),
        session_id: session_id(),
        node_id: NodeId::generate(),
        lease_ttl: LEASE_TTL,
        progress: progress.map(reported),
    }
}

fn progress_missed(attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::ProgressMissed,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn progress_timeout_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        detail_code: "PROGRESS_TIMEOUT".to_owned(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn the_fake_gives_a_claimed_attempt_a_progress_entry_only_when_the_call_asks_for_progress() {
    let backend = FakeBackend::new(backend_clock());
    let (_call, attempt) = running_with_a_progress_interval(&backend).await;
    let plain_backend = FakeBackend::new(backend_clock());
    let (_plain, plain_attempt) = running(&plain_backend).await;

    assert_eq!(
        progress_entry(&backend, &attempt),
        Some(backend_now().unix_micros() + 10_000_000)
    );
    assert_eq!(progress_entry(&plain_backend, &plain_attempt), None);
}

#[tokio::test]
async fn the_fake_moves_the_progress_entry_on_a_report_and_not_on_a_heartbeat_without_one() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_call, attempt) = running_with_a_progress_interval(&backend).await;
    let claimed = backend_now().unix_micros();
    clock.advance(Duration::from_secs(4)).unwrap();

    backend
        .progress(&[heartbeat_of(&attempt, None)])
        .await
        .unwrap();
    let after_heartbeat = progress_entry(&backend, &attempt);
    backend
        .progress(&[heartbeat_of(&attempt, Some(Progress::default()))])
        .await
        .unwrap();

    assert_eq!(after_heartbeat, Some(claimed + 10_000_000));
    assert_eq!(
        progress_entry(&backend, &attempt),
        Some(claimed + 4_000_000 + 10_000_000)
    );
}

#[tokio::test]
async fn the_fake_records_the_same_report_id_on_the_next_attempt_of_a_branch_as_a_new_report() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let mut call = dispatchable_call();
    call.record.policy.as_mut().unwrap().progress_interval_ms = Some(10_000);
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    let first = backend
        .claim_invocations(claim(registration.reg_id, &session, "c-1", 4))
        .await
        .unwrap()
        .invocations
        .remove(0)
        .attempt_ref;
    backend
        .progress(&[heartbeat_of(&first, Some(Progress::default()))])
        .await
        .unwrap();
    clock.advance(LEASE_TTL).unwrap();
    let lost = backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(first.clone()),
            next: Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: call.deadline,
            },
        })
        .await
        .unwrap();
    assert!(matches!(lost, Transition::Applied(_)), "{lost:?}");
    backend.register(registration.clone()).await.unwrap();
    let second = backend
        .claim_invocations(claim(registration.reg_id, &session, "c-2", 4))
        .await
        .unwrap()
        .invocations
        .remove(0)
        .attempt_ref;
    let claimed = clock.now().unix_micros();
    clock.advance(Duration::from_secs(4)).unwrap();

    backend
        .progress(&[heartbeat_of(&second, Some(Progress::default()))])
        .await
        .unwrap();

    assert_eq!(
        (second.attempt, progress_entry(&backend, &second)),
        (
            AttemptNumber::try_from(2).unwrap(),
            Some(claimed + 4_000_000 + 10_000_000)
        ),
        "the report of the id the first attempt reported is a new report on the second, and re-arms its progress expiry"
    );
}

#[tokio::test]
async fn the_fake_stops_an_attempt_that_reported_no_progress_and_leaves_it_live_with_the_failure_pending()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running_with_a_progress_interval(&backend).await;
    let stop = progress_missed(
        &attempt,
        Next::Stop {
            pending_outcome: progress_timeout_outcome(),
        },
    );
    clock.advance(Duration::from_micros(9_999_999)).unwrap();
    let early = backend.resolve(stop.clone()).await.unwrap();
    clock.advance(Duration::from_micros(1)).unwrap();

    let on_time = backend.resolve(stop).await.unwrap();

    assert_eq!(early, Transition::Stale);
    assert!(matches!(on_time, Transition::Applied(_)));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
    assert_eq!(
        backend
            .attempt_of(&call.call_id)
            .and_then(|attempt| attempt.stopping.map(|s| s.reason)),
        Some("PROGRESS_TIMEOUT".to_owned())
    );
    assert_eq!(
        backend
            .pending_outcome_of(&call.call_id)
            .map(|outcome| (outcome.code, outcome.detail_code)),
        Some((
            OutcomeCode::ResponderFailed.into(),
            "PROGRESS_TIMEOUT".to_owned()
        ))
    );
}

#[tokio::test]
async fn the_fake_does_not_stop_an_attempt_that_reported_progress_since_its_entry_was_read() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running_with_a_progress_interval(&backend).await;
    clock.advance(Duration::from_secs(4)).unwrap();
    backend
        .progress(&[heartbeat_of(&attempt, Some(Progress::default()))])
        .await
        .unwrap();
    clock.advance(Duration::from_secs(6)).unwrap();

    let transition = backend
        .resolve(progress_missed(
            &attempt,
            Next::Stop {
                pending_outcome: progress_timeout_outcome(),
            },
        ))
        .await
        .unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(backend.pending_outcome_of(&call.call_id), None);
}

#[tokio::test]
async fn the_fake_fails_the_calls_of_each_method_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let reg_id = RegId::generate();
    backend.fail(FailingMethod::Register, 1);
    backend.fail(FailingMethod::Renew, 1);
    backend.fail(FailingMethod::ClaimInvocations, 1);
    backend.fail(FailingMethod::Progress, 1);
    backend.fail(FailingMethod::Call, 1);

    let failures: Vec<bool> = vec![
        backend
            .register(registration(reg_id, &session, "eu", vec![create()], 4))
            .await
            .is_err(),
        backend.renew(&session, &[]).await.is_err(),
        backend
            .claim_invocations(claim(reg_id, &session, "c-1", 1))
            .await
            .is_err(),
        backend.progress(&[]).await.is_err(),
        backend.call(&call_id()).await.is_err(),
    ];

    assert_eq!(failures, vec![true; 5]);
    backend
        .register(registration(reg_id, &session, "eu", vec![create()], 4))
        .await
        .expect("a later call answers normally");
}

#[tokio::test]
async fn the_fake_refuses_a_lease_that_cannot_become_a_lease_end() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let reg_id = RegId::generate();
    let forever = Registration {
        lease_ttl: Duration::MAX,
        sdk: None,
        ..registration(reg_id, &session, "eu", vec![create()], 4)
    };

    let registered = backend.register(forever).await;
    backend
        .register(registration(reg_id, &session, "eu", vec![create()], 4))
        .await
        .expect("a usable lease is accepted");
    let claimed = backend
        .claim_invocations(ClaimRequest {
            lease_ttl: Duration::MAX,
            ..claim(reg_id, &session, "c-1", 1)
        })
        .await;
    let reported = backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt_ref(),
            session_id: session.clone(),
            node_id: NodeId::generate(),
            lease_ttl: Duration::MAX,
            progress: None,
        }])
        .await;

    for refused in [registered.err(), claimed.err(), reported.err()] {
        assert!(
            matches!(refused, Some(BackendError::Invalid { .. })),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn the_fake_refuses_a_renewal_whose_lease_would_end_past_the_largest_instant() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let session = session_id();
    let reg_id = RegId::generate();
    // The lease fits now and no longer fits once the clock has moved on.
    let almost_forever = Duration::from_secs(9_200_000_000_000);
    backend
        .register(Registration {
            lease_ttl: almost_forever,
            sdk: None,
            ..registration(reg_id, &session, "eu", vec![create()], 4)
        })
        .await
        .expect("the lease still fits");
    clock
        .advance(Duration::from_secs(100_000_000_000))
        .expect("the clock stays in range");

    let refused = backend
        .renew(
            &session,
            &[RegRenewal {
                reg_id,
                advertised_credits: 1,
            }],
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_knows_no_attempt_of_a_branch_a_unicast_call_has_not() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;

    let states = backend
        .progress(&[AttemptProgress {
            attempt_ref: AttemptRef {
                branch: "eu".parse().unwrap(),
                ..attempt
            },
            session_id: session_id(),
            node_id: NodeId::generate(),
            lease_ttl: LEASE_TTL,
            progress: None,
        }])
        .await
        .unwrap();

    assert_eq!(states, vec![AttemptState::Gone]);
}

/// The cancel of the test Client, as the core passes it on.
fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "the caller went away".to_owned(),
        by: "orders-app".to_owned(),
    }
}

#[tokio::test]
async fn the_fake_refuses_a_cancel_reason_longer_than_the_limit() {
    let backend = FakeBackend::new(backend_clock());
    let (call, _) = running(&backend).await;

    let refused = backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "x".repeat(257),
                ..cancel_request()
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_deadline_that_resolves_an_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let (_, attempt) = running(&backend).await;

    let refused = backend
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "a call's deadline resolves the call, not one of its attempts: {refused:?}"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_stop_grace_that_resolves_a_call() {
    let backend = FakeBackend::new(backend_clock());
    let (call, _) = running(&backend).await;

    let refused = backend
        .resolve(Resolve {
            reason: ResolveReason::StopGraceExpired,
            target: ResolveTarget::Call(call.call_id),
            next: Next::Final,
        })
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "a stop grace resolves the attempt it bounds: {refused:?}"
    );
}

#[tokio::test]
async fn the_fake_keeps_the_result_of_a_completed_call_and_answers_no_result_before() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;

    let before = backend.result(&call.call_id).await.unwrap();
    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();
    let after = backend.result(&call.call_id).await.unwrap();

    assert_eq!(before, None, "a call keeps a result only once it completed");
    assert_eq!(
        after,
        Some(ostrel_backend::types::StoredResult {
            outcome: Some(Outcome {
                code: OutcomeCode::Ok.into(),
                executed: Executed::Yes.into(),
                attempts: 1,
                call_id: call.call_id.to_string(),
                ..Outcome::default()
            }),
            payload: b"done".to_vec(),
            branches: Vec::new(),
        })
    );
}

#[tokio::test]
async fn the_fake_completes_a_stopping_call_with_the_outcome_it_decided() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(CallSelector::CallId(call.call_id), cancel_request())
        .await
        .unwrap();

    backend
        .complete(
            &attempt,
            AttemptResult::Failed {
                detail: "it broke".to_owned(),
                detail_code: String::new(),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(
        backend.outcome_of(&call.call_id),
        Some(Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: call.call_id.to_string(),
            ..Outcome::default()
        }),
        "a result that does not win leaves the decided outcome in place"
    );
    assert_eq!(
        backend.attempt_of(&call.call_id).and_then(|a| a.outcome),
        Some(Outcome {
            code: OutcomeCode::ResponderFailed.into(),
            executed: Executed::Unknown.into(),
            detail: "it broke".to_owned(),
            ..Outcome::default()
        }),
        "the attempt keeps the outcome its own result made of it"
    );
}

#[tokio::test]
async fn the_fake_lets_a_winning_result_beat_the_outcome_a_cancel_decided() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(CallSelector::CallId(call.call_id), cancel_request())
        .await
        .unwrap();

    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(
        backend.outcome_of(&call.call_id),
        Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            call_id: call.call_id.to_string(),
            ..Outcome::default()
        }),
        "a handler that ignored the cancel and succeeded still wins"
    );
}

#[tokio::test]
async fn the_fake_publishes_the_state_a_transition_left_the_call_in() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;

    backend
        .complete(
            &attempt,
            AttemptResult::Ok {
                result: Bytes::new(),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(
        backend.published(),
        vec![(
            Channel::Call(call.call_id),
            Event::CallChanged {
                call_id: call.call_id,
                state: CallState::Completed,
            }
        )]
    );
}

#[tokio::test]
async fn the_fake_leaves_the_stop_grace_of_a_broadcast_branch_alone() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(CallSelector::CallId(call.call_id), cancel_request())
        .await
        .unwrap();

    let branch = backend
        .resolve(Resolve {
            reason: ResolveReason::StopGraceExpired,
            target: ResolveTarget::Attempt(AttemptRef {
                branch: "eu".parse().unwrap(),
                ..attempt
            }),
            next: Next::Final,
        })
        .await
        .unwrap();

    assert_eq!(
        branch,
        Transition::Stale,
        "a unicast call has no branch of its own to give up on"
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
}

#[tokio::test]
async fn the_fake_reports_no_call_for_a_cancel_of_one_it_never_admitted() {
    let backend = FakeBackend::new(backend_clock());

    let result = backend
        .cancel(CallSelector::CallId(call_id()), cancel_request())
        .await
        .unwrap();

    assert_eq!(result, CancelResult::NotFound);
}

fn keyed_call(scope: &str, key: &str) -> NewCall {
    NewCall {
        dedup: Some(DedupSpec::of(scope, key, [7; 32])),
        ..admitted_call()
    }
}

fn create_op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

#[tokio::test]
async fn the_fake_admits_a_call_that_claims_a_key_and_keeps_the_claim_it_was_made_with() {
    let backend = FakeBackend::new(backend_clock());
    let call = keyed_call("tenant:acme", "order-1");

    let admission = backend.admit(call.clone()).await.unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
        }
    );
    assert_eq!(backend.admitted(), vec![(call, backend_now())]);
}

#[tokio::test]
async fn the_fake_cancels_the_call_a_claimed_key_names() {
    let backend = FakeBackend::new(backend_clock());
    let call = keyed_call("tenant:acme", "order-1");
    backend.admit(call.clone()).await.unwrap();

    let cancelled = backend
        .cancel(
            CallSelector::IdempotencyKey {
                op: create_op(),
                scope: "tenant:acme".to_owned(),
                key: "order-1".to_owned(),
            },
            cancel_request(),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            &cancelled,
            CancelResult::Finished { call_id, outcome, .. }
                if call_id == &call.call_id && outcome.code() == OutcomeCode::Cancelled
        ),
        "{cancelled:?}"
    );
}

#[tokio::test]
async fn the_fake_answers_not_found_to_a_cancel_by_a_key_of_another_scope_or_op_or_nobody() {
    let backend = FakeBackend::new(backend_clock());
    backend
        .admit(keyed_call("tenant:acme", "order-1"))
        .await
        .unwrap();
    let selectors = [
        ("another scope", create_op(), "tenant:other", "order-1"),
        ("another key", create_op(), "tenant:acme", "order-2"),
        (
            "another op",
            "acme.orders.v1.Orders/Cancel".parse().unwrap(),
            "tenant:acme",
            "order-1",
        ),
    ];

    for (what, op, scope, key) in selectors {
        let answer = backend
            .cancel(
                CallSelector::IdempotencyKey {
                    op,
                    scope: scope.to_owned(),
                    key: key.to_owned(),
                },
                cancel_request(),
            )
            .await
            .unwrap();

        assert_eq!(answer, CancelResult::NotFound, "{what}");
    }
}

#[tokio::test]
async fn the_fake_reads_the_record_a_claimed_key_names_and_none_for_any_other() {
    let backend = FakeBackend::new(backend_clock());
    let call = keyed_call("tenant:acme", "order-1");
    backend.admit(call.clone()).await.unwrap();

    let held = backend
        .dedup_record(&create_op(), "tenant:acme", "order-1")
        .await
        .unwrap();
    let other_scope = backend
        .dedup_record(&create_op(), "tenant:other", "order-1")
        .await
        .unwrap();
    let other_key = backend
        .dedup_record(&create_op(), "tenant:acme", "order-2")
        .await
        .unwrap();

    assert_eq!(held.map(|record| record.call_id), Some(call.call_id));
    assert_eq!(other_scope, None);
    assert_eq!(other_key, None);
}

/// A call whose policy gives its attempts twenty seconds, which a responder of group `eu` claimed.
async fn running_with_an_attempt_timeout(backend: &FakeBackend) -> (NewCall, AttemptRef) {
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let mut call = dispatchable_call();
    call.record.policy.as_mut().unwrap().attempt_timeout_ms = Some(20_000);
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    let invocations = backend
        .claim_invocations(claim(registration.reg_id, &session, "c-1", 4))
        .await
        .unwrap();
    let attempt = invocations.invocations.first().unwrap().attempt_ref.clone();
    (call, attempt)
}

fn attempt_timed_out(attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptTimedOut,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn attempt_timeout_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        detail_code: "ATTEMPT_TIMEOUT".to_owned(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn the_fake_gives_a_claimed_attempt_an_attempt_timeout_entry_and_a_call_without_one_none() {
    let backend = FakeBackend::new(backend_clock());
    let (_call, attempt) = running_with_an_attempt_timeout(&backend).await;

    let entry = backend.expiry_entry(
        ExpiryKind::AttemptTimeout,
        &ExpirySubject::Attempt(attempt.clone()),
    );
    let plain_backend = FakeBackend::new(backend_clock());
    let (_plain, plain_attempt) = running(&plain_backend).await;

    assert_eq!(
        entry.map(|(_, due_at)| due_at.unix_micros()),
        Some(backend_now().unix_micros() + 20_000_000)
    );
    assert_eq!(
        plain_backend.expiry_entry(
            ExpiryKind::AttemptTimeout,
            &ExpirySubject::Attempt(plain_attempt)
        ),
        None
    );
}

#[tokio::test]
async fn the_fake_stops_an_attempt_that_timed_out_and_leaves_it_live_with_the_timeout_pending() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running_with_an_attempt_timeout(&backend).await;
    clock.advance(Duration::from_secs(20)).unwrap();

    let transition = backend
        .resolve(attempt_timed_out(
            &attempt,
            Next::Stop {
                pending_outcome: attempt_timeout_outcome(),
            },
        ))
        .await
        .unwrap();

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
    assert_eq!(
        backend.pending_outcome_of(&call.call_id),
        Some(Outcome {
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: call.call_id.to_string(),
            ..attempt_timeout_outcome()
        })
    );
    let stopped = backend.attempt_of(&call.call_id).unwrap();
    assert_eq!(stopped.ended_at, None);
    assert_eq!(
        stopped.stopping.map(|stopping| stopping.reason),
        Some("ATTEMPT_TIMEOUT".to_owned())
    );
    assert_eq!(
        backend.expiry_entry(ExpiryKind::AttemptTimeout, &ExpirySubject::Attempt(attempt)),
        None
    );
}

#[tokio::test]
async fn the_fake_leaves_an_attempt_whose_timeout_is_not_due_alone() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running_with_an_attempt_timeout(&backend).await;

    let transition = backend
        .resolve(attempt_timed_out(
            &attempt,
            Next::Stop {
                pending_outcome: attempt_timeout_outcome(),
            },
        ))
        .await
        .unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(backend.pending_outcome_of(&call.call_id), None);
}

#[tokio::test]
async fn the_fake_refuses_an_attempt_timeout_that_ends_the_attempt() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_call, attempt) = running_with_an_attempt_timeout(&backend).await;
    clock.advance(Duration::from_secs(20)).unwrap();

    for next in [
        Next::Final,
        Next::RetryAt(backend_now()),
        Next::Redeliver {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: backend_now(),
        },
    ] {
        let refused = backend
            .resolve(attempt_timed_out(&attempt, next.clone()))
            .await;

        assert!(
            matches!(refused, Err(BackendError::Internal { .. })),
            "{next:?}: {refused:?}"
        );
    }
}

#[tokio::test]
async fn the_fake_moves_a_timed_out_attempt_aside_for_its_retry_and_keeps_it_live() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running_with_an_attempt_timeout(&backend).await;
    clock.advance(Duration::from_secs(20)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 30_000_000).unwrap();

    let transition = backend
        .resolve(attempt_timed_out(&attempt, Next::StopAndRetryAt(retry_at)))
        .await
        .unwrap();

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Backoff));
    let stopped = backend.attempt_of(&call.call_id).unwrap();
    assert_eq!(stopped.ended_at, None, "the handler may still be running");
    assert!(stopped.stopping.is_some());
    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::AttemptLease, &ExpirySubject::Attempt(attempt))
            .map(|_entry| ()),
        Some(()),
        "a stopping attempt still holds its lease"
    );
}

#[tokio::test]
async fn the_fake_makes_a_call_wait_and_dispatches_a_waiting_call_to_the_unassigned_queue() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let until = call.deadline;

    let waiting = backend.wait_one(&call.call_id, until, None).await.unwrap();

    assert!(matches!(waiting, Transition::Applied(_)), "{waiting:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Waiting));
    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(call.call_id))
            .map(|(_, due)| due),
        Some(until)
    );
    let listed = backend
        .calls(
            CallFilter {
                state: Some(StateFilter::Is(CallState::Waiting)),
                ..CallFilter::default()
            },
            page(),
        )
        .await
        .unwrap();
    assert_eq!(
        listed
            .items
            .iter()
            .map(|summary| summary.call_id)
            .collect::<Vec<_>>(),
        vec![call.call_id]
    );

    let queued = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    allowed_groups: None,
                },
                ..spec("eu", call.deadline)
            },
        )
        .await
        .unwrap();

    assert!(matches!(queued, Transition::Applied(_)), "{queued:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(call.call_id)),
        None
    );
}

#[tokio::test]
async fn the_fake_ends_the_wait_of_a_call_that_backs_off_as_the_adapters_do() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let until = Ts::try_from(backend_now().unix_micros() + 2_000_000).unwrap();
    backend.wait_one(&call.call_id, until, None).await.unwrap();
    clock.advance(Duration::from_secs(3)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();

    let transition = backend
        .resolve(unclaimed_failure(call.call_id, 1, Next::RetryAt(retry_at)))
        .await
        .unwrap();

    assert!(
        matches!(transition, Transition::Applied(_)),
        "{transition:?}"
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Backoff));
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(call.call_id)),
        None,
        "a call that left waiting has no wait entry"
    );
    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(record.wait_until, None);
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_failure_of_a_call_that_waits_until_its_wait_has_ended() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let until = Ts::try_from(backend_now().unix_micros() + 2_000_000).unwrap();
    backend.wait_one(&call.call_id, until, None).await.unwrap();

    let transition = backend
        .resolve(unclaimed_failure(call.call_id, 1, Next::Final))
        .await
        .unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Waiting));
}

fn failed_with_a_retry(attempt: &AttemptRef, retry_at: Ts) -> (AttemptRef, AttemptResult, Next) {
    (
        attempt.clone(),
        AttemptResult::Failed {
            detail: "the handler broke".to_owned(),
            detail_code: String::new(),
        },
        Next::RetryAt(retry_at),
    )
}

fn cancel_request_by_caller() -> CancelRequest {
    CancelRequest {
        reason: "CALLER".to_owned(),
        by: "orders-app".to_owned(),
    }
}

#[tokio::test]
async fn the_fake_does_not_retry_through_a_fail_a_call_whose_attempt_is_queued() {
    let backend = FakeBackend::new(backend_clock());
    let (call, _registration) = queued(&backend, "eu").await;
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();

    let transition = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::RetryAt(retry_at),
        })
        .await
        .unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
}

#[tokio::test]
async fn the_fake_completes_with_the_pending_outcome_a_stopping_attempt_that_failed_with_a_retry() {
    let backend = FakeBackend::new(backend_clock());
    let (call, attempt) = running(&backend).await;
    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            cancel_request_by_caller(),
        )
        .await
        .unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();
    let (attempt, result, next) = failed_with_a_retry(&attempt, retry_at);

    backend.complete(&attempt, result, next).await.unwrap();

    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Completed));
    assert_eq!(
        backend
            .outcome_of(&call.call_id)
            .map(|outcome| outcome.code()),
        Some(OutcomeCode::Cancelled),
        "the continuation of an attempt that was stopping is ignored"
    );
    assert_eq!(
        backend.expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: call.call_id,
                branch: Branch::Unicast,
            }
        ),
        None
    );
}

#[tokio::test]
async fn the_fake_applies_the_lost_lease_of_a_stopping_attempt_with_the_pending_outcome_whatever_the_continuation()
 {
    let clock = backend_clock();
    let later = Ts::try_from(backend_now().unix_micros() + 90_000_000).unwrap();

    for next in [
        Next::RetryAt(later),
        Next::Redeliver {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: later,
        },
    ] {
        let backend = FakeBackend::new(Arc::clone(&clock));
        let (call, attempt) = running(&backend).await;
        backend
            .cancel(
                CallSelector::CallId(call.call_id),
                cancel_request_by_caller(),
            )
            .await
            .unwrap();
        clock.advance(LEASE_TTL).unwrap();

        let transition = backend
            .resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt),
                next: next.clone(),
            })
            .await
            .unwrap();

        assert!(
            matches!(transition, Transition::Applied(_)),
            "{next:?}: {transition:?}"
        );
        assert_eq!(
            backend
                .outcome_of(&call.call_id)
                .map(|outcome| outcome.code()),
            Some(OutcomeCode::Cancelled),
            "{next:?}"
        );
    }
}

#[tokio::test]
async fn the_fake_ends_alone_the_lost_lease_of_an_attempt_that_is_no_longer_the_current_one() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, attempt) = running_with_an_attempt_timeout(&backend).await;
    clock.advance(Duration::from_secs(20)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 60_000_000).unwrap();
    backend
        .resolve(attempt_timed_out(&attempt, Next::StopAndRetryAt(retry_at)))
        .await
        .unwrap();
    clock.advance(LEASE_TTL).unwrap();

    let transition = backend
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: call.deadline,
            },
        })
        .await
        .unwrap();

    assert!(
        matches!(transition, Transition::Applied(_)),
        "{transition:?}"
    );
    assert_eq!(
        backend.state_of(&call.call_id),
        Some(CallState::Backoff),
        "the call waits for the attempt it scheduled"
    );
    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(record.branches[0].redeliveries, 0);
    assert_eq!(record.branches[0].current_attempt.get(), 2);
    assert!(
        backend
            .attempt_of(&call.call_id)
            .unwrap()
            .ended_at
            .is_some()
    );
}

#[tokio::test]
async fn the_fake_settles_the_dedup_record_of_a_call_with_the_end_it_had() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let mut records = Vec::new();
    for (key, result) in [
        (
            "order-ok",
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
        ),
        (
            "order-failed",
            AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            },
        ),
    ] {
        let call = NewCall {
            deadline: dispatchable_call().deadline,
            ..keyed_call("tenant:acme", key)
        };
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, spec("eu", call.deadline))
            .await
            .unwrap();
        let claim_id = format!("claim-{key}");
        let invocations = backend
            .claim_invocations(claim(registration.reg_id, &session, &claim_id, 1))
            .await
            .unwrap();
        let attempt = invocations.invocations.first().unwrap().attempt_ref.clone();
        backend
            .complete(&attempt, result, Next::Final)
            .await
            .unwrap();
        records.push(
            backend
                .dedup_record(&create_op(), "tenant:acme", key)
                .await
                .unwrap(),
        );
    }

    assert_eq!(
        records[0].as_ref().map(|record| record.state),
        Some(DedupRecordState::Completed { cached: true }),
        "an OK completes its record"
    );
    assert_eq!(records[1], None, "a failure releases its key");
}

fn broadcast_call() -> NewCall {
    let mut call = dispatchable_call();
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    call
}

fn eu() -> ostrel_gateway_proto::identifiers::GroupName {
    "eu".parse().unwrap()
}

fn us() -> ostrel_gateway_proto::identifiers::GroupName {
    "us".parse().unwrap()
}

fn broadcast_spec(queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        target: Target::Broadcast {
            branches: crate::test_support::branch_targets(vec![eu(), us()]),
        },
        collect: Some(CollectRule::All),
        ..spec("eu", queue_expires_at)
    }
}

fn branch_ref(
    call_id: CallId,
    group: &ostrel_gateway_proto::identifiers::GroupName,
    attempt: u32,
) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Group(group.clone()),
        attempt: AttemptNumber::try_from(attempt).unwrap(),
    }
}

fn queue_entry(backend: &FakeBackend, attempt: &AttemptRef) -> Option<Ts> {
    backend
        .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone()))
        .map(|(_, due_at)| due_at)
}

fn retry_entry(
    backend: &FakeBackend,
    call_id: CallId,
    group: &ostrel_gateway_proto::identifiers::GroupName,
) -> Option<Ts> {
    backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id,
                branch: Branch::Group(group.clone()),
            },
        )
        .map(|(_, due_at)| due_at)
}

async fn branch_of(
    backend: &FakeBackend,
    call_id: CallId,
    group: &ostrel_gateway_proto::identifiers::GroupName,
) -> BranchRecord {
    let record = backend.call(&call_id).await.unwrap().unwrap();
    record
        .branches
        .into_iter()
        .find(|branch| branch.branch == Branch::Group(group.clone()))
        .expect("the record has the branch")
}

/// A Broadcast to `eu` and `us` that is dispatched, with the queue of `eu` expired into a retry at `retry_at`.
async fn broadcast_with_eu_backing_off(backend: &FakeBackend, retry_at: Ts) -> NewCall {
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();
    let retried = backend
        .resolve(Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: no_responders(),
            },
            target: ResolveTarget::Attempt(branch_ref(call.call_id, &eu(), 1)),
            next: Next::RetryAt(retry_at),
        })
        .await
        .unwrap();
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    call
}

#[tokio::test]
async fn the_fake_queues_a_broadcast_as_one_branch_per_group_each_with_its_own_queue_entry() {
    let backend = FakeBackend::new(backend_clock());
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();

    let applied = backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();

    let Transition::Applied(moved) = applied else {
        panic!("a Broadcast dispatch applies: {applied:?}");
    };
    assert_eq!(
        (moved.call.left, moved.call.entered),
        (CallState::Admitted, CallState::Queued)
    );
    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(record.collect, Some(CollectRule::All));
    assert_eq!(record.state, CallState::Queued);
    let branches: Vec<_> = record
        .branches
        .iter()
        .map(|branch| {
            (
                branch.branch.clone(),
                branch.state,
                branch.current_attempt,
                branch.retries,
            )
        })
        .collect();
    assert_eq!(
        branches,
        vec![
            (
                Branch::Group(eu()),
                CallState::Queued,
                AttemptNumber::FIRST,
                0
            ),
            (
                Branch::Group(us()),
                CallState::Queued,
                AttemptNumber::FIRST,
                0
            ),
        ]
    );
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &eu(), 1)),
        Some(call.deadline)
    );
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &us(), 1)),
        Some(call.deadline)
    );
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id)),
        None
    );
}

#[tokio::test]
async fn the_fake_refuses_a_broadcast_dispatch_without_groups_without_a_collect_rule_or_with_a_group_twice()
 {
    let backend = FakeBackend::new(backend_clock());
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    let refusals = [
        DispatchSpec {
            target: Target::Broadcast {
                branches: Vec::new(),
            },
            ..broadcast_spec(call.deadline)
        },
        DispatchSpec {
            collect: None,
            ..broadcast_spec(call.deadline)
        },
        DispatchSpec {
            target: Target::Broadcast {
                branches: crate::test_support::branch_targets(vec![eu(), eu()]),
            },
            ..broadcast_spec(call.deadline)
        },
    ];

    for refusal in refusals {
        let refused = backend.dispatch(&call.call_id, refusal.clone()).await;
        assert!(
            matches!(refused, Err(BackendError::Internal { .. })),
            "{refusal:?} gave {refused:?}"
        );
    }

    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

#[tokio::test]
async fn the_fake_dispatches_a_broadcast_once_and_answers_stale_to_a_second_dispatch() {
    let backend = FakeBackend::new(backend_clock());
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();

    let second = backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();

    assert_eq!(second, Transition::Stale);
}

#[tokio::test]
async fn the_fake_dispatches_a_backed_off_broadcast_at_the_attempt_it_backed_off_to_and_not_at_another()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    let retry_at = Ts::try_from(clock.now().unix_micros() + 1_000_000).unwrap();
    backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::RetryAt(retry_at),
        })
        .await
        .unwrap();
    let second = AttemptNumber::try_from(2).unwrap();
    clock.set(retry_at).unwrap();

    let first_again = backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();
    let retried = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                attempt: second,
                ..broadcast_spec(call.deadline)
            },
        )
        .await
        .unwrap();

    assert_eq!(first_again, Transition::Stale);
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    assert_eq!(
        backend.state_of(&call.call_id),
        Some(CallState::Queued),
        "the retry's dispatch queued the branches"
    );
    assert_eq!(
        backend.expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: call.call_id,
                branch: Branch::Unicast
            }
        ),
        None,
        "and took the RetryDue entry"
    );
    assert!(
        backend
            .expiry_entry(
                ExpiryKind::Queue,
                &ExpirySubject::Attempt(branch_ref(call.call_id, &eu(), 2))
            )
            .is_some(),
        "each branch's invocation is its second attempt"
    );
}

#[tokio::test]
async fn the_fake_refuses_the_dispatch_to_the_group_of_a_branch_of_a_call_that_is_not_a_broadcast()
{
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let refused = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Group(eu()),
                    group: eu(),
                },
                ..spec("eu", call.deadline)
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_fake_backs_off_the_branch_whose_queued_attempt_expired_and_no_other() {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();

    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;

    let eu_branch = branch_of(&backend, call.call_id, &eu()).await;
    assert_eq!(
        (
            eu_branch.state,
            eu_branch.current_attempt,
            eu_branch.retries
        ),
        (CallState::Backoff, AttemptNumber::try_from(2).unwrap(), 1)
    );
    let us_branch = branch_of(&backend, call.call_id, &us()).await;
    assert_eq!(
        (
            us_branch.state,
            us_branch.current_attempt,
            us_branch.retries
        ),
        (CallState::Queued, AttemptNumber::FIRST, 0)
    );
    assert_eq!(retry_entry(&backend, call.call_id, &eu()), Some(retry_at));
    assert_eq!(retry_entry(&backend, call.call_id, &us()), None);
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &eu(), 1)),
        None
    );
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &us(), 1)),
        Some(call.deadline)
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
}

#[tokio::test]
async fn the_fake_answers_stale_to_the_queue_expiry_of_a_branch_attempt_that_is_not_queued() {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;

    let again = backend
        .resolve(Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: no_responders(),
            },
            target: ResolveTarget::Attempt(branch_ref(call.call_id, &eu(), 1)),
            next: Next::Final,
        })
        .await
        .unwrap();
    let unknown = backend
        .resolve(Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: no_responders(),
            },
            target: ResolveTarget::Attempt(branch_ref(call.call_id, &"ap".parse().unwrap(), 1)),
            next: Next::Final,
        })
        .await
        .unwrap();

    assert_eq!((again, unknown), (Transition::Stale, Transition::Stale));
    assert_eq!(
        branch_of(&backend, call.call_id, &eu()).await.retries,
        1,
        "the branch backed off once"
    );
}

#[tokio::test]
async fn the_fake_dispatches_the_branch_that_backed_off_to_its_own_group_and_no_other_branch() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    clock.set(retry_at).unwrap();
    let expires_at = Ts::try_from(LOCAL_START_MICROS + 90_000_000).unwrap();

    let applied = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Group(eu()),
                    group: eu(),
                },
                attempt: AttemptNumber::try_from(2).unwrap(),
                collect: None,
                ..spec("eu", expires_at)
            },
        )
        .await
        .unwrap();

    assert!(matches!(applied, Transition::Applied(_)), "{applied:?}");
    let eu_branch = branch_of(&backend, call.call_id, &eu()).await;
    assert_eq!(
        (eu_branch.state, eu_branch.current_attempt),
        (CallState::Queued, AttemptNumber::try_from(2).unwrap())
    );
    assert_eq!(retry_entry(&backend, call.call_id, &eu()), None);
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &eu(), 2)),
        Some(expires_at)
    );
    assert_eq!(
        queue_entry(&backend, &branch_ref(call.call_id, &us(), 1)),
        Some(call.deadline),
        "the other branch keeps its queue entry"
    );
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_branch_dispatch_of_another_attempt_or_of_a_branch_not_in_backoff()
 {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    let branch_dispatch =
        |group: ostrel_gateway_proto::identifiers::GroupName, attempt: u32| DispatchSpec {
            target: Target::Group {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                branch: Branch::Group(group.clone()),
                group,
            },
            attempt: AttemptNumber::try_from(attempt).unwrap(),
            collect: None,
            ..spec("eu", call.deadline)
        };

    let wrong_attempt = backend
        .dispatch(&call.call_id, branch_dispatch(eu(), 3))
        .await
        .unwrap();
    let queued_branch = backend
        .dispatch(&call.call_id, branch_dispatch(us(), 1))
        .await
        .unwrap();

    assert_eq!(
        (wrong_attempt, queued_branch),
        (Transition::Stale, Transition::Stale)
    );
}

#[tokio::test]
async fn the_fake_refuses_a_branch_dispatch_to_a_group_other_than_the_branchs_own() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    clock.set(retry_at).unwrap();

    let refused = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Group(eu()),
                    group: us(),
                },
                attempt: AttemptNumber::try_from(2).unwrap(),
                collect: None,
                ..spec("eu", call.deadline)
            },
        )
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
        "{refused:?}"
    );
}

fn fail_branch(
    call_id: CallId,
    group: &ostrel_gateway_proto::identifiers::GroupName,
    next: Next,
) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: no_responders(),
        },
        target: ResolveTarget::Branch {
            call_id,
            branch: Branch::Group(group.clone()),
            attempt: AttemptNumber::try_from(2).unwrap(),
        },
        next,
    }
}

#[tokio::test]
async fn the_fake_ends_the_branch_that_failed_before_any_claim_alone() {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;

    let ended = backend
        .resolve(fail_branch(call.call_id, &eu(), Next::Final))
        .await
        .unwrap();

    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    let eu_branch = branch_of(&backend, call.call_id, &eu()).await;
    assert_eq!(eu_branch.state, CallState::Completed);
    assert_eq!(
        eu_branch
            .outcome
            .map(|outcome| (outcome.code, outcome.attempts, outcome.executed)),
        Some((OutcomeCode::NoResponders.into(), 2, Executed::No.into()))
    );
    assert_eq!(retry_entry(&backend, call.call_id, &eu()), None);
    assert_eq!(
        branch_of(&backend, call.call_id, &us()).await.state,
        CallState::Queued
    );
}

#[tokio::test]
async fn the_fake_backs_a_branch_that_failed_before_any_claim_off_again_for_a_retry() {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    let later = Ts::try_from(LOCAL_START_MICROS + 120_000_000).unwrap();

    let retried = backend
        .resolve(fail_branch(call.call_id, &eu(), Next::RetryAt(later)))
        .await
        .unwrap();

    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    let eu_branch = branch_of(&backend, call.call_id, &eu()).await;
    assert_eq!(
        (
            eu_branch.state,
            eu_branch.current_attempt,
            eu_branch.retries
        ),
        (CallState::Backoff, AttemptNumber::try_from(3).unwrap(), 2)
    );
    assert_eq!(retry_entry(&backend, call.call_id, &eu()), Some(later));
}

#[tokio::test]
async fn the_fake_answers_stale_to_a_pre_claim_failure_of_a_branch_that_is_queued_or_unknown_or_ended()
 {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;

    let queued = backend
        .resolve(fail_branch(call.call_id, &us(), Next::Final))
        .await
        .unwrap();
    let unknown = backend
        .resolve(fail_branch(
            call.call_id,
            &"ap".parse().unwrap(),
            Next::Final,
        ))
        .await
        .unwrap();
    backend
        .resolve(fail_branch(call.call_id, &eu(), Next::Final))
        .await
        .unwrap();
    let ended = backend
        .resolve(fail_branch(call.call_id, &eu(), Next::Final))
        .await
        .unwrap();

    assert_eq!(
        (queued, unknown, ended),
        (Transition::Stale, Transition::Stale, Transition::Stale)
    );
}

fn contracts_changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

#[tokio::test]
async fn a_subscription_receives_what_is_published_on_its_channels_in_order_and_nothing_else() {
    let backend = FakeBackend::new(backend_clock());
    let mut events = backend
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();
    let membership = Event::MembershipChanged {
        op: crate::test_support::op("acme.orders.v1.Orders/Create"),
    };

    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();
    backend
        .notify(Channel::Node(NodeId::generate()), cancel_of(attempt_ref()))
        .await
        .unwrap();
    backend
        .notify(Channel::Membership, membership.clone())
        .await
        .unwrap();
    backend
        .notify(Channel::Contracts, contracts_changed(2))
        .await
        .unwrap();

    assert_eq!(next_event(&mut events).await, Some(contracts_changed(1)));
    assert_eq!(next_event(&mut events).await, Some(membership));
    assert_eq!(next_event(&mut events).await, Some(contracts_changed(2)));
}

fn cancel_of(attempt: AttemptRef) -> Event {
    Event::CancelAttempt {
        attempt,
        reason: "changed my mind".to_owned(),
    }
}

#[tokio::test]
async fn every_subscription_that_holds_a_channel_receives_its_events() {
    let backend = FakeBackend::new(backend_clock());
    let mut first = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let mut second = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    backend
        .notify(Channel::Contracts, contracts_changed(7))
        .await
        .unwrap();

    assert_eq!(next_event(&mut first).await, Some(contracts_changed(7)));
    assert_eq!(next_event(&mut second).await, Some(contracts_changed(7)));
}

#[tokio::test]
async fn a_subscriber_that_falls_behind_loses_the_oldest_events_as_every_adapter_does() {
    let backend = FakeBackend::new(backend_clock());
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let overflow = u64::try_from(ostrel_backend::types::INBOX_CAPACITY).unwrap() + 2;

    for seq in 1..=overflow {
        backend
            .notify(Channel::Contracts, contracts_changed(seq))
            .await
            .unwrap();
    }

    let mut kept = Vec::new();
    while kept.len() < ostrel_backend::types::INBOX_CAPACITY {
        kept.push(next_event(&mut events).await.unwrap());
    }
    assert_eq!(kept.first(), Some(&contracts_changed(3)));
    assert_eq!(kept.last(), Some(&contracts_changed(overflow)));
    let more = event_now(&mut events);
    assert!(
        more.is_pending(),
        "the two oldest events are gone: {more:?}"
    );
}

#[tokio::test]
async fn a_subscription_receives_nothing_published_before_it_was_made() {
    let backend = FakeBackend::new(backend_clock());
    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    backend
        .notify(Channel::Contracts, contracts_changed(2))
        .await
        .unwrap();

    assert_eq!(next_event(&mut events).await, Some(contracts_changed(2)));
}

#[tokio::test]
async fn an_unsubscribed_channel_is_no_longer_delivered_to_any_subscription() {
    let backend = FakeBackend::new(backend_clock());
    let mut events = backend
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await
        .unwrap();

    backend.unsubscribe(&[Channel::Contracts]).await.unwrap();
    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();
    let membership = Event::MembershipChanged {
        op: crate::test_support::op("acme.orders.v1.Orders/Create"),
    };
    backend
        .notify(Channel::Membership, membership.clone())
        .await
        .unwrap();

    assert_eq!(next_event(&mut events).await, Some(membership));
}

#[tokio::test]
async fn a_subscription_without_channels_and_an_unsubscribe_without_channels_are_invalid() {
    let backend = FakeBackend::new(backend_clock());

    let subscribed = backend.subscribe(&[]).await;
    let unsubscribed = backend.unsubscribe(&[]).await;

    assert!(
        matches!(&subscribed, Err(BackendError::Invalid { detail }) if detail == "a subscription needs at least one channel"),
        "{:?}",
        subscribed.err()
    );
    assert!(
        matches!(&unsubscribed, Err(BackendError::Invalid { detail }) if detail == "an unsubscribe needs at least one channel"),
        "{unsubscribed:?}"
    );
}

#[tokio::test]
async fn an_event_the_channel_does_not_carry_is_refused_and_delivered_to_no_one() {
    let backend = FakeBackend::new(backend_clock());
    let mut events = backend.subscribe(&[Channel::Membership]).await.unwrap();

    let refused = backend
        .notify(Channel::Membership, contracts_changed(1))
        .await;

    assert!(
        matches!(&refused, Err(BackendError::Invalid { detail }) if detail.starts_with("channel membership does not carry ")),
        "{refused:?}"
    );
    assert_eq!(backend.published(), Vec::new());
    let delivered = event_now(&mut events);
    assert!(
        delivered.is_pending(),
        "nothing was delivered: {delivered:?}"
    );
}

#[tokio::test]
async fn a_dropped_stream_closes_its_subscription_and_ending_the_subscriptions_ends_every_stream() {
    let backend = FakeBackend::new(backend_clock());
    let dropped = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let mut kept = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    drop(dropped);
    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();
    assert_eq!(backend.open_subscriptions(), 1);
    assert_eq!(next_event(&mut kept).await, Some(contracts_changed(1)));

    backend.end_subscriptions();

    assert_eq!(next_event(&mut kept).await, None);
    assert_eq!(backend.open_subscriptions(), 0);
}

#[tokio::test]
async fn the_fake_fails_the_subscriptions_a_test_makes_fail_and_then_subscribes_again() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::Subscribe, 1);

    let failed = backend.subscribe(&[Channel::Contracts]).await;
    let subscribed = backend.subscribe(&[Channel::Contracts]).await;

    assert!(matches!(failed, Err(BackendError::NotExecuted { .. })));
    assert!(subscribed.is_ok());
    assert_eq!(backend.open_subscriptions(), 1);
}

#[tokio::test]
async fn a_transition_that_stops_an_attempt_reaches_the_subscription_of_the_node_holding_it() {
    let backend = FakeBackend::new(backend_clock());
    let node_id = NodeId::generate();
    let mut events = backend.subscribe(&[Channel::Node(node_id)]).await.unwrap();
    let attempt = attempt_ref();

    backend
        .notify(Channel::Node(node_id), cancel_of(attempt.clone()))
        .await
        .unwrap();

    assert_eq!(next_event(&mut events).await, Some(cancel_of(attempt)));
}

const BRANCH_LEASE: Duration = LEASE_TTL;

/// A Broadcast to `eu` and `us` whose branches both have been claimed by a Session of their own group.
struct ClaimedBroadcast {
    clock: Arc<ManualClock>,
    backend: FakeBackend,
    call: NewCall,
}

async fn claimed_broadcast(tweak: impl FnOnce(&mut PolicySnapshot)) -> ClaimedBroadcast {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let mut call = broadcast_call();
    if let Some(policy) = call.record.policy.as_mut() {
        tweak(policy);
    }
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();
    for group in ["eu", "us"] {
        let session = SessionId::try_from(format!("session-{group}")).unwrap();
        let held = registration(RegId::generate(), &session, group, vec![create()], 4);
        backend.register(held.clone()).await.unwrap();
        let claimed = backend
            .claim_invocations(claim(held.reg_id, &session, &format!("claim-{group}"), 4))
            .await
            .unwrap();
        assert_eq!(
            claimed
                .invocations
                .iter()
                .map(|invocation| invocation.attempt_ref.clone())
                .collect::<Vec<_>>(),
            vec![branch_ref(call.call_id, &group.parse().unwrap(), 1)],
            "the Session of {group} claims the invocation of its own branch and no other"
        );
    }
    ClaimedBroadcast {
        clock,
        backend,
        call,
    }
}

impl ClaimedBroadcast {
    async fn branch(&self, group: &ostrel_gateway_proto::identifiers::GroupName) -> BranchRecord {
        branch_of(&self.backend, self.call.call_id, group).await
    }

    fn attempt(
        &self,
        group: &ostrel_gateway_proto::identifiers::GroupName,
        number: u32,
    ) -> AttemptRef {
        branch_ref(self.call.call_id, group, number)
    }

    async fn call_state(&self) -> CallState {
        self.backend
            .call(&self.call.call_id)
            .await
            .unwrap()
            .unwrap()
            .state
    }

    async fn assert_us_untouched(&self) {
        let us = self.branch(&us()).await;
        assert_eq!(
            (
                us.state,
                us.current_attempt.get(),
                us.retries,
                us.redeliveries
            ),
            (CallState::Running, 1, 0, 0),
            "the other branch is where it was"
        );
        assert!(
            us.attempts
                .iter()
                .all(|made| made.ended_at.is_none() && made.stopping.is_none()),
            "the other branch's attempt is live and not stopping"
        );
    }
}

fn lost_lease(attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn branch_report(percent: u32) -> Progress {
    Progress {
        percent: Some(percent),
        message: format!("{percent}% done"),
        at: None,
    }
}

fn recorded_report(percent: u32, at: Ts) -> Progress {
    Progress {
        at: Some(at.into()),
        ..branch_report(percent)
    }
}

impl ClaimedBroadcast {
    async fn heartbeat_of(
        &self,
        group: &str,
        node_id: NodeId,
        progress: Option<Progress>,
    ) -> AttemptState {
        let states = self
            .backend
            .progress(&[AttemptProgress {
                attempt_ref: self.attempt(&group.parse().unwrap(), 1),
                session_id: SessionId::try_from(format!("session-{group}")).unwrap(),
                node_id,
                lease_ttl: Duration::from_secs(60),
                progress: progress.map(reported),
            }])
            .await
            .unwrap();
        states.into_iter().next().unwrap()
    }

    async fn reported(&self) -> Option<Progress> {
        self.backend
            .call(&self.call.call_id)
            .await
            .unwrap()
            .unwrap()
            .progress
    }
}

#[tokio::test]
async fn the_fake_renews_a_branch_attempt_and_records_the_latest_report_of_any_branch_on_the_call()
{
    let fleet = claimed_broadcast(|_policy| {}).await;
    let node = NodeId::generate();
    assert_eq!(fleet.reported().await, None);

    let first = fleet
        .heartbeat_of("eu", node, Some(branch_report(10)))
        .await;
    let eu_report = fleet.reported().await;
    let second = fleet
        .heartbeat_of("us", node, Some(branch_report(20)))
        .await;
    let us_report = fleet.reported().await;
    let third = fleet
        .heartbeat_of("eu", node, Some(branch_report(30)))
        .await;
    let eu_again = fleet.reported().await;
    let bare = fleet.heartbeat_of("us", node, None).await;
    let after_bare = fleet.reported().await;

    assert_eq!(
        [first, second, third, bare],
        [
            AttemptState::Running,
            AttemptState::Running,
            AttemptState::Running,
            AttemptState::Running
        ],
        "a branch's attempt is renewed by its heartbeat"
    );
    assert_eq!(eu_report, Some(recorded_report(10, fleet.clock.now())));
    assert_eq!(us_report, Some(recorded_report(20, fleet.clock.now())));
    assert_eq!(eu_again, Some(recorded_report(30, fleet.clock.now())));
    assert_eq!(after_bare, Some(recorded_report(30, fleet.clock.now())));
    let eu_attempt = &fleet.branch(&eu_group()).await.attempts[0];
    assert_eq!(
        (
            eu_attempt.node_id,
            eu_attempt.lease_expires_at.unix_micros()
        ),
        (node, backend_now().unix_micros() + 60_000_000),
        "the branch's attempt is rehomed and its lease renewed"
    );
}

#[tokio::test]
async fn the_fake_tells_a_heartbeat_of_a_branch_attempt_that_is_not_live_it_is_gone_and_records_no_report()
 {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet
        .backend
        .complete(
            &fleet.attempt(&eu_group(), 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let ended = fleet
        .heartbeat_of("eu", NodeId::generate(), Some(branch_report(10)))
        .await;

    assert_eq!(ended, AttemptState::Gone);
    assert_eq!(fleet.reported().await, None);
}

#[tokio::test]
async fn the_fake_runs_each_branch_of_a_broadcast_as_the_attempt_of_the_session_of_its_group() {
    let fleet = claimed_broadcast(|_policy| {}).await;

    let eu = fleet.branch(&eu()).await;
    let us = fleet.branch(&us()).await;

    assert_eq!(
        (eu.state, us.state, fleet.call_state().await),
        (CallState::Running, CallState::Running, CallState::Running)
    );
    assert_eq!(
        eu.attempts
            .iter()
            .map(|made| (
                made.attempt.get(),
                made.session_id.clone(),
                made.group.clone()
            ))
            .collect::<Vec<_>>(),
        vec![(1, SessionId::try_from("session-eu").unwrap(), eu_group())]
    );
    assert_eq!(
        us.attempts
            .iter()
            .map(|made| (
                made.attempt.get(),
                made.session_id.clone(),
                made.group.clone()
            ))
            .collect::<Vec<_>>(),
        vec![(1, SessionId::try_from("session-us").unwrap(), us_group())]
    );
    assert_eq!(
        fleet
            .backend
            .expiry_entry(
                ExpiryKind::AttemptLease,
                &ExpirySubject::Attempt(fleet.attempt(&eu_group(), 1))
            )
            .map(|(_, due_at)| due_at.unix_micros()),
        Some(backend_now().unix_micros() + 30_000_000),
        "each branch's attempt holds a lease of its own"
    );
    assert_eq!(
        fleet.backend.expiry_entry(
            ExpiryKind::Queue,
            &ExpirySubject::Attempt(fleet.attempt(&eu_group(), 1))
        ),
        None,
        "the claim took the branch's invocation out of the queue"
    );
}

#[tokio::test]
async fn the_fake_does_not_claim_the_invocation_of_a_branch_for_another_group_or_after_its_queue_expiry()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(
            &call.call_id,
            broadcast_spec(Ts::try_from(backend_now().unix_micros() + 1_000_000).unwrap()),
        )
        .await
        .unwrap();
    let session = session_id();
    let elsewhere = registration(RegId::generate(), &session, "ap", vec![create()], 4);
    backend.register(elsewhere.clone()).await.unwrap();
    let held = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(held.clone()).await.unwrap();

    let other_group = backend
        .claim_invocations(claim(elsewhere.reg_id, &session, "c-ap", 4))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(1)).unwrap();
    let expired = backend
        .claim_invocations(claim(held.reg_id, &session, "c-eu", 4))
        .await
        .unwrap();

    assert_eq!(
        (other_group.invocations, expired.invocations),
        (Vec::new(), Vec::new())
    );
}

fn eu_group() -> ostrel_gateway_proto::identifiers::GroupName {
    eu()
}

fn us_group() -> ostrel_gateway_proto::identifiers::GroupName {
    us()
}

#[tokio::test]
async fn the_fake_retries_a_branch_whose_result_asks_for_a_retry_and_no_other_branch() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();

    let ended = fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 1),
            AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            },
            Next::RetryAt(retry_at),
        )
        .await
        .unwrap();

    assert!(matches!(
        ended,
        Completion::Accepted {
            is_final: false,
            ..
        }
    ));
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    assert_eq!(
        retry_entry(&fleet.backend, fleet.call.call_id, &eu_group()),
        Some(retry_at)
    );
    assert_eq!(
        retry_entry(&fleet.backend, fleet.call.call_id, &us_group()),
        None
    );
    assert_eq!(
        fleet.call_state().await,
        CallState::Running,
        "the call is not decided by a branch that backs off"
    );
    fleet.assert_us_untouched().await;
}

#[tokio::test]
async fn the_fake_ends_a_branch_whose_result_is_final_and_leaves_the_call_and_the_other_branch_running()
 {
    let fleet = claimed_broadcast(|_policy| {}).await;

    let ended = fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"eu"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert!(matches!(ended, Completion::Accepted { .. }));
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (
            eu.state,
            eu.outcome.map(|outcome| (outcome.code, outcome.attempts))
        ),
        (CallState::Completed, Some((i32::from(OutcomeCode::Ok), 1)))
    );
    assert_eq!(
        fleet.call_state().await,
        CallState::Running,
        "the fake decides no collect: the call does not complete from a branch end"
    );
    fleet.assert_us_untouched().await;
}

#[tokio::test]
async fn the_fake_knows_no_branch_attempt_a_result_does_not_name() {
    let fleet = claimed_broadcast(|_policy| {}).await;

    let wrong_number = fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 2),
            AttemptResult::Ok {
                result: Bytes::new(),
            },
            Next::Final,
        )
        .await
        .unwrap();
    let wrong_group = fleet
        .backend
        .complete(
            &branch_ref(fleet.call.call_id, &"ap".parse().unwrap(), 1),
            AttemptResult::Ok {
                result: Bytes::new(),
            },
            Next::Final,
        )
        .await
        .unwrap();

    assert_eq!(
        (wrong_number, wrong_group),
        (Completion::Gone, Completion::Gone)
    );
    assert_eq!(fleet.branch(&eu_group()).await.state, CallState::Running);
}

#[tokio::test]
async fn the_fake_redelivers_the_branch_whose_lease_ran_out_and_no_other_branch() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet.clock.advance(BRANCH_LEASE).unwrap();

    let lost = fleet
        .backend
        .resolve(lost_lease(
            &fleet.attempt(&eu(), 1),
            Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: fleet.call.deadline,
            },
        ))
        .await
        .unwrap();

    assert!(matches!(lost, Transition::Applied(_)), "{lost:?}");
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (
            eu.state,
            eu.current_attempt.get(),
            eu.redeliveries,
            eu.retries
        ),
        (CallState::Queued, 2, 1, 0)
    );
    assert_eq!(
        queue_entry(&fleet.backend, &fleet.attempt(&eu_group(), 2)),
        Some(fleet.call.deadline),
        "the next attempt of the branch waits in the queue of its group"
    );
    fleet.assert_us_untouched().await;
}

#[tokio::test]
async fn the_fake_backs_the_branch_whose_lease_ran_out_off_and_ends_it_when_no_retry_follows() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet.clock.advance(BRANCH_LEASE).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 40_000_000).unwrap();

    let retried = fleet
        .backend
        .resolve(lost_lease(
            &fleet.attempt(&eu(), 1),
            Next::RetryAt(retry_at),
        ))
        .await
        .unwrap();
    let ended = fleet
        .backend
        .resolve(lost_lease(&fleet.attempt(&us(), 1), Next::Final))
        .await
        .unwrap();

    assert!(matches!(retried, Transition::Applied(_)));
    assert!(matches!(ended, Transition::Applied(_)));
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    let us = fleet.branch(&us_group()).await;
    assert_eq!(
        (
            us.state,
            us.outcome.map(|outcome| (outcome.code, outcome.attempts))
        ),
        (
            CallState::Completed,
            Some((i32::from(OutcomeCode::ResponderLost), 1))
        )
    );
    assert_eq!(
        fleet.call_state().await,
        CallState::Backoff,
        "the call waits for the branch that retries, and is not decided by the one that ended"
    );
}

#[tokio::test]
async fn the_fake_leaves_a_branch_attempt_whose_lease_has_not_run_out_alone() {
    let fleet = claimed_broadcast(|_policy| {}).await;

    let lost = fleet
        .backend
        .resolve(lost_lease(
            &fleet.attempt(&eu(), 1),
            Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: fleet.call.deadline,
            },
        ))
        .await
        .unwrap();

    assert_eq!(lost, Transition::Stale);
    assert_eq!(fleet.branch(&eu_group()).await.state, CallState::Running);
}

#[tokio::test]
async fn the_fake_stops_the_branch_attempt_that_timed_out_and_backs_its_branch_off_for_the_retry() {
    let fleet = claimed_broadcast(|policy| policy.attempt_timeout_ms = Some(10_000)).await;
    fleet.clock.advance(Duration::from_secs(10)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 20_000_000).unwrap();

    let stopped = fleet
        .backend
        .resolve(attempt_timed_out(
            &fleet.attempt(&eu(), 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await
        .unwrap();

    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    assert_eq!(
        eu.attempts
            .iter()
            .map(|made| (
                made.ended_at,
                made.stopping
                    .as_ref()
                    .map(|stopping| stopping.reason.clone())
            ))
            .collect::<Vec<_>>(),
        vec![(None, Some("ATTEMPT_TIMEOUT".to_owned()))],
        "the attempt stays live while it stops"
    );
    fleet.assert_us_untouched().await;
}

#[tokio::test]
async fn the_fake_stops_the_branch_attempt_that_timed_out_with_the_timeout_pending_and_no_other_branch()
 {
    let fleet = claimed_broadcast(|policy| policy.attempt_timeout_ms = Some(10_000)).await;
    fleet.clock.advance(Duration::from_secs(10)).unwrap();

    let stopped = fleet
        .backend
        .resolve(attempt_timed_out(
            &fleet.attempt(&eu(), 1),
            Next::Stop {
                pending_outcome: attempt_timeout_outcome(),
            },
        ))
        .await
        .unwrap();

    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(eu.state, CallState::Running);
    assert_eq!(
        eu.pending_outcome.map(|pending| pending.detail_code),
        Some("ATTEMPT_TIMEOUT".to_owned())
    );
    assert_eq!(
        eu.attempts
            .iter()
            .map(|made| made
                .stopping
                .as_ref()
                .map(|stopping| stopping.reason.clone()))
            .collect::<Vec<_>>(),
        vec![Some("ATTEMPT_TIMEOUT".to_owned())]
    );
    fleet.assert_us_untouched().await;
}

#[tokio::test]
async fn the_fake_leaves_a_branch_attempt_whose_timeout_is_not_due_alone() {
    let fleet = claimed_broadcast(|policy| policy.attempt_timeout_ms = Some(10_000)).await;
    fleet.clock.advance(Duration::from_millis(9_999)).unwrap();

    let stopped = fleet
        .backend
        .resolve(attempt_timed_out(
            &fleet.attempt(&eu(), 1),
            Next::Stop {
                pending_outcome: attempt_timeout_outcome(),
            },
        ))
        .await
        .unwrap();

    assert_eq!(stopped, Transition::Stale);
    assert_eq!(fleet.branch(&eu_group()).await.state, CallState::Running);
}

#[tokio::test]
async fn the_fake_stops_the_branch_attempt_that_reported_no_progress_and_backs_its_branch_off() {
    let fleet = claimed_broadcast(|policy| policy.progress_interval_ms = Some(10_000)).await;
    fleet.clock.advance(Duration::from_secs(10)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 20_000_000).unwrap();

    let stopped = fleet
        .backend
        .resolve(progress_missed(
            &fleet.attempt(&eu(), 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await
        .unwrap();

    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    let eu = fleet.branch(&eu_group()).await;
    assert_eq!(
        (eu.state, eu.current_attempt.get(), eu.retries),
        (CallState::Backoff, 2, 1)
    );
    assert_eq!(
        eu.attempts
            .iter()
            .map(|made| made
                .stopping
                .as_ref()
                .map(|stopping| stopping.reason.clone()))
            .collect::<Vec<_>>(),
        vec![Some("PROGRESS_TIMEOUT".to_owned())]
    );
    fleet.assert_us_untouched().await;
}

fn with_a_minute(clock: &ManualClock) -> NewCall {
    NewCall {
        deadline: Ts::try_from(clock.now().unix_micros() + 60_000_000).unwrap(),
        ..admitted_call()
    }
}

#[tokio::test]
async fn the_fake_does_not_dispatch_a_call_at_or_past_its_deadline() {
    for past in [0, 1] {
        let clock = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&clock));
        let call = with_a_minute(&clock);
        backend.admit(call.clone()).await.unwrap();
        clock
            .set(Ts::try_from(call.deadline.unix_micros() + past).unwrap())
            .unwrap();

        let dispatched = backend
            .dispatch(&call.call_id, spec("eu", call.deadline))
            .await
            .unwrap();

        assert_eq!(dispatched, Transition::Stale, "{past} µs past it");
        assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
    }
}

#[tokio::test]
async fn the_fake_does_not_dispatch_a_retry_before_its_time_even_while_a_claim_hides_its_entry() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = with_a_minute(&clock);
    backend.admit(call.clone()).await.unwrap();
    let retry_at = Ts::try_from(clock.now().unix_micros() + 1_000_000).unwrap();
    backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::RetryAt(retry_at),
        })
        .await
        .unwrap();
    let second = DispatchSpec {
        attempt: AttemptNumber::try_from(2).unwrap(),
        ..spec("eu", call.deadline)
    };

    clock
        .set(Ts::try_from(retry_at.unix_micros() - 1).unwrap())
        .unwrap();
    let early = backend
        .dispatch(&call.call_id, second.clone())
        .await
        .unwrap();
    clock.set(retry_at).unwrap();
    backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::RetryDue,
            10,
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    let claimed = backend.dispatch(&call.call_id, second).await.unwrap();

    assert_eq!(early, Transition::Stale);
    assert!(matches!(claimed, Transition::Applied(_)), "{claimed:?}");
}

#[tokio::test]
async fn the_fake_leaves_an_entry_moved_after_its_claim_when_it_is_acknowledged() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = with_a_minute(&clock);
    backend.admit(call.clone()).await.unwrap();
    let subject = ExpirySubject::Call(call.call_id);
    let (id, due_at) = backend
        .expiry_entry(ExpiryKind::Dispatch, &subject)
        .expect("an admitted call has a watchdog");
    clock.set(due_at).unwrap();
    backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    backend.set_expiry_due(
        ExpiryKind::Dispatch,
        &subject,
        Ts::try_from(due_at.unix_micros() + 5).unwrap(),
    );

    backend
        .ack_expired(
            ExpiryKind::Dispatch,
            &unclaimed(),
            std::slice::from_ref(&id),
        )
        .await
        .unwrap();

    assert_eq!(
        backend
            .expiry_entry(ExpiryKind::Dispatch, &subject)
            .map(|(_, due)| due.unix_micros()),
        Some(due_at.unix_micros() + 5)
    );
}

#[tokio::test]
async fn the_fake_answers_stale_to_the_failure_of_a_branch_that_names_another_attempt_or_a_branch_not_in_backoff()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    let named = |group: &ostrel_gateway_proto::identifiers::GroupName, attempt: u32| Resolve {
        reason: ResolveReason::Fail {
            outcome: no_responders(),
        },
        target: ResolveTarget::Branch {
            call_id: call.call_id,
            branch: Branch::Group(group.clone()),
            attempt: AttemptNumber::try_from(attempt).unwrap(),
        },
        next: Next::Final,
    };

    assert_eq!(
        backend.resolve(named(&eu(), 1)).await.unwrap(),
        Transition::Stale,
        "the branch backs off for its second attempt"
    );
    assert_eq!(
        backend.resolve(named(&us(), 1)).await.unwrap(),
        Transition::Stale,
        "the other branch is queued"
    );
    assert!(matches!(
        backend.resolve(named(&eu(), 2)).await.unwrap(),
        Transition::Applied(_)
    ));
}

fn branch_result(
    group: &str,
    outcome: Option<Outcome>,
    payload: &[u8],
) -> ostrel_gateway_proto::ostrel::gateway::v1::BranchResult {
    ostrel_gateway_proto::ostrel::gateway::v1::BranchResult {
        group: group.to_owned(),
        outcome,
        payload: payload.to_vec(),
    }
}

async fn ended_outcome(
    fleet: &ClaimedBroadcast,
    group: &ostrel_gateway_proto::identifiers::GroupName,
) -> Option<Outcome> {
    fleet.branch(group).await.outcome
}

#[tokio::test]
async fn the_fake_reads_no_result_of_a_call_it_does_not_hold() {
    let backend = FakeBackend::new(backend_clock());
    let unknown = call_id();

    assert_eq!(
        backend
            .branch_results(&unknown, &BTreeSet::new())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        backend.take_calls(),
        vec![FakeCall::BranchResults {
            call_id: unknown,
            excluded: BTreeSet::new()
        }],
        "the read is recorded"
    );
}

#[tokio::test]
async fn the_fake_reads_no_branch_of_a_unicast_call_running_or_completed() {
    let backend = FakeBackend::new(backend_clock());
    let (call, _attempt) = running(&backend).await;
    assert_eq!(
        backend
            .branch_results(&call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "a running unicast call"
    );

    let backend = FakeBackend::new(backend_clock());
    let done = completed(&backend).await;
    assert_eq!(
        backend
            .branch_results(&done.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "a completed unicast call has the one result `result` reads and no branch"
    );
}

#[tokio::test]
async fn the_fake_reads_no_branch_of_a_broadcast_before_its_dispatch_or_while_no_branch_ended() {
    let backend = FakeBackend::new(backend_clock());
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    assert_eq!(
        backend
            .branch_results(&call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "not dispatched"
    );

    backend
        .dispatch(&call.call_id, broadcast_spec(call.deadline))
        .await
        .unwrap();
    assert_eq!(
        backend
            .branch_results(&call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "dispatched, every branch queued"
    );

    let fleet = claimed_broadcast(|_policy| {}).await;
    assert_eq!(
        fleet
            .backend
            .branch_results(&fleet.call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "every branch running"
    );
}

#[tokio::test]
async fn the_fake_reads_the_branch_that_ended_with_its_response_and_not_the_one_that_runs() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet
        .backend
        .complete(
            &fleet.attempt(&us(), 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"us-response"),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let read = fleet
        .backend
        .branch_results(&fleet.call.call_id, &BTreeSet::new())
        .await
        .unwrap();

    let outcome = ended_outcome(&fleet, &us_group()).await;
    assert_eq!(
        outcome.as_ref().map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::Ok))
    );
    assert_eq!(
        read,
        Some(vec![branch_result("us", outcome, b"us-response")]),
        "the branch that answered, with its own outcome and response; the running branch is not read"
    );
}

#[tokio::test]
async fn the_fake_reads_the_ended_branches_in_the_order_of_the_dispatch_and_a_failed_one_without_response()
 {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet
        .backend
        .complete(
            &fleet.attempt(&us(), 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"us"),
            },
            Next::Final,
        )
        .await
        .unwrap();
    fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 1),
            AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            },
            Next::Final,
        )
        .await
        .unwrap();

    let read = fleet
        .backend
        .branch_results(&fleet.call.call_id, &BTreeSet::new())
        .await
        .unwrap();

    let failed = ended_outcome(&fleet, &eu_group()).await;
    assert_ne!(
        failed.as_ref().map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::Ok))
    );
    let answered = ended_outcome(&fleet, &us_group()).await;
    assert_eq!(
        read,
        Some(vec![
            branch_result("eu", failed, b""),
            branch_result("us", answered, b"us"),
        ]),
        "dispatch order, whatever the order of the ends; a branch that did not answer carries no response"
    );
}

#[tokio::test]
async fn the_fake_does_not_read_a_branch_that_backs_off_for_a_retry_or_waits_queued_for_it() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();
    fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 1),
            AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            },
            Next::RetryAt(retry_at),
        )
        .await
        .unwrap();
    assert_eq!(
        fleet
            .backend
            .branch_results(&fleet.call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "a branch that backs off for a retry has not ended"
    );

    fleet.clock.set(retry_at).unwrap();
    fleet
        .backend
        .dispatch(
            &fleet.call.call_id,
            DispatchSpec {
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Group(eu()),
                    group: eu(),
                },
                attempt: AttemptNumber::try_from(2).unwrap(),
                collect: None,
                ..spec("eu", fleet.call.deadline)
            },
        )
        .await
        .unwrap();
    assert_eq!(
        fleet
            .backend
            .branch_results(&fleet.call.call_id, &BTreeSet::new())
            .await
            .unwrap(),
        Some(Vec::new()),
        "nor has a branch whose retry is queued"
    );
}

#[tokio::test]
async fn the_fake_leaves_the_excluded_groups_out_of_what_it_reads_and_ignores_unknown_ones() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet
        .backend
        .complete(
            &fleet.attempt(&us(), 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"us-response"),
            },
            Next::Final,
        )
        .await
        .unwrap();
    let id = fleet.call.call_id;
    let excluding = |groups: &[&str]| -> BTreeSet<String> {
        groups.iter().map(|group| (*group).to_owned()).collect()
    };

    let all = fleet
        .backend
        .branch_results(&id, &BTreeSet::new())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(
        fleet
            .backend
            .branch_results(&id, &excluding(&[all[0].group.as_str()]))
            .await
            .unwrap(),
        Some(Vec::new()),
        "the group the reader has is not returned"
    );
    assert_eq!(
        fleet
            .backend
            .branch_results(&id, &excluding(&["nowhere"]))
            .await
            .unwrap(),
        Some(all),
        "a group the call lacks is ignored"
    );
}

#[tokio::test]
async fn the_fake_reads_the_branch_that_ended_before_any_claim_without_response() {
    let backend = FakeBackend::new(backend_clock());
    let retry_at = Ts::try_from(LOCAL_START_MICROS + 60_000_000).unwrap();
    let call = broadcast_with_eu_backing_off(&backend, retry_at).await;
    backend
        .resolve(fail_branch(call.call_id, &eu(), Next::Final))
        .await
        .unwrap();

    let read = backend
        .branch_results(&call.call_id, &BTreeSet::new())
        .await
        .unwrap();

    let outcome = branch_of(&backend, call.call_id, &eu()).await.outcome;
    assert_eq!(
        outcome.as_ref().map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::NoResponders))
    );
    assert_eq!(read, Some(vec![branch_result("eu", outcome, b"")]));
}

mod broadcast_decision {
    use std::collections::BTreeSet;

    use ostrel_backend::types::{AttemptResult, DecidedOutcome, Next};
    use ostrel_backend::{Backend, BackendError};
    use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};

    use crate::test_support::{BroadcastFixture, CallSettings};

    fn outcome(code: OutcomeCode) -> Outcome {
        Outcome {
            code: code.into(),
            executed: Executed::Unknown.into(),
            ..Outcome::default()
        }
    }

    async fn answer(fleet: &BroadcastFixture, group: &str, response: &'static [u8]) {
        fleet
            .backend
            .complete(
                &fleet.attempt(group, 1),
                AttemptResult::Ok {
                    result: bytes::Bytes::from_static(response),
                },
                Next::Final,
            )
            .await
            .expect("the branch accepts its result");
    }

    #[tokio::test]
    async fn the_fake_reads_the_branches_in_the_order_they_were_dispatched_not_in_the_order_of_their_names()
     {
        let fleet = BroadcastFixture::running_in(
            &["us", "eu", "ap"],
            CallSettings::default(),
            |_policy| {},
        )
        .await;
        answer(&fleet, "ap", b"a").await;
        answer(&fleet, "eu", b"e").await;
        answer(&fleet, "us", b"u").await;

        let read = fleet
            .backend
            .branch_results(&fleet.call_id, &BTreeSet::new())
            .await
            .unwrap()
            .expect("the call is held");

        assert_eq!(
            read.iter()
                .map(|result| result.group.as_str())
                .collect::<Vec<_>>(),
            vec!["us", "eu", "ap"]
        );
        let record = fleet.record().await;
        assert_eq!(
            record
                .branches
                .iter()
                .map(|branch| branch.branch.to_string())
                .collect::<Vec<_>>(),
            vec!["us", "eu", "ap"],
            "the record lists them in the same order"
        );
    }

    #[tokio::test]
    async fn a_decided_broadcast_reads_its_snapshot_with_every_branch_and_the_record_carries_the_decision()
     {
        let fleet =
            BroadcastFixture::running_in(&["us", "eu"], CallSettings::default(), |_policy| {})
                .await;
        answer(&fleet, "eu", b"e").await;
        let eu = fleet.branch("eu").await.outcome;
        let stopping = outcome(OutcomeCode::Cancelled);

        fleet
            .backend
            .decide(fleet.call_id, outcome(OutcomeCode::Ok), &stopping);

        let snapshot = vec![
            BranchResult {
                group: "us".to_owned(),
                outcome: Some(stopping),
                payload: Vec::new(),
            },
            BranchResult {
                group: "eu".to_owned(),
                outcome: eu,
                payload: b"e".to_vec(),
            },
        ];
        assert_eq!(
            fleet
                .backend
                .branch_results(&fleet.call_id, &BTreeSet::new())
                .await
                .unwrap(),
            Some(snapshot.clone())
        );
        assert_eq!(
            fleet.record().await.decided_outcome,
            Some(DecidedOutcome {
                outcome: outcome(OutcomeCode::Ok),
                branches: snapshot,
            })
        );
    }

    #[tokio::test]
    async fn a_failed_read_of_the_branches_of_a_decided_broadcast_is_the_scripted_failure() {
        let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
        fleet.backend.decide(
            fleet.call_id,
            outcome(OutcomeCode::Ok),
            &outcome(OutcomeCode::Cancelled),
        );
        fleet
            .backend
            .fail(crate::test_backend::FailingMethod::BranchResults, 1);

        let error = fleet
            .backend
            .branch_results(&fleet.call_id, &BTreeSet::new())
            .await
            .unwrap_err();

        assert!(
            matches!(error, BackendError::NotExecuted { .. }),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_held_read_of_the_branches_answers_what_it_read_before_the_hold() {
        let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
        answer(&fleet, "eu", b"e").await;
        let gate = fleet.backend.hold_next_branch_read();
        let nothing_excluded = BTreeSet::new();

        let (read, ()) = tokio::join!(
            fleet
                .backend
                .branch_results(&fleet.call_id, &nothing_excluded),
            async {
                gate.entered().await;
                answer(&fleet, "us", b"u").await;
                gate.release();
            }
        );

        assert_eq!(
            read.unwrap().expect("the call is held").len(),
            1,
            "the branch that ended while the read was held is not in it"
        );
        assert_eq!(
            fleet
                .backend
                .branch_results(&fleet.call_id, &BTreeSet::new())
                .await
                .unwrap()
                .expect("the call is held")
                .len(),
            2,
            "the hold is spent: the next read is not held and sees both"
        );
    }
}

#[tokio::test]
async fn the_fake_keeps_the_latest_report_of_a_live_attempt_on_the_call_record_and_a_heartbeat_without_one_leaves_it()
 {
    use crate::test_support::{CallFixture, CallSettings};
    let fixture = CallFixture::running(CallSettings::default()).await;
    let heartbeat = |progress: Option<Progress>| AttemptProgress {
        attempt_ref: fixture.attempt.clone(),
        session_id: fixture.session.clone(),
        node_id: fixture.node_id,
        lease_ttl: LEASE_TTL,
        progress: progress.map(reported),
    };
    let first = Progress {
        percent: Some(10),
        message: "first".to_owned(),
        at: None,
    };
    let second = Progress {
        percent: None,
        message: String::new(),
        at: None,
    };
    let now = fixture.clock.now();
    let stamped = |report: &Progress| Progress {
        at: Some(now.into()),
        ..report.clone()
    };
    let recorded = || async { fixture.record().await.progress };

    assert_eq!(recorded().await, None, "nothing was reported yet");
    fixture
        .backend
        .progress(&[heartbeat(Some(first.clone()))])
        .await
        .expect("the heartbeat is accepted");
    assert_eq!(recorded().await, Some(stamped(&first)));
    fixture
        .backend
        .progress(&[heartbeat(None)])
        .await
        .expect("the heartbeat is accepted");
    assert_eq!(
        recorded().await,
        Some(stamped(&first)),
        "a heartbeat reports nothing"
    );
    fixture
        .backend
        .progress(&[heartbeat(Some(second.clone()))])
        .await
        .expect("the heartbeat is accepted");
    assert_eq!(
        recorded().await,
        Some(stamped(&second)),
        "the latest report wins"
    );
}

#[tokio::test]
async fn the_fake_stamps_a_report_with_its_own_time_and_keeps_the_first_stamp_of_an_entry_sent_again()
 {
    use crate::test_support::{CallFixture, CallSettings};
    let fixture = CallFixture::running(CallSettings::default()).await;
    let entry = AttemptProgress {
        attempt_ref: fixture.attempt.clone(),
        session_id: fixture.session.clone(),
        node_id: fixture.node_id,
        lease_ttl: LEASE_TTL,
        progress: Some(reported(Progress {
            percent: Some(10),
            message: "carried".to_owned(),
            at: Some(Ts::UNIX_EPOCH.into()),
        })),
    };
    let first_at = fixture.clock.now();

    fixture
        .backend
        .progress(std::slice::from_ref(&entry))
        .await
        .expect("accepted");
    fixture
        .clock
        .advance(Duration::from_secs(5))
        .expect("the clock advances");
    fixture
        .backend
        .progress(std::slice::from_ref(&entry))
        .await
        .expect("accepted");

    assert_eq!(
        fixture.record().await.progress,
        Some(Progress {
            percent: Some(10),
            message: "carried".to_owned(),
            at: Some(first_at.into()),
        })
    );
}

#[tokio::test]
async fn the_fake_records_an_entry_anew_when_another_report_replaced_it_since() {
    use crate::test_support::{CallFixture, CallSettings};
    let fixture = CallFixture::running(CallSettings::default()).await;
    let entry = |message: &str| AttemptProgress {
        attempt_ref: fixture.attempt.clone(),
        session_id: fixture.session.clone(),
        node_id: fixture.node_id,
        lease_ttl: LEASE_TTL,
        progress: Some(reported(Progress {
            percent: Some(10),
            message: message.to_owned(),
            at: None,
        })),
    };
    let (a, b) = (entry("a"), entry("bb"));

    for sent in [&a, &b] {
        fixture
            .backend
            .progress(std::slice::from_ref(sent))
            .await
            .expect("accepted");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the clock advances");
    }
    let again_at = fixture.clock.now();
    fixture
        .backend
        .progress(std::slice::from_ref(&a))
        .await
        .expect("accepted");

    assert_eq!(
        fixture.record().await.progress,
        Some(Progress {
            percent: Some(10),
            message: "a".to_owned(),
            at: Some(again_at.into()),
        }),
        "only the last report is remembered, so the first sent after another is recorded anew"
    );
}

#[tokio::test]
async fn the_fake_answers_the_waits_a_test_scripts_and_then_waits_as_it_does_unscripted() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend.script_waits([TransitionReply::Stale, TransitionReply::NotExecuted]);
    let until = call.deadline;

    let stale = backend.wait_one(&call.call_id, until, None).await.unwrap();
    let failed = backend.wait_one(&call.call_id, until, None).await;
    let applied = backend.wait_one(&call.call_id, until, None).await.unwrap();

    assert_eq!(stale, Transition::Stale);
    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert!(matches!(applied, Transition::Applied(_)), "{applied:?}");
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Waiting));
}

fn span(byte: u8) -> ostrel_backend::types::SpanId {
    ostrel_backend::types::SpanId::try_from([byte; 8]).unwrap()
}

#[tokio::test]
async fn the_fake_stores_the_span_id_of_a_call_it_admits() {
    let backend = FakeBackend::new(backend_clock());
    let (call, registration) = queued(&backend, "eu").await;

    backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            3,
        ))
        .await
        .unwrap();

    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(record.span_id, call.span_id);
}

#[tokio::test]
async fn the_fake_replays_an_admission_whatever_span_id_the_repeat_carries_and_a_claim_as_it_was_first_answered()
 {
    let backend = FakeBackend::new(backend_clock());
    let (call, registration) = queued(&backend, "eu").await;
    let again = NewCall {
        span_id: span(9),
        ..call.clone()
    };

    let replayed = backend.admit(again).await.unwrap();
    let request = claim(registration.reg_id, &registration.session_id, "c-1", 2);
    let first = backend.claim_invocations(request.clone()).await.unwrap();
    let repeat = backend.claim_invocations(request).await.unwrap();

    assert_eq!(
        replayed,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        }
    );
    assert_eq!(
        backend.call(&call.call_id).await.unwrap().unwrap().span_id,
        call.span_id
    );
    assert_eq!(repeat, first);
}

fn span_spec(group: &str, queue_expires_at: Ts, id: ostrel_backend::types::SpanId) -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            span_id: id,
            branch: Branch::Unicast,
            group: group.parse().unwrap(),
        },
        ..spec(group, queue_expires_at)
    }
}

#[tokio::test]
async fn the_fake_gives_the_attempt_the_span_id_its_dispatch_carried_in_the_claim_and_the_record() {
    let backend = FakeBackend::new(backend_clock());
    let registration = registration(RegId::generate(), &session_id(), "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, span_spec("eu", call.deadline, span(7)))
        .await
        .unwrap();

    let claimed = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            2,
        ))
        .await
        .unwrap();

    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        vec![span(7)]
    );
    let record = backend.call(&call.call_id).await.unwrap().unwrap();
    assert_eq!(
        record.branches[0]
            .attempts
            .iter()
            .map(|attempt| attempt.span_id)
            .collect::<Vec<_>>(),
        vec![span(7)]
    );
    assert_eq!(
        record.branches[0].dispatched,
        vec![ostrel_backend::types::DispatchedAttempt {
            attempt: AttemptNumber::FIRST,
            span_id: span(7),
            queued_at: Ts::UNIX_EPOCH,
            unclaimed_end: None,
        }]
    );
}

#[tokio::test]
async fn the_fake_gives_each_branch_of_a_broadcast_the_span_id_its_own_dispatch_carried() {
    let backend = FakeBackend::new(backend_clock());
    let call = broadcast_call();
    backend.admit(call.clone()).await.unwrap();
    let spec = DispatchSpec {
        target: Target::Broadcast {
            branches: vec![
                ostrel_backend::types::BranchTarget {
                    group: eu(),
                    span_id: span(1),
                },
                ostrel_backend::types::BranchTarget {
                    group: us(),
                    span_id: span(2),
                },
            ],
        },
        ..broadcast_spec(call.deadline)
    };
    backend.dispatch(&call.call_id, spec).await.unwrap();
    let mut claimed = Vec::new();
    for group in ["eu", "us"] {
        let session = SessionId::try_from(format!("session-{group}")).unwrap();
        let held = registration(RegId::generate(), &session, group, vec![create()], 4);
        backend.register(held.clone()).await.unwrap();
        let invocations = backend
            .claim_invocations(claim(held.reg_id, &session, &format!("claim-{group}"), 4))
            .await
            .unwrap();
        claimed.extend(
            invocations
                .invocations
                .into_iter()
                .map(|invocation| (invocation.attempt_ref.branch, invocation.attempt_span_id)),
        );
    }

    assert_eq!(
        claimed,
        vec![
            (Branch::Group(eu()), span(1)),
            (Branch::Group(us()), span(2))
        ]
    );
    let us_branch = branch_of(&backend, call.call_id, &us()).await;
    assert_eq!(
        (us_branch.dispatched, us_branch.attempts[0].span_id),
        (
            vec![ostrel_backend::types::DispatchedAttempt {
                attempt: AttemptNumber::FIRST,
                span_id: span(2),
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            }],
            span(2)
        )
    );
}

#[tokio::test]
async fn the_fake_gives_a_redelivered_attempt_the_span_id_of_its_redelivery_and_keeps_the_first_of_a_repeat()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let registration = registration(RegId::generate(), &session_id(), "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, span_spec("eu", call.deadline, span(7)))
        .await
        .unwrap();
    let first = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            1,
        ))
        .await
        .unwrap();
    clock.advance(LEASE_TTL).unwrap();
    let redeliver = |id| {
        lost_lease(
            &first.invocations[0].attempt_ref,
            Next::Redeliver {
                queue_expires_at: call.deadline,
                span_id: id,
            },
        )
    };

    let redelivered = backend.resolve(redeliver(span(8))).await.unwrap();
    let repeated = backend.resolve(redeliver(span(9))).await.unwrap();
    let renewed = self::registration(
        RegId::generate(),
        &SessionId::try_from("session-2").unwrap(),
        "eu",
        vec![create()],
        4,
    );
    backend.register(renewed.clone()).await.unwrap();
    let second = backend
        .claim_invocations(claim(renewed.reg_id, &renewed.session_id, "c-2", 1))
        .await
        .unwrap();

    assert!(
        matches!(redelivered, Transition::Applied(_)),
        "{redelivered:?}"
    );
    assert_eq!(repeated, Transition::Stale);
    assert_eq!(
        second
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        vec![span(8)]
    );
    assert_eq!(
        backend.call(&call.call_id).await.unwrap().unwrap().branches[0].dispatched,
        vec![
            ostrel_backend::types::DispatchedAttempt {
                attempt: AttemptNumber::FIRST,
                span_id: span(7),
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            },
            ostrel_backend::types::DispatchedAttempt {
                attempt: AttemptNumber::try_from(2).unwrap(),
                span_id: span(8),
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            },
        ]
    );
}

/// A registration in `eu` and, queued ahead of one call it may claim, `junk` calls whose queue expiry has come:
/// entries a claim passes over. Returns the call it may claim, and the registration.
async fn junk_ahead_of_one_claimable(
    backend: &FakeBackend,
    clock: &ManualClock,
    junk: usize,
) -> (NewCall, Registration) {
    let session = session_id();
    let registration = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let soon = Ts::try_from(backend_now().unix_micros() + 1_000_000).unwrap();
    for _ in 0..junk {
        let call = dispatchable_call();
        backend.admit(call.clone()).await.unwrap();
        backend
            .dispatch(&call.call_id, spec("eu", soon))
            .await
            .unwrap();
    }
    let claimable = dispatchable_call();
    backend.admit(claimable.clone()).await.unwrap();
    backend
        .dispatch(&claimable.call_id, spec("eu", claimable.deadline))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(2)).unwrap();
    (claimable, registration)
}

#[tokio::test]
async fn the_fake_passes_over_at_most_the_bound_of_a_queue_and_says_it_stopped() {
    for (junk, expected) in [(255, (1, false)), (256, (1, false)), (257, (0, true))] {
        let clock = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&clock));
        let (_, registration) = junk_ahead_of_one_claimable(&backend, &clock, junk).await;

        let claimed = backend
            .claim_invocations(claim(
                registration.reg_id,
                &registration.session_id,
                "c-1",
                4,
            ))
            .await
            .unwrap();

        assert_eq!(
            (claimed.invocations.len(), claimed.continuation.is_some()),
            expected,
            "{junk} entries passed over ahead of the claimable one"
        );
    }
}

fn continuing(registration: &Registration, claim_id: &str, after: &Claimed) -> ClaimRequest {
    ClaimRequest {
        continuation: after.continuation.clone(),
        ..claim(registration.reg_id, &registration.session_id, claim_id, 4)
    }
}

#[tokio::test]
async fn the_fake_goes_on_from_the_continuation_and_a_claim_without_one_starts_at_the_head() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (claimable, registration) = junk_ahead_of_one_claimable(&backend, &clock, 600).await;
    let first = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            4,
        ))
        .await
        .unwrap();
    let second = backend
        .claim_invocations(continuing(&registration, "c-2", &first))
        .await
        .unwrap();
    let third = backend
        .claim_invocations(continuing(&registration, "c-3", &second))
        .await
        .unwrap();
    let fresh = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-4",
            4,
        ))
        .await
        .unwrap();

    let answers: Vec<_> = [&first, &second, &third, &fresh]
        .iter()
        .map(|claimed| (claimed.invocations.len(), claimed.continuation.is_some()))
        .collect();
    assert_eq!(
        answers,
        vec![(0, true), (0, true), (1, false), (0, true)],
        "the chain reaches the claimable call in three claims and takes it once ({claimable:?}); a claim without a continuation passes the bound again from the head"
    );
}

#[tokio::test]
async fn a_claim_the_fake_replays_returns_its_stopped_answer_with_its_continuation() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, registration) = junk_ahead_of_one_claimable(&backend, &clock, 257).await;
    let request = claim(registration.reg_id, &registration.session_id, "c-1", 4);

    let first = backend.claim_invocations(request.clone()).await.unwrap();
    let again = backend.claim_invocations(request).await.unwrap();
    let next = backend
        .claim_invocations(continuing(&registration, "c-2", &first))
        .await
        .unwrap();

    assert!(first.continuation.is_some(), "the first claim stopped");
    assert_eq!(again, first);
    assert_eq!(
        (next.invocations.len(), next.continuation.is_some()),
        (1, false)
    );
}

#[tokio::test]
async fn the_fake_refuses_a_continuation_of_another_registration_or_a_garbled_one() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (_, registration) = junk_ahead_of_one_claimable(&backend, &clock, 257).await;
    let first = backend
        .claim_invocations(claim(
            registration.reg_id,
            &registration.session_id,
            "c-1",
            4,
        ))
        .await
        .unwrap();
    let foreign = ClaimRequest {
        reg_id: RegId::generate(),
        ..continuing(&registration, "c-2", &first)
    };
    let garbled = ClaimRequest {
        continuation: Some(ClaimContinuation::try_from("garbled").unwrap()),
        ..continuing(&registration, "c-3", &first)
    };

    for request in [foreign, garbled] {
        let refused = backend.claim_invocations(request).await.unwrap_err();

        assert!(
            matches!(&refused, BackendError::Invalid { detail } if detail.contains("is not a continuation handed out by a claim of registration")),
            "{refused:?}"
        );
    }
}

fn reaper_claim_id(text: &str) -> ClaimId {
    ClaimId::try_from(text).expect("a test claim id is not empty")
}

async fn fake_with_a_due_dispatch() -> (Arc<ManualClock>, FakeBackend, CallId) {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    (clock, backend, call.call_id)
}

#[tokio::test]
async fn the_fake_returns_the_same_entries_to_a_claim_sent_again_and_leaves_the_hold_where_the_first_claim_put_it()
 {
    let (clock, backend, call_id) = fake_with_a_due_dispatch().await;
    let id = reaper_claim_id("reaper-a");
    let first = backend
        .claim_expired(id.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(10)).unwrap();

    let again = backend
        .claim_expired(id, ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(19)).unwrap();
    let before_the_hold_ends = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(1)).unwrap();
    let at_the_hold_end = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(first.len(), 1);
    assert_eq!(again, first);
    assert_eq!(first[0].subject(), &ExpirySubject::Call(call_id));
    assert_eq!(before_the_hold_ends, Vec::new());
    assert_eq!(
        at_the_hold_end, first,
        "the repeat did not extend the hold of the first claim"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_claim_id_sent_again_with_another_batch() {
    let (_clock, backend, _call_id) = fake_with_a_due_dispatch().await;
    let id = reaper_claim_id("reaper-a");
    backend
        .claim_expired(id.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    let reused = backend
        .claim_expired(id, ExpiryKind::Dispatch, 5, CLAIM_TTL)
        .await;

    assert!(
        matches!(reused, Err(BackendError::Invalid { .. })),
        "{reused:?}"
    );
}

#[tokio::test]
async fn the_fake_makes_the_entries_of_a_released_claim_due_at_once_and_forgets_the_claim() {
    let (_clock, backend, _call_id) = fake_with_a_due_dispatch().await;
    let id = reaper_claim_id("reaper-a");
    let claimed = backend
        .claim_expired(id.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    backend
        .release_expired(ExpiryKind::Dispatch, &id)
        .await
        .unwrap();
    backend
        .release_expired(ExpiryKind::Dispatch, &id)
        .await
        .unwrap();
    let other = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    let released_again = backend
        .claim_expired(id, ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(other, claimed);
    assert_eq!(
        released_again,
        Vec::new(),
        "the other claim holds the entry now"
    );
}

#[tokio::test]
async fn the_fake_does_not_return_what_another_claim_took_after_the_hold_lapsed() {
    let (clock, backend, _call_id) = fake_with_a_due_dispatch().await;
    let id = reaper_claim_id("reaper-a");
    backend
        .claim_expired(id.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();
    clock.advance(CLAIM_TTL).unwrap();
    let taken = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    let repeated = backend
        .claim_expired(id, ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert_eq!(taken.len(), 1);
    assert_eq!(repeated, Vec::new());
}

#[tokio::test]
async fn the_fake_applies_a_claim_by_id_whose_answer_the_test_loses() {
    let (_clock, backend, _call_id) = fake_with_a_due_dispatch().await;
    let id = reaper_claim_id("reaper-a");
    backend.fail(FailingMethod::ClaimExpiredAnswerLost, 1);

    let lost = backend
        .claim_expired(id.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await;
    let repeated = backend
        .claim_expired(id, ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await
        .unwrap();

    assert!(
        matches!(lost, Err(BackendError::Ambiguous { .. })),
        "{lost:?}"
    );
    assert_eq!(
        repeated.len(),
        1,
        "the lost claim was applied and the repeat returns it"
    );
}

mod reselection {
    use super::*;

    async fn queued_unassigned() -> (Arc<ManualClock>, FakeBackend, NewCall, Ts) {
        let clock = backend_clock();
        let backend = FakeBackend::new(Arc::clone(&clock));
        let call = dispatchable_call();
        backend.admit(call.clone()).await.unwrap();
        let queue_expires_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();
        let queued = backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    target: Target::Unassigned {
                        span_id: ostrel_backend::types::SpanId::from_nonzero(
                            std::num::NonZeroU64::MIN,
                        ),
                        allowed_groups: None,
                    },
                    ..spec("eu", queue_expires_at)
                },
            )
            .await
            .unwrap();
        assert!(matches!(queued, Transition::Applied(_)), "{queued:?}");
        (clock, backend, call, queue_expires_at)
    }

    fn reselected(call_id: CallId, queue_expires_at: Ts) -> Resolve {
        Resolve {
            reason: ResolveReason::QueueReselected {
                group: "us".parse().unwrap(),
                queue_expires_at,
            },
            target: ResolveTarget::Attempt(AttemptRef {
                call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            }),
            next: Next::Final,
        }
    }

    #[tokio::test]
    async fn the_fake_answers_stale_to_the_reselection_of_an_unassigned_invocation_before_its_expiry()
     {
        let (clock, backend, call, queue_expires_at) = queued_unassigned().await;
        clock.advance(Duration::from_micros(4_999_999)).unwrap();
        let later = Ts::try_from(queue_expires_at.unix_micros() + 5_000_000).unwrap();

        let answer = backend.resolve(reselected(call.call_id, later)).await;

        assert_eq!(answer.as_ref().ok(), Some(&Transition::Stale), "{answer:?}");
        assert_eq!(backend.state_of(&call.call_id), Some(CallState::Queued));
    }

    #[tokio::test]
    async fn the_fake_answers_invalid_to_the_reselection_of_an_unassigned_invocation_at_its_expiry()
    {
        let (clock, backend, call, queue_expires_at) = queued_unassigned().await;
        clock.advance(Duration::from_secs(5)).unwrap();
        let later = Ts::try_from(queue_expires_at.unix_micros() + 5_000_000).unwrap();

        let answer = backend.resolve(reselected(call.call_id, later)).await;

        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{answer:?}"
        );
    }
}

fn retry_named(outcome: Outcome, retry_at: Ts) -> LedTo {
    LedTo::Retry {
        outcome,
        attempt: AttemptNumber::try_from(2).unwrap(),
        at: retry_at,
    }
}

#[tokio::test]
async fn the_fake_names_the_retry_a_branch_backs_off_for_when_its_result_asks_for_one() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();

    let ended = fleet
        .backend
        .complete(
            &fleet.attempt(&eu(), 1),
            AttemptResult::Failed {
                detail: String::new(),
                detail_code: String::new(),
            },
            Next::RetryAt(retry_at),
        )
        .await
        .unwrap();

    let Completion::Accepted { moved, .. } = ended else {
        panic!("the result is accepted: {ended:?}");
    };
    assert_eq!(
        moved.call.led_to,
        retry_named(
            Outcome {
                code: OutcomeCode::ResponderFailed.into(),
                executed: Executed::Unknown.into(),
                ..Outcome::default()
            },
            retry_at
        )
    );
}

#[tokio::test]
async fn the_fake_names_the_retry_a_branch_backs_off_for_when_its_lease_is_lost() {
    let fleet = claimed_broadcast(|_policy| {}).await;
    fleet.clock.advance(BRANCH_LEASE).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 5_000_000).unwrap();

    let lost = fleet
        .backend
        .resolve(lost_lease(
            &fleet.attempt(&eu(), 1),
            Next::RetryAt(retry_at),
        ))
        .await
        .unwrap();

    let Transition::Applied(moved) = lost else {
        panic!("the loss is applied: {lost:?}");
    };
    assert_eq!(
        moved.call.led_to,
        retry_named(
            Outcome {
                code: OutcomeCode::ResponderLost.into(),
                ..Outcome::default()
            },
            retry_at
        )
    );
}

#[tokio::test]
async fn the_fake_names_the_retry_a_branch_backs_off_for_when_its_attempt_is_stopped_for_it() {
    let fleet = claimed_broadcast(|policy| policy.attempt_timeout_ms = Some(10_000)).await;
    fleet.clock.advance(Duration::from_secs(10)).unwrap();
    let retry_at = Ts::try_from(backend_now().unix_micros() + 20_000_000).unwrap();

    let stopped = fleet
        .backend
        .resolve(attempt_timed_out(
            &fleet.attempt(&eu(), 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await
        .unwrap();

    let Transition::Applied(moved) = stopped else {
        panic!("the stop is applied: {stopped:?}");
    };
    assert_eq!(
        moved.call.led_to,
        retry_named(
            Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                ..Outcome::default()
            },
            retry_at
        )
    );
}

/// A call of a streaming op admitted with the policy a channel needs: an idle timeout of thirty seconds.
fn streaming_call() -> NewCall {
    let mut call = dispatchable_call();
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    call.record.policy.as_mut().unwrap().stream = Some(
        ostrel_proto::ostrel::internal::v1::policy_snapshot::Stream {
            window_items: 4,
            window_bytes: 64,
            max_item_bytes: 16,
            max_items: None,
            idle_timeout_ms: 30_000,
            validate_items: true,
        },
    );
    call
}

fn channel(call: &NewCall, direction: StreamDirection) -> StreamRef {
    StreamRef {
        call_id: call.call_id,
        direction,
    }
}

fn text_item(seq: u64, text: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from_static(text.as_bytes()),
        charged: u64::try_from(text.len()).expect("a test payload fits"),
    }
}

fn stream_state_of(
    granted_seq: u64,
    granted_bytes: u64,
    last_seq: u64,
    cum_bytes: u64,
    closed: bool,
    call_terminal: bool,
) -> StreamState {
    StreamState {
        granted_seq,
        granted_bytes,
        last_seq,
        cum_bytes,
        closed,
        call_terminal,
    }
}

#[tokio::test]
async fn the_fake_judges_an_append_as_the_backends_do_in_one_order() {
    let backend = FakeBackend::new(backend_clock());
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let up = channel(&call, StreamDirection::Up);
    backend.grant(&up, 2, 10).await.unwrap();

    let answers = [
        backend.append(&up, text_item(2, "gap")).await.unwrap(),
        backend.append(&up, text_item(1, "abcd")).await.unwrap(),
        backend.append(&up, text_item(1, "abcd")).await.unwrap(),
        backend.append(&up, text_item(1, "other")).await.unwrap(),
        backend.append(&up, text_item(2, "abcdefg")).await.unwrap(),
        backend.append(&up, text_item(2, "abcdef")).await.unwrap(),
        backend.append(&up, text_item(3, "")).await.unwrap(),
        backend
            .append(&up, StreamItem::End { seq: 3 })
            .await
            .unwrap(),
        backend
            .append(&up, StreamItem::End { seq: 3 })
            .await
            .unwrap(),
        backend.append(&up, text_item(4, "late")).await.unwrap(),
    ];

    assert_eq!(
        answers,
        [
            AppendResult::SeqConflict,
            AppendResult::Ok,
            AppendResult::Duplicate,
            AppendResult::SeqConflict,
            AppendResult::NoCredit,
            AppendResult::Ok,
            AppendResult::NoCredit,
            AppendResult::Ok,
            AppendResult::Duplicate,
            AppendResult::Closed,
        ]
    );
    assert_eq!(
        backend.stream_state(&up).await.unwrap(),
        stream_state_of(2, 10, 3, 10, true, false)
    );
    assert_eq!(
        backend.read(&up, 2, 10).await.unwrap(),
        vec![text_item(2, "abcdef"), StreamItem::End { seq: 3 }]
    );
    assert_eq!(
        backend.read(&up, 1, 10).await.unwrap(),
        vec![text_item(2, "abcdef"), StreamItem::End { seq: 3 }],
        "a read trims what it passed"
    );
}

#[tokio::test]
async fn the_fake_raises_a_grant_never_lowers_it_and_announces_each_grant_and_item() {
    let backend = FakeBackend::new(backend_clock());
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let down = channel(&call, StreamDirection::Down);
    let before = backend.published().len();

    backend.grant(&down, 5, 100).await.unwrap();
    backend.grant(&down, 3, 200).await.unwrap();
    backend.append(&down, text_item(1, "x")).await.unwrap();
    backend.append(&down, text_item(1, "x")).await.unwrap();

    assert_eq!(
        backend.stream_state(&down).await.unwrap(),
        stream_state_of(5, 200, 1, 1, false, false)
    );
    let activity = Event::StreamActivity {
        stream: down.clone(),
    };
    assert_eq!(
        backend.published()[before..],
        [
            (Channel::Call(call.call_id), activity.clone()),
            (Channel::Call(call.call_id), activity.clone()),
            (Channel::Call(call.call_id), activity),
        ],
        "a grant that raises one value, an item; the duplicate publishes none"
    );
}

#[tokio::test]
async fn the_fake_refuses_a_call_it_does_not_hold_or_that_has_not_the_channel_as_invalid() {
    let backend = FakeBackend::new(backend_clock());
    let plain = dispatchable_call();
    backend.admit(plain.clone()).await.unwrap();
    let mut request_stream = streaming_call();
    request_stream.record.exchange_pattern = ExchangePattern::RequestStream.into();
    backend.admit(request_stream.clone()).await.unwrap();

    for stream in [
        channel(&streaming_call(), StreamDirection::Up),
        channel(&plain, StreamDirection::Up),
        channel(&request_stream, StreamDirection::Up),
    ] {
        assert!(
            matches!(
                backend.stream_state(&stream).await,
                Err(BackendError::Invalid { .. })
            ),
            "{stream:?}"
        );
        assert!(matches!(
            backend.grant(&stream, 1, 1).await,
            Err(BackendError::Invalid { .. })
        ));
        assert!(matches!(
            backend.append(&stream, text_item(1, "x")).await,
            Err(BackendError::Invalid { .. })
        ));
    }
    let up = channel(&streaming_call(), StreamDirection::Up);
    assert!(matches!(
        backend.read(&up, 0, 1).await,
        Err(BackendError::Invalid { .. })
    ));
}

#[tokio::test]
async fn the_fake_moves_the_idle_entry_of_a_claimed_call_with_each_item() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let up = channel(&call, StreamDirection::Up);
    let subject = ExpirySubject::Call(call.call_id);
    backend.grant(&up, 3, 10).await.unwrap();
    assert_eq!(backend.expiry_entry(ExpiryKind::StreamIdle, &subject), None);

    backend.append(&up, text_item(1, "a")).await.unwrap();
    assert_eq!(
        backend.expiry_entry(ExpiryKind::StreamIdle, &subject),
        None,
        "an item taken before any responder claimed the call arms no idle entry"
    );
    let session = session_id();
    let responder = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(responder.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    backend
        .claim_invocations(claim(responder.reg_id, &session, "c-idle", 4))
        .await
        .unwrap();
    backend.append(&up, text_item(2, "b")).await.unwrap();
    let first = backend
        .expiry_entry(ExpiryKind::StreamIdle, &subject)
        .unwrap()
        .1;
    clock.advance(Duration::from_secs(10)).unwrap();
    backend.append(&up, text_item(3, "c")).await.unwrap();
    let second = backend
        .expiry_entry(ExpiryKind::StreamIdle, &subject)
        .unwrap()
        .1;

    assert_eq!(
        second.unix_micros() - first.unix_micros(),
        10_000_000,
        "an item moves the entry to now and the idle timeout"
    );
}

#[tokio::test]
async fn the_fake_takes_items_of_a_call_nobody_claimed_with_no_idle_entry_and_drops_the_channels_with_the_call()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let up = channel(&call, StreamDirection::Up);
    let subject = ExpirySubject::Call(call.call_id);
    backend.grant(&up, 2, 10).await.unwrap();
    assert_eq!(backend.expiry_entry(ExpiryKind::StreamIdle, &subject), None);

    backend.append(&up, text_item(1, "a")).await.unwrap();
    assert_eq!(
        backend.expiry_entry(ExpiryKind::StreamIdle, &subject),
        None,
        "an item taken before any responder claimed the call arms no idle entry"
    );
    backend.append(&up, text_item(2, "b")).await.unwrap();
    backend
        .cancel(CallSelector::CallId(call.call_id), cancel_request())
        .await
        .unwrap();

    assert_eq!(backend.expiry_entry(ExpiryKind::StreamIdle, &subject), None);
    assert_eq!(
        backend.append(&up, text_item(3, "c")).await.unwrap(),
        AppendResult::Closed
    );
    backend.grant(&up, 9, 99).await.unwrap();
    assert_eq!(
        backend.stream_state(&up).await.unwrap(),
        stream_state_of(2, 10, 2, 2, false, true),
        "a call that ended keeps its grant and says it ended"
    );

    clock.advance(Duration::from_secs(59)).unwrap();
    assert_eq!(backend.sweep(SweepKind::Streams, 10).await.unwrap(), 0);
    clock.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(backend.sweep(SweepKind::Streams, 10).await.unwrap(), 1);
    assert_eq!(
        backend.stream_state(&up).await.unwrap(),
        stream_state_of(0, 0, 0, 0, false, true),
        "a swept channel reads as one nothing touched"
    );
}

#[tokio::test]
async fn the_fake_names_the_streaming_calls_of_the_node_of_a_caller_and_of_a_claimed_attempt() {
    let backend = FakeBackend::new(backend_clock());
    let caller = NodeId::generate();
    let mut streaming = streaming_call();
    streaming.record.caller_node = caller.to_string();
    let mut plain = dispatchable_call();
    plain.record.caller_node = caller.to_string();
    backend.admit(streaming.clone()).await.unwrap();
    backend.admit(plain).await.unwrap();

    assert_eq!(
        backend.streaming_calls_of(&caller).await.unwrap(),
        vec![streaming.call_id],
        "the caller's node, for a streaming call alone"
    );

    let session = session_id();
    let responder = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(responder.clone()).await.unwrap();
    backend
        .dispatch(&streaming.call_id, spec("eu", streaming.deadline))
        .await
        .unwrap();
    let home = NodeId::generate();
    let request = ClaimRequest {
        node_id: home,
        ..claim(responder.reg_id, &session, "c-stream", 4)
    };
    backend.claim_invocations(request).await.unwrap();

    assert_eq!(
        backend.streaming_calls_of(&home).await.unwrap(),
        vec![streaming.call_id]
    );
    backend
        .cancel(CallSelector::CallId(streaming.call_id), cancel_request())
        .await
        .unwrap();
    assert_eq!(
        backend.streaming_calls_of(&caller).await.unwrap(),
        vec![streaming.call_id],
        "a call that stops is still held until it ends"
    );
}

fn stream_end_of(reason: ResolveReason, call: &NewCall) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Call(call.call_id),
        next: Next::Final,
    }
}

fn stream_outcome(
    call: &NewCall,
    code: OutcomeCode,
    detail_code: &str,
    executed: Executed,
    attempts: u32,
) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: call.call_id.to_string(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

/// A streaming call that took one item, so that its idle entry stands `idle_timeout_ms` after it.
async fn streaming_call_with_an_item(backend: &FakeBackend) -> NewCall {
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let up = channel(&call, StreamDirection::Up);
    backend.grant(&up, 2, 10).await.unwrap();
    backend.append(&up, text_item(1, "a")).await.unwrap();
    call
}

#[tokio::test]
async fn the_fake_leaves_a_stream_nobody_claimed_alone_when_it_is_told_it_is_idle() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let call = streaming_call_with_an_item(&backend).await;
    clock.advance(Duration::from_secs(60)).unwrap();

    assert_eq!(
        backend
            .resolve(stream_end_of(ResolveReason::StreamIdle, &call))
            .await
            .unwrap(),
        Transition::Stale,
        "an item taken while the call waited armed no idle entry"
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Admitted));
}

#[tokio::test]
async fn the_fake_interrupts_a_running_stream_by_stopping_its_attempt_with_the_outcome_pending() {
    let backend = FakeBackend::new(backend_clock());
    let call = streaming_call();
    backend.admit(call.clone()).await.unwrap();
    let session = session_id();
    let responder = registration(RegId::generate(), &session, "eu", vec![create()], 4);
    backend.register(responder.clone()).await.unwrap();
    backend
        .dispatch(&call.call_id, spec("eu", call.deadline))
        .await
        .unwrap();
    let home = NodeId::generate();
    let request = ClaimRequest {
        node_id: home,
        ..claim(responder.reg_id, &session, "c-stream", 4)
    };
    backend.claim_invocations(request).await.unwrap();
    let mut node_events = backend.subscribe(&[Channel::Node(home)]).await.unwrap();

    assert!(matches!(
        backend
            .resolve(stream_end_of(
                ResolveReason::StreamInterrupted { detail_code: None },
                &call
            ))
            .await
            .unwrap(),
        Transition::Applied(_)
    ));

    assert_eq!(
        backend.pending_outcome_of(&call.call_id),
        Some(stream_outcome(
            &call,
            OutcomeCode::StreamInterrupted,
            "",
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(backend.state_of(&call.call_id), Some(CallState::Running));
    assert_eq!(
        next_event(&mut node_events).await,
        Some(Event::CancelAttempt {
            attempt: AttemptRef {
                call_id: call.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(1).unwrap(),
            },
            reason: "STREAM_INTERRUPTED".to_owned(),
        }),
        "the attempt is told to stop for the reason of the end"
    );
    assert_eq!(
        backend
            .resolve(stream_end_of(ResolveReason::StreamIdle, &call))
            .await
            .unwrap(),
        Transition::Stale,
        "a call that is ending ends no other way"
    );
}

#[tokio::test]
async fn the_fake_refuses_to_end_a_call_that_is_not_a_stream() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    for reason in [
        ResolveReason::StreamInterrupted { detail_code: None },
        ResolveReason::StreamIdle,
    ] {
        assert!(
            matches!(
                backend.resolve(stream_end_of(reason, &call)).await,
                Err(BackendError::Invalid { .. })
            ),
            "a stream end of a unary call is invalid"
        );
    }
}

fn audit_event(id: &str, action: &str, at_unix_us: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: action.to_owned(),
        at_unix_us,
        ..AuditEvent::default()
    }
}

#[tokio::test]
async fn the_fake_keeps_the_audit_events_appended_to_it_in_order() {
    let backend = FakeBackend::new(backend_clock());
    let now = backend.now().await.unwrap().unix_micros();
    let first = audit_event("a1", "x", now);
    let second = audit_event("a2", "x", now);

    backend.append_audit(first.clone()).await.unwrap();
    backend.append_audit(second.clone()).await.unwrap();

    assert_eq!(backend.appended_audit(), vec![first, second]);
}

#[tokio::test]
async fn the_fake_refuses_the_audit_events_both_adapters_refuse() {
    let backend = FakeBackend::new(backend_clock());
    let now = backend.now().await.unwrap().unix_micros();
    let bound = i64::try_from(ostrel_backend::types::AUDIT_FUTURE_BOUND.as_micros()).unwrap();

    for refused in [
        audit_event("", "x", now),
        audit_event("a", "", now),
        audit_event("a", "x", -1),
        audit_event("a", "x", now + bound + 1),
    ] {
        assert!(
            matches!(
                backend.append_audit(refused.clone()).await,
                Err(BackendError::Invalid { .. })
            ),
            "{refused:?}"
        );
    }
    backend
        .append_audit(audit_event("a", "x", now + bound))
        .await
        .unwrap();
    assert_eq!(backend.appended_audit().len(), 1);
}

#[tokio::test]
async fn the_fake_lists_its_live_registrations_by_registration_id_a_page_at_a_time() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let mut ids = Vec::new();
    for _ in 0..3 {
        let reg_id = RegId::generate();
        ids.push(reg_id.to_string());
        backend
            .register(registration(reg_id, &session, "eu", vec![create()], 4))
            .await
            .unwrap();
    }
    ids.sort();

    let first = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::new(2).unwrap(),
            },
        )
        .await
        .unwrap();
    let second = backend
        .registrations(
            RegFilter::default(),
            Page {
                after: first.next.clone(),
                limit: NonZeroU32::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    let listed = |paged: &Paged<RegistrationInfo>| {
        paged
            .items
            .iter()
            .map(|info| info.registration.reg_id.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&first), ids[..2].to_vec());
    assert_eq!(listed(&second), ids[2..].to_vec());
    assert_eq!(second.next, None);
}

#[tokio::test]
async fn the_fake_lists_no_registration_that_was_deregistered_and_narrows_by_op() {
    let backend = FakeBackend::new(backend_clock());
    let session = session_id();
    let gone = RegId::generate();
    let creating = RegId::generate();
    let other = RegId::generate();
    backend
        .register(registration(gone, &session, "eu", vec![create()], 4))
        .await
        .unwrap();
    backend
        .register(registration(creating, &session, "eu", vec![create()], 4))
        .await
        .unwrap();
    backend
        .register(registration(
            other,
            &session,
            "eu",
            vec!["acme.orders.v1.Orders/Other".parse().unwrap()],
            4,
        ))
        .await
        .unwrap();
    backend.deregister(&gone).await.unwrap();

    let listed = backend
        .registrations(
            RegFilter {
                op: Some(create()),
                ..RegFilter::default()
            },
            Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        listed
            .items
            .iter()
            .map(|info| info.registration.reg_id)
            .collect::<Vec<_>>(),
        vec![creating]
    );
}

#[tokio::test]
async fn the_fake_grants_the_sampler_lease_as_the_port_specifies_it() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (first, second) = (NodeId::generate(), NodeId::generate());
    let ttl = Duration::from_secs(10);

    assert_eq!(
        backend.acquire_sampler(&first, ttl).await.unwrap(),
        SamplerLease::Held
    );
    assert_eq!(
        backend.acquire_sampler(&second, ttl).await.unwrap(),
        SamplerLease::HeldBy(first)
    );
    clock
        .advance(ttl.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    assert_eq!(
        backend.acquire_sampler(&second, ttl).await.unwrap(),
        SamplerLease::HeldBy(first),
        "a microsecond before its end the lease is the holder's"
    );
    backend.release_sampler(&second).await.unwrap();
    assert_eq!(
        backend.acquire_sampler(&first, ttl).await.unwrap(),
        SamplerLease::Held,
        "a release by a node that does not hold it changes nothing, and the holder renews"
    );
    backend.release_sampler(&first).await.unwrap();
    assert_eq!(
        backend.acquire_sampler(&second, ttl).await.unwrap(),
        SamplerLease::Held,
        "a release passes the lease on at once"
    );
    clock.advance(ttl).unwrap();
    assert_eq!(
        backend.acquire_sampler(&first, ttl).await.unwrap(),
        SamplerLease::Held,
        "an expired lease passes on"
    );
}

#[tokio::test]
async fn the_fake_answers_the_counts_it_was_given_and_fails_each_sampling_method_as_never_sent() {
    let backend = FakeBackend::new(backend_clock());
    let node = NodeId::generate();
    let counts = ClusterCounts {
        calls_in_flight: BTreeMap::from([("acme.orders.v1.Orders/Create".parse().unwrap(), 2)]),
        ..ClusterCounts::default()
    };
    backend.set_cluster_counts(counts.clone());

    assert_eq!(backend.cluster_counts().await.unwrap(), counts);

    backend.fail(FailingMethod::ClusterCounts, 1);
    backend.fail(FailingMethod::AcquireSampler, 1);
    backend.fail(FailingMethod::ReleaseSampler, 1);
    assert!(matches!(
        backend.cluster_counts().await,
        Err(BackendError::NotExecuted { .. })
    ));
    assert!(matches!(
        backend.acquire_sampler(&node, Duration::from_secs(1)).await,
        Err(BackendError::NotExecuted { .. })
    ));
    assert!(matches!(
        backend.release_sampler(&node).await,
        Err(BackendError::NotExecuted { .. })
    ));
    assert_eq!(backend.cluster_counts().await.unwrap(), counts);
}

/// A call queued in `group` that prefers `wanted`, and a registration of the group that carries `own`.
async fn queued_preferring(
    backend: &FakeBackend,
    group: &str,
    wanted: &[(&str, &str)],
    own: &[(&str, &str)],
) -> (NewCall, Registration) {
    let registration = Registration {
        labels: own
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..registration(RegId::generate(), &session_id(), group, vec![create()], 4)
    };
    backend.register(registration.clone()).await.unwrap();
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer: Some(ostrel_backend::types::InstancePreference {
                    labels: wanted
                        .iter()
                        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                        .collect(),
                    wait: Duration::from_secs(3),
                }),
                ..spec(group, call.deadline)
            },
        )
        .await
        .unwrap();
    (call, registration)
}

#[tokio::test]
async fn the_fake_keeps_a_preferring_invocation_from_a_registration_without_the_labels_for_the_wait_and_says_it_passed_over()
 {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let (call, elsewhere) =
        queued_preferring(&backend, "eu", &[("zone", "b")], &[("zone", "a")]).await;
    let claim_of = |id: &str| claim(elsewhere.reg_id, &elsewhere.session_id, id, 4);

    let at_once = backend.claim_invocations(claim_of("c-1")).await.unwrap();
    clock
        .advance(Duration::from_secs(3) - Duration::from_micros(1))
        .unwrap();
    let just_before = backend.claim_invocations(claim_of("c-2")).await.unwrap();
    clock.advance(Duration::from_micros(1)).unwrap();
    let after = backend.claim_invocations(claim_of("c-3")).await.unwrap();

    assert_eq!(
        (
            at_once.invocations.len(),
            at_once.passed_over,
            just_before.invocations.len(),
            just_before.passed_over,
            after.invocations.len(),
            after.passed_over,
        ),
        (0, true, 0, true, 1, false)
    );
    assert_eq!(after.invocations[0].attempt_ref.call_id, call.call_id);
}

#[tokio::test]
async fn the_fake_gives_a_preferring_invocation_at_once_to_a_registration_with_the_labels() {
    let backend = FakeBackend::new(backend_clock());
    let (_call, matching) = queued_preferring(
        &backend,
        "eu",
        &[("zone", "b")],
        &[("zone", "b"), ("extra", "x")],
    )
    .await;

    let claimed = backend
        .claim_invocations(claim(matching.reg_id, &matching.session_id, "c-1", 4))
        .await
        .unwrap();

    assert_eq!((claimed.invocations.len(), claimed.passed_over), (1, false));
}

fn local_claim(registration: &Registration, claim: &str) -> ostrel_backend::types::LocalClaim {
    ostrel_backend::types::LocalClaim {
        claim_id: ClaimId::try_from(claim).unwrap(),
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        lease_ttl: LEASE_TTL,
    }
}

async fn admitted_dispatchable(backend: &FakeBackend) -> NewCall {
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    call
}

#[tokio::test]
async fn the_fake_dispatches_and_claims_a_call_for_a_live_registration() {
    let backend = FakeBackend::new(backend_clock());
    let registration = registration(RegId::generate(), &session_id(), "eu", vec![create()], 4);
    backend.register(registration.clone()).await.unwrap();
    let call = admitted_dispatchable(&backend).await;

    let answered = backend
        .dispatch_and_claim(
            &call.call_id,
            spec("eu", call.deadline),
            local_claim(&registration, "claim-1"),
        )
        .await
        .unwrap();

    let DispatchedClaim::Claimed { moved, invocation } = answered else {
        panic!("a live registration with nothing older claims the call: {answered:?}");
    };
    assert_eq!(
        (moved.call.left, moved.call.entered),
        (CallState::Admitted, CallState::Running)
    );
    assert_eq!(invocation.attempt_ref.call_id, call.call_id);
}

#[tokio::test]
async fn the_fake_only_dispatches_for_a_registration_that_is_not_live_for_the_session() {
    let backend = FakeBackend::new(backend_clock());
    let registration = registration(RegId::generate(), &session_id(), "eu", vec![create()], 4);
    let call = admitted_dispatchable(&backend).await;

    let answered = backend
        .dispatch_and_claim(
            &call.call_id,
            spec("eu", call.deadline),
            local_claim(&registration, "claim-1"),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            answered,
            DispatchedClaim::Dispatched {
                because: NotClaimed::RegistrationNotLive,
                transition: Transition::Applied(_)
            }
        ),
        "{answered:?}"
    );
}

#[tokio::test]
async fn the_fake_only_dispatches_while_an_older_invocation_of_the_registration_waits() {
    let backend = FakeBackend::new(backend_clock());
    let (_older, registration) = queued(&backend, "eu").await;
    let call = admitted_dispatchable(&backend).await;

    let answered = backend
        .dispatch_and_claim(
            &call.call_id,
            spec("eu", call.deadline),
            local_claim(&registration, "claim-1"),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            answered,
            DispatchedClaim::Dispatched {
                because: NotClaimed::OlderInvocationWaits,
                ..
            }
        ),
        "{answered:?}"
    );
}

#[tokio::test]
async fn the_slice_of_the_asking_node_sums_its_live_registrations_of_the_group() {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    let here = registration(RegId::generate(), &session_id(), "eu", vec![create()], 3);
    let elsewhere = registration(RegId::generate(), &session_id(), "eu", vec![create()], 5);
    backend.register(here.clone()).await.unwrap();
    backend.register(elsewhere).await.unwrap();

    let info = backend.members(&create(), &here.node_id).await.unwrap();

    assert_eq!(
        info.iter()
            .map(|group| (
                group.live_registrations,
                group.advertised_credits,
                group.local_registrations,
                group.local_credits
            ))
            .collect::<Vec<_>>(),
        vec![(2, 8, 1, 3)],
        "the group totals and the asker's share of them"
    );
    let stranger = backend
        .members(&create(), &NodeId::generate())
        .await
        .unwrap();
    assert_eq!(
        stranger
            .iter()
            .map(|group| (group.local_registrations, group.local_credits))
            .collect::<Vec<_>>(),
        vec![(0, 0)],
        "a node with none of the group's registrations has an empty slice"
    );

    clock.advance(LEASE_TTL + Duration::from_secs(1)).unwrap();
    assert_eq!(
        backend.members(&create(), &here.node_id).await.unwrap(),
        Vec::new(),
        "a lapsed registration is in no slice and its group is gone"
    );
}

#[tokio::test]
async fn the_read_of_a_call_and_the_read_of_its_status_fail_independently() {
    let backend = FakeBackend::new(backend_clock());
    let id = call_id();

    backend.fail(FailingMethod::CallStatus, 1);
    assert_eq!(
        backend
            .call(&id)
            .await
            .expect("the record read is not failed"),
        None
    );
    assert!(matches!(
        backend.call_status(&id).await,
        Err(BackendError::NotExecuted { .. })
    ));
    assert_eq!(
        backend
            .call_status(&id)
            .await
            .expect("the failure was scripted once"),
        None
    );

    backend.fail(FailingMethod::Call, 1);
    assert_eq!(
        backend
            .call_status(&id)
            .await
            .expect("the status read is not failed"),
        None
    );
    assert!(matches!(
        backend.call(&id).await,
        Err(BackendError::NotExecuted { .. })
    ));
}
