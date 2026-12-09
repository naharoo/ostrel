use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, ExpirySubject, GroupInfo, Next, Resolve, ResolveReason, ResolveTarget,
};
use ostrel_backend::{Clock, ManualClock};
use ostrel_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupNameError, NodeId, OpId, OpIdError, Ts,
};
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, TraceContext};

use super::*;
use crate::admission::caller::CallerAuth;
use crate::admission::caller_options::CallOptions;
use crate::admission::{AdmissionPipeline, AdmissionRequest};
use crate::dispatch::{DispatchableCall, Dispatched, Dispatcher, GroupDraw};
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall, TransitionReply};
use crate::test_support::{
    LOCAL_START_MICROS, ORDERS_CONTRACT, access_token, authz_defaults, backend_clock, cel_compiler,
    client_auth, config, create_order_payload, listener, local_clock, orders_revision,
    synced_revisions, system_time, tenant_expression,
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
        &CallerAuth::new(client_auth(), tenant_expression(), authz_defaults()),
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
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id,
        trace: TraceContext::default(),
    }))
    .await
    .expect("the test call is admitted");
    backend.set_members(&admitted.op, vec![group(group_name, 2, 4)]);
    let dispatched = Dispatcher::new(
        &backend,
        &clock,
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

#[tokio::test]
async fn an_unclaimed_invocation_ends_its_attempt_overloaded_while_its_op_has_a_live_registration()
{
    let fixture = queued().await;

    let expired = expire_unclaimed(
        &fixture.backend,
        &fixture.entry,
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
                op: fixture.op.clone()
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
                op: fixture.op.clone()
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the queue expiry ends the attempt")
}

#[tokio::test]
async fn an_unclaimed_invocation_is_classified_against_the_group_it_waits_in_for_a_call_that_may_go_to_any_group()
 {
    for (members, outcome, why) in [
        (
            vec![group("eu", 0, 0), group("us", 3, 9)],
            PreClaimOutcome::NoResponders,
            "eu lost its registrations while us, which can never take the invocation, has some",
        ),
        (
            vec![group("eu", 2, 4), group("us", 0, 0)],
            PreClaimOutcome::Overloaded,
            "eu has registrations that did not take it, whatever the others have",
        ),
        (
            vec![group("eu", 2, 0), group("us", 3, 9)],
            PreClaimOutcome::Overloaded,
            "eu has registrations that did not take it, and so do the others",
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
                op: fixture.op.clone()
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
                op: fixture.op.clone()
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
        &gone,
        &BackoffDraw::UNIFORM,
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
    use ostrel_proto::ostrel::RetryOn;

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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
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
    use ostrel_proto::ostrel::RetryOn;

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
        &fixture.attempt,
        &A_QUARTER_SECOND,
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
    use ostrel_proto::ostrel::RetryOn;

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
        &fixture.attempt,
        &BackoffDraw::UNIFORM,
    )
    .await
    .expect("the expiry is handled");

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::NoResponders));
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
}
