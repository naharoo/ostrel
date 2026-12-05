use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptResult, CallSelector, CallState, CancelRequest, Channel, DedupSpec, Event, NewCall,
    Next, NodeInfo, SweepKind,
};
use ostrel_proto::identifiers::{NodeId, Ts};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::*;
use crate::error::{MemoryBackendError, UnsupportedFeature};
use crate::state::State;
use crate::state::test_support::{
    BEFORE_EXPIRY, RESULT_RETENTION_MS, attempt, create, drain, idempotent_call, new_call, op,
    registration, run, ts,
};

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

/// When a call completed at `completed_at` expires.
fn expiry_after(completed_at: i64) -> Ts {
    ts(completed_at + i64::try_from(RESULT_RETENTION_MS).unwrap() * 1_000)
}

/// Admits a call at 0 and cancels it at `cancelled_at`, which completes it.
fn cancelled(state: &mut State, cancelled_at: i64) -> ostrel_proto::identifiers::CallId {
    let call = new_call(&create(), ts(1_000));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .cancel(
            &CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
            ts(cancelled_at),
        )
        .unwrap();
    call.call_id
}

#[test]
fn sweeping_results_then_calls_removes_the_expired_calls() {
    let mut state = State::default();
    let expired = cancelled(&mut state, 10);
    let kept = cancelled(&mut state, 20);
    let now = expiry_after(10);

    assert_eq!(state.sweep(SweepKind::Results, batch(10), now), Ok(1));
    assert_eq!(state.sweep(SweepKind::Calls, batch(10), now), Ok(1));
    assert_eq!(state.calls.record(&expired, BEFORE_EXPIRY), None);
    assert_eq!(
        state.calls.record(&kept, now).map(|record| record.state),
        Some(CallState::Completed)
    );
    assert_eq!(
        state
            .calls
            .result(&kept, now)
            .map(|result| result.outcome.map(|outcome| outcome.code)),
        Some(Some(OutcomeCode::Cancelled.into()))
    );
}

#[test]
fn sweeping_registrations_publishes_a_membership_change_for_every_op_of_each_one_removed() {
    let mut state = State::default();
    let cancel = op("acme.orders.v1.Orders/Cancel");
    let expired = registration("s1", "default", &[create(), cancel.clone()]);
    state.membership.register(expired, ts(0)).unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Membership])
        .unwrap();

    let swept = state.sweep(SweepKind::Registrations, batch(10), ts(1_000));

    assert_eq!(swept, Ok(1));
    assert_eq!(
        drain(&mut events),
        vec![
            Event::MembershipChanged { op: create() },
            Event::MembershipChanged { op: cancel },
        ]
    );
}

#[test]
fn sweeping_nodes_removes_the_dead_ones() {
    let mut state = State::default();
    state.nodes.heartbeat(
        NodeInfo {
            node_id: NodeId::generate(),
            version: "1.0.0".to_owned(),
            started_at: ts(0),
        },
        ts(10),
    );

    assert_eq!(state.sweep(SweepKind::Nodes, batch(10), ts(10)), Ok(1));
    assert_eq!(state.sweep(SweepKind::Nodes, batch(10), ts(10)), Ok(0));
}

#[test]
fn kinds_the_memory_backend_keeps_no_records_of_sweep_nothing() {
    let mut state = State::default();

    for kind in [SweepKind::Streams, SweepKind::Deks, SweepKind::Audit] {
        assert_eq!(state.sweep(kind, batch(10), ts(0)), Ok(0), "{kind:?}");
    }
}

#[test]
fn revisions_are_not_swept_as_the_memory_backend_knows_no_revision_retention() {
    let mut state = State::default();

    let error = state
        .sweep(SweepKind::Revisions, batch(10), ts(0))
        .unwrap_err();

    assert_eq!(
        error,
        SweepError::Unsupported {
            feature: UnsupportedFeature::RevisionRetention
        }
    );
    assert_eq!(
        error.to_string(),
        "sweeping needs revision retention, which the memory backend does not support yet"
    );
    let BackendError::Internal { source } = BackendError::from(error) else {
        panic!("expected an internal error");
    };
    assert_eq!(
        source.downcast_ref::<MemoryBackendError>().copied(),
        Some(MemoryBackendError::Unsupported {
            feature: UnsupportedFeature::RevisionRetention
        })
    );
}

#[test]
fn sweeping_dedup_deletes_expired_completed_records_and_answers_and_nothing_else() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(5_000_000), 1);
    run(&mut state, &original);
    state
        .complete(
            &attempt(original.call_id, 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"ok"),
            },
            &Next::Final,
            ts(200),
        )
        .unwrap();
    let in_flight = NewCall {
        dedup: Some(DedupSpec::of("tenant:acme", "order-18", [1; 32])),
        ..idempotent_call(&create(), ts(5_000_000), 1)
    };
    state.admit(in_flight, ts(0)).unwrap();
    state
        .admit(idempotent_call(&create(), ts(900), 1), ts(300))
        .unwrap();
    let window_ends = 1_000_000;

    assert_eq!(state.sweep(SweepKind::Dedup, batch(10), ts(899)), Ok(0));
    assert_eq!(
        state.sweep(SweepKind::Dedup, batch(10), ts(window_ends)),
        Ok(2),
        "the completed record and the answer of the attach"
    );
    assert_eq!(
        state.sweep(SweepKind::Dedup, batch(10), ts(window_ends)),
        Ok(0)
    );
}

#[test]
fn a_quotas_sweep_deletes_the_rate_states_and_slots_that_cannot_throttle_any_more() {
    use crate::state::test_support::{create, quoted_call, rate_check, slots_check};

    let mut state = State::default();
    let call = quoted_call(
        &create(),
        ts(500),
        vec![
            rate_check("tenant-rate", "acme", 1.0, 1),
            slots_check("tenant-calls", "acme", 1),
        ],
    );
    state.admit(call.clone(), ts(0)).unwrap();
    state.calls.complete_at_deadline(&call.call_id, ts(500));

    assert_eq!(state.sweep(SweepKind::Quotas, batch(10), ts(500)), Ok(1));
    assert_eq!(
        state.sweep(SweepKind::Quotas, batch(10), ts(1_000_000)),
        Ok(1)
    );
    assert_eq!(
        state.sweep(SweepKind::Quotas, batch(10), ts(1_000_000)),
        Ok(0)
    );
}
