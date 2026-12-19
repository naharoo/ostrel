use crate::capabilities::StreamsCapability;
use crate::dispatch::retry_timers::RetryTimers;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallRecord, CallState, ExpiryKind, ExpirySubject, GroupInfo, Next, Resolve, ResolveReason,
    ResolveTarget,
};
use ostrel_backend::{Clock, ManualClock};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, GroupNameError, OpId, OpIdError,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, TraceContext};
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::admission::caller::CallerAuth;
use crate::admission::caller_options::CallOptions;
use crate::admission::{AdmissionPipeline, AdmissionRequest, PayloadForm};
use crate::dispatch::{DispatchableCall, Dispatched, Dispatcher, GroupDraw};
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall, TransitionReply};
use crate::test_support::{
    LOCAL_START_MICROS, ORDERS_CONTRACT, access_token, asking_node, authz_defaults, backend_clock,
    cel_compiler, client_auth, config, create_order_payload, listener, local_clock,
    orders_revision, synced_revisions, system_time, tenant_expression,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const PINNED: &str = "acme.orders.v1.Orders/Pinned";
const ORDERED: &str = "acme.orders.v1.Orders/Ordered";

/// A node whose call waits in the queue of `eu`, unclaimed.
struct Fixture {
    backend: FakeBackend,
    clock: Arc<ManualClock>,
    call_id: CallId,
    op: OpId,
    attempt: AttemptRef,
    entry: ExpiryId,
}

fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

async fn queued() -> Fixture {
    queued_in(CREATE, "eu").await
}

/// A node whose call of `op` waits in the queue of `group`, unclaimed.
async fn queued_in(op: &str, group_name: &str) -> Fixture {
    let backend_time = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&backend_time));
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let local = local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .expect("the fake Backend answers its time");
    let cel = cel_compiler();
    let node_id = NodeId::generate();
    backend.fail(FailingMethod::Members, 1);
    let pipeline = AdmissionPipeline::new(
        &backend,
        &latest,
        &clock,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        ),
        &cel,
        &config().metadata,
        &config().housekeeping,
        &[],
        node_id,
    );
    let admitted = Box::pin(pipeline.admit(AdmissionRequest {
        op: op.to_owned(),
        listener: listener("internal"),
        client_token: Some(access_token(
            "orders-app",
            system_time(Ts::try_from(LOCAL_START_MICROS).expect("the test instant is valid")),
        )),
        user_token: None,
        payload: Some(create_order_payload(2)),
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id,
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    }))
    .await
    .expect("the test call is admitted");
    backend.set_members(&admitted.op, vec![group(group_name, 2, 4)]);
    let dispatched = Dispatcher::new(
        &backend,
        &clock,
        asking_node(),
        &config().housekeeping,
        GroupDraw { below: &|_bound| 0 },
    )
    .dispatch(
        &DispatchableCall::admitted(&admitted).expect("the admitted test call is dispatchable"),
    )
    .await
    .expect("the test call is dispatched");
    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    let attempt = AttemptRef {
        call_id: admitted.call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    let (entry, _) = backend
        .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone()))
        .expect("a queued invocation has a Queue entry");
    backend.take_calls();
    Fixture {
        backend,
        clock: backend_time,
        call_id: admitted.call_id,
        op: admitted.op.clone(),
        attempt,
        entry,
    }
}

fn expiry(call_id: CallId, code: OutcomeCode) -> Resolve {
    Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: Outcome {
                code: code.into(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Attempt(AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        }),
        next: Next::Final,
    }
}

fn due_of(fixture: &Fixture) -> Ts {
    fixture
        .backend
        .expiry_entry(
            ExpiryKind::Queue,
            &ExpirySubject::Attempt(fixture.attempt.clone()),
        )
        .expect("a queued invocation has a Queue entry")
        .1
}

fn micros_after(at: Ts, micros: i64) -> Ts {
    Ts::try_from(at.unix_micros() + micros).expect("the test instant is valid")
}

fn reselection(call_id: CallId, group_name: &str, queue_expires_at: Ts) -> Resolve {
    Resolve {
        reason: ResolveReason::QueueReselected {
            group: group_name.parse().expect("the test group name is valid"),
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

/// Handles the expiry at the instant the Backend's queue expiry of the invocation comes, on `members`.
async fn expired_when_due(fixture: &Fixture, members: Vec<GroupInfo>) -> QueueExpiry {
    fixture.backend.set_members(&fixture.op, members);
    fixture
        .clock
        .set(due_of(fixture))
        .expect("Backend time moves forward to the queue expiry");
    fixture.backend.take_calls();
    expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry is handled")
}

fn queued_group_and_passed_over(record: &CallRecord) -> (Option<GroupName>, Vec<GroupName>) {
    let branch = &record.branches[0];
    (branch.queued_group.clone(), branch.passed_over.clone())
}

#[tokio::test]
async fn an_invocation_no_registration_of_its_group_claimed_is_selected_a_group_again_where_the_op_has_another_live_one()
 {
    let fixture = queued().await;
    let before = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");

    let expired = expired_when_due(&fixture, vec![group("eu", 2, 4), group("us", 3, 9)]).await;

    let new_expiry = micros_after(fixture.clock.now(), 5_000_000);
    assert_eq!(
        expired,
        QueueExpiry::Reselected {
            group: "us".parse().expect("the test group name is valid")
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Now,
            FakeCall::Resolve(reselection(fixture.call_id, "us", new_expiry)),
        ],
        "one read of the call and of the membership, then one atomic step"
    );
    let after = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    assert_eq!(
        queued_group_and_passed_over(&after),
        (
            Some("us".parse().expect("the test group name is valid")),
            vec!["eu".parse().expect("the test group name is valid")]
        )
    );
    assert_eq!(
        (
            after.state,
            after.deadline,
            after.branches[0].current_attempt,
            after.branches[0].retries,
            after.branches[0].redeliveries,
            &after.branches[0].dispatched
        ),
        (
            CallState::Queued,
            before.deadline,
            before.branches[0].current_attempt,
            before.branches[0].retries,
            before.branches[0].redeliveries,
            &before.branches[0].dispatched
        ),
        "the attempt, its retries, the span and the deadline are the ones it had"
    );
}

#[tokio::test]
async fn an_invocation_of_a_group_that_lost_its_registrations_or_its_credit_goes_to_another_group_that_has_both()
 {
    for (members, why) in [
        (
            vec![group("eu", 0, 0), group("us", 3, 9)],
            "eu lost its registrations while us has some",
        ),
        (
            vec![group("eu", 2, 0), group("us", 3, 9)],
            "eu has registrations that did not take it and no credit, and us has both",
        ),
    ] {
        let fixture = queued().await;

        let expired = expired_when_due(&fixture, members).await;

        assert_eq!(
            expired,
            QueueExpiry::Reselected {
                group: "us".parse().expect("the test group name is valid")
            },
            "{why}"
        );
    }
}

#[tokio::test]
async fn an_invocation_is_not_selected_a_group_again_where_no_other_group_is_live_or_advertises_credit()
 {
    for (members, why) in [
        (
            vec![group("eu", 2, 4), group("us", 0, 0)],
            "the other group has no live registration",
        ),
        (
            vec![group("eu", 2, 4), group("us", 3, 0)],
            "the other group advertises no credit, so waiting behind it is no better",
        ),
        (vec![group("eu", 2, 4)], "the op has no other group"),
    ] {
        let fixture = queued().await;

        let expired = expired_when_due(&fixture, members).await;

        assert_eq!(
            expired,
            QueueExpiry::Ended(PreClaimOutcome::Overloaded),
            "{why}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed),
            "{why}"
        );
    }
}

#[tokio::test]
async fn a_group_that_already_did_not_claim_the_invocation_is_not_selected_again_while_another_is_live()
 {
    let fixture = queued().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    record.branches[0].passed_over = vec!["us".parse().expect("the test group name is valid")];
    fixture.backend.set_record(fixture.call_id, record);

    let expired = expired_when_due(
        &fixture,
        vec![group("eu", 2, 4), group("us", 3, 9), group("ap", 1, 2)],
    )
    .await;

    assert_eq!(
        expired,
        QueueExpiry::Reselected {
            group: "ap".parse().expect("the test group name is valid")
        },
        "us did not claim it before, so ap is the only group left"
    );
}

#[tokio::test]
async fn an_invocation_every_live_group_already_passed_over_ends_as_an_unclaimed_invocation_does() {
    let fixture = queued().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    record.branches[0].passed_over = vec!["us".parse().expect("the test group name is valid")];
    fixture.backend.set_record(fixture.call_id, record);

    let expired = expired_when_due(&fixture, vec![group("eu", 2, 4), group("us", 3, 9)]).await;

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::Overloaded));
}

#[tokio::test]
async fn a_call_pinned_to_its_group_is_never_selected_a_group_again() {
    let fixture = queued_in(PINNED, "tenant-acme").await;

    let expired = expired_when_due(
        &fixture,
        vec![group("eu", 3, 9), group("tenant-acme", 2, 4)],
    )
    .await;

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::Overloaded));
}

#[tokio::test]
async fn a_call_that_prefers_groups_is_selected_again_among_the_groups_it_prefers_only() {
    let fixture = queued_in(ORDERED, "eu").await;

    let expired = expired_when_due(
        &fixture,
        vec![group("eu", 1, 4), group("ap", 3, 9), group("us", 2, 5)],
    )
    .await;

    assert_eq!(
        expired,
        QueueExpiry::Reselected {
            group: "us".parse().expect("the test group name is valid")
        },
        "ap is not preferred, whatever it advertises"
    );
}

/// Handles the expiry at the instant the queue expiry comes, selecting again with `reselection`.
async fn expired_selecting_with(
    fixture: &Fixture,
    members: Vec<GroupInfo>,
    reselection: &Reselection<'_>,
) -> QueueExpiry {
    fixture.backend.set_members(&fixture.op, members);
    fixture
        .clock
        .set(due_of(fixture))
        .expect("Backend time moves forward to the queue expiry");
    fixture.backend.take_calls();
    expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        reselection,
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry is handled")
}

fn reselected(group_name: &str) -> QueueExpiry {
    QueueExpiry::Reselected {
        group: group_name.parse().expect("the test group name is valid"),
    }
}

fn running(info: GroupInfo, attempts: u64) -> GroupInfo {
    GroupInfo {
        running_attempts: attempts,
        ..info
    }
}

/// Gives the call of the fixture a limit of `limit` running attempts for the group `limited`.
async fn limiting(fixture: &Fixture, limited: &str, limit: u32) {
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    let policy = record
        .init
        .policy
        .as_mut()
        .expect("the call has a policy snapshot");
    policy.group_max_in_flight = Some(
        ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits {
            default_limit: None,
            per_group: std::collections::HashMap::from([(limited.to_owned(), limit)]),
        },
    );
    fixture.backend.set_record(fixture.call_id, record);
}

#[tokio::test]
async fn an_invocation_is_selected_into_a_group_with_room_under_the_limits_of_the_call_before_one_that_is_full()
 {
    let fixture = queued().await;
    limiting(&fixture, "us", 1).await;

    let expired = expired_when_due(
        &fixture,
        vec![
            group("eu", 2, 4),
            running(group("us", 3, 9), 1),
            group("ap", 1, 2),
        ],
    )
    .await;

    assert_eq!(
        expired,
        reselected("ap"),
        "us is listed first and advertises more, but its one running attempt fills its limit"
    );
}

#[tokio::test]
async fn an_invocation_is_selected_into_a_full_group_that_advertises_credit_when_no_other_has_room()
{
    let fixture = queued().await;
    limiting(&fixture, "us", 1).await;

    let expired = expired_when_due(
        &fixture,
        vec![group("eu", 2, 4), running(group("us", 3, 9), 1)],
    )
    .await;

    assert_eq!(
        expired,
        reselected("us"),
        "it waits in the queue of us until a slot frees, which is no worse than ending the attempt"
    );
}

#[tokio::test]
async fn an_invocation_is_not_held_back_from_a_group_below_its_limit() {
    let fixture = queued().await;
    limiting(&fixture, "us", 2).await;

    let expired = expired_when_due(
        &fixture,
        vec![
            group("eu", 2, 4),
            running(group("us", 3, 9), 1),
            group("ap", 1, 2),
        ],
    )
    .await;

    assert_eq!(expired, reselected("us"), "one running of two leaves room");
}

#[tokio::test]
async fn the_draw_of_a_call_that_may_go_to_any_group_names_which_of_the_candidates_it_is_selected_into()
 {
    let second = GroupDraw { below: &|_bound| 1 };
    let fixture = queued().await;

    let expired = expired_selecting_with(
        &fixture,
        vec![group("eu", 2, 4), group("us", 3, 9), group("ap", 1, 2)],
        &Reselection::new(&second, Duration::from_secs(5), asking_node()),
    )
    .await;

    assert_eq!(
        expired,
        reselected("ap"),
        "the group the queue was left is not a candidate, so the candidates are us and ap and the draw gave the second"
    );
}

#[tokio::test]
async fn a_call_that_may_go_to_any_group_whose_queued_group_is_dead_and_whose_other_group_has_no_credit_ends_no_responders()
 {
    let fixture = queued().await;

    let expired = expired_when_due(&fixture, vec![group("eu", 0, 0), group("us", 3, 0)]).await;

    assert_eq!(
        expired,
        QueueExpiry::Ended(PreClaimOutcome::NoResponders),
        "us is live but advertises no credit, so it is not selected, and the group the invocation waits in has no registration"
    );
}

#[tokio::test]
async fn a_claim_that_won_the_race_leaves_nothing_to_select_again_and_the_entry_is_acknowledged() {
    let fixture = queued().await;
    fixture.backend.script_resolves([TransitionReply::Stale]);

    let expired = expired_when_due(&fixture, vec![group("eu", 2, 4), group("us", 3, 9)]).await;

    assert_eq!(expired, QueueExpiry::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Now,
            FakeCall::Resolve(reselection(
                fixture.call_id,
                "us",
                micros_after(fixture.clock.now(), 5_000_000)
            )),
            FakeCall::AckExpired {
                kind: ExpiryKind::Queue,
                ids: vec![fixture.entry.clone()]
            },
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued),
        "a stale reselection ends nothing"
    );
}

#[tokio::test]
async fn a_reselection_the_backend_failed_leaves_the_entry_due_and_ends_nothing() {
    let fixture = queued().await;
    fixture
        .backend
        .set_members(&fixture.op, vec![group("eu", 2, 4), group("us", 3, 9)]);
    fixture
        .clock
        .set(due_of(&fixture))
        .expect("Backend time moves forward to the queue expiry");
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let error = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect_err("the Backend failed the reselection");

    assert!(matches!(error, QueueExpiryError::Backend(_)), "{error:?}");
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn an_unclaimed_invocation_ends_its_attempt_overloaded_while_its_op_has_a_live_registration()
{
    let fixture = queued().await;

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry ends the attempt");

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::Overloaded));
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Resolve(expiry(fixture.call_id, OutcomeCode::Overloaded)),
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(Outcome {
            code: OutcomeCode::Overloaded.into(),
            ..Outcome::default()
        }),
        "the Backend fills in the call id, the attempts made and whether the call executed"
    );
}

#[tokio::test]
async fn an_unclaimed_invocation_of_a_pinned_call_reports_its_own_group() {
    let fixture = queued_in(PINNED, "tenant-acme").await;
    fixture.backend.set_members(
        &fixture.op,
        vec![group("eu", 3, 9), group("tenant-acme", 0, 0)],
    );

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry ends the attempt");

    assert_eq!(
        expired,
        QueueExpiry::Ended(PreClaimOutcome::NoResponders),
        "the group the call is pinned to lost its registrations"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Resolve(expiry(fixture.call_id, OutcomeCode::NoResponders)),
        ]
    );
}

async fn expired_with(fixture: &Fixture, members: Vec<GroupInfo>) -> QueueExpiry {
    fixture.backend.set_members(&fixture.op, members);
    expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry ends the attempt")
}

#[tokio::test]
async fn an_unclaimed_invocation_is_classified_against_the_group_it_waits_in_for_a_call_that_may_go_to_any_group()
 {
    for (members, outcome, why) in [
        (
            vec![group("eu", 2, 4), group("us", 0, 0)],
            PreClaimOutcome::Overloaded,
            "eu has registrations that did not take it, whatever the others have",
        ),
        (
            vec![group("eu", 0, 0), group("us", 0, 0)],
            PreClaimOutcome::NoResponders,
            "no group has a registration",
        ),
    ] {
        let fixture = queued_in(CREATE, "eu").await;

        let expired = expired_with(&fixture, members).await;

        assert_eq!(expired, QueueExpiry::Ended(outcome), "{why}");
    }
}

#[tokio::test]
async fn an_unclaimed_invocation_is_classified_against_the_group_it_waits_in_for_a_call_that_prefers_groups()
 {
    for (members, outcome, why) in [
        (
            vec![group("eu", 0, 0), group("us", 2, 0), group("ap", 3, 9)],
            PreClaimOutcome::NoResponders,
            "us, which the call prefers but the invocation does not wait in, and ap, which it does not prefer, cannot take it",
        ),
        (
            vec![group("eu", 0, 0), group("us", 0, 0), group("ap", 3, 9)],
            PreClaimOutcome::NoResponders,
            "a group outside the list has registrations, which can never claim the invocation",
        ),
        (
            vec![group("eu", 1, 0), group("us", 0, 0), group("ap", 3, 9)],
            PreClaimOutcome::Overloaded,
            "the group it waits in has registrations that did not take it",
        ),
    ] {
        let fixture = queued_in(ORDERED, "eu").await;

        let expired = expired_with(&fixture, members).await;

        assert_eq!(expired, QueueExpiry::Ended(outcome), "{why}");
    }
}

/// The record of the fixture's call as it reads for an invocation of the unassigned queue, which waits in no
/// group's queue.
async fn in_the_unassigned_queue(fixture: &Fixture) {
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    for branch in &mut record.branches {
        branch.queued_group = None;
    }
    fixture.backend.set_record(fixture.call_id, record);
}

#[tokio::test]
async fn an_unclaimed_invocation_of_the_unassigned_queue_is_classified_against_the_groups_that_may_claim_it()
 {
    for (op, members, outcome, why) in [
        (
            CREATE,
            vec![group("eu", 0, 0), group("us", 2, 9)],
            PreClaimOutcome::Overloaded,
            "any group may claim an invocation of a call that goes to any group",
        ),
        (
            CREATE,
            vec![group("eu", 0, 0), group("us", 0, 0)],
            PreClaimOutcome::NoResponders,
            "no group has a registration",
        ),
        (
            ORDERED,
            vec![group("eu", 0, 0), group("us", 2, 0), group("ap", 3, 9)],
            PreClaimOutcome::Overloaded,
            "a group the call prefers has registrations",
        ),
        (
            ORDERED,
            vec![group("eu", 0, 0), group("us", 0, 0), group("ap", 3, 9)],
            PreClaimOutcome::NoResponders,
            "only a group outside the list has registrations, which cannot claim it",
        ),
    ] {
        let fixture = queued_in(op, "eu").await;
        in_the_unassigned_queue(&fixture).await;

        let expired = expired_with(&fixture, members).await;

        assert_eq!(expired, QueueExpiry::Ended(outcome), "{why}");
    }
}

#[tokio::test]
async fn an_unclaimed_invocation_ends_its_attempt_no_responders_without_a_live_registration() {
    let fixture = queued().await;
    fixture
        .backend
        .set_members(&fixture.op, vec![group("eu", 0, 4)]);

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry ends the attempt");

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::NoResponders));
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Resolve(expiry(fixture.call_id, OutcomeCode::NoResponders)),
        ]
    );
}

#[tokio::test]
async fn an_unclaimed_invocation_past_the_deadline_leaves_the_outcome_to_the_deadline() {
    let fixture = queued().await;
    fixture
        .clock
        .advance(Duration::from_secs(31))
        .expect("the test clock stays in range");

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry leaves the call alone");

    assert_eq!(expired, QueueExpiry::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::Members {
                op: fixture.op.clone(),
                asker: asking_node()
            },
            FakeCall::Resolve(expiry(fixture.call_id, OutcomeCode::Overloaded)),
            FakeCall::AckExpired {
                kind: ExpiryKind::Queue,
                ids: vec![fixture.entry.clone()],
            },
        ],
        "nothing else is written once the deadline decides"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), None);
}

#[tokio::test]
async fn the_queue_expiry_of_a_call_that_no_longer_exists_acknowledges_its_entry() {
    let fixture = queued().await;
    let gone = AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &gone,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry has nothing to do");

    assert_eq!(expired, QueueExpiry::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: gone.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Queue,
                ids: vec![fixture.entry.clone()],
            },
        ]
    );
}

#[tokio::test]
async fn a_queue_expiry_whose_invocation_moved_on_acknowledges_its_entry() {
    let fixture = queued().await;
    fixture.backend.script_resolves([TransitionReply::Stale]);

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry has nothing to do");

    assert_eq!(expired, QueueExpiry::Stale);
    let acknowledged = fixture
        .backend
        .take_calls()
        .into_iter()
        .any(|call| matches!(call, FakeCall::AckExpired { .. }));
    assert!(acknowledged, "the entry is acknowledged");
}

#[tokio::test]
async fn a_membership_the_node_cannot_read_leaves_the_entry_to_the_next_reaper() {
    let fixture = queued().await;
    fixture.backend.fail(FailingMethod::Members, 1);

    let failed = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(failed, Err(QueueExpiryError::Backend(_))),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued)
    );
    assert!(
        fixture
            .backend
            .expiry_entry(
                ExpiryKind::Queue,
                &ExpirySubject::Attempt(fixture.attempt.clone())
            )
            .is_some(),
        "the invocation keeps its Queue entry"
    );
}

#[tokio::test]
async fn a_queue_expiry_of_a_record_whose_pinned_group_is_not_a_group_name_is_refused() {
    let fixture = queued().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the queued call has a record");
    "Not A Group".clone_into(&mut record.init.pinned_group);
    fixture.backend.set_record(fixture.call_id, record);

    let refused = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(
            &refused,
            Err(QueueExpiryError::PinnedGroupNotAGroup { call_id, named, error })
                if *call_id == fixture.call_id
                    && named == "Not A Group"
                    && *error == GroupNameError::InvalidFirstCharacter { character: 'N' }
        ),
        "{refused:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued),
        "a record the node cannot read leaves the call to its deadline"
    );
}

#[tokio::test]
async fn a_queue_expiry_of_a_record_whose_op_is_not_an_op_id_is_refused() {
    let fixture = queued().await;
    let mut record = fixture
        .backend
        .call(&fixture.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the queued call has a record");
    record.init.op_id = "Orders".to_owned();
    fixture.backend.set_record(fixture.call_id, record);

    let refused = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await;

    assert!(
        matches!(
            &refused,
            Err(QueueExpiryError::OpNotAnOpId { call_id, named, error })
                if *call_id == fixture.call_id
                    && named == "Orders"
                    && *error == OpIdError::MissingMethodSeparator
        ),
        "{refused:?}"
    );
}

fn long_call() -> crate::test_support::CallSettings {
    crate::test_support::CallSettings {
        timeout: Duration::from_secs(120),
        ..crate::test_support::CallSettings::default()
    }
}

#[tokio::test]
async fn an_unclaimed_invocation_the_policy_retries_sends_its_call_to_backoff() {
    use crate::test_support::{CallFixture, retrying};
    use ostrel_gateway_proto::ostrel::RetryOn;

    let fixture = CallFixture::queued_with(long_call(), retrying(2, &[RetryOn::Overloaded])).await;
    fixture
        .backend
        .set_members(&crate::test_support::op(CREATE), vec![group("eu", 2, 4)]);
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::Queue)
        .expect("a queued invocation has a Queue entry");
    let now = fixture.clock.now();

    let expired = expire_unclaimed(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the expiry is handled");

    assert_eq!(expired, QueueExpiry::Retried(PreClaimOutcome::Overloaded));
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: PreClaimOutcome::Overloaded.outcome(),
                },
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::RetryAt(
                    Ts::try_from(now.unix_micros() + 1_000_000).expect("the test instant is valid")
                ),
            }))
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Backoff)
    );
}

#[tokio::test]
async fn an_unclaimed_invocation_is_retried_at_the_time_the_injected_draw_gives() {
    use crate::test_support::{
        A_QUARTER_SECOND, CallFixture, a_quarter_second_after, jittered_fully, retrying,
    };
    use ostrel_gateway_proto::ostrel::RetryOn;

    let fixture = CallFixture::queued_with(long_call(), |policy| {
        retrying(2, &[RetryOn::Overloaded])(policy);
        jittered_fully(policy);
    })
    .await;
    fixture
        .backend
        .set_members(&crate::test_support::op(CREATE), vec![group("eu", 2, 4)]);
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::Queue)
        .expect("a queued invocation has a Queue entry");
    let retry_at = a_quarter_second_after(fixture.clock.now());

    let expired = expire_unclaimed(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &A_QUARTER_SECOND,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the expiry is handled");

    assert_eq!(expired, QueueExpiry::Retried(PreClaimOutcome::Overloaded));
    assert!(
        fixture
            .backend
            .take_calls()
            .contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: PreClaimOutcome::Overloaded.outcome(),
                },
                target: ResolveTarget::Attempt(fixture.attempt.clone()),
                next: Next::RetryAt(retry_at),
            }))
    );
}

#[tokio::test]
async fn an_unclaimed_invocation_the_policy_does_not_retry_ends_its_call() {
    use crate::test_support::{CallFixture, retrying};
    use ostrel_gateway_proto::ostrel::RetryOn;

    let fixture = CallFixture::queued_with(long_call(), retrying(2, &[RetryOn::Throttled])).await;
    fixture
        .backend
        .set_members(&crate::test_support::op(CREATE), Vec::new());
    let (entry, _) = fixture
        .attempt_entry(ExpiryKind::Queue)
        .expect("a queued invocation has a Queue entry");

    let expired = expire_unclaimed(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the expiry is handled");

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::NoResponders));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
}

mod arming {
    use super::*;
    use crate::dispatch::retry_timers::{ArmedRetry, retry_timers};
    use crate::test_support::{CallFixture, retrying};
    use ostrel_gateway_proto::ostrel::RetryOn;

    async fn overloaded_and_retrying() -> (CallFixture, ExpiryId) {
        let fixture =
            CallFixture::queued_with(long_call(), retrying(2, &[RetryOn::Overloaded])).await;
        fixture
            .backend
            .set_members(&crate::test_support::op(CREATE), vec![group("eu", 2, 4)]);
        let (entry, _) = fixture
            .attempt_entry(ExpiryKind::Queue)
            .expect("a queued invocation has a Queue entry");
        (fixture, entry)
    }

    #[tokio::test]
    async fn an_unclaimed_invocation_the_policy_retries_arms_the_timer_of_its_retry() {
        let (fixture, entry) = overloaded_and_retrying().await;
        let retry_at = Ts::try_from(fixture.clock.now().unix_micros() + 1_000_000)
            .expect("the test instant is valid");
        let (retries, mut queue) = retry_timers();

        let expired = expire_unclaimed(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &retries,
        )
        .await
        .expect("the expiry is handled");

        assert_eq!(expired, QueueExpiry::Retried(PreClaimOutcome::Overloaded));
        let trace =
            crate::test_support::trace_of_the_sample_call(&fixture.backend, fixture.call_id).await;
        assert_eq!(
            queue.armed_so_far(),
            vec![ArmedRetry {
                call_id: fixture.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(2)
                    .expect("the retry of the first attempt is the second"),
                at: retry_at,
                trace: Some(trace),
            }]
        );
    }

    #[tokio::test]
    async fn an_expiry_the_backend_found_stale_arms_nothing() {
        let (fixture, entry) = overloaded_and_retrying().await;
        fixture.backend.script_resolves([TransitionReply::Stale]);
        let (retries, mut queue) = retry_timers();

        let expired = expire_unclaimed(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &retries,
        )
        .await
        .expect("the expiry is handled");

        assert_eq!(expired, QueueExpiry::Stale);
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn an_expiry_that_never_executed_arms_nothing() {
        let (fixture, entry) = overloaded_and_retrying().await;
        fixture
            .backend
            .script_resolves([TransitionReply::NotExecuted]);
        let (retries, mut queue) = retry_timers();

        let failed = expire_unclaimed(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &retries,
        )
        .await;

        assert!(
            matches!(
                failed,
                Err(QueueExpiryError::Backend(BackendError::NotExecuted { .. }))
            ),
            "{failed:?}"
        );
        assert_eq!(queue.armed_so_far(), Vec::new());
    }
}
