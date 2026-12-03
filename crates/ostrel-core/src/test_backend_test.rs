//! The fake Backend refuses every method that admission does not need, loudly.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AttemptResult, AuditEvent, AuditFilter, CallFilter, CallSelector, CancelRequest,
    Capabilities, Channel, ClaimRequest, DedupSpec, DispatchSpec, Event, ExpiryKind, NewCall, Next,
    NodeInfo, Page, RegFilter, Registration, Resolve, ResolveReason, ResolveTarget, RevisionNumber,
    RevisionWrite, Seq, SessionId, StreamItem, StreamRef, SweepKind, WrappedDek,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

use super::FakeBackend;
use crate::test_support::{ORDERS_CONTRACT, backend_clock, orders_revision};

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
    refuses!(backend, members(&op));
    refuses!(backend, registrations(RegFilter::default(), page()));
    refuses!(backend, wait(&call_id(), Ts::UNIX_EPOCH, None));
    refuses!(
        backend,
        dispatch(
            &call_id(),
            DispatchSpec {
                target: ostrel_backend::types::Target::Unassigned {
                    allowed_groups: None,
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: Ts::UNIX_EPOCH,
                avoid_session: None,
                collect: None,
            }
        )
    );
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
    refuses!(
        backend,
        resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Call(call_id()),
            next: Next::Final,
        })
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
    refuses!(backend, call(&call_id()));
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
    refuses!(backend, ack_expired(ExpiryKind::CallDeadline, &[]));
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
