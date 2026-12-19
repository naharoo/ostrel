use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use std::time::Duration;

use std::collections::BTreeMap;

use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CallState, GroupLimits, GroupLimitsError, InstancePreference,
    SessionId,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, Branch, CallId, GroupNameError, OpIdError, RegId,
};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::group_selection::Mode;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};
use ostrel_values::NodeId;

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
        prefer: None,
        plan: DispatchPlan::Unicast,
        call_id,
        op: CREATE.parse().expect("the test op id is valid"),
        revision: 1,
        admitted_at: admitted_at(),
        deadline: deadline(),
        effective_timeout: Duration::from_secs(30),
        effective_wait_for_responder: wait_for_responder,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        attached: false,
        deprecated: false,
        selection: GroupSelection::Any,
        group_limits: GroupLimits::default(),
        exchange_pattern: ExchangePattern::RequestResponse,
        up_window: None,
        up_judge: None,
        log_trace: None,
        tenant: String::new(),
        encrypt_payloads: false,
    }
}

fn snapshot(mode: Mode, wait_for_responder_ms: u64) -> PolicySnapshot {
    PolicySnapshot {
        dispatch: Dispatch::Unicast.into(),
        timeout_ms: 30_000,
        wait_for_responder_ms,
        group_selection: Some(policy_snapshot::GroupSelection {
            prefer_instance_labels: std::collections::HashMap::new(),
            prefer_instance_wait_ms: 0,
            mode: mode.into(),
            preferred: Vec::new(),
            target: None,
        }),
        ..PolicySnapshot::default()
    }
}

fn record(call_id: CallId, policy: Option<PolicySnapshot>) -> CallRecord {
    CallRecord {
        forwarded_token: None,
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
            scheduled_retries: Vec::new(),
            dispatched: Vec::new(),
            queued_group: None,
            passed_over: Vec::new(),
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
        span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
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
fn an_admitted_call_that_waits_for_a_responder_waits_until_the_end_of_its_wait() {
    let call = DispatchableCall::admitted(&admitted(CallId::generate(), Duration::from_secs(1)))
        .expect("a call that waits is dispatchable");

    assert!(call.waits());
    assert_eq!(
        call.wait_until(),
        Ts::try_from(admitted_at().unix_micros() + 1_000_000).expect("the test instant is valid")
    );
}

#[test]
fn a_wait_that_outlasts_the_deadline_ends_at_the_deadline() {
    let call = DispatchableCall::admitted(&admitted(CallId::generate(), Duration::from_secs(60)))
        .expect("a call that waits is dispatchable");

    assert!(call.waits());
    assert_eq!(call.wait_until(), deadline());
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
fn a_record_of_a_broadcast_call_is_dispatched_as_a_broadcast_with_its_collect_rule() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            dispatch: Dispatch::Broadcast.into(),
            collect: Some(policy_snapshot::Collect {
                policy: Policy::FirstOk.into(),
                quorum: 0,
            }),
            ..snapshot(Mode::Any, 0)
        }),
    );

    let call = DispatchableCall::of_record(call_id, &stored)
        .expect("a Broadcast record with a collect rule is dispatchable");

    assert_eq!(call.plan(), &DispatchPlan::Broadcast(CollectRule::FirstOk));
    assert_eq!(call.attempt(), AttemptNumber::FIRST);
}

#[test]
fn a_record_that_waits_for_a_responder_waits_until_the_end_of_its_wait() {
    let call_id = CallId::generate();
    let stored = record(call_id, Some(snapshot(Mode::Any, 1_000)));

    let call =
        DispatchableCall::of_record(call_id, &stored).expect("a record that waits is dispatchable");

    assert!(call.waits());
    assert_eq!(
        call.wait_until(),
        Ts::try_from(stored.admitted_at.unix_micros() + 1_000_000)
            .expect("the test instant is valid")
    );
}

#[test]
fn a_wait_is_counted_from_the_instant_the_deadline_is_counted_from_whenever_the_backend_admitted_the_call()
 {
    let call_id = CallId::generate();
    let mut stored = record(call_id, Some(snapshot(Mode::Any, 1_000)));
    stored.admitted_at =
        Ts::try_from(admitted_at().unix_micros() + 400_000).expect("the test instant is valid");

    let call =
        DispatchableCall::of_record(call_id, &stored).expect("a record that waits is dispatchable");

    assert_eq!(
        call.wait_until(),
        Ts::try_from(admitted_at().unix_micros() + 1_000_000).expect("the test instant is valid"),
        "the same end as the node that admitted the call computes"
    );
}

#[test]
fn a_wait_longer_than_the_timeout_ends_at_the_deadline() {
    let call_id = CallId::generate();
    let stored = record(call_id, Some(snapshot(Mode::Any, 60_000)));

    let call =
        DispatchableCall::of_record(call_id, &stored).expect("a record that waits is dispatchable");

    assert_eq!(call.wait_until(), deadline());
}

#[test]
fn the_end_of_the_wait_a_waiting_record_keeps_is_the_end_of_its_wait() {
    let call_id = CallId::generate();
    let mut stored = record(call_id, Some(snapshot(Mode::Any, 1_000)));
    let kept =
        Ts::try_from(admitted_at().unix_micros() + 3_000_000).expect("the test instant is valid");
    stored.state = CallState::Waiting;
    stored.branches[0].state = CallState::Waiting;
    stored.wait_until = Some(kept);

    let call =
        DispatchableCall::of_record(call_id, &stored).expect("a record that waits is dispatchable");

    assert_eq!(call.wait_until(), kept);
}

#[test]
fn a_retried_attempt_does_not_wait_again() {
    let call_id = CallId::generate();
    let mut stored = record(call_id, Some(snapshot(Mode::Any, 1_000)));
    stored.branches[0].current_attempt = AttemptNumber::try_from(2).expect("attempt 2 is a number");

    let call =
        DispatchableCall::of_record(call_id, &stored).expect("a record that waits is dispatchable");

    assert!(!call.waits());
    assert_eq!(call.wait_until(), stored.admitted_at);
}

#[test]
fn a_record_of_a_retried_attempt_dispatches_the_attempt_it_is_on() {
    let call_id = CallId::generate();
    let mut stored = admitted_record(call_id);
    let second = AttemptNumber::try_from(2).expect("attempt 2 is a number");
    stored.branches[0].current_attempt = second;

    let dispatchable = DispatchableCall::of_record(call_id, &stored)
        .expect("a call waiting for its retry is dispatchable");

    assert_eq!(dispatchable.attempt(), second);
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

fn claimed_by(attempt: u32, session: &str) -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: AttemptNumber::try_from(attempt).expect("a test attempt number is not zero"),
        group: "eu".parse().expect("the test group name is valid"),
        reg_id: RegId::generate(),
        session_id: SessionId::try_from(session).expect("the test session id is not empty"),
        node_id: NodeId::generate(),
        labels: BTreeMap::new(),
        claimed_at: admitted_at(),
        lease_expires_at: deadline(),
        stopping: None,
        outcome: None,
        ended_at: None,
        span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
    }
}

fn retried_record(
    call_id: CallId,
    prefers_another: bool,
    current: u32,
    attempts: Vec<AttemptRecord>,
) -> CallRecord {
    let mut policy = snapshot(Mode::Any, 0);
    policy.retry = Some(policy_snapshot::Retry {
        max_attempts: 5,
        prefer_different_responder: prefers_another,
        ..policy_snapshot::Retry::default()
    });
    let mut record = record(call_id, Some(policy));
    record.branches[0].current_attempt =
        AttemptNumber::try_from(current).expect("a test attempt number is not zero");
    record.branches[0].attempts = attempts;
    record
}

fn avoided(record: &CallRecord) -> Option<String> {
    DispatchableCall::of_record(CallId::generate(), record)
        .expect("the record is dispatchable")
        .avoid_session()
        .map(ToString::to_string)
}

#[test]
fn a_retry_avoids_the_session_of_the_latest_earlier_attempt_not_of_an_older_one() {
    let record = retried_record(
        CallId::generate(),
        true,
        3,
        vec![claimed_by(1, "session-a"), claimed_by(2, "session-b")],
    );

    assert_eq!(avoided(&record).as_deref(), Some("session-b"));
}

#[test]
fn the_latest_earlier_attempt_is_avoided_whatever_order_the_record_lists_the_attempts_in() {
    let record = retried_record(
        CallId::generate(),
        true,
        3,
        vec![claimed_by(2, "session-b"), claimed_by(1, "session-a")],
    );

    assert_eq!(avoided(&record).as_deref(), Some("session-b"));
}

#[test]
fn the_attempt_being_dispatched_is_not_one_the_retry_avoids() {
    let record = retried_record(
        CallId::generate(),
        true,
        3,
        vec![
            claimed_by(1, "session-a"),
            claimed_by(2, "session-b"),
            claimed_by(3, "session-c"),
        ],
    );

    assert_eq!(avoided(&record).as_deref(), Some("session-b"));
}

#[test]
fn a_retry_that_does_not_prefer_another_responder_avoids_no_session() {
    let record = retried_record(
        CallId::generate(),
        false,
        3,
        vec![claimed_by(1, "session-a"), claimed_by(2, "session-b")],
    );

    assert_eq!(avoided(&record), None);
}

#[test]
fn a_first_attempt_has_no_session_to_avoid() {
    let record = retried_record(CallId::generate(), true, 1, Vec::new());

    assert_eq!(avoided(&record), None);
}

fn branch_on(group: &str, current: u32, attempts: Vec<AttemptRecord>) -> BranchRecord {
    BranchRecord {
        scheduled_retries: Vec::new(),
        dispatched: Vec::new(),
        queued_group: None,
        passed_over: Vec::new(),
        branch: Branch::Group(group.parse().expect("the test group name is valid")),
        state: CallState::Backoff,
        current_attempt: AttemptNumber::try_from(current).expect("a test attempt is not zero"),
        retries: 1,
        redeliveries: 0,
        pending_outcome: None,
        outcome: None,
        attempts,
    }
}

fn two_branches_of_different_sessions(prefers_another: bool) -> CallRecord {
    let mut policy = snapshot(Mode::Any, 0);
    policy.dispatch = Dispatch::Broadcast.into();
    policy.collect = Some(policy_snapshot::Collect {
        policy: Policy::All.into(),
        quorum: 0,
    });
    policy.retry = Some(policy_snapshot::Retry {
        max_attempts: 5,
        prefer_different_responder: prefers_another,
        ..policy_snapshot::Retry::default()
    });
    let mut record = record(CallId::generate(), Some(policy));
    record.state = CallState::Queued;
    record.branches = vec![
        branch_on("west", 2, vec![claimed_by(1, "west-1")]),
        branch_on(
            "east",
            3,
            vec![claimed_by(1, "east-1"), claimed_by(2, "east-2")],
        ),
    ];
    record
}

fn avoided_by_branch(record: &CallRecord, group: &str) -> Option<String> {
    let branch = Branch::Group(group.parse().expect("the test group name is valid"));
    DispatchableCall::of_branch(CallId::generate(), record, &branch)
        .expect("the branch is dispatchable")
        .avoid_session()
        .map(ToString::to_string)
}

#[test]
fn a_branch_retry_avoids_the_session_of_that_branchs_last_attempt_and_no_other_branchs() {
    let record = two_branches_of_different_sessions(true);

    assert_eq!(
        (
            avoided_by_branch(&record, "east").as_deref(),
            avoided_by_branch(&record, "west").as_deref()
        ),
        (Some("east-2"), Some("west-1"))
    );
}

#[test]
fn a_branch_retry_avoids_no_session_where_the_policy_does_not_prefer_another_responder() {
    let record = two_branches_of_different_sessions(false);

    assert_eq!(
        (
            avoided_by_branch(&record, "east"),
            avoided_by_branch(&record, "west")
        ),
        (None, None)
    );
}

fn wire_limits(default_limit: Option<u32>) -> policy_snapshot::GroupLimits {
    policy_snapshot::GroupLimits {
        default_limit,
        per_group: std::collections::HashMap::from([("eu".to_owned(), 3)]),
    }
}

#[test]
fn an_admitted_call_keeps_the_group_limits_it_was_admitted_with() {
    let limits = GroupLimits::parse(Some(&wire_limits(Some(2)))).expect("the limits are valid");
    let admitted = AdmittedCall {
        plan: DispatchPlan::Unicast,
        group_limits: limits.clone(),
        ..admitted(CallId::generate(), Duration::ZERO)
    };

    let call = DispatchableCall::admitted(&admitted).expect("the call is dispatchable");

    assert_eq!(call.group_limits(), &limits);
}

#[test]
fn a_record_gives_the_group_limits_of_its_policy_snapshot() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            group_max_in_flight: Some(wire_limits(Some(2))),
            ..snapshot(Mode::Any, 0)
        }),
    );

    let call = DispatchableCall::of_record(call_id, &stored).expect("the record is dispatchable");

    assert_eq!(
        call.group_limits(),
        &GroupLimits::parse(Some(&wire_limits(Some(2)))).expect("the limits are valid")
    );
}

#[test]
fn a_record_without_group_limits_runs_every_group_unlimited() {
    let call_id = CallId::generate();

    let call = DispatchableCall::of_record(call_id, &admitted_record(call_id))
        .expect("the record is dispatchable");

    assert!(call.group_limits().is_unlimited());
}

#[test]
fn a_record_whose_group_limits_cannot_be_enforced_is_refused() {
    let call_id = CallId::generate();
    let stored = record(
        call_id,
        Some(PolicySnapshot {
            group_max_in_flight: Some(wire_limits(Some(0))),
            ..snapshot(Mode::Any, 0)
        }),
    );

    let refused = DispatchableCall::of_record(call_id, &stored);

    assert_eq!(
        refused,
        Err(NotDispatchable::GroupLimits {
            call_id,
            error: GroupLimitsError::ZeroDefault,
        })
    );
}

#[test]
fn the_record_of_a_unicast_call_that_prefers_labels_dispatches_with_the_preference_and_a_branch_never_does()
 {
    let call_id = CallId::generate();
    let mut preferring = snapshot(Mode::Any, 0);
    preferring.group_selection = Some(policy_snapshot::GroupSelection {
        prefer_instance_labels: std::collections::HashMap::from([(
            "zone".to_owned(),
            "b".to_owned(),
        )]),
        prefer_instance_wait_ms: 3000,
        ..preferring
            .group_selection
            .expect("the snapshot has a selection")
    });
    let stored = record(call_id, Some(preferring.clone()));
    let unmentioned = record(call_id, Some(snapshot(Mode::Any, 0)));

    let call = DispatchableCall::of_record(call_id, &stored).expect("dispatchable");
    let plain = DispatchableCall::of_record(call_id, &unmentioned).expect("dispatchable");

    assert_eq!(
        call.prefer(),
        Some(&InstancePreference {
            labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
            wait: Duration::from_secs(3),
        })
    );
    assert_eq!(plain.prefer(), None);

    let mut broadcast = two_branches_of_different_sessions(false);
    broadcast.init.policy = Some(PolicySnapshot {
        group_selection: preferring.group_selection,
        ..broadcast.init.policy.expect("the record has a policy")
    });
    let branch = Branch::Group("east".parse().expect("the test group name is valid"));
    let retried = DispatchableCall::of_branch(CallId::generate(), &broadcast, &branch)
        .expect("the branch is dispatchable");
    assert_eq!(
        retried.prefer(),
        None,
        "a branch of a Broadcast takes no preference"
    );
}

#[test]
fn an_admitted_call_dispatches_with_the_preference_it_was_admitted_with() {
    let call_id = CallId::generate();
    let preference = InstancePreference {
        labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
        wait: Duration::from_secs(3),
    };
    let admitted = AdmittedCall {
        prefer: Some(preference.clone()),
        ..admitted(call_id, Duration::ZERO)
    };

    let call = DispatchableCall::admitted(&admitted).expect("dispatchable");

    assert_eq!(call.prefer(), Some(&preference));
}
