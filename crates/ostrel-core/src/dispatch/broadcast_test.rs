use crate::dispatch::retry_timers::RetryTimers;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallRecord, CollectRule, DispatchSpec, ExpiryKind, ExpirySubject, GroupInfo, Next, Resolve,
    ResolveReason, ResolveTarget, Target,
};
use ostrel_backend::{Backend, Clock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::collect::Policy;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, RetryOn};
use ostrel_proto::ostrel::internal::v1::{PolicySnapshot, policy_snapshot};
use ostrel_values::Ts;

use crate::dispatch::dispatchable_call::DispatchPlan;
use crate::dispatch::{
    DispatchableCall, Dispatched, Dispatcher, GroupDraw, NotDispatchable, PreClaimOutcome,
    QueueExpiry, Waiters, expire_unclaimed,
};
use crate::node_clock::NodeClock;
use crate::retry_decision::BackoffDraw;
use crate::test_backend::{FakeBackend, FakeCall};
use crate::test_support::{
    CREATE, CallSettings, ORDERS_CONTRACT, asking_node, at_least_once, backend_clock, config,
    local_clock, new_call, op, orders_revision, retrying, synced_revisions,
};
use ostrel_backend::types::{CallState, ExpiryId};

const CLAIM_GRACE_MICROS: i64 = 5_000_000;

fn name(text: &str) -> GroupName {
    text.parse().expect("the test group name is valid")
}

fn member(group: &str, live_registrations: u32) -> GroupInfo {
    GroupInfo {
        group: name(group),
        live_registrations,
        advertised_credits: 4,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

fn collect(policy: Policy, quorum: u32) -> policy_snapshot::Collect {
    policy_snapshot::Collect {
        policy: policy.into(),
        quorum,
    }
}

struct Fixture {
    time: Arc<ostrel_backend::ManualClock>,
    local: Arc<ostrel_backend::ManualClock>,
    backend: FakeBackend,
    clock: NodeClock,
    call_id: CallId,
}

/// A Broadcast call the Backend admitted, with the policy `tweak` leaves it.
async fn admitted(tweak: impl FnOnce(&mut PolicySnapshot)) -> Fixture {
    admitted_with(CallSettings::default(), tweak).await
}

async fn admitted_with(settings: CallSettings, tweak: impl FnOnce(&mut PolicySnapshot)) -> Fixture {
    let backend_time = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&backend_time));
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    synced_revisions(&backend).await;
    let local = local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .expect("the fake Backend answers its time");
    let mut call = new_call(settings, backend_time.now());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
        policy.collect = Some(collect(Policy::All, 0));
        tweak(policy);
    }
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    backend.take_calls();
    Fixture {
        time: backend_time,
        local,
        backend,
        clock,
        call_id,
    }
}

impl Fixture {
    fn dispatcher(&self) -> Dispatcher<'_> {
        Dispatcher::new(
            &self.backend,
            &self.clock,
            asking_node(),
            &config().housekeeping,
            GroupDraw { below: &|_bound| 0 },
        )
        .drawing_span_ids_by(crate::span_id_draw::SpanIdDraw { below: &|_bound| 0 })
    }

    async fn record(&self) -> CallRecord {
        self.backend
            .call(&self.call_id)
            .await
            .expect("the fake Backend answers the record")
            .expect("the test call has a record")
    }

    async fn call(&self) -> DispatchableCall {
        DispatchableCall::of_record(self.call_id, &self.record().await)
            .expect("the test call is dispatchable")
    }

    fn members(&self, groups: Vec<GroupInfo>) {
        self.backend.set_members(&op(CREATE), groups);
    }

    async fn admitted_at(&self) -> i64 {
        self.record().await.admitted_at.unix_micros()
    }

    fn dispatches(&self) -> Vec<DispatchSpec> {
        self.backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                if let FakeCall::Dispatch { spec, .. } = call {
                    Some(spec)
                } else {
                    None
                }
            })
            .collect()
    }

    fn resolves(&self) -> Vec<Resolve> {
        self.backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                if let FakeCall::Resolve(resolve) = call {
                    Some(resolve)
                } else {
                    None
                }
            })
            .collect()
    }

    /// The Broadcast is dispatched to `eu` and `us`, and the queue of `eu` expires into a retry.
    async fn with_eu_backing_off(&self) -> ExpiryId {
        self.members(vec![member("eu", 1), member("us", 1)]);
        self.dispatcher()
            .dispatch(&self.call().await)
            .await
            .expect("the Broadcast is dispatched");
        let retry_at = Ts::try_from(self.admitted_at().await + 10_000_000).expect("valid");
        self.backend
            .resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: Outcome {
                        code: OutcomeCode::NoResponders.into(),
                        ..Outcome::default()
                    },
                },
                target: ResolveTarget::Attempt(attempt(self.call_id, "eu", 1)),
                next: Next::RetryAt(retry_at),
            })
            .await
            .expect("the queue expiry is applied");
        self.backend.take_calls();
        self.backend
            .expiry_entry(
                ExpiryKind::RetryDue,
                &ExpirySubject::Branch {
                    call_id: self.call_id,
                    branch: Branch::Group(name("eu")),
                },
            )
            .expect("the branch waits for its retry")
            .0
    }
}

fn attempt(call_id: CallId, group: &str, number: u32) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Group(name(group)),
        attempt: AttemptNumber::try_from(number).expect("not zero"),
    }
}

fn no_responders() -> Outcome {
    Outcome {
        code: OutcomeCode::NoResponders.into(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_broadcast_goes_to_every_group_with_a_live_registration_in_one_dispatch() {
    let fixture = admitted(|_policy| {}).await;
    fixture.members(vec![member("eu", 2), member("ap", 0), member("us", 1)]);

    let dispatched = fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    let queue_expires_at =
        Ts::try_from(fixture.admitted_at().await + CLAIM_GRACE_MICROS).expect("valid");
    assert_eq!(
        dispatched,
        Dispatched::Broadcast {
            groups: vec![name("eu"), name("us")],
            queue_expires_at,
        }
    );
    assert_eq!(
        fixture.dispatches(),
        vec![DispatchSpec {
            prefer: None,
            target: Target::Broadcast {
                branches: crate::test_support::branch_targets(vec![name("eu"), name("us")])
            },
            attempt: AttemptNumber::FIRST,
            queue_expires_at,
            avoid_session: None,
            collect: Some(CollectRule::All),
        }]
    );
}

#[tokio::test]
async fn a_broadcast_takes_no_combined_step_though_a_seat_serves_one_of_its_groups() {
    use ostrel_backend::types::SessionId;
    use tokio::sync::mpsc;

    use crate::local_seats::{LocalSeats, SeatTerms, UnpromisedCredits};

    let fixture = admitted(|_policy| {}).await;
    fixture.members(vec![member("eu", 2), member("us", 1)]);
    let seats = LocalSeats::new();
    let (sender, mut deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(
        SeatTerms {
            reg_id: ostrel_gateway_proto::identifiers::RegId::generate(),
            session_id: SessionId::try_from("session-here").expect("the session id is not empty"),
            group: name("eu"),
            ops: vec![op(CREATE)],
            credits: UnpromisedCredits::granted(1),
        },
        sender,
    );

    let dispatched = fixture
        .dispatcher()
        .dispatching_locally(&seats, Duration::from_secs(30))
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    assert!(
        matches!(dispatched, Dispatched::Broadcast { .. }),
        "{dispatched:?}"
    );
    let calls = fixture.backend.take_calls();
    assert!(
        calls
            .iter()
            .all(|call| !matches!(call, FakeCall::DispatchAndClaim { .. })),
        "a Broadcast branch is dispatched to its queue as before: {calls:?}"
    );
    assert!(deliveries.try_recv().is_err());
}

#[tokio::test]
async fn each_branch_of_a_broadcast_gets_its_own_id_in_the_order_of_its_groups() {
    let fixture = admitted(|_policy| {}).await;
    fixture.members(vec![member("eu", 2), member("ap", 0), member("us", 1)]);
    let next = std::sync::atomic::AtomicU64::new(70);
    let draw = crate::span_id_draw::SpanIdDraw {
        below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    };

    fixture
        .dispatcher()
        .drawing_span_ids_by(draw)
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    let id = |number: u64| {
        ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::new(number).unwrap())
    };
    assert_eq!(
        fixture
            .dispatches()
            .into_iter()
            .map(|spec| spec.target)
            .collect::<Vec<_>>(),
        vec![Target::Broadcast {
            branches: vec![
                ostrel_backend::types::BranchTarget {
                    group: name("eu"),
                    span_id: id(71)
                },
                ostrel_backend::types::BranchTarget {
                    group: name("us"),
                    span_id: id(72)
                },
            ]
        }]
    );
    assert_eq!(
        next.load(std::sync::atomic::Ordering::SeqCst),
        72,
        "two branches were created, so two ids were drawn"
    );
}

#[tokio::test]
async fn a_broadcast_is_queued_the_claim_grace_whatever_credit_its_groups_advertise() {
    for (timeout, groups) in [
        (
            Duration::from_secs(4),
            vec![GroupInfo {
                advertised_credits: 0,
                ..member("eu", 2)
            }],
        ),
        (
            Duration::from_millis(500),
            vec![GroupInfo {
                advertised_credits: 0,
                ..member("eu", 2)
            }],
        ),
        (
            Duration::from_secs(60),
            vec![GroupInfo {
                advertised_credits: 0,
                ..member("eu", 2)
            }],
        ),
        (
            Duration::from_millis(500),
            vec![
                GroupInfo {
                    advertised_credits: 0,
                    ..member("eu", 2)
                },
                member("us", 1),
            ],
        ),
    ] {
        let fixture = admitted_with(
            CallSettings {
                timeout,
                ..CallSettings::default()
            },
            |_policy| {},
        )
        .await;
        let names: Vec<GroupName> = groups
            .iter()
            .map(|info| name(info.group.as_str()))
            .collect();
        fixture.members(groups);

        let dispatched = fixture
            .dispatcher()
            .dispatch(&fixture.call().await)
            .await
            .expect("the Broadcast is dispatched");

        let queue_expires_at =
            Ts::try_from(fixture.admitted_at().await + CLAIM_GRACE_MICROS).expect("valid");
        assert_eq!(
            dispatched,
            Dispatched::Broadcast {
                groups: names,
                queue_expires_at,
            },
            "{timeout:?} timeout"
        );
    }
}

#[tokio::test]
async fn the_membership_of_a_broadcast_is_read_once_so_a_group_that_registers_later_is_not_added() {
    let fixture = admitted(|_policy| {}).await;
    fixture.backend.script_members([vec![member("eu", 1)]]);
    fixture.members(vec![member("eu", 1), member("late", 1)]);

    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    let calls = fixture.backend.take_calls();
    let reads = calls
        .iter()
        .filter(|call| matches!(call, FakeCall::Members { .. }))
        .count();
    assert_eq!(reads, 1);
    let sent: Vec<_> = calls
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
        vec![Target::Broadcast {
            branches: crate::test_support::branch_targets(vec![name("eu")])
        }]
    );
}

#[tokio::test]
async fn each_collect_policy_is_passed_to_the_backend_as_its_rule() {
    for (policy, quorum, rule) in [
        (Policy::All, 0, CollectRule::All),
        (Policy::FirstOk, 0, CollectRule::FirstOk),
        (
            Policy::Quorum,
            2,
            CollectRule::Quorum(std::num::NonZeroU32::new(2).expect("two")),
        ),
    ] {
        let fixture = admitted(|snapshot| snapshot.collect = Some(collect(policy, quorum))).await;
        fixture.members(vec![member("eu", 1), member("us", 1)]);

        fixture
            .dispatcher()
            .dispatch(&fixture.call().await)
            .await
            .expect("the Broadcast is dispatched");

        let rules: Vec<_> = fixture
            .dispatches()
            .into_iter()
            .map(|spec| spec.collect)
            .collect();
        assert_eq!(rules, vec![Some(rule)], "{policy:?}");
    }
}

#[tokio::test]
async fn a_broadcast_whose_record_names_no_usable_collect_rule_is_not_dispatchable() {
    for broken in [
        None,
        Some(collect(Policy::Unspecified, 0)),
        Some(collect(Policy::Quorum, 0)),
    ] {
        let fixture = admitted(|snapshot| snapshot.collect = broken).await;

        let refused = DispatchableCall::of_record(fixture.call_id, &fixture.record().await);

        assert_eq!(
            refused,
            Err(NotDispatchable::NoCollectRule {
                call_id: fixture.call_id
            })
        );
    }
}

fn retry_at_after(base: i64, seconds: i64) -> Ts {
    Ts::try_from(base + seconds * 1_000_000).expect("the test instant is valid")
}

#[tokio::test]
async fn a_broadcast_with_no_group_and_no_wait_goes_to_backoff_where_the_policy_retries_no_responders()
 {
    let fixture = admitted(retrying_no_responders).await;
    fixture.members(vec![member("eu", 0)]);
    let admitted_at = fixture.admitted_at().await;

    let dispatched = fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Retried(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Unclaimed {
                call_id: fixture.call_id,
                attempt: AttemptNumber::FIRST
            },
            next: Next::RetryAt(retry_at_after(admitted_at, 1)),
        }]
    );
    assert_eq!(fixture.record().await.state, CallState::Backoff);
}

#[tokio::test]
async fn a_broadcast_with_no_group_ends_no_responders_where_the_policy_does_not_retry_it() {
    let fixture = admitted(|policy| retrying(3, &[RetryOn::Overloaded])(policy)).await;
    fixture.members(vec![member("eu", 0)]);

    let dispatched = fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Unclaimed {
                call_id: fixture.call_id,
                attempt: AttemptNumber::FIRST
            },
            next: Next::Final,
        }]
    );
}

/// A Broadcast whose first dispatch found no group and backed off, with `members` registered since.
async fn backed_off_with(
    tweak: impl FnOnce(&mut PolicySnapshot),
    members: Vec<GroupInfo>,
) -> (Fixture, ExpiryId) {
    let fixture = admitted(tweak).await;
    fixture.members(Vec::new());
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast backs off");
    let entry = fixture
        .backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: fixture.call_id,
                branch: Branch::Unicast,
            },
        )
        .expect("a backed off Broadcast has a RetryDue entry")
        .0;
    fixture.members(members);
    fixture
        .time
        .advance(Duration::from_secs(1))
        .expect("the test instant is valid");
    fixture.backend.take_calls();
    (fixture, entry)
}

#[tokio::test]
async fn the_retry_of_a_broadcast_that_found_no_group_takes_the_snapshot_again_and_reaches_a_group_that_registered_since()
 {
    let (fixture, entry) = backed_off_with(retrying_no_responders, vec![member("eu", 1)]).await;

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Unicast,
        )
        .await
        .expect("the retry is dispatched");

    let queue_expires_at = retry_at_after(fixture.admitted_at().await, 5);
    assert_eq!(
        dispatched,
        Dispatched::Broadcast {
            groups: vec![name("eu")],
            queue_expires_at,
        }
    );
    assert_eq!(
        fixture.dispatches(),
        vec![DispatchSpec {
            prefer: None,
            target: Target::Broadcast {
                branches: crate::test_support::branch_targets(vec![name("eu")])
            },
            attempt: AttemptNumber::try_from(2).expect("attempt 2 is a number"),
            queue_expires_at,
            avoid_session: None,
            collect: Some(CollectRule::All),
        }]
    );
    assert_eq!(fixture.record().await.state, CallState::Queued);
}

#[tokio::test]
async fn the_retry_of_a_broadcast_never_waits_again_and_goes_through_the_retry_rule() {
    let fixture = admitted(|policy| {
        retrying_no_responders(policy);
        policy.wait_for_responder_ms = 10_000;
    })
    .await;
    fixture.members(Vec::new());
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast waits");
    let wait_entry = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
        .expect("a waiting call has a Wait entry")
        .0;
    fixture
        .time
        .advance(Duration::from_secs(10))
        .expect("the test instant is valid");
    fixture
        .dispatcher()
        .wait_due(
            &wait_entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
        )
        .await
        .expect("the wait is over and the Broadcast backs off");
    let retry_entry = fixture
        .backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: fixture.call_id,
                branch: Branch::Unicast,
            },
        )
        .expect("a backed off Broadcast has a RetryDue entry")
        .0;
    fixture
        .time
        .advance(Duration::from_secs(1))
        .expect("the test instant is valid");
    let now = fixture.admitted_at().await + 11_000_000;
    fixture.backend.take_calls();

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &retry_entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Unicast,
        )
        .await
        .expect("the retry is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Retried(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Unclaimed {
                call_id: fixture.call_id,
                attempt: AttemptNumber::try_from(2).expect("attempt 2 is a number"),
            },
            next: Next::RetryAt(retry_at_after(now, 2)),
        }],
        "the second retry waits two seconds, and the wait for a responder is not given again"
    );
}

#[tokio::test]
async fn the_last_retry_of_a_broadcast_that_finds_no_group_ends_no_responders() {
    let (fixture, entry) = backed_off_with(
        |policy| retrying(2, &[RetryOn::NoResponders])(policy),
        Vec::new(),
    )
    .await;

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Unicast,
        )
        .await
        .expect("the retry is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Unclaimed {
                call_id: fixture.call_id,
                attempt: AttemptNumber::try_from(2).expect("attempt 2 is a number"),
            },
            next: Next::Final,
        }]
    );
    assert_eq!(fixture.record().await.state, CallState::Completed);
}

fn retrying_no_responders(policy: &mut PolicySnapshot) {
    retrying(3, &[RetryOn::NoResponders])(policy);
}

#[tokio::test]
async fn a_broadcast_with_no_group_waits_for_a_responder_whichever_its_delivery() {
    for delivery in [Delivery::AtMostOnce, Delivery::AtLeastOnce] {
        let fixture = admitted(|policy| {
            at_least_once(1)(policy);
            policy.delivery = delivery.into();
            policy.wait_for_responder_ms = 10_000;
        })
        .await;
        fixture.members(Vec::new());

        let dispatched = fixture
            .dispatcher()
            .dispatch(&fixture.call().await)
            .await
            .expect("the Broadcast is dispatched");

        let until = Ts::try_from(fixture.admitted_at().await + 10_000_000).expect("valid");
        assert_eq!(dispatched, Dispatched::Waiting { until }, "{delivery:?}");
        let sent = fixture.backend.take_calls();
        assert!(
            sent.iter()
                .any(|call| matches!(call, FakeCall::Wait { until: at, .. } if *at == until)),
            "{delivery:?}: {sent:?}"
        );
        assert!(
            !sent
                .iter()
                .any(|call| matches!(call, FakeCall::Dispatch { .. })),
            "{delivery:?}: a Broadcast is never queued unassigned"
        );
    }
}

/// The waiter of a Broadcast, whichever its delivery, only dispatches early: the lease of a node-driven wait is
/// for a call delivered at most once, and one delivered at least once keeps the one-interval entry the reaper
/// reschedules, which no renewal moves.
#[tokio::test]
async fn the_waiter_of_a_broadcast_delivered_at_least_once_keeps_the_one_interval_entry_and_renews_no_lease()
 {
    let fixture = admitted(|policy| {
        at_least_once(1)(policy);
        policy.delivery = Delivery::AtLeastOnce.into();
        policy.wait_for_responder_ms = 3_600_000;
    })
    .await;
    fixture.members(Vec::new());
    let waiters = Waiters::new(4);
    let interval = config().housekeeping.wait_recheck_interval.as_duration();
    let entry = || {
        fixture
            .backend
            .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
            .expect("a waiting call has a Wait entry")
            .1
    };

    fixture
        .dispatcher()
        .holding(&waiters)
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast waits");
    let due = entry();
    fixture.time.advance(Duration::from_secs(1)).unwrap();
    fixture.backend.take_calls();
    fixture.dispatcher().holding(&waiters).renew_waiters().await;

    assert_eq!(
        due.unix_micros(),
        fixture.admitted_at().await + i64::try_from(interval.as_micros()).unwrap(),
        "one interval, not the two of a lease"
    );
    assert!(waiters.holds(&fixture.call_id), "the call has a waiter");
    assert_eq!(entry(), due, "the renewal did not move the entry");
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Wait { .. })),
        "a waiter that holds no lease renews none"
    );
}

#[tokio::test]
async fn a_waiting_broadcast_is_dispatched_once_a_group_registers() {
    let fixture = admitted(|policy| policy.wait_for_responder_ms = 10_000).await;
    fixture.members(Vec::new());
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast waits");
    fixture.backend.take_calls();
    fixture.members(vec![member("eu", 1)]);
    let entry = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
        .expect("a waiting call has a Wait entry")
        .0;

    let dispatched = fixture
        .dispatcher()
        .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the wait is handled");

    assert!(
        matches!(dispatched, Dispatched::Broadcast { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture
            .dispatches()
            .into_iter()
            .map(|spec| spec.target)
            .collect::<Vec<_>>(),
        vec![Target::Broadcast {
            branches: crate::test_support::branch_targets(vec![name("eu")])
        }]
    );
}

#[tokio::test]
async fn a_broadcast_whose_wait_is_over_with_no_group_goes_to_backoff_where_the_policy_retries_no_responders()
 {
    let fixture = admitted(|policy| {
        retrying_no_responders(policy);
        policy.wait_for_responder_ms = 10_000;
    })
    .await;
    fixture.members(Vec::new());
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast waits");
    fixture.backend.take_calls();
    let entry = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
        .expect("a waiting call has a Wait entry")
        .0;
    fixture
        .time
        .advance(Duration::from_secs(10))
        .expect("the test instant is valid");

    let dispatched = fixture
        .dispatcher()
        .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the wait is handled");

    assert_eq!(
        dispatched,
        Dispatched::Retried(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.call_id),
            next: Next::RetryAt(retry_at_after(fixture.admitted_at().await + 10_000_000, 1)),
        }]
    );
}

#[tokio::test]
async fn a_branch_that_backed_off_is_dispatched_again_to_its_own_group_alone() {
    let fixture = admitted(retrying_no_responders).await;
    let entry = fixture.with_eu_backing_off().await;
    fixture
        .time
        .advance(Duration::from_secs(10))
        .expect("the test clock stays in range");

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("eu")),
        )
        .await
        .expect("the retry is dispatched");

    let queue_expires_at =
        Ts::try_from(fixture.admitted_at().await + CLAIM_GRACE_MICROS).expect("valid");
    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: name("eu"),
            queue_expires_at
        }
    );
    assert_eq!(
        fixture.dispatches(),
        vec![DispatchSpec {
            prefer: None,
            target: Target::Group {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                branch: Branch::Group(name("eu")),
                group: name("eu")
            },
            attempt: AttemptNumber::try_from(2).expect("two"),
            queue_expires_at,
            avoid_session: None,
            collect: None,
        }]
    );
}

#[tokio::test]
async fn the_retry_of_a_branch_takes_no_combined_step_though_a_seat_serves_its_group() {
    use ostrel_backend::types::SessionId;
    use tokio::sync::mpsc;

    use crate::local_seats::{LocalSeats, SeatTerms, UnpromisedCredits};

    let fixture = admitted(retrying_no_responders).await;
    let entry = fixture.with_eu_backing_off().await;
    fixture
        .time
        .advance(Duration::from_secs(10))
        .expect("the test clock stays in range");
    let seats = LocalSeats::new();
    let (sender, mut deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(
        SeatTerms {
            reg_id: ostrel_gateway_proto::identifiers::RegId::generate(),
            session_id: SessionId::try_from("session-here").expect("the session id is not empty"),
            group: name("eu"),
            ops: vec![op(CREATE)],
            credits: UnpromisedCredits::granted(1),
        },
        sender,
    );
    fixture.backend.take_calls();

    let dispatched = fixture
        .dispatcher()
        .dispatching_locally(&seats, Duration::from_secs(30))
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("eu")),
        )
        .await
        .expect("the retry is dispatched");

    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    let calls = fixture.backend.take_calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, FakeCall::Dispatch { .. })),
        "the branch was dispatched to its queue: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .all(|call| !matches!(call, FakeCall::DispatchAndClaim { .. })),
        "a branch of a Broadcast is never claimed in the combined step: {calls:?}"
    );
    assert!(deliveries.try_recv().is_err());
}

#[tokio::test]
async fn the_retry_of_a_branch_never_goes_to_another_group_whatever_room_it_has() {
    let fixture = admitted(retrying_no_responders).await;
    let entry = fixture.with_eu_backing_off().await;
    fixture.members(vec![member("eu", 0), member("us", 3)]);

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("eu")),
        )
        .await
        .expect("the retry is handled");

    assert_eq!(
        dispatched,
        Dispatched::Retried(PreClaimOutcome::NoResponders)
    );
    let resolves = fixture.resolves();
    assert_eq!(resolves.len(), 1, "{resolves:?}");
    assert_eq!(
        (resolves[0].reason.clone(), resolves[0].target.clone()),
        (
            ResolveReason::Fail {
                outcome: no_responders()
            },
            ResolveTarget::Branch {
                call_id: fixture.call_id,
                branch: Branch::Group(name("eu")),
                attempt: AttemptNumber::try_from(2).expect("two"),
            }
        )
    );
    assert!(matches!(resolves[0].next, Next::RetryAt(_)));
}

#[tokio::test]
async fn the_retry_of_a_branch_with_no_retries_left_ends_that_branch_alone() {
    let fixture = admitted(|policy| retrying(2, &[RetryOn::NoResponders])(policy)).await;
    let entry = fixture.with_eu_backing_off().await;
    fixture.members(vec![member("eu", 0)]);

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("eu")),
        )
        .await
        .expect("the retry is handled");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.resolves(),
        vec![Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Branch {
                call_id: fixture.call_id,
                branch: Branch::Group(name("eu")),
                attempt: AttemptNumber::try_from(2).expect("two"),
            },
            next: Next::Final,
        }]
    );
}

fn without_credit(group: &str) -> GroupInfo {
    GroupInfo {
        advertised_credits: 0,
        ..member(group, 1)
    }
}

async fn branch_retried_to_a_group_without_credit(
    max_attempts: u32,
    retry_on: &[RetryOn],
) -> (Fixture, Dispatched) {
    let fixture = admitted(|policy| retrying(max_attempts, retry_on)(policy)).await;
    let entry = fixture.with_eu_backing_off().await;
    fixture.members(vec![without_credit("eu"), member("us", 3)]);
    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("eu")),
        )
        .await
        .expect("the retry is handled");
    (fixture, dispatched)
}

fn overloaded_branch_of_eu(fixture: &Fixture, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: PreClaimOutcome::Overloaded.outcome(),
        },
        target: ResolveTarget::Branch {
            call_id: fixture.call_id,
            branch: Branch::Group(name("eu")),
            attempt: AttemptNumber::try_from(2).expect("two"),
        },
        next,
    }
}

async fn state_of_branch(fixture: &Fixture, group: &str) -> (CallState, Option<Outcome>) {
    let record = fixture.record().await;
    let branch = record
        .branches
        .iter()
        .find(|branch| branch.branch == Branch::Group(name(group)))
        .expect("the Broadcast has a branch for the group");
    (branch.state, branch.outcome.clone())
}

#[tokio::test]
async fn the_retry_of_a_branch_to_its_own_group_without_credit_ends_overloaded_and_the_retry_rule_decides_for_that_branch()
 {
    let (fixture, dispatched) =
        branch_retried_to_a_group_without_credit(3, &[RetryOn::NoResponders, RetryOn::Overloaded])
            .await;

    assert_eq!(dispatched, Dispatched::Retried(PreClaimOutcome::Overloaded));
    let resolves = fixture.resolves();
    assert_eq!(resolves.len(), 1, "{resolves:?}");
    let retry_at = resolves[0].next.clone();
    assert!(matches!(retry_at, Next::RetryAt(_)), "{retry_at:?}");
    assert_eq!(resolves[0], overloaded_branch_of_eu(&fixture, retry_at));
    assert_eq!(
        state_of_branch(&fixture, "eu").await.0,
        CallState::Backoff,
        "eu backs off for another retry"
    );
    assert_eq!(
        state_of_branch(&fixture, "us").await,
        (CallState::Queued, None),
        "the other branch is untouched"
    );
}

#[tokio::test]
async fn the_retry_of_a_branch_to_its_own_group_without_credit_is_final_where_the_policy_does_not_retry_overloaded()
 {
    let (fixture, dispatched) =
        branch_retried_to_a_group_without_credit(3, &[RetryOn::NoResponders]).await;

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    assert_eq!(
        fixture.resolves(),
        vec![overloaded_branch_of_eu(&fixture, Next::Final)]
    );
    let (state, outcome) = state_of_branch(&fixture, "eu").await;
    assert_eq!(
        (state, outcome.map(|outcome| outcome.code)),
        (CallState::Completed, Some(OutcomeCode::Overloaded.into())),
        "eu ends overloaded"
    );
    assert_eq!(
        state_of_branch(&fixture, "us").await,
        (CallState::Queued, None),
        "the other branch is untouched"
    );
}

#[tokio::test]
async fn the_last_retry_of_a_branch_to_its_own_group_without_credit_ends_that_branch_alone() {
    let (fixture, dispatched) =
        branch_retried_to_a_group_without_credit(2, &[RetryOn::Overloaded, RetryOn::NoResponders])
            .await;

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    assert_eq!(
        fixture.resolves(),
        vec![overloaded_branch_of_eu(&fixture, Next::Final)]
    );
    assert_eq!(
        state_of_branch(&fixture, "us").await,
        (CallState::Queued, None)
    );
}

#[tokio::test]
async fn the_retry_entry_of_a_branch_that_does_not_back_off_is_stale_and_acknowledged() {
    let fixture = admitted(retrying_no_responders).await;
    let entry = fixture.with_eu_backing_off().await;

    let dispatched = fixture
        .dispatcher()
        .retry_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.call_id,
            &Branch::Group(name("us")),
        )
        .await
        .expect("the retry is handled");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(fixture.dispatches(), Vec::new());
}

#[tokio::test]
async fn the_unicast_retry_is_dispatched_as_before() {
    let fixture = admitted(|policy| {
        policy.dispatch = Dispatch::Unicast.into();
        policy.collect = None;
    })
    .await;

    let record = fixture.record().await;
    let call = DispatchableCall::of_branch(fixture.call_id, &record, &Branch::Unicast)
        .expect("a unicast call has its unicast branch");

    assert_eq!(call.plan(), &DispatchPlan::Unicast);
    let unknown = DispatchableCall::of_branch(fixture.call_id, &record, &Branch::Group(name("eu")));
    assert_eq!(
        unknown,
        Err(NotDispatchable::NoSuchBranch {
            call_id: fixture.call_id,
            branch: Branch::Group(name("eu"))
        })
    );
}

#[tokio::test]
async fn a_branch_names_its_group_as_the_group_it_is_pinned_to() {
    let fixture = admitted(retrying_no_responders).await;
    fixture.with_eu_backing_off().await;

    let call = DispatchableCall::of_branch(
        fixture.call_id,
        &fixture.record().await,
        &Branch::Group(name("eu")),
    )
    .expect("the branch is dispatchable");

    assert_eq!(call.plan(), &DispatchPlan::Branch(name("eu")));
    assert_eq!(call.attempt(), AttemptNumber::try_from(2).expect("two"));
    assert!(!call.waits());
}

#[tokio::test]
async fn the_branch_of_a_broadcast_that_nobody_claimed_is_overloaded_only_while_its_own_group_has_a_registration()
 {
    let members = [member("eu", 0), member("us", 2)];

    let outcome = PreClaimOutcome::unclaimed(&members, Some(&[name("eu")]));

    assert_eq!(outcome, PreClaimOutcome::NoResponders);
    assert_eq!(
        PreClaimOutcome::unclaimed(&members, None),
        PreClaimOutcome::Overloaded
    );
}

#[tokio::test]
async fn the_queue_expiry_of_a_branch_looks_only_at_the_group_of_that_branch() {
    let fixture = admitted(|policy| {
        retrying(1, &[RetryOn::NoResponders])(policy);
    })
    .await;
    fixture.members(vec![member("eu", 1), member("us", 1)]);
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");
    fixture.backend.take_calls();
    fixture.members(vec![member("eu", 0), member("us", 2)]);
    let queued = AttemptRef {
        call_id: fixture.call_id,
        branch: Branch::Group(name("eu")),
        attempt: AttemptNumber::FIRST,
    };
    let entry = fixture
        .backend
        .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(queued.clone()))
        .expect("the branch has a Queue entry")
        .0;

    let expired = expire_unclaimed(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &queued,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the expiry is handled");

    assert_eq!(expired, QueueExpiry::Ended(PreClaimOutcome::NoResponders));
}

#[tokio::test]
async fn the_watchdog_dispatches_an_admitted_broadcast_to_its_membership_in_one_dispatch() {
    let fixture = admitted(|_policy| {}).await;
    fixture.members(vec![member("eu", 1), member("us", 3)]);
    let (entry, _) = fixture
        .backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(fixture.call_id))
        .expect("an admitted call has a Dispatch entry");

    let dispatched = fixture
        .dispatcher()
        .dispatch_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the watchdog dispatches the Broadcast");

    let queue_expires_at =
        Ts::try_from(fixture.admitted_at().await + CLAIM_GRACE_MICROS).expect("valid");
    assert_eq!(
        dispatched,
        Dispatched::Broadcast {
            groups: vec![name("eu"), name("us")],
            queue_expires_at,
        }
    );
    assert_eq!(
        fixture.dispatches(),
        vec![DispatchSpec {
            prefer: None,
            target: Target::Broadcast {
                branches: crate::test_support::branch_targets(vec![name("eu"), name("us")])
            },
            attempt: AttemptNumber::FIRST,
            queue_expires_at,
            avoid_session: None,
            collect: Some(CollectRule::All),
        }]
    );
    assert_eq!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(fixture.call_id)),
        None,
        "the dispatch removed the entry itself"
    );
}

#[tokio::test]
async fn the_watchdog_acknowledges_a_broadcast_that_was_dispatched_already_and_dispatches_nothing()
{
    let fixture = admitted(|_policy| {}).await;
    fixture.members(vec![member("eu", 1)]);
    let (entry, _) = fixture
        .backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(fixture.call_id))
        .expect("an admitted call has a Dispatch entry");
    fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");
    fixture.backend.take_calls();

    let dispatched = fixture
        .dispatcher()
        .dispatch_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the watchdog finds the call moved on");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Dispatch,
                ids: vec![entry]
            },
        ]
    );
}

fn incomplete() -> Outcome {
    Outcome {
        code: OutcomeCode::Incomplete.into(),
        ..Outcome::default()
    }
}

async fn dispatch_quorum_of(
    votes: u32,
    members: Vec<GroupInfo>,
    tweak: impl FnOnce(&mut PolicySnapshot),
) -> (Fixture, Dispatched) {
    let fixture = admitted(|snapshot| {
        snapshot.collect = Some(collect(Policy::Quorum, votes));
        tweak(snapshot);
    })
    .await;
    fixture.members(members);
    let dispatched = fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast is dispatched");
    (fixture, dispatched)
}

/// What the dispatch sent the Backend that changes a call: dispatches and resolutions, not reads.
fn writes(fixture: &Fixture) -> Vec<FakeCall> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Dispatch { .. } | FakeCall::Resolve(_)))
        .collect()
}

fn incomplete_at_once(fixture: &Fixture) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: incomplete(),
        },
        target: ResolveTarget::Unclaimed {
            call_id: fixture.call_id,
            attempt: AttemptNumber::FIRST,
        },
        next: Next::Final,
    }
}

#[tokio::test]
async fn a_quorum_the_snapshot_cannot_reach_ends_incomplete_at_once_and_dispatches_no_branch() {
    let (fixture, dispatched) = dispatch_quorum_of(2, vec![member("eu", 1)], |_| {}).await;

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Incomplete));
    assert_eq!(
        writes(&fixture),
        vec![FakeCall::Resolve(incomplete_at_once(&fixture))],
        "only the failure of the call is sent: nothing is dispatched"
    );
}

#[tokio::test]
async fn a_quorum_of_exactly_the_live_groups_is_dispatched_to_every_group() {
    let (fixture, dispatched) =
        dispatch_quorum_of(2, vec![member("eu", 1), member("us", 1)], |_| {}).await;

    let Dispatched::Broadcast { groups, .. } = dispatched else {
        panic!("a quorum the snapshot reaches is dispatched: {dispatched:?}");
    };
    assert_eq!(groups, vec![name("eu"), name("us")]);
    assert_eq!(fixture.dispatches().len(), 1);
}

#[tokio::test]
async fn a_quorum_below_the_live_groups_is_dispatched_to_every_group() {
    let (fixture, _dispatched) = dispatch_quorum_of(
        2,
        vec![member("eu", 1), member("us", 1), member("ap", 1)],
        |_| {},
    )
    .await;

    let dispatches = fixture.dispatches();
    assert_eq!(
        dispatches
            .iter()
            .map(|spec| spec.target.clone())
            .collect::<Vec<_>>(),
        vec![Target::Broadcast {
            branches: crate::test_support::branch_targets(vec![name("eu"), name("us"), name("ap")])
        }]
    );
}

#[tokio::test]
async fn a_group_with_no_live_registration_does_not_count_towards_a_quorum() {
    let (fixture, dispatched) =
        dispatch_quorum_of(2, vec![member("eu", 1), member("us", 0)], |_| {}).await;

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Incomplete));
    assert_eq!(
        writes(&fixture),
        vec![FakeCall::Resolve(incomplete_at_once(&fixture))]
    );
}

#[tokio::test]
async fn a_quorum_of_one_with_one_live_group_is_dispatched() {
    let (fixture, _dispatched) = dispatch_quorum_of(1, vec![member("eu", 1)], |_| {}).await;

    assert_eq!(
        fixture
            .dispatches()
            .into_iter()
            .map(|spec| spec.collect)
            .collect::<Vec<_>>(),
        vec![Some(CollectRule::Quorum(
            std::num::NonZeroU32::new(1).expect("one")
        ))]
    );
}

#[tokio::test]
async fn with_no_live_group_a_quorum_follows_the_rule_for_a_call_that_finds_none() {
    let (fixture, dispatched) = dispatch_quorum_of(2, Vec::new(), |policy| {
        retrying(3, &[RetryOn::Overloaded])(policy);
    })
    .await;

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders),
        "no group at all is the no-responders rule, not the unreachable quorum"
    );
    assert_eq!(
        writes(&fixture),
        vec![FakeCall::Resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: no_responders()
            },
            target: ResolveTarget::Unclaimed {
                call_id: fixture.call_id,
                attempt: AttemptNumber::FIRST
            },
            next: Next::Final,
        })]
    );
}

#[tokio::test]
async fn a_quorum_the_snapshot_cannot_reach_is_not_retried_though_the_policy_retries_no_responders()
{
    let (fixture, dispatched) = dispatch_quorum_of(3, vec![member("eu", 1)], |policy| {
        retrying(3, &[RetryOn::NoResponders, RetryOn::Overloaded])(policy);
    })
    .await;

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Incomplete));
    assert_eq!(
        writes(&fixture),
        vec![FakeCall::Resolve(incomplete_at_once(&fixture))]
    );
    assert_eq!(fixture.record().await.state, CallState::Completed);
}

const WAITING_QUORUM_WAIT_MICROS: i64 = 10_000_000;

fn live_groups(count: usize) -> Vec<GroupInfo> {
    ["eu", "us", "ap", "sa"]
        .iter()
        .take(count)
        .map(|group| member(group, 1))
        .collect()
}

/// A Broadcast under `QUORUM(votes)` that found no group and waits, with its `Wait` entry.
async fn waiting_quorum(votes: u32) -> (Fixture, ExpiryId) {
    let fixture = admitted(|policy| {
        policy.collect = Some(collect(Policy::Quorum, votes));
        policy.wait_for_responder_ms = 10_000;
    })
    .await;
    fixture.members(Vec::new());
    let waiting = fixture
        .dispatcher()
        .dispatch(&fixture.call().await)
        .await
        .expect("the Broadcast waits");
    assert!(matches!(waiting, Dispatched::Waiting { .. }), "{waiting:?}");
    let entry = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
        .expect("a waiting call has a Wait entry")
        .0;
    fixture.backend.take_calls();
    (fixture, entry)
}

async fn ended_incomplete_with_no_attempt(fixture: &Fixture) {
    let record = fixture.record().await;
    assert_eq!(
        (
            record.state,
            record
                .outcome
                .map(|outcome| (outcome.code(), outcome.attempts))
        ),
        (CallState::Completed, Some((OutcomeCode::Incomplete, 0)))
    );
}

#[tokio::test]
async fn a_wait_the_reaper_finds_a_quorum_the_live_groups_cannot_reach_for_ends_incomplete_at_once()
{
    for (votes, live) in [(2, 1), (3, 1), (3, 2)] {
        let (fixture, entry) = waiting_quorum(votes).await;
        fixture.members(live_groups(live));

        let dispatched = fixture
            .dispatcher()
            .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
            .await
            .expect("the wait is handled");

        assert_eq!(
            dispatched,
            Dispatched::Failed(PreClaimOutcome::Incomplete),
            "a quorum of {votes} and {live} live groups"
        );
        assert_eq!(
            writes(&fixture),
            vec![FakeCall::Resolve(incomplete_at_once(&fixture))],
            "only the failure is sent: nothing is dispatched and the wait is not rescheduled"
        );
        ended_incomplete_with_no_attempt(&fixture).await;
    }
}

#[tokio::test]
async fn a_wake_that_finds_a_quorum_the_live_groups_cannot_reach_for_ends_the_waiting_call_incomplete_at_once()
 {
    for (votes, live) in [(2, 1), (3, 1), (3, 2)] {
        let (fixture, _entry) = waiting_quorum(votes).await;
        fixture.members(live_groups(live));

        let woken = fixture
            .dispatcher()
            .dispatch_waiting(&op(CREATE))
            .await
            .expect("the wake goes on");

        assert_eq!(
            woken,
            vec![Dispatched::Failed(PreClaimOutcome::Incomplete)],
            "a quorum of {votes} and {live} live groups"
        );
        ended_incomplete_with_no_attempt(&fixture).await;
    }
}

#[tokio::test]
async fn a_waiting_quorum_with_no_live_group_keeps_waiting() {
    let (fixture, entry) = waiting_quorum(3).await;
    let until = Ts::try_from(fixture.admitted_at().await + WAITING_QUORUM_WAIT_MICROS)
        .expect("a valid instant");

    let dispatched = fixture
        .dispatcher()
        .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the wait is handled");

    assert_eq!(dispatched, Dispatched::Waiting { until });
    assert_eq!(fixture.record().await.state, CallState::Waiting);
    assert!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(fixture.call_id))
            .is_some(),
        "the wait is still scheduled"
    );
}

#[tokio::test]
async fn a_failure_the_backend_answers_stale_leaves_the_waiting_call_rescheduled() {
    let (fixture, entry) = waiting_quorum(3).await;
    fixture.members(live_groups(1));
    fixture.local.advance(Duration::from_secs(31)).unwrap();
    let until = Ts::try_from(fixture.admitted_at().await + WAITING_QUORUM_WAIT_MICROS)
        .expect("a valid instant");
    let now = Ts::try_from(fixture.time.now().unix_micros()).expect("a valid instant");
    let recheck_at = until.min(
        Ts::try_from(
            now.unix_micros()
                + i64::try_from(
                    config()
                        .housekeeping
                        .wait_recheck_interval
                        .as_duration()
                        .as_micros(),
                )
                .expect("a small duration"),
        )
        .expect("a valid instant"),
    );

    let dispatched = fixture
        .dispatcher()
        .wait_due(&entry, &crate::test_backend::unclaimed(), fixture.call_id)
        .await
        .expect("the wait is handled");

    assert_eq!(
        dispatched,
        Dispatched::Waiting { until },
        "the node's clock is past the deadline and the Backend's is not: nothing ends"
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Wait {
            call_id: fixture.call_id,
            until,
            recheck_at: Some(recheck_at),
        })
    );
    assert_eq!(fixture.record().await.state, CallState::Waiting);
}

mod arming {
    use super::*;
    use crate::dispatch::retry_timers::{ArmedRetry, retry_timers};

    #[tokio::test]
    async fn the_queue_expiry_of_a_branch_the_policy_retries_arms_the_timer_of_that_branch() {
        let fixture = admitted(|policy| {
            retrying(2, &[RetryOn::NoResponders])(policy);
        })
        .await;
        fixture.members(vec![member("eu", 1), member("us", 1)]);
        fixture
            .dispatcher()
            .dispatch(&fixture.call().await)
            .await
            .expect("the Broadcast is dispatched");
        fixture.members(vec![member("us", 1)]);
        let queued = AttemptRef {
            call_id: fixture.call_id,
            branch: Branch::Group(name("eu")),
            attempt: AttemptNumber::FIRST,
        };
        let entry = fixture
            .backend
            .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(queued.clone()))
            .expect("the branch has a Queue entry")
            .0;
        let retry_at = Ts::try_from(fixture.backend.now_micros() + 1_000_000)
            .expect("the test instant is valid");
        let (retries, mut queue) = retry_timers();

        let expired = expire_unclaimed(
            &fixture.backend,
            &entry,
            &crate::test_backend::unclaimed(),
            &queued,
            &BackoffDraw::UNIFORM,
            &crate::test_support::reselecting_the_first(),
            &retries,
        )
        .await
        .expect("the expiry is handled");

        assert_eq!(expired, QueueExpiry::Retried(PreClaimOutcome::NoResponders));
        let trace =
            crate::test_support::trace_of_the_sample_call(&fixture.backend, fixture.call_id).await;
        assert_eq!(
            queue.armed_so_far(),
            vec![ArmedRetry {
                call_id: fixture.call_id,
                branch: Branch::Group(name("eu")),
                attempt: AttemptNumber::try_from(2)
                    .expect("the retry of the first attempt is the second"),
                at: retry_at,
                trace: Some(trace),
            }]
        );
    }
}
