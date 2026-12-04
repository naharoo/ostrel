use std::time::Duration;

use ostrel_backend::types::{BranchRecord, CallState};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, GroupNameError, OpIdError};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};

use super::*;
use crate::admission::AdmittedCall;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn admitted_at() -> Ts {
    Ts::try_from(1_800_000_000_000_000).expect("the test instant is valid")
}

fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("the test instant is valid")
}

fn admitted(call_id: CallId, wait_for_responder: Duration) -> AdmittedCall {
    AdmittedCall {
        call_id,
        op: CREATE.parse().expect("the test op id is valid"),
        revision: 1,
        admitted_at: admitted_at(),
        deadline: deadline(),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: wait_for_responder,
        effective_max_attempts: 1,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
    }
}

fn snapshot(mode: Mode, wait_for_responder_ms: u64) -> PolicySnapshot {
    PolicySnapshot {
        dispatch: Dispatch::Unicast.into(),
        wait_for_responder_ms,
        group_selection: Some(policy_snapshot::GroupSelection {
            mode: mode.into(),
            preferred: Vec::new(),
            target: None,
        }),
        ..PolicySnapshot::default()
    }
}

fn record(call_id: CallId, policy: Option<PolicySnapshot>) -> CallRecord {
    CallRecord {
        init: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: CREATE.to_owned(),
            policy,
            ..CallRecordInit::default()
        },
        dedup: None,
        admitted_at: admitted_at(),
        deadline: deadline(),
        wait_until: None,
        state: CallState::Admitted,
        cancel: None,
        collect: None,
        branches: vec![BranchRecord {
            branch: Branch::Unicast,
            state: CallState::Admitted,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: None,
            attempts: Vec::new(),
        }],
        decided_outcome: None,
        progress: None,
        outcome: None,
        expires_at: None,
    }
}

fn admitted_record(call_id: CallId) -> CallRecord {
    record(call_id, Some(snapshot(Mode::Any, 0)))
}

#[test]
fn an_admitted_call_dispatches_its_first_attempt_as_soon_as_it_is_admitted() {
    let call_id = CallId::generate();

    let call = DispatchableCall::admitted(&admitted(call_id, Duration::ZERO))
        .expect("a call that waits for no responder is dispatchable");

    assert_eq!(call.call_id(), call_id);
    assert_eq!(call.op(), &CREATE.parse().expect("the test op id is valid"));
    assert_eq!(call.selection(), &GroupSelection::Any);
    assert_eq!(call.attempt(), AttemptNumber::FIRST);
    assert_eq!(
        call.wait_until(),
        admitted_at(),
        "with no wait, the wait ends at the admission"
    );
}

#[test]
fn an_admitted_call_that_waits_for_a_responder_is_not_dispatched_yet() {
    let call_id = CallId::generate();

    let refused = DispatchableCall::admitted(&admitted(call_id, Duration::from_secs(1)));

    assert_eq!(
        refused,
        Err(NotDispatchable::Unsupported {
            call_id,
            feature: UnsupportedFeature::Waiting,
        })
    );
}

#[test]
fn the_record_of_an_admitted_call_dispatches_its_current_attempt() {
    let call_id = CallId::generate();

    let call = DispatchableCall::of_record(call_id, &admitted_record(call_id))
        .expect("the record of an admitted unicast call is dispatchable");

    assert_eq!(call.call_id(), call_id);
    assert_eq!(call.op(), &CREATE.parse().expect("the test op id is valid"));
    assert_eq!(call.selection(), &GroupSelection::Any);
    assert_eq!(call.attempt(), AttemptNumber::FIRST);
    assert_eq!(call.wait_until(), admitted_at());
}

#[test]
fn a_record_whose_op_is_not_an_op_id_is_refused() {
    let call_id = CallId::generate();
    let mut stored = admitted_record(call_id);
    stored.init.op_id = "Orders".to_owned();

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::OpNotAnOpId {
            call_id,
            named: "Orders".to_owned(),
            error: OpIdError::MissingMethodSeparator,
        })
    );
}

#[test]
fn a_record_without_a_policy_snapshot_is_refused() {
    let call_id = CallId::generate();

    let refused = DispatchableCall::of_record(call_id, &record(call_id, None));

    assert_eq!(refused, Err(NotDispatchable::NoPolicySnapshot { call_id }));
}

#[test]
fn a_record_whose_snapshot_has_no_group_selection_is_refused() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            group_selection: None,
            ..snapshot(Mode::Any, 0)
        }),
    );

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(refused, Err(NotDispatchable::NoGroupSelection { call_id }));
}

#[test]
fn a_record_without_a_known_dispatch_is_refused() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            dispatch: 0,
            ..snapshot(Mode::Any, 0)
        }),
    );

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::UnknownDispatch { call_id, value: 0 })
    );
}

#[test]
fn a_record_of_a_broadcast_call_is_not_dispatched_yet() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            dispatch: Dispatch::Broadcast.into(),
            ..snapshot(Mode::Any, 0)
        }),
    );

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::Unsupported {
            call_id,
            feature: UnsupportedFeature::Broadcast,
        })
    );
}

#[test]
fn a_record_that_waits_for_a_responder_is_not_dispatched_yet() {
    let call_id = CallId::generate();
    let stored = record(call_id, Some(snapshot(Mode::Any, 1)));

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::Unsupported {
            call_id,
            feature: UnsupportedFeature::Waiting,
        })
    );
}

#[test]
fn a_record_of_a_retried_attempt_is_not_dispatched_yet() {
    let call_id = CallId::generate();
    let mut stored = admitted_record(call_id);
    stored.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::Unsupported {
            call_id,
            feature: UnsupportedFeature::Retries,
        })
    );
}

#[test]
fn the_record_of_a_targeted_call_dispatches_it_to_the_group_it_is_pinned_to() {
    let call_id = CallId::generate();
    let mut stored = record(call_id, Some(snapshot(Mode::Targeted, 0)));
    "tenant-acme".clone_into(&mut stored.init.pinned_group);

    let call = DispatchableCall::of_record(call_id, &stored)
        .expect("a targeted record names the group it is pinned to");

    assert_eq!(
        call.selection(),
        &GroupSelection::Targeted("tenant-acme".parse().expect("the test group is valid"))
    );
}

#[test]
fn a_targeted_record_that_names_no_pinned_group_is_refused() {
    let call_id = CallId::generate();
    let stored = record(call_id, Some(snapshot(Mode::Targeted, 0)));

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::GroupSelection {
            call_id,
            error: GroupSelectionError::TargetGroupUnknown,
        })
    );
}

#[test]
fn a_record_whose_pinned_group_is_not_a_group_name_is_refused() {
    let call_id = CallId::generate();
    let mut stored = record(call_id, Some(snapshot(Mode::Targeted, 0)));
    "Not A Group".clone_into(&mut stored.init.pinned_group);

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::PinnedGroupNotAGroup {
            call_id,
            named: "Not A Group".to_owned(),
            error: GroupNameError::InvalidFirstCharacter { character: 'N' },
        })
    );
}

#[test]
fn a_record_without_a_unicast_branch_is_refused() {
    let call_id = CallId::generate();
    let mut stored = admitted_record(call_id);
    stored.branches.clear();

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(refused, Err(NotDispatchable::NoUnicastBranch { call_id }));
}
