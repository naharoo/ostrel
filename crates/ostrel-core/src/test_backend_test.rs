//! The fake Backend refuses every method that admission does not need, loudly.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AttemptResult, AuditEvent, AuditFilter, CallFilter, CallSelector, CallState,
    CancelRequest, Capabilities, Channel, ClaimRequest, DedupSpec, DispatchSpec, Event, ExpiryKind,
    ExpirySubject, GroupInfo, NewCall, Next, NodeInfo, Page, RegFilter, Registration, Resolve,
    ResolveReason, ResolveTarget, RevisionNumber, RevisionWrite, Seq, SessionId, StreamItem,
    StreamRef, SweepKind, Target, Transition, WrappedDek,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

use super::{FakeBackend, TransitionReply};
use crate::test_support::{
    BACKEND_AHEAD, LOCAL_START_MICROS, ORDERS_CONTRACT, backend_clock, orders_revision,
};

fn call_id() -> CallId {
    CallId::generate()
}

fn session_id() -> SessionId {
    SessionId::try_from("session-1").unwrap()
}

fn claim_id() -> ostrel_backend::types::ClaimId {
    ostrel_backend::types::ClaimId::try_from("claim-1").unwrap()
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
#[expect(
    clippy::too_many_lines,
    reason = "one call per method the fake does not implement"
)]
async fn every_method_the_fake_does_not_implement_is_refused() {
    let backend = FakeBackend::new(backend_clock());
    let package: ContractPackage = "acme.orders.v1".parse().unwrap();
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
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
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "0.1.0".to_owned(),
        started_at: Ts::UNIX_EPOCH,
    };
    let registration = Registration {
        reg_id: RegId::generate(),
        session_id: session_id(),
        node_id: NodeId::generate(),
        group: "default".parse().unwrap(),
        ops: vec![op.clone()],
        capacity: 1,
        labels: BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
    };
    let stream = StreamRef {
        call_id: call_id(),
        direction: ostrel_backend::types::StreamDirection::Up,
    };

    refuses!(backend, layout_version());
    refuses!(backend, migrate(1));
    refuses!(backend, put_revision(write, Seq::ZERO));
    refuses!(backend, delete_contract(&package, Seq::ZERO));
    refuses!(backend, revisions(&package));
    refuses!(backend, node_heartbeat(&node, Duration::from_secs(30)));
    refuses!(backend, node_leave(&node.node_id));
    refuses!(backend, nodes());
    refuses!(backend, register(registration));
    refuses!(backend, renew(&session_id(), &[]));
    refuses!(backend, deregister(&RegId::generate()));
    refuses!(backend, registrations(RegFilter::default(), page()));
    refuses!(backend, wait(&call_id(), Ts::UNIX_EPOCH, None));
    refuses!(
        backend,
        claim_invocations(ClaimRequest {
            claim_id: claim_id(),
            reg_id: RegId::generate(),
            session_id: session_id(),
            node_id: NodeId::generate(),
            max: 1,
            lease_ttl: Duration::from_secs(30),
        })
    );
    refuses!(
        backend,
        complete(
            &attempt_ref(),
            AttemptResult::Ok {
                result: Bytes::new()
            },
            Next::Final
        )
    );
    refuses!(backend, progress(&[]));
    refuses!(
        backend,
        cancel(
            CallSelector::CallId(call_id()),
            CancelRequest {
                reason: "no longer needed".to_owned(),
                by: "orders-app".to_owned(),
            }
        )
    );
    refuses!(backend, calls(CallFilter::default(), page()));
    refuses!(backend, result(&call_id()));
    refuses!(backend, dedup_record(&op, "tenant:acme", "key-1"));
    refuses!(backend, grant(&stream, 0, 0));
    refuses!(backend, stream_state(&stream));
    refuses!(
        backend,
        append(
            &stream,
            StreamItem::Item {
                seq: 1,
                payload: Bytes::new(),
            }
        )
    );
    refuses!(backend, read(&stream, 0, 1));
    refuses!(
        backend,
        claim_expired(ExpiryKind::CallDeadline, 1, Duration::from_secs(30))
    );
    refuses!(backend, sweep(SweepKind::Calls, 1));
    refuses!(backend, subscribe(&[Channel::Contracts]));
    refuses!(backend, unsubscribe(&[Channel::Contracts]));
    refuses!(
        backend,
        notify(
            Channel::Contracts,
            Event::ContractsChanged { seq: Seq::ZERO }
        )
    );
    refuses!(backend, put_dek(WrappedDek::default()));
    refuses!(backend, dek(&DekId::generate()));
    refuses!(backend, append_audit(AuditEvent::default()));
    refuses!(backend, audit(AuditFilter::default(), page()));
}

#[tokio::test]
async fn the_fake_names_the_method_it_refuses() {
    let backend = FakeBackend::new(backend_clock());

    let refused = backend.nodes().await;

    assert!(
        matches!(
            &refused,
            Err(BackendError::Internal { source })
                if source.to_string().contains("nodes")
        ),
        "{refused:?}"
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
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: Ts::UNIX_EPOCH,
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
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
            call_id: call.call_id
        }
    );
    assert_eq!(replay, first);
    assert_eq!(backend.admitted().len(), 1);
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

#[tokio::test]
async fn the_fake_refuses_a_call_with_a_dedup_record() {
    let backend = FakeBackend::new(backend_clock());
    let call = admitted_call();

    let refused = backend
        .admit(NewCall {
            dedup: Some(DedupSpec {
                scope_hash: [0; 32],
                key_hash: [0; 32],
                request_hash: [0; 32],
            }),
            ..call
        })
        .await;

    assert!(
        matches!(refused, Err(BackendError::Internal { .. })),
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
    }
}

fn spec(group: &str, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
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

    assert_eq!(backend.members(&op).await.unwrap(), vec![group("eu", 2, 7)]);
    assert_eq!(backend.members(&other).await.unwrap(), Vec::new());
}

#[tokio::test]
async fn the_fake_fails_the_membership_reads_a_test_scripts() {
    let backend = FakeBackend::new(backend_clock());
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    backend.set_members(&op, vec![group("eu", 2, 7)]);
    backend.script_members([TransitionReply::NotExecuted]);

    let failed = backend.members(&op).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(backend.members(&op).await.unwrap(), vec![group("eu", 2, 7)]);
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

    assert_eq!(applied, Transition::Applied);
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
async fn the_fake_refuses_a_dispatch_to_anything_but_one_group_of_a_unicast_call() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let refused = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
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
async fn the_fake_completes_a_call_whose_attempt_failed_before_any_claim() {
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();

    let applied = backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders(),
            },
            target: ResolveTarget::Call(call.call_id),
            next: Next::Final,
        })
        .await
        .unwrap();

    assert_eq!(applied, Transition::Applied);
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

    assert_eq!(before, Transition::Applied);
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
            "a continuation other than Next::Final",
            Resolve {
                reason: ResolveReason::Fail {
                    outcome: no_responders(),
                },
                target: ResolveTarget::Call(call.call_id),
                next: Next::RetryAt(call.deadline),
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
            target: ResolveTarget::Call(call.call_id),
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
    let backend = FakeBackend::new(backend_clock());
    let call = dispatchable_call();
    backend.admit(call.clone()).await.unwrap();
    let (watchdog, _) = backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id))
        .unwrap();

    backend
        .ack_expired(ExpiryKind::CallDeadline, std::slice::from_ref(&watchdog))
        .await
        .unwrap();
    let kept = backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id));
    backend
        .ack_expired(ExpiryKind::Dispatch, &[watchdog])
        .await
        .unwrap();

    assert!(kept.is_some(), "another kind's entry stays");
    assert_eq!(
        backend.expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(call.call_id)),
        None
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
