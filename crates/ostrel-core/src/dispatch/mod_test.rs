use crate::capabilities::StreamsCapability;
use crate::dispatch::retry_timers::RetryTimers;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, ExpirySubject, GroupInfo, GroupLimits, Next, Resolve, ResolveReason, ResolveTarget,
    Target,
};
use ostrel_backend::{Clock, ManualClock};
use ostrel_config::HousekeepingConfig;
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, TraceContext};
use ostrel_values::NodeId;

use super::*;
use crate::admission::caller::CallerAuth;
use crate::admission::caller_options::CallOptions;
use crate::admission::{AdmissionPipeline, AdmissionRequest, AdmittedCall, PayloadForm};
use crate::node_clock::NodeClock;
use crate::span_id_draw::SpanIdDraw;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall, TransitionReply};
use crate::test_support::{
    BACKEND_AHEAD, LOCAL_START_MICROS, ORDERS_CONTRACT, access_token, asking_node, authz_defaults,
    backend_clock, cel_compiler, client_auth, config, create_order_payload, listener, local_clock,
    orders_revision, synced_revisions, system_time, tenant_expression,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const PINNED: &str = "acme.orders.v1.Orders/Pinned";
const ORDERED: &str = "acme.orders.v1.Orders/Ordered";
const CLAIM_GRACE_MICROS: i64 = 5_000_000;

/// A node that admitted one call and is about to dispatch it.
pub(super) struct Fixture {
    pub(super) backend: FakeBackend,
    pub(super) clock: NodeClock,
    pub(super) local: Arc<ManualClock>,
    pub(super) admitted: AdmittedCall,
}

pub(super) async fn fixture(op: &str) -> Fixture {
    fixture_with_clocks(op, local_clock(), backend_clock()).await
}

pub(super) async fn fixture_with_clocks(
    op: &str,
    local: Arc<ManualClock>,
    backend_time: Arc<ManualClock>,
) -> Fixture {
    let backend = FakeBackend::new(backend_time);
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .expect("the fake Backend answers its time");
    let cel = cel_compiler();
    backend.fail(FailingMethod::Members, 1);
    let request = AdmissionRequest {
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
        node_id: NodeId::generate(),
        trace: TraceContext {
            traceparent: format!(
                "00-{}-00f067aa0ba902b7-01",
                crate::test_support::CALL_TRACE_ID
            ),
            ..TraceContext::default()
        },
        streams: StreamsCapability::NotListed,
    };
    let node_id = request.node_id;
    let admitted = AdmissionPipeline::new(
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
        &housekeeping(),
        &[],
        node_id,
    )
    .admit(request)
    .await
    .expect("the test call is admitted");
    backend.take_calls();
    Fixture {
        backend,
        clock,
        local,
        admitted,
    }
}

pub(super) fn housekeeping() -> HousekeepingConfig {
    config().housekeeping
}

pub(super) fn dispatcher<'a>(fixture: &'a Fixture, draw: GroupDraw<'a>) -> Dispatcher<'a> {
    Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping(),
        draw,
    )
    .drawing_span_ids_by(SpanIdDraw { below: &|_bound| 0 })
}

/// A draw that always answers the first candidate.
pub(super) fn first() -> GroupDraw<'static> {
    GroupDraw { below: &|_bound| 0 }
}

pub(super) fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

pub(super) fn dispatchable(fixture: &Fixture) -> DispatchableCall {
    DispatchableCall::admitted(&fixture.admitted).expect("the admitted test call is dispatchable")
}

pub(super) fn expired(fixture: &Fixture) -> ExpiryId {
    fixture
        .backend
        .expiry_entry(
            ExpiryKind::Dispatch,
            &ExpirySubject::Call(fixture.admitted.call_id),
        )
        .expect("an admitted call has a Dispatch watchdog entry")
        .0
}

pub(super) fn resolution(call_id: CallId, code: OutcomeCode) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: code.into(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Unclaimed {
            call_id,
            attempt: AttemptNumber::FIRST,
        },
        next: Next::Final,
    }
}

#[tokio::test]
async fn the_admission_arms_the_dispatch_watchdog_at_the_dispatch_grace() {
    let fixture = fixture(CREATE).await;

    let (_, due_at) = fixture
        .backend
        .expiry_entry(
            ExpiryKind::Dispatch,
            &ExpirySubject::Call(fixture.admitted.call_id),
        )
        .expect("an admitted call has a Dispatch watchdog entry");

    assert_eq!(
        due_at.unix_micros(),
        fixture.admitted.admitted_at.unix_micros() + 5_000_000,
        "the watchdog is due a dispatch grace after the admission"
    );
}

#[tokio::test]
async fn a_dispatched_call_queues_its_invocation_in_the_group_that_was_selected() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    let queue_expires_at =
        Ts::try_from(fixture.admitted.admitted_at.unix_micros() + CLAIM_GRACE_MICROS)
            .expect("the test instant is valid");
    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "eu".parse().expect("the test group name is valid"),
            queue_expires_at,
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Members {
                op: fixture.admitted.op.clone(),
                asker: asking_node()
            },
            FakeCall::Dispatch {
                call_id: fixture.admitted.call_id,
                spec: DispatchSpec {
                    prefer: None,
                    target: Target::Group {
                        span_id: ostrel_backend::types::SpanId::from_nonzero(
                            std::num::NonZeroU64::MIN
                        ),
                        branch: Branch::Unicast,
                        group: "eu".parse().expect("the test group name is valid"),
                    },
                    attempt: AttemptNumber::FIRST,
                    queue_expires_at,
                    avoid_session: None,
                    collect: None,
                },
            },
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_dispatch_gives_its_attempt_the_id_its_draw_answers_and_draws_exactly_once() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    let next = std::sync::atomic::AtomicU64::new(500);
    let draw = SpanIdDraw {
        below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    };

    dispatcher(&fixture, first())
        .drawing_span_ids_by(draw)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    let sent: Vec<_> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Dispatch { spec, .. } = call {
                Some(spec.target)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        sent,
        vec![Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(
                std::num::NonZeroU64::new(501).unwrap()
            ),
            branch: Branch::Unicast,
            group: "eu".parse().expect("the test group name is valid"),
        }]
    );
    assert_eq!(
        next.load(std::sync::atomic::Ordering::SeqCst),
        501,
        "one attempt was created, so one id was drawn"
    );
}

#[tokio::test]
async fn the_queue_expiry_of_a_dispatch_carries_the_claim_grace_from_backend_time() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    fixture
        .local
        .advance(Duration::from_secs(7))
        .expect("the test clock stays in range");

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    let expected =
        Ts::try_from(fixture.admitted.admitted_at.unix_micros() + 7_000_000 + CLAIM_GRACE_MICROS)
            .expect("the test instant is valid");
    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "eu".parse().expect("the test group name is valid"),
            queue_expires_at: expected,
        }
    );
}

#[tokio::test]
async fn the_queue_expiry_never_falls_before_the_wait_of_the_call_ends() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    let admitted_at = fixture.admitted.admitted_at;
    let admitted_later = AdmittedCall {
        plan: DispatchPlan::Unicast,
        effective_wait_for_responder: Duration::from_secs(60),
        effective_timeout: Duration::from_secs(3_600),
        deadline: Ts::try_from(admitted_at.unix_micros() + 3_600_000_000)
            .expect("the test instant is valid"),
        ..fixture.admitted.clone()
    };
    let call = DispatchableCall::admitted(&admitted_later).expect("the call is dispatchable");

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&call)
        .await
        .expect("the call is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "eu".parse().expect("the test group name is valid"),
            queue_expires_at: Ts::try_from(admitted_at.unix_micros() + 60_000_000)
                .expect("the test instant is valid"),
        }
    );
}

#[tokio::test]
async fn a_call_without_a_live_registration_ends_its_attempt_no_responders() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 0, 9)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the attempt ends with its pre-claim outcome");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Members {
                op: fixture.admitted.op.clone(),
                asker: asking_node()
            },
            FakeCall::Resolve(resolution(
                fixture.admitted.call_id,
                OutcomeCode::NoResponders
            )),
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.expiry_entry(
            ExpiryKind::Dispatch,
            &ExpirySubject::Call(fixture.admitted.call_id)
        ),
        None,
        "the transition out of ADMITTED removes the watchdog entry"
    );
}

fn micros_between(from: Ts, to: Ts) -> Duration {
    Duration::from_micros(
        u64::try_from(to.unix_micros() - from.unix_micros())
            .expect("the test instants are ordered"),
    )
}

/// A call no group can take, after `after` of Backend time has passed, as the node reads it.
async fn dispatched_without_a_group_after(
    after: impl FnOnce(&AdmittedCall) -> Duration,
) -> (Fixture, Dispatched) {
    let local = local_clock();
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(CREATE, Arc::clone(&local), Arc::clone(&backend_time)).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 0, 9)]);
    let passed = after(&fixture.admitted);
    local
        .advance(passed)
        .expect("the test clock stays in range");
    backend_time
        .advance(passed)
        .expect("the test clock stays in range");
    fixture.backend.take_calls();
    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the dispatch decides");
    (fixture, dispatched)
}

#[tokio::test]
async fn a_call_no_group_can_take_is_failed_until_the_instant_before_its_deadline() {
    let (fixture, dispatched) = Box::pin(dispatched_without_a_group_after(|admitted| {
        micros_between(admitted.admitted_at, admitted.deadline)
            .saturating_sub(Duration::from_micros(1))
    }))
    .await;

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn a_call_no_group_can_take_at_or_after_its_deadline_is_left_to_the_deadline_handling() {
    for past_deadline in [Duration::ZERO, Duration::from_secs(1)] {
        let (fixture, dispatched) = Box::pin(dispatched_without_a_group_after(|admitted| {
            micros_between(admitted.admitted_at, admitted.deadline) + past_deadline
        }))
        .await;

        assert_eq!(dispatched, Dispatched::Stale, "{past_deadline:?} past it");
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Admitted)
        );
        assert!(
            !fixture
                .backend
                .take_calls()
                .iter()
                .any(|call| matches!(call, FakeCall::Resolve(_))),
            "no failure is sent, {past_deadline:?} past the deadline"
        );
    }
}

#[tokio::test]
async fn the_watchdog_leaves_a_call_at_or_past_its_deadline_to_the_deadline_handling() {
    for past_deadline in [Duration::ZERO, Duration::from_secs(1)] {
        let local = local_clock();
        let backend_time = backend_clock();
        let fixture =
            fixture_with_clocks(CREATE, Arc::clone(&local), Arc::clone(&backend_time)).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
        let entry = expired(&fixture);
        let passed =
            micros_between(fixture.admitted.admitted_at, fixture.admitted.deadline) + past_deadline;
        local
            .advance(passed)
            .expect("the test clock stays in range");
        backend_time
            .advance(passed)
            .expect("the test clock stays in range");

        let dispatched = dispatcher(&fixture, first())
            .dispatch_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.admitted.call_id,
            )
            .await
            .expect("the deadline decides");

        assert_eq!(dispatched, Dispatched::Stale, "{past_deadline:?} past it");
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Admitted),
            "{past_deadline:?} past it"
        );
    }
}

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const CLAIM_GRACE: Duration = Duration::from_secs(5);

/// A call of `members` that is dispatched `passed` after it was admitted, with `prepare` applied to it first.
async fn dispatched_after(
    members: Vec<GroupInfo>,
    passed: Duration,
    prepare: impl FnOnce(&mut AdmittedCall),
) -> (Fixture, Dispatched) {
    let local = local_clock();
    let backend_time = backend_clock();
    let mut fixture =
        fixture_with_clocks(CREATE, Arc::clone(&local), Arc::clone(&backend_time)).await;
    prepare(&mut fixture.admitted);
    fixture.backend.set_members(&fixture.admitted.op, members);
    local
        .advance(passed)
        .expect("the test clock stays in range");
    backend_time
        .advance(passed)
        .expect("the test clock stays in range");
    fixture.backend.take_calls();
    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the dispatch decides");
    (fixture, dispatched)
}

/// A call of `members` whose deadline is `remaining` away when it is dispatched, with `prepare` applied to it
/// first.
async fn dispatched_with_time_left(
    members: Vec<GroupInfo>,
    remaining: Duration,
    prepare: impl FnOnce(&mut AdmittedCall),
) -> (Fixture, Dispatched) {
    let probe = fixture(CREATE).await;
    let passed = micros_between(probe.admitted.admitted_at, probe.admitted.deadline)
        .checked_sub(remaining)
        .expect("the call has more time than the test leaves it");
    dispatched_after(members, passed, prepare).await
}

/// A call of an hour that waits `wait` for a responder.
fn waiting(wait: Duration) -> impl FnOnce(&mut AdmittedCall) {
    move |admitted| {
        admitted.effective_wait_for_responder = wait;
        admitted.effective_timeout = Duration::from_hours(1);
        admitted.deadline = Ts::try_from(admitted.admitted_at.unix_micros() + 3_600_000_000)
            .expect("the test instant is valid");
    }
}

fn expiry_after(now: Ts, queued_for: Duration) -> Ts {
    Ts::try_from(now.unix_micros() + i64::try_from(queued_for.as_micros()).expect("fits"))
        .expect("the test instant is valid")
}

fn overloaded_at_dispatch(fixture: &Fixture) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: PreClaimOutcome::Overloaded.outcome(),
        },
        target: ResolveTarget::Unclaimed {
            call_id: fixture.admitted.call_id,
            attempt: AttemptNumber::FIRST,
        },
        next: Next::Final,
    }
}

#[tokio::test]
async fn a_group_advertising_no_credit_ends_the_attempt_overloaded_at_once_when_the_call_has_no_wait()
 {
    for remaining in [Duration::from_secs(30), Duration::from_secs(1)] {
        let (fixture, dispatched) = Box::pin(dispatched_with_time_left(
            vec![group("eu", 2, 0)],
            remaining,
            |_| {},
        ))
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Failed(PreClaimOutcome::Overloaded),
            "{remaining:?} left"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Completed)
        );
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Members {
                    op: fixture.admitted.op.clone(),
                    asker: asking_node()
                },
                FakeCall::Resolve(overloaded_at_dispatch(&fixture)),
            ],
            "{remaining:?} left: nothing is queued"
        );
    }
}

#[tokio::test]
async fn a_group_advertising_no_credit_is_queued_while_the_wait_of_the_call_lasts_and_at_least_the_claim_grace()
 {
    for (wait, queued_for) in [
        (Duration::from_secs(60), Duration::from_secs(60)),
        (Duration::from_secs(2), CLAIM_GRACE),
    ] {
        let (fixture, dispatched) = Box::pin(dispatched_after(
            vec![group("eu", 2, 0)],
            Duration::ZERO,
            waiting(wait),
        ))
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the test group name is valid"),
                queue_expires_at: expiry_after(fixture.admitted.admitted_at, queued_for),
            },
            "a wait of {wait:?}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Queued)
        );
    }
}

#[tokio::test]
async fn a_group_advertising_no_credit_is_queued_for_the_claim_grace_when_the_wait_of_the_call_is_over()
 {
    let wait = Duration::from_secs(2);
    for passed in [
        Duration::from_micros(1_999_999),
        wait,
        wait + ONE_MICROSECOND,
        Duration::from_secs(10),
    ] {
        let (fixture, dispatched) = Box::pin(dispatched_after(
            vec![group("eu", 2, 0)],
            passed,
            waiting(wait),
        ))
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the test group name is valid"),
                queue_expires_at: expiry_after(fixture.admitted.admitted_at, passed + CLAIM_GRACE),
            },
            "{passed:?} after the admission"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Queued)
        );
    }
}

#[tokio::test]
async fn a_group_advertising_credits_is_queued_for_the_claim_grace_whether_or_not_the_wait_is_over()
{
    for passed in [Duration::ZERO, Duration::from_secs(3)] {
        let (fixture, dispatched) = Box::pin(dispatched_after(
            vec![group("eu", 2, 1)],
            passed,
            waiting(Duration::from_secs(2)),
        ))
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the test group name is valid"),
                queue_expires_at: expiry_after(fixture.admitted.admitted_at, passed + CLAIM_GRACE),
            },
            "{passed:?} after the admission"
        );
    }
}

#[tokio::test]
async fn a_call_whose_group_advertises_credits_is_still_queued_when_its_deadline_is_inside_the_claim_grace()
 {
    let (fixture, dispatched) = Box::pin(dispatched_with_time_left(
        vec![group("eu", 2, 3)],
        Duration::from_secs(1),
        |_| {},
    ))
    .await;

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.as_str() == "eu"),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_preferred_call_whose_groups_all_advertise_no_credit_ends_overloaded_at_once_in_the_group_it_drew()
 {
    let fixture = fixture(ORDERED).await;
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![group("us", 1, 0), group("eu", 1, 0)],
    );
    let last = GroupDraw { below: &|_bound| 1 };

    let dispatched = dispatcher(&fixture, last)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn a_preferred_call_goes_to_the_group_that_advertises_credit_though_it_is_not_the_one_it_drew()
 {
    let fixture = fixture(ORDERED).await;
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![group("us", 1, 0), group("eu", 1, 2)],
    );

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.as_str() == "eu"),
        "{dispatched:?}"
    );
}

#[tokio::test]
async fn a_targeted_call_whose_group_advertises_no_credit_ends_overloaded_at_once() {
    let fixture = fixture(PINNED).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("tenant-acme", 1, 0)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn a_targeted_call_whose_group_has_no_live_registration_ends_its_attempt_no_responders() {
    let fixture = fixture(PINNED).await;
    assert_eq!(
        fixture.admitted.selection,
        GroupSelection::Targeted("tenant-acme".parse().expect("the test group name is valid")),
        "the targeted op pins the call to the group it computes"
    );
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 3, 9)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the attempt ends with its pre-claim outcome");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
}

fn running(name: &str, advertised_credits: u64, running_attempts: u64) -> GroupInfo {
    GroupInfo {
        running_attempts,
        ..group(name, 1, advertised_credits)
    }
}

fn at_most(limit: u32) -> GroupLimits {
    GroupLimits::parse(Some(
        &ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits {
            default_limit: Some(limit),
            per_group: std::collections::HashMap::new(),
        },
    ))
    .expect("the test limit is valid")
}

#[tokio::test]
async fn a_preferred_call_whose_first_group_is_at_its_limit_goes_to_the_next_group() {
    let mut fixture = fixture(ORDERED).await;
    fixture.admitted.group_limits = at_most(2);
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![running("eu", 4, 2), running("us", 4, 0)],
    );

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(
            &dispatched,
            Dispatched::Queued { group, .. } if group.as_str() == "us"
        ),
        "{dispatched:?}"
    );
}

#[tokio::test]
async fn a_preferred_call_goes_to_the_group_with_credit_at_its_limit_rather_than_the_one_with_room_and_none()
 {
    let mut fixture = fixture(ORDERED).await;
    fixture.admitted.group_limits = at_most(2);
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![running("eu", 0, 0), running("us", 4, 2)],
    );

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "us".parse().expect("the test group name is valid"),
            queue_expires_at: expiry_after(fixture.admitted.admitted_at, CLAIM_GRACE),
        }
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn an_any_call_goes_to_the_group_with_credit_at_its_limit_whatever_it_draws() {
    for draw in [0, 1] {
        let mut fixture = fixture(CREATE).await;
        fixture.admitted.group_limits = at_most(2);
        fixture.backend.set_members(
            &fixture.admitted.op,
            vec![running("a", 0, 0), running("b", 4, 2)],
        );
        let drawn = GroupDraw {
            below: &move |_bound| draw,
        };

        let dispatched = dispatcher(&fixture, drawn)
            .dispatch(&dispatchable(&fixture))
            .await
            .expect("the call is dispatched");

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "b".parse().expect("the test group name is valid"),
                queue_expires_at: expiry_after(fixture.admitted.admitted_at, CLAIM_GRACE),
            },
            "the draw answers {draw}"
        );
    }
}

#[tokio::test]
async fn a_preferred_call_whose_groups_are_all_at_their_limit_is_queued_in_the_first() {
    let mut fixture = fixture(ORDERED).await;
    fixture.admitted.group_limits = at_most(2);
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![running("us", 4, 2), running("eu", 4, 2)],
    );

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(
            &dispatched,
            Dispatched::Queued { group, .. } if group.as_str() == "eu"
        ),
        "{dispatched:?}"
    );
}

#[tokio::test]
async fn a_preferred_call_goes_to_the_first_of_its_groups_whatever_the_draw_says() {
    let fixture = fixture(ORDERED).await;
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![group("us", 1, 4), group("eu", 1, 4)],
    );
    let last = GroupDraw { below: &|_bound| 1 };

    let dispatched = dispatcher(&fixture, last)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(
            &dispatched,
            Dispatched::Queued { group, .. } if group.as_str() == "eu"
        ),
        "{dispatched:?}"
    );
}

#[tokio::test]
async fn a_pre_claim_outcome_the_node_cannot_write_leaves_the_call_to_the_watchdog() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await;

    assert!(
        matches!(failed, Err(DispatchError::Backend(_))),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
    assert!(
        fixture
            .backend
            .expiry_entry(
                ExpiryKind::Dispatch,
                &ExpirySubject::Call(fixture.admitted.call_id)
            )
            .is_some(),
        "the call keeps its watchdog entry"
    );
}

#[tokio::test]
async fn a_dispatch_the_backend_finds_stale_changes_nothing() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    fixture.backend.script_dispatches([TransitionReply::Stale]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("a stale dispatch is not a failure");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
}

#[tokio::test]
async fn a_pre_claim_outcome_the_backend_finds_stale_changes_nothing() {
    let fixture = fixture(CREATE).await;
    fixture.backend.script_resolves([TransitionReply::Stale]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("a stale resolution is not a failure");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
}

#[tokio::test]
async fn a_membership_the_node_cannot_read_leaves_the_call_to_the_watchdog() {
    let fixture = fixture(CREATE).await;
    fixture.backend.fail(FailingMethod::Members, 1);

    let failed = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await;

    assert!(
        matches!(failed, Err(DispatchError::Backend(_))),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
    assert!(
        fixture
            .backend
            .expiry_entry(
                ExpiryKind::Dispatch,
                &ExpirySubject::Call(fixture.admitted.call_id)
            )
            .is_some(),
        "the call keeps its watchdog entry"
    );
}

#[tokio::test]
async fn a_dispatch_the_backend_never_applied_leaves_the_call_to_the_watchdog() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    fixture
        .backend
        .script_dispatches([TransitionReply::NotExecuted]);

    let failed = dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await;

    assert!(
        matches!(failed, Err(DispatchError::Backend(_))),
        "{failed:?}"
    );
    assert!(
        fixture
            .backend
            .expiry_entry(
                ExpiryKind::Dispatch,
                &ExpirySubject::Call(fixture.admitted.call_id)
            )
            .is_some(),
        "the call keeps its watchdog entry"
    );
}

#[tokio::test]
async fn a_queue_expiry_beyond_the_largest_instant_is_refused() {
    let beyond_the_range = [
        ("Backend time itself", i64::MAX - 1),
        (
            "the claim grace after it",
            i64::MAX - i64::try_from(BACKEND_AHEAD.as_micros()).expect("the offset fits") - 1,
        ),
    ];

    for (what, local_now) in beyond_the_range {
        let fixture = fixture(CREATE).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
        let ahead = u64::try_from(local_now - LOCAL_START_MICROS).expect("the test clock moves on");
        fixture
            .local
            .advance(Duration::from_micros(ahead))
            .expect("the test clock stays in range");

        let refused = dispatcher(&fixture, first())
            .dispatch(&dispatchable(&fixture))
            .await;

        assert!(
            matches!(
                refused,
                Err(DispatchError::QueueExpiryUnrepresentable { call_id })
                    if call_id == fixture.admitted.call_id
            ),
            "{what} is beyond the range: {refused:?}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Admitted),
            "{what}: the call keeps its watchdog entry"
        );
    }
}

#[tokio::test]
async fn the_watchdog_dispatches_a_call_whose_node_never_did() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    let entry = expired(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the watchdog dispatches the call");

    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    let acknowledged = fixture
        .backend
        .take_calls()
        .into_iter()
        .any(|call| matches!(call, FakeCall::AckExpired { .. }));
    assert!(
        !acknowledged,
        "the dispatch removes the entry, so the watchdog does not acknowledge it"
    );
}

#[tokio::test]
async fn the_watchdog_ends_the_attempt_of_a_call_without_responders() {
    let fixture = fixture(CREATE).await;
    let entry = expired(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the watchdog ends the attempt");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Completed)
    );
}

#[tokio::test]
async fn a_call_never_stays_admitted_once_the_watchdog_has_run() {
    let memberships = [
        ("a group with credits", vec![group("eu", 2, 4)]),
        ("a group without credits", vec![group("eu", 2, 0)]),
        ("no live registration", Vec::new()),
    ];

    for (what, members) in memberships {
        let fixture = fixture(CREATE).await;
        fixture.backend.set_members(&fixture.admitted.op, members);
        let entry = expired(&fixture);

        dispatcher(&fixture, first())
            .dispatch_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.admitted.call_id,
            )
            .await
            .expect("the watchdog runs the dispatch algorithm");

        assert_ne!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Admitted),
            "{what} leaves the call out of ADMITTED"
        );
    }
}

#[tokio::test]
async fn the_watchdog_acknowledges_the_entry_of_a_call_that_is_no_longer_admitted() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
    let entry = expired(&fixture);
    dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the watchdog has nothing to do");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Dispatch,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn the_watchdog_acknowledges_the_entry_of_a_call_that_no_longer_exists() {
    let fixture = fixture(CREATE).await;
    let entry = expired(&fixture);
    let gone = CallId::generate();

    let dispatched = dispatcher(&fixture, first())
        .dispatch_due(&entry, &crate::test_backend::unclaimed(), gone)
        .await
        .expect("the watchdog has nothing to do");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call { call_id: gone },
            FakeCall::AckExpired {
                kind: ExpiryKind::Dispatch,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn the_watchdog_dispatches_a_targeted_call_to_the_group_it_is_pinned_to() {
    let fixture = fixture(PINNED).await;
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![group("eu", 2, 4), group("tenant-acme", 1, 1)],
    );
    let entry = expired(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the watchdog dispatches the pinned call");

    assert!(
        matches!(
            &dispatched,
            Dispatched::Queued { group, .. } if group.as_str() == "tenant-acme"
        ),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn the_watchdog_refuses_a_targeted_record_that_names_no_pinned_group() {
    let fixture = fixture(PINNED).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("tenant-acme", 2, 4)]);
    let entry = expired(&fixture);
    let mut record = fixture
        .backend
        .call(&fixture.admitted.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the admitted call has a record");
    record.init.pinned_group = String::new();
    fixture.backend.set_record(fixture.admitted.call_id, record);
    fixture.backend.take_calls();

    let refused = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await;

    assert!(
        matches!(
            &refused,
            Err(DispatchError::NotDispatchable(NotDispatchable::GroupSelection {
                call_id,
                error,
            }))
                if *call_id == fixture.admitted.call_id
                    && *error == GroupSelectionError::TargetGroupUnknown
        ),
        "{refused:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted),
        "a record the node cannot read leaves the call to its deadline"
    );
    let acknowledged = fixture
        .backend
        .take_calls()
        .into_iter()
        .any(|call| matches!(call, FakeCall::AckExpired { .. }));
    assert!(!acknowledged, "the entry is not acknowledged");
}

#[tokio::test]
async fn the_watchdog_refuses_a_record_whose_op_is_not_an_op_id() {
    let fixture = fixture(CREATE).await;
    let entry = expired(&fixture);
    let mut record = fixture
        .backend
        .call(&fixture.admitted.call_id)
        .await
        .expect("the fake answers the record")
        .expect("the admitted call has a record");
    record.init.op_id = "Orders".to_owned();
    fixture.backend.set_record(fixture.admitted.call_id, record);
    fixture.backend.take_calls();

    let refused = dispatcher(&fixture, first())
        .dispatch_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await;

    assert!(
        matches!(
            refused,
            Err(DispatchError::NotDispatchable(
                NotDispatchable::OpNotAnOpId { .. }
            ))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_admission_hands_the_dispatch_the_instant_it_admitted_the_call() {
    let fixture = fixture(CREATE).await;

    assert_eq!(
        fixture.admitted.admitted_at.unix_micros(),
        LOCAL_START_MICROS + i64::try_from(BACKEND_AHEAD.as_micros()).expect("the offset fits"),
        "the call was admitted at Backend time"
    );
    assert_eq!(
        fixture.admitted.deadline.unix_micros(),
        fixture.admitted.admitted_at.unix_micros() + 30_000_000,
        "its deadline is its timeout after that"
    );
}

mod retries {
    use ostrel_gateway_proto::ostrel::RetryOn;
    use ostrel_proto::ostrel::internal::v1::PolicySnapshot;

    use super::*;
    use crate::test_support::{
        A_QUARTER_SECOND, CallFixture, CallSettings, a_quarter_second_after, at_least_once,
        jittered_fully, retrying,
    };

    const LONG: CallSettings = CallSettings {
        timeout: Duration::from_secs(120),
        stop_grace: None,
        result_retention: Duration::from_secs(3600),
    };

    fn eu(credits: u64) -> Vec<GroupInfo> {
        vec![group("eu", 1, credits)]
    }

    fn create() -> OpId {
        crate::test_support::op(CREATE)
    }

    struct Node<'a> {
        clock: NodeClock,
        fixture: &'a CallFixture,
    }

    async fn node(fixture: &CallFixture) -> Node<'_> {
        let clock = NodeClock::sync(
            Arc::clone(&fixture.clock) as Arc<dyn Clock>,
            &fixture.backend,
        )
        .await
        .expect("the fake Backend answers its time");
        Node { clock, fixture }
    }

    impl Node<'_> {
        fn dispatcher(&self) -> Dispatcher<'_> {
            Dispatcher::new(
                &self.fixture.backend,
                &self.clock,
                asking_node(),
                &housekeeping(),
                first(),
            )
            .drawing_span_ids_by(SpanIdDraw { below: &|_bound| 0 })
        }

        async fn call(&self) -> DispatchableCall {
            DispatchableCall::of_record(self.fixture.call_id, &self.fixture.record().await)
                .expect("the test call is dispatchable")
        }

        fn retry_entry(&self) -> Option<(ExpiryId, Ts)> {
            self.fixture.backend.expiry_entry(
                ExpiryKind::RetryDue,
                &ExpirySubject::Branch {
                    call_id: self.fixture.call_id,
                    branch: Branch::Unicast,
                },
            )
        }
    }

    fn one_second_after(now: Ts) -> Ts {
        Ts::try_from(now.unix_micros() + 1_000_000).expect("the test instant is valid")
    }

    #[tokio::test]
    async fn a_pre_claim_failure_the_policy_retries_sends_the_call_to_backoff() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        let now = fixture.clock.now();

        let dispatched = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");

        assert_eq!(
            dispatched,
            Dispatched::Retried(PreClaimOutcome::NoResponders)
        );
        assert!(
            fixture
                .backend
                .take_calls()
                .contains(&FakeCall::Resolve(Resolve {
                    reason: ResolveReason::Fail {
                        outcome: PreClaimOutcome::NoResponders.outcome(),
                    },
                    target: ResolveTarget::Unclaimed {
                        call_id: fixture.call_id,
                        attempt: AttemptNumber::FIRST,
                    },
                    next: Next::RetryAt(one_second_after(now)),
                }))
        );
        assert_eq!(
            node.retry_entry().map(|(_, due_at)| due_at),
            Some(one_second_after(now))
        );
    }

    #[tokio::test]
    async fn a_pre_claim_failure_is_retried_at_the_time_the_injected_draw_gives() {
        let fixture = CallFixture::admitted_with(LONG, |policy| {
            retrying(2, &[RetryOn::NoResponders])(policy);
            jittered_fully(policy);
        })
        .await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        let retry_at = a_quarter_second_after(fixture.clock.now());

        let dispatched = node
            .dispatcher()
            .backing_off_by(A_QUARTER_SECOND)
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");

        assert_eq!(
            dispatched,
            Dispatched::Retried(PreClaimOutcome::NoResponders)
        );
        assert!(
            fixture
                .backend
                .take_calls()
                .contains(&FakeCall::Resolve(Resolve {
                    reason: ResolveReason::Fail {
                        outcome: PreClaimOutcome::NoResponders.outcome(),
                    },
                    target: ResolveTarget::Unclaimed {
                        call_id: fixture.call_id,
                        attempt: AttemptNumber::FIRST,
                    },
                    next: Next::RetryAt(retry_at),
                }))
        );
    }

    #[tokio::test]
    async fn a_wait_that_ends_is_retried_at_the_time_the_injected_draw_gives() {
        let fixture = CallFixture::admitted_with(LONG, |policy| {
            asking_to_wait(policy);
            retrying(2, &[RetryOn::NoResponders])(policy);
            jittered_fully(policy);
        })
        .await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        let waiting = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the call waits for a responder");
        assert!(matches!(waiting, Dispatched::Waiting { .. }), "{waiting:?}");
        let (entry, _) = fixture
            .backend
            .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
            .expect("a waiting call has a Wait entry");
        fixture
            .clock
            .advance(Duration::from_secs(6))
            .expect("the test clock stays in range");
        let retry_at = a_quarter_second_after(fixture.clock.now());
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .backing_off_by(A_QUARTER_SECOND)
            .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
            .await
            .expect("the wait ends");

        assert_eq!(
            dispatched,
            Dispatched::Retried(PreClaimOutcome::NoResponders)
        );
        assert!(
            fixture
                .backend
                .take_calls()
                .contains(&FakeCall::Resolve(Resolve {
                    reason: ResolveReason::WaitExpired,
                    target: ResolveTarget::Call(fixture.call_id),
                    next: Next::RetryAt(retry_at),
                }))
        );
    }

    #[tokio::test]
    async fn a_pre_claim_failure_of_a_call_whose_record_is_gone_by_the_time_it_is_decided_is_stale()
    {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        let call = node.call().await;
        fixture.backend.lose_record(fixture.call_id);
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .dispatch(&call)
            .await
            .expect("a call that is gone is not an error");

        assert_eq!(dispatched, Dispatched::Stale);
        assert!(
            fixture
                .backend
                .take_calls()
                .iter()
                .all(|call| !matches!(call, FakeCall::Resolve(_))),
            "nothing is sent for a call that is gone"
        );
    }

    #[tokio::test]
    async fn a_retry_that_is_not_due_yet_is_not_dispatched_and_keeps_its_entry() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture.backend.set_members(&create(), eu(4));
        let (entry, due_at) = node.retry_entry().expect("a retry waits");

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is left for its time");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Backoff)
        );
        assert_eq!(node.retry_entry(), Some((entry, due_at)));
    }

    #[tokio::test]
    async fn a_retry_that_is_due_draws_its_group_without_the_locality_weight() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture
            .backend
            .set_members(&create(), local_us_and_remote_eu());
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        let draw = |_bound: std::num::NonZeroUsize| 2;
        let housekeeping = weighted_housekeeping();

        let dispatched = Dispatcher::new(
            &fixture.backend,
            &node.clock,
            asking_node(),
            &housekeeping,
            GroupDraw { below: &draw },
        )
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Unicast,
        )
        .await
        .expect("the retry is dispatched");

        assert!(
            matches!(&dispatched, Dispatched::Queued { group, .. } if group.as_str() == "eu"),
            "a retry is steered by the call's own selection, never towards the node that runs the reaper: {dispatched:?}"
        );
    }

    #[tokio::test]
    async fn a_retry_that_is_due_dispatches_the_next_attempt_and_only_once() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture.backend.set_members(&create(), eu(4));
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");

        assert!(
            matches!(
                &dispatched,
                Dispatched::Queued { group, .. } if group.as_str() == "eu"
            ),
            "{dispatched:?}"
        );
        assert!(fixture.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Dispatch { spec, .. }
                if spec.attempt == AttemptNumber::try_from(2).expect("attempt 2 is a number")
                    && spec.avoid_session.is_none()
        )));
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Queued)
        );
        assert_eq!(node.retry_entry(), None);
        assert_eq!(
            node.dispatcher()
                .retry_due(
                    &entry,
                    &crate::test_backend::unclaimed(),
                    fixture.call_id,
                    &Branch::Unicast
                )
                .await
                .expect("a second reaper finds the call moved on"),
            Dispatched::Stale
        );
    }

    /// A call whose first attempt found no group and whose retry is due, dispatched to `members` a second after.
    async fn retry_dispatched_to(
        max_attempts: u32,
        retry_on: &[RetryOn],
        first_members: Vec<GroupInfo>,
        members: Vec<GroupInfo>,
    ) -> (CallFixture, Dispatched) {
        let fixture = CallFixture::admitted_with(LONG, retrying(max_attempts, retry_on)).await;
        fixture.backend.set_members(&create(), first_members);
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture.backend.set_members(&create(), members);
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        fixture.backend.take_calls();
        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");
        (fixture, dispatched)
    }

    fn second_attempt() -> AttemptNumber {
        AttemptNumber::try_from(2).expect("attempt 2 is a number")
    }

    #[tokio::test]
    async fn a_retry_to_a_group_that_advertises_no_credit_ends_overloaded_at_once_and_goes_through_the_retry_rule()
     {
        let (fixture, dispatched) = retry_dispatched_to(
            3,
            &[RetryOn::NoResponders, RetryOn::Overloaded],
            Vec::new(),
            eu(0),
        )
        .await;

        let due = Ts::try_from(fixture.clock.now().unix_micros() + 2_000_000)
            .expect("the test instant is valid");
        assert_eq!(dispatched, Dispatched::Retried(PreClaimOutcome::Overloaded));
        let calls = fixture.backend.take_calls();
        assert!(
            calls.contains(&FakeCall::Resolve(Resolve {
                reason: ResolveReason::Fail {
                    outcome: PreClaimOutcome::Overloaded.outcome(),
                },
                target: ResolveTarget::Unclaimed {
                    call_id: fixture.call_id,
                    attempt: second_attempt(),
                },
                next: Next::RetryAt(due),
            })),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|call| !matches!(call, FakeCall::Dispatch { .. })),
            "nothing is queued: {calls:?}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Backoff)
        );
    }

    fn asking_to_wait(policy: &mut PolicySnapshot) {
        policy.wait_for_responder_ms = 5_000;
    }

    #[tokio::test]
    async fn the_watchdog_queues_for_the_claim_grace_a_call_that_asked_to_wait_when_its_wait_is_over()
     {
        let fixture = CallFixture::admitted_with(LONG, asking_to_wait).await;
        fixture.backend.set_members(&create(), eu(0));
        fixture
            .clock
            .advance(Duration::from_secs(6))
            .expect("the test clock stays in range");
        let node = node(&fixture).await;

        let dispatched = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the call is dispatched");

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the group name is valid"),
                queue_expires_at: expiry_after(fixture.clock.now(), CLAIM_GRACE),
            }
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Queued)
        );
    }

    #[tokio::test]
    async fn the_watchdog_ends_the_attempt_overloaded_at_once_for_a_call_that_asked_for_no_wait() {
        let fixture = CallFixture::admitted_with(LONG, |_policy| {}).await;
        fixture.backend.set_members(&create(), eu(0));
        fixture
            .clock
            .advance(Duration::from_secs(6))
            .expect("the test clock stays in range");
        let node = node(&fixture).await;

        let dispatched = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the call is dispatched");

        assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
    }

    #[tokio::test]
    async fn a_retry_of_a_call_that_asked_to_wait_ends_overloaded_at_once_at_a_group_without_credit()
     {
        let fixture = CallFixture::admitted_with(LONG, |policy| {
            asking_to_wait(policy);
            retrying(3, &[RetryOn::Overloaded])(policy);
        })
        .await;
        fixture.backend.set_members(&create(), eu(4));
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the first attempt is queued");
        let attempt = AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        };
        let (queued, _) = fixture
            .backend
            .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone()))
            .expect("the dispatched invocation has a Queue entry");
        fixture.backend.set_members(&create(), eu(0));
        fixture
            .clock
            .advance(Duration::from_secs(5))
            .expect("the test clock stays in range");
        let expiry = expire_unclaimed(
            &fixture.backend,
            &queued,
            &crate::test_backend::unclaimed(),
            &attempt,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the expiry is handled");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");

        let retry = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");

        assert_eq!(expiry, QueueExpiry::Retried(PreClaimOutcome::Overloaded));
        assert_eq!(retry, Dispatched::Retried(PreClaimOutcome::Overloaded));
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Backoff)
        );
    }

    #[tokio::test]
    async fn a_retry_ended_overloaded_reaches_the_group_that_has_credit_when_the_next_one_is_due() {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::Overloaded])).await;
        let groups = vec![group("eu", 1, 0), group("us", 1, 0)];
        fixture.backend.set_members(&create(), groups);
        let node = node(&fixture).await;
        let first = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the first attempt is ended");
        fixture
            .backend
            .set_members(&create(), vec![group("eu", 1, 0), group("us", 1, 4)]);
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");

        let retry = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");

        assert_eq!(first, Dispatched::Retried(PreClaimOutcome::Overloaded));
        assert_eq!(
            retry,
            Dispatched::Queued {
                group: "us".parse().expect("the group name is valid"),
                queue_expires_at: expiry_after(fixture.clock.now(), CLAIM_GRACE),
            }
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Queued)
        );
    }

    #[tokio::test]
    async fn the_last_retry_to_a_group_that_advertises_no_credit_ends_the_call_overloaded() {
        let (fixture, dispatched) = retry_dispatched_to(
            2,
            &[RetryOn::NoResponders, RetryOn::Overloaded],
            Vec::new(),
            eu(0),
        )
        .await;

        assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
        assert!(
            fixture
                .backend
                .take_calls()
                .contains(&FakeCall::Resolve(Resolve {
                    reason: ResolveReason::Fail {
                        outcome: PreClaimOutcome::Overloaded.outcome(),
                    },
                    target: ResolveTarget::Unclaimed {
                        call_id: fixture.call_id,
                        attempt: second_attempt(),
                    },
                    next: Next::Final,
                }))
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
    }

    #[tokio::test]
    async fn a_retry_to_a_group_that_advertises_no_credit_is_final_where_the_policy_does_not_retry_overloaded()
     {
        let (fixture, dispatched) =
            retry_dispatched_to(3, &[RetryOn::NoResponders], Vec::new(), eu(0)).await;

        assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
    }

    #[tokio::test]
    async fn a_call_queued_in_a_group_that_lost_its_responders_goes_to_the_other_group_at_its_queue_expiry_without_a_retry()
     {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture
            .backend
            .set_members(&create(), vec![group("eu", 1, 4), group("us", 1, 4)]);
        let node = node(&fixture).await;
        let first = node
            .dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the first attempt is queued");
        let attempt = AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        };
        let (queued, _) = fixture
            .backend
            .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone()))
            .expect("the dispatched invocation has a Queue entry");
        fixture
            .backend
            .set_members(&create(), vec![group("eu", 0, 0), group("us", 1, 4)]);
        fixture
            .clock
            .advance(Duration::from_micros(
                u64::try_from(CLAIM_GRACE_MICROS).expect("the grace is not negative"),
            ))
            .expect("the test clock stays in range");

        let expiry = expire_unclaimed(
            &fixture.backend,
            &queued,
            &crate::test_backend::unclaimed(),
            &attempt,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the expiry is handled");
        assert_eq!(
            expiry,
            QueueExpiry::Reselected {
                group: "us".parse().expect("the group name is valid")
            },
            "eu lost its responders and us has some"
        );
        assert!(
            matches!(&first, Dispatched::Queued { group, .. } if group.as_str() == "eu"),
            "{first:?}"
        );
        assert_eq!(
            node.retry_entry(),
            None,
            "the call waits in the queue of us as its first attempt: no retry was made"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Queued)
        );
    }

    #[tokio::test]
    async fn a_retry_to_a_group_that_advertises_credit_is_queued_for_the_claim_grace() {
        let (fixture, dispatched) = retry_dispatched_to(
            2,
            &[RetryOn::NoResponders, RetryOn::Overloaded],
            Vec::new(),
            eu(1),
        )
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the group name is valid"),
                queue_expires_at: expiry_after(fixture.clock.now(), CLAIM_GRACE),
            }
        );
    }

    #[tokio::test]
    async fn a_retry_whose_invocation_nobody_claims_ends_overloaded_and_goes_through_the_retry_rule_again()
     {
        let fixture = CallFixture::admitted_with(
            LONG,
            retrying(3, &[RetryOn::NoResponders, RetryOn::Overloaded]),
        )
        .await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture.backend.set_members(&create(), eu(4));
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");
        fixture
            .clock
            .advance(Duration::from_micros(
                u64::try_from(CLAIM_GRACE_MICROS).expect("the grace is not negative"),
            ))
            .expect("the test clock stays in range");
        let retry = AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2).expect("attempt 2 is a number"),
        };
        let (queued, _) = fixture
            .backend
            .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(retry.clone()))
            .expect("the dispatched retry has a Queue entry");

        let expiry = expire_unclaimed(
            &fixture.backend,
            &queued,
            &crate::test_backend::unclaimed(),
            &retry,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the expiry is handled");

        assert_eq!(expiry, QueueExpiry::Retried(PreClaimOutcome::Overloaded));
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Backoff)
        );
    }

    #[tokio::test]
    async fn a_retry_on_its_last_attempt_whose_invocation_nobody_claims_ends_overloaded_for_good() {
        let fixture = CallFixture::admitted_with(
            LONG,
            retrying(2, &[RetryOn::NoResponders, RetryOn::Overloaded]),
        )
        .await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture.backend.set_members(&create(), eu(4));
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");
        fixture
            .clock
            .advance(Duration::from_micros(
                u64::try_from(CLAIM_GRACE_MICROS).expect("the grace is not negative"),
            ))
            .expect("the test clock stays in range");
        let retry = AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2).expect("attempt 2 is a number"),
        };
        let (queued, _) = fixture
            .backend
            .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(retry.clone()))
            .expect("the dispatched retry has a Queue entry");
        fixture.backend.take_calls();

        let expiry = expire_unclaimed(
            &fixture.backend,
            &queued,
            &crate::test_backend::unclaimed(),
            &retry,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the expiry is handled");

        assert_eq!(expiry, QueueExpiry::Ended(PreClaimOutcome::Overloaded));
        assert!(
            fixture
                .backend
                .take_calls()
                .contains(&FakeCall::Resolve(Resolve {
                    reason: ResolveReason::QueueExpired {
                        outcome: PreClaimOutcome::Overloaded.outcome(),
                    },
                    target: ResolveTarget::Attempt(retry.clone()),
                    next: Next::Final,
                })),
            "the last attempt's outcome is the call's"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
    }

    /// A call whose first attempt found no responder and waits in backoff for its retry, whose `RetryDue`
    /// entry is due.
    async fn waiting_for_its_retry(fixture: &CallFixture) -> ExpiryId {
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        fixture.backend.take_calls();
        entry
    }

    #[tokio::test]
    async fn a_retry_entry_of_a_call_that_is_no_longer_in_backoff_is_acknowledged_and_dispatches_nothing()
     {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        let entry = waiting_for_its_retry(&fixture).await;
        fixture.backend.set_members(&create(), eu(4));
        let node = node(&fixture).await;
        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the first reaper dispatches the retry");
        fixture.backend.take_calls();

        let second = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the second reaper finds the call moved on");

        assert_eq!(second, Dispatched::Stale);
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Call {
                    call_id: fixture.call_id
                },
                FakeCall::AckExpired {
                    kind: ExpiryKind::RetryDue,
                    ids: vec![entry],
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_retry_entry_of_a_call_in_another_state_than_backoff_dispatches_nothing_whatever_the_groups()
     {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        let entry = waiting_for_its_retry(&fixture).await;
        fixture.backend.set_members(&create(), eu(4));
        let mut record = fixture.record().await;
        record.state = CallState::Running;
        for branch in &mut record.branches {
            branch.state = CallState::Running;
        }
        fixture.backend.set_record(fixture.call_id, record);
        let node = node(&fixture).await;
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the entry is acknowledged");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Call {
                    call_id: fixture.call_id
                },
                FakeCall::AckExpired {
                    kind: ExpiryKind::RetryDue,
                    ids: vec![entry],
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_retry_entry_of_a_call_whose_record_is_gone_is_acknowledged() {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        let entry = waiting_for_its_retry(&fixture).await;
        fixture.backend.lose_record(fixture.call_id);
        let node = node(&fixture).await;
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the entry is acknowledged");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            fixture.backend.take_calls(),
            vec![
                FakeCall::Call {
                    call_id: fixture.call_id
                },
                FakeCall::AckExpired {
                    kind: ExpiryKind::RetryDue,
                    ids: vec![entry],
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_retry_that_finds_no_responder_again_goes_through_the_retry_decision_again() {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        let now = fixture.clock.now();

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is decided again");

        assert_eq!(
            dispatched,
            Dispatched::Retried(PreClaimOutcome::NoResponders)
        );
        assert_eq!(
            node.retry_entry().map(|(_, due_at)| due_at),
            Some(Ts::try_from(now.unix_micros() + 2_000_000).expect("the test instant is valid")),
            "the second retry waits the second backoff"
        );
    }

    #[tokio::test]
    async fn the_last_retry_that_finds_no_responder_ends_the_call_with_its_last_outcome() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the call ends");

        assert_eq!(
            dispatched,
            Dispatched::Failed(PreClaimOutcome::NoResponders)
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Completed)
        );
        assert_eq!(
            fixture
                .backend
                .outcome_of(&fixture.call_id)
                .map(|outcome| outcome.code()),
            Some(OutcomeCode::NoResponders)
        );
    }

    #[tokio::test]
    async fn a_retry_that_prefers_another_responder_avoids_the_session_of_the_attempt_that_failed()
    {
        let fixture = CallFixture::running_with(LONG, |policy| {
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::ResponderLost])(policy);
            if let Some(retry) = policy.retry.as_mut() {
                retry.prefer_different_responder = true;
            }
        })
        .await;
        fixture.backend.set_members(&create(), eu(4));
        fixture
            .clock
            .advance(Duration::from_secs(31))
            .expect("the test clock stays in range");
        let (lease, _) = fixture
            .attempt_entry(ExpiryKind::AttemptLease)
            .expect("a claimed attempt has a lease");
        crate::attempt_lease::lease_lost(
            &fixture.backend,
            &lease,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &SpanIdDraw { below: &|_bound| 0 },
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the lost lease ends the attempt");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let node = node(&fixture).await;
        let (entry, _) = node.retry_entry().expect("a retry waits");
        fixture.backend.take_calls();

        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");

        assert!(fixture.backend.take_calls().iter().any(|call| matches!(
            call,
            FakeCall::Dispatch { spec, .. } if spec.avoid_session.as_ref() == Some(&fixture.session)
        )));
    }

    #[tokio::test]
    async fn a_retry_that_does_not_prefer_another_responder_avoids_no_session() {
        let fixture = CallFixture::running_with(LONG, |policy| {
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::ResponderLost])(policy);
            if let Some(retry) = policy.retry.as_mut() {
                retry.prefer_different_responder = false;
            }
        })
        .await;
        fixture.backend.set_members(&create(), eu(4));
        fixture
            .clock
            .advance(Duration::from_secs(31))
            .expect("the test clock stays in range");
        let (lease, _) = fixture
            .attempt_entry(ExpiryKind::AttemptLease)
            .expect("a claimed attempt has a lease");
        crate::attempt_lease::lease_lost(
            &fixture.backend,
            &lease,
            &crate::test_backend::unclaimed(),
            &fixture.attempt,
            &BackoffDraw::UNIFORM,
            &SpanIdDraw { below: &|_bound| 0 },
            &RetryTimers::disconnected(),
        )
        .await
        .expect("the lost lease ends the attempt");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let node = node(&fixture).await;
        let (entry, _) = node.retry_entry().expect("a retry waits");
        fixture.backend.take_calls();

        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the retry is dispatched");

        let calls = fixture.backend.take_calls();
        assert!(calls.iter().any(|call| matches!(
            call,
            FakeCall::Dispatch { spec, .. } if spec.avoid_session.is_none()
        )));
        assert!(!calls.iter().any(|call| matches!(
            call,
            FakeCall::Dispatch { spec, .. } if spec.avoid_session.is_some()
        )));
    }

    /// Two parties that dispatch the same attempt of a call, the second one deciding on what it read before the
    /// first one acted.
    #[tokio::test]
    async fn a_failer_that_read_the_call_before_another_retried_it_leaves_the_retry_alone() {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        let read_before = node.call().await;
        node.dispatcher()
            .dispatch(&read_before)
            .await
            .expect("the first party retries the call");
        let waiting = node.retry_entry();
        fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .dispatch(&read_before)
            .await
            .expect("the second party finds the call moved on");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Backoff),
            "the call still waits for its retry"
        );
        assert_eq!(node.retry_entry(), waiting);
        let record = fixture.record().await;
        assert_eq!(record.branches[0].retries, 1, "one retry was made, not two");
        assert_eq!(
            record.branches[0].current_attempt,
            AttemptNumber::try_from(2).expect("attempt 2 is a number")
        );
        assert!(
            matches!(
                fixture
                    .backend
                    .take_calls()
                    .iter()
                    .rfind(|call| matches!(call, FakeCall::Resolve(_))),
                Some(FakeCall::Resolve(Resolve {
                    target: ResolveTarget::Unclaimed { attempt, .. },
                    ..
                })) if *attempt == AttemptNumber::FIRST
            ),
            "the party names the attempt it read, and the Backend finds it stale"
        );
    }

    #[tokio::test]
    async fn a_failer_that_read_the_call_before_it_was_queued_does_not_end_it() {
        let fixture = CallFixture::admitted_with(LONG, |_policy| {}).await;
        let node = node(&fixture).await;
        let read_before = node.call().await;
        fixture.backend.set_members(&create(), eu(4));
        node.dispatcher()
            .dispatch(&read_before)
            .await
            .expect("the first party queues the call");
        fixture.backend.set_members(&create(), Vec::new());

        let dispatched = node
            .dispatcher()
            .dispatch(&read_before)
            .await
            .expect("the second party finds the call moved on");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            fixture.backend.state_of(&fixture.call_id),
            Some(CallState::Queued)
        );
    }

    #[tokio::test]
    async fn two_reapers_of_one_retry_that_find_no_group_make_one_retry() {
        let fixture = CallFixture::admitted_with(LONG, retrying(4, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        fixture
            .clock
            .advance(Duration::from_secs(1))
            .expect("the test clock stays in range");
        let (entry, _) = node.retry_entry().expect("a retry waits");
        let read_before = node.call().await;
        node.dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("the first reaper retries again");

        let dispatched = node
            .dispatcher()
            .dispatch(&read_before)
            .await
            .expect("the second reaper finds the call moved on");

        assert_eq!(dispatched, Dispatched::Stale);
        let record = fixture.record().await;
        assert_eq!(
            record.branches[0].retries, 2,
            "two retries, one per attempt"
        );
        assert_eq!(
            record.branches[0].current_attempt,
            AttemptNumber::try_from(3).expect("attempt 3 is a number")
        );
    }

    #[tokio::test]
    async fn a_retry_whose_record_no_node_can_dispatch_keeps_its_entry_for_the_deadline() {
        let fixture = CallFixture::admitted_with(LONG, retrying(2, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let node = node(&fixture).await;
        node.dispatcher()
            .dispatch(&node.call().await)
            .await
            .expect("the attempt is ended");
        let (entry, due_at) = node.retry_entry().expect("a retry waits");
        let mut record = fixture.record().await;
        record.init.op_id = "Orders".to_owned();
        fixture.backend.set_record(fixture.call_id, record);
        fixture.backend.take_calls();

        let refused = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.call_id,
                &Branch::Unicast,
            )
            .await;

        assert!(
            matches!(
                refused,
                Err(DispatchError::NotDispatchable(
                    NotDispatchable::OpNotAnOpId { .. }
                ))
            ),
            "{refused:?}"
        );
        assert!(
            !fixture
                .backend
                .take_calls()
                .iter()
                .any(|call| matches!(call, FakeCall::AckExpired { .. })),
            "the entry is not acknowledged: a reaper claims it again, and the deadline ends the call"
        );
        assert_eq!(node.retry_entry(), Some((entry, due_at)));
    }
}

#[tokio::test]
async fn a_call_that_prefers_labels_is_queued_with_the_preference_and_one_that_does_not_is_queued_without()
 {
    let preference = ostrel_backend::types::InstancePreference {
        labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
        wait: Duration::from_secs(3),
    };
    for prefer in [Some(preference), None] {
        let fixture = fixture(CREATE).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![group("eu", 2, 4)]);
        let admitted = AdmittedCall {
            prefer: prefer.clone(),
            ..fixture.admitted.clone()
        };
        let call = DispatchableCall::admitted(&admitted).expect("the call is dispatchable");

        dispatcher(&fixture, first())
            .dispatch(&call)
            .await
            .expect("the call is dispatched");

        assert_eq!(fixture.backend.queue_preference(&call.call_id()), prefer);
    }
}

#[tokio::test]
async fn a_call_that_prefers_labels_is_queued_past_the_wait_of_its_preference_and_the_claim_grace()
{
    for wait in [Duration::from_secs(3), Duration::from_secs(40)] {
        let (fixture, dispatched) = Box::pin(dispatched_after(
            vec![group("eu", 2, 4)],
            Duration::ZERO,
            |admitted| {
                admitted.prefer = Some(ostrel_backend::types::InstancePreference {
                    labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
                    wait,
                });
                admitted.effective_timeout = Duration::from_hours(1);
                admitted.deadline =
                    Ts::try_from(admitted.admitted_at.unix_micros() + 3_600_000_000)
                        .expect("the test instant is valid");
            },
        ))
        .await;

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the test group name is valid"),
                queue_expires_at: expiry_after(fixture.admitted.admitted_at, wait + CLAIM_GRACE),
            },
            "the invocation outlives the wait of {wait:?} by the claim grace, so a Responder that does not match is served"
        );
    }
}

/// The group an `ANY` call is queued in when the draw answers 2 for a node whose locality weight is `weight`, over
/// a group `eu` it holds nothing of and a group `us` it holds credits of.
async fn queued_group_for_the_draw_two_at_weight(weight: u32) -> GroupName {
    let fixture = fixture(CREATE).await;
    let local_us = GroupInfo {
        local_registrations: 1,
        local_credits: 2,
        ..group("us", 1, 2)
    };
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 2, 4), local_us]);
    let draw = |_bound: std::num::NonZeroUsize| 2;
    let housekeeping = HousekeepingConfig {
        local_group_weight: weight,
        ..housekeeping()
    };
    let dispatched = Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping,
        GroupDraw { below: &draw },
    )
    .dispatch(&dispatchable(&fixture))
    .await
    .expect("the call is dispatched");
    let Dispatched::Queued { group, .. } = dispatched else {
        panic!("the call is queued: {dispatched:?}");
    };
    group
}

#[tokio::test]
async fn an_any_call_is_drawn_among_the_groups_as_today_while_the_locality_weight_is_zero() {
    assert_eq!(
        Box::pin(queued_group_for_the_draw_two_at_weight(0)).await,
        "eu".parse::<GroupName>()
            .expect("the test group name is valid")
    );
}

fn local_us_and_remote_eu() -> Vec<GroupInfo> {
    let local_us = GroupInfo {
        local_registrations: 1,
        local_credits: 2,
        ..group("us", 1, 2)
    };
    vec![group("eu", 2, 4), local_us]
}

fn weighted_housekeeping() -> HousekeepingConfig {
    HousekeepingConfig {
        local_group_weight: 3,
        ..housekeeping()
    }
}

#[tokio::test]
async fn the_watchdog_of_a_call_another_node_admitted_draws_without_the_locality_weight() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, local_us_and_remote_eu());
    let entry = expired(&fixture);
    let draw = |_bound: std::num::NonZeroUsize| 2;
    let housekeeping = weighted_housekeeping();

    let dispatched = Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping,
        GroupDraw { below: &draw },
    )
    .dispatch_due(
        &entry,
        &crate::test_backend::unclaimed(),
        fixture.admitted.call_id,
    )
    .await
    .expect("the watchdog dispatches the call");

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.as_str() == "eu"),
        "the reaping node's own groups give the call no weight, as the admitting node's would: {dispatched:?}"
    );
}

#[tokio::test]
async fn an_any_call_is_drawn_with_the_locality_weight_of_the_node() {
    assert_eq!(
        Box::pin(queued_group_for_the_draw_two_at_weight(3)).await,
        "us".parse::<GroupName>()
            .expect("the test group name is valid")
    );
}
