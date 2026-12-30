use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, Channel, Event, ExpiryId, ExpiryKind, ExpirySubject, WAIT_BATCH_BOUND, WaitAnswer,
};
use ostrel_backend::{Backend, ManualClock};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::Ts;

use futures_util::FutureExt;

use super::super::mod_test::{
    Fixture, dispatchable, dispatcher, first, fixture_with_clocks, group, housekeeping,
};
use super::super::{DispatchableCall, Dispatched, Waiters};
use super::{Held, SERVING_CONCURRENCY};
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{asking_node, backend_clock, local_clock, logging};

const PATIENT: &str = "acme.orders.v1.Orders/Patient";
const OTHER_PATIENT: &str = "acme.orders.v1.Orders/PatientRetrying";
const WAIT: Duration = Duration::from_secs(5);
const ROOM: usize = 16;
const ONE_MILLISECOND: Duration = Duration::from_millis(1);

async fn patient() -> (Fixture, Arc<ManualClock>) {
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(PATIENT, local_clock(), Arc::clone(&backend_time)).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, Vec::new());
    (fixture, backend_time)
}

fn after(at: Ts, by: Duration) -> Ts {
    Ts::try_from(at.unix_micros() + i64::try_from(by.as_micros()).expect("a small duration"))
        .expect("the test instant is valid")
}

fn now(fixture: &Fixture) -> Ts {
    Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid")
}

fn wait_until(fixture: &Fixture) -> Ts {
    after(fixture.admitted.admitted_at, WAIT)
}

fn interval() -> Duration {
    housekeeping().wait_recheck_interval.as_duration()
}

fn wait_entry(fixture: &Fixture) -> Option<(ExpiryId, Ts)> {
    fixture.backend.expiry_entry(
        ExpiryKind::Wait,
        &ExpirySubject::Call(fixture.admitted.call_id),
    )
}

fn entry_due(fixture: &Fixture) -> Ts {
    wait_entry(fixture)
        .expect("a waiting call has a Wait entry")
        .1
}

fn serve_group(fixture: &Fixture) {
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
}

async fn hold(fixture: &Fixture, waiters: &Waiters) -> Dispatched {
    dispatcher(fixture, first())
        .holding(waiters)
        .dispatch(&dispatchable(fixture))
        .await
        .expect("the call waits")
}

async fn another_admitted_call(fixture: &Fixture) -> CallId {
    let mut call = fixture
        .backend
        .admitted_call(&fixture.admitted.call_id)
        .expect("the fixture's call was admitted");
    call.call_id = CallId::generate();
    call.record.call_id = call.call_id.to_string();
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the copy is admitted");
    call.call_id
}

#[tokio::test]
async fn an_at_most_once_call_a_waiter_holds_has_a_lease_of_two_recheck_intervals() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);

    let dispatched = hold(&fixture, &waiters).await;

    assert_eq!(
        dispatched,
        Dispatched::Waiting {
            until: wait_until(&fixture)
        }
    );
    assert_eq!(
        entry_due(&fixture),
        after(now(&fixture), interval() * 2).min(wait_until(&fixture))
    );
    assert!(waiters.holds(&fixture.admitted.call_id));
    assert_eq!(waiters.len(), 1);
}

#[tokio::test]
async fn the_lease_of_a_waiter_never_outlasts_the_end_of_the_wait() {
    let (fixture, backend_time) = patient().await;
    backend_time.advance(Duration::from_secs(2)).unwrap();
    fixture.local.advance(Duration::from_secs(2)).unwrap();
    let waiters = Waiters::new(ROOM);

    hold(&fixture, &waiters).await;

    assert_eq!(entry_due(&fixture), wait_until(&fixture));
    assert!(waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_node_with_no_room_for_a_waiter_leaves_the_call_to_the_reaper_with_the_interval_entry() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(0);

    let dispatched = hold(&fixture, &waiters).await;

    assert_eq!(
        dispatched,
        Dispatched::Waiting {
            until: wait_until(&fixture)
        }
    );
    assert_eq!(entry_due(&fixture), after(now(&fixture), interval()));
    assert!(!waiters.holds(&fixture.admitted.call_id));
    assert_eq!(waiters.len(), 0);
}

#[tokio::test]
async fn a_node_holds_waiters_up_to_its_cap_and_the_call_beyond_it_waits_for_the_reaper() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(1);
    hold(&fixture, &waiters).await;
    let beyond = another_admitted_call(&fixture).await;
    let record = fixture
        .backend
        .call(&beyond)
        .await
        .expect("the Backend answers")
        .expect("the copy has a record");
    let beyond_call = DispatchableCall::of_record(beyond, &record).expect("the copy dispatches");

    let dispatched = dispatcher(&fixture, first())
        .holding(&waiters)
        .dispatch(&beyond_call)
        .await
        .expect("the call beyond the cap waits");

    assert_eq!(
        dispatched,
        Dispatched::Waiting {
            until: wait_until(&fixture)
        }
    );
    assert_eq!(waiters.len(), 1);
    assert!(waiters.holds(&fixture.admitted.call_id));
    assert!(!waiters.holds(&beyond));
    assert_eq!(
        fixture.backend.state_of(&beyond),
        Some(CallState::Waiting),
        "a call beyond the cap is not refused"
    );
}

#[tokio::test]
async fn a_dispatcher_that_holds_no_waiters_waits_as_the_reaper_does() {
    let (fixture, _) = patient().await;

    dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call waits");

    assert_eq!(entry_due(&fixture), after(now(&fixture), interval()));
}

#[tokio::test]
async fn a_wait_the_backend_answers_stale_holds_no_waiter() {
    let (fixture, _) = patient().await;
    serve_group(&fixture);
    dispatcher(&fixture, first())
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("another node dispatches the call");
    fixture
        .backend
        .set_members(&fixture.admitted.op, Vec::new());
    let waiters = Waiters::new(ROOM);

    let dispatched = hold(&fixture, &waiters).await;

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(waiters.len(), 0);
}

#[tokio::test]
async fn a_group_that_appears_between_the_wait_and_the_hold_dispatches_the_call_at_once() {
    let (fixture, _) = patient().await;
    fixture
        .backend
        .script_members([Vec::new(), vec![group("eu", 1, 4)]]);
    let waiters = Waiters::new(ROOM);

    let dispatched = hold(&fixture, &waiters).await;

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.to_string() == "eu"),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_membership_change_of_the_op_dispatches_the_calls_its_waiters_hold() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(wait_entry(&fixture), None);
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_membership_change_that_leaves_no_usable_group_keeps_the_waiter_and_the_wait() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    let lease = entry_due(&fixture);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
    assert_eq!(entry_due(&fixture), lease);
    assert!(waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_membership_change_of_another_op_leaves_the_waiters_of_this_one_alone() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);
    let other: OpId = "acme.orders.v1.Orders/Create"
        .parse()
        .expect("the op id is valid");
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&other)
        .await;

    assert_eq!(fixture.backend.take_calls(), Vec::new());
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
    assert!(waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_waiter_of_a_call_that_moved_on_is_released_and_nothing_is_written() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);
    dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("another node dispatches the call");
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Members {
                op: fixture.admitted.op.clone(),
                asker: asking_node()
            },
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            }
        ],
        "the membership is read once for the op, then the call: no dispatch and no write"
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_dispatch_the_backend_answers_stale_because_another_node_won_releases_the_waiter() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);
    fixture.backend.script_dispatches([TransitionReply::Stale]);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    assert!(!waiters.holds(&fixture.admitted.call_id));
}

/// Waits, for a bounded number of turns, until the Backend has been asked to dispatch `call_id`.
async fn until_dispatch_asked(fixture: &Fixture, call_id: CallId) -> bool {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        let asked = fixture.backend.take_calls();
        if asked.iter().any(
            |call| matches!(call, FakeCall::Dispatch { call_id: dispatching, .. } if *dispatching == call_id),
        ) {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

/// A waiter's wake and the registration wake of another node both read the call waiting, then both dispatch it,
/// the one `first` names reaching the Backend first. Answers what the registration wake returned, and the waiters.
async fn a_waiter_and_a_registration_wake_race(
    fixture: &Fixture,
    waiters: &Waiters,
    waiter_first: bool,
) -> Vec<Dispatched> {
    let waiter_read = fixture.backend.hold_next_call_read();
    let wake_read = fixture.backend.hold_next_call_read();
    let waiter_node = dispatcher(fixture, first()).holding(waiters);
    let registering_node = dispatcher(fixture, first());
    let call_id = fixture.admitted.call_id;

    let ((), woken, dispatched) = tokio::join!(
        waiter_node.membership_changed(&fixture.admitted.op),
        async {
            registering_node
                .dispatch_waiting(&fixture.admitted.op)
                .await
                .expect("the registration wake lists the waiting calls")
        },
        async {
            waiter_read.entered().await;
            wake_read.entered().await;
            let (winner, loser) = if waiter_first {
                (&waiter_read, &wake_read)
            } else {
                (&wake_read, &waiter_read)
            };
            winner.release();
            let dispatched = until_dispatch_asked(fixture, call_id).await;
            loser.release();
            dispatched
        }
    );

    assert!(dispatched, "the first dispatch reached the Backend");
    woken
}

#[tokio::test]
async fn a_waiter_that_dispatches_first_wins_and_the_registration_wake_is_answered_stale() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);

    let woken = a_waiter_and_a_registration_wake_race(&fixture, &waiters, true).await;

    assert_eq!(woken, vec![Dispatched::Stale]);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_registration_wake_that_dispatches_first_wins_and_the_waiter_is_answered_stale_and_released()
 {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);

    let woken = a_waiter_and_a_registration_wake_race(&fixture, &waiters, false).await;

    assert!(
        matches!(woken.as_slice(), [Dispatched::Queued { group, .. }] if group.to_string() == "eu"),
        "{woken:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_waiter_whose_wake_fails_stays_held_and_the_next_wake_serves_it() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);
    fixture.backend.fail(FailingMethod::Members, 1);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    assert!(waiters.holds(&fixture.admitted.call_id));
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn the_renewal_moves_the_lease_of_every_waiter_to_two_recheck_intervals_from_now() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    backend_time.advance(Duration::from_secs(1)).unwrap();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert_eq!(
        entry_due(&fixture),
        after(now(&fixture), interval() * 2).min(wait_until(&fixture))
    );
    assert!(waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn the_renewal_dispatches_a_call_whose_group_came_without_any_notification() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    serve_group(&fixture);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn the_renewal_lets_go_of_a_waiter_whose_wait_is_over_and_leaves_the_end_to_the_reaper() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    let lease = entry_due(&fixture);
    backend_time.set(wait_until(&fixture)).unwrap();
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert!(!waiters.holds(&fixture.admitted.call_id));
    assert_eq!(entry_due(&fixture), lease);
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Wait { .. } | FakeCall::Dispatch { .. }))
    );
}

#[tokio::test]
async fn a_renewal_the_backend_answers_stale_releases_the_waiter_and_leaves_the_entry_as_it_is() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    let lease = entry_due(&fixture);
    backend_time.advance(Duration::from_secs(1)).unwrap();
    fixture.backend.script_waits([TransitionReply::Stale]);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert!(!waiters.holds(&fixture.admitted.call_id));
    assert_eq!(
        entry_due(&fixture),
        lease,
        "the stale renewal moved nothing"
    );
}

#[tokio::test]
async fn a_renewal_the_backend_does_not_receive_keeps_the_waiter_for_the_next_pass() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    backend_time.advance(Duration::from_secs(1)).unwrap();
    fixture.backend.script_waits([TransitionReply::NotExecuted]);
    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;
    let kept = waiters.holds(&fixture.admitted.call_id);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert!(kept, "the lost renewal released nothing");
    assert_eq!(
        entry_due(&fixture),
        after(now(&fixture), interval() * 2).min(wait_until(&fixture)),
        "the next pass renewed the lease"
    );
}

const YIELDS_BEFORE_GIVING_UP: usize = 10_000;

/// Runs `serve` beside `scenario`, which answers whether it saw what it waited for within a bounded number of
/// turns of the runtime.
async fn serving<F: Future<Output = bool>>(
    fixture: &Fixture,
    waiters: &Waiters,
    notified: bool,
    scenario: F,
) -> bool {
    let dispatcher = dispatcher(fixture, first()).holding(waiters);
    tokio::select! {
        () = dispatcher.serve(notified) => false,
        seen = scenario => seen,
    }
}

async fn until_state(fixture: &Fixture, wanted: CallState) -> bool {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        if fixture.backend.state_of(&fixture.admitted.call_id) == Some(wanted) {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

/// Waits, for a bounded number of turns, until the node's clock has `sleepers` waiters: the serving loop is
/// between two passes, waiting for the next one.
async fn until_sleeping(fixture: &Fixture, sleepers: usize) {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        if fixture.local.sleepers() == sleepers {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the waiters never had {sleepers} sleepers on the node's clock");
}

/// Moves the node's clock and Backend time on together. The clock ends the sleepers it reaches in the move
/// itself, so a sleeper counted right after a move was not reached by it.
fn move_on(fixture: &Fixture, backend_time: &ManualClock, by: Duration) {
    fixture
        .local
        .advance(by)
        .expect("the test clock stays in range");
    backend_time
        .advance(by)
        .expect("the test clock stays in range");
}

async fn until_subscribed(fixture: &Fixture) -> bool {
    let mut seen = Vec::new();
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        seen.extend(fixture.backend.take_calls());
        if seen
            .iter()
            .any(|call| matches!(call, FakeCall::Subscribe(channels) if channels == &[Channel::Membership]))
        {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

#[tokio::test(start_paused = true)]
async fn a_membership_notification_dispatches_the_calls_the_waiters_hold_before_any_recheck_interval()
 {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;

    let dispatched = serving(&fixture, &waiters, true, async {
        if !until_subscribed(&fixture).await {
            return false;
        }
        serve_group(&fixture);
        fixture
            .backend
            .notify(
                Channel::Membership,
                Event::MembershipChanged {
                    op: fixture.admitted.op.clone(),
                },
            )
            .await
            .expect("the fake carries the notification");
        until_state(&fixture, CallState::Queued).await
    })
    .await;

    assert!(dispatched, "the notification dispatched the waiting call");
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[cfg(feature = "test-clock")]
#[tokio::test(start_paused = true)]
async fn each_membership_notification_the_waiters_finished_is_counted_under_its_op_even_where_no_call_waits_for_it()
 {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    let other = fixture.admitted.op.clone();
    let name = format!("{}:{other}", crate::armed_waits::MEMBERSHIP_HANDLED_KIND);

    let counted = serving(&fixture, &waiters, true, async {
        if !until_subscribed(&fixture).await {
            return false;
        }
        for _ in 0..2 {
            fixture
                .backend
                .notify(
                    Channel::Membership,
                    Event::MembershipChanged { op: other.clone() },
                )
                .await
                .expect("the fake carries the notification");
        }
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            let counted = crate::armed_waits::Waits::process()
                .tallies()
                .get(&name)
                .copied();
            if counted == Some(2) {
                return true;
            }
            tokio::task::yield_now().await;
        }
        false
    })
    .await;

    assert!(counted, "two notifications handled, each counted once");
}

/// Waits, for a bounded number of turns, until the Backend has been asked `wanted` times for what `counts`
/// recognises, over everything it was asked since `seen` was last read.
async fn until_asked(
    fixture: &Fixture,
    seen: &mut Vec<FakeCall>,
    counts: fn(&FakeCall) -> bool,
    wanted: usize,
) -> bool {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        seen.extend(fixture.backend.take_calls());
        if count(seen, counts) >= wanted {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

#[tokio::test(start_paused = true)]
async fn a_node_that_is_not_notified_polls_its_waiters_at_each_recheck_interval_and_not_before() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.take_calls();

    let seen_in_order = serving(&fixture, &waiters, false, async {
        let mut seen = Vec::new();
        let renewal: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Wait { .. });
        if !until_asked(&fixture, &mut seen, renewal, 1).await {
            return false;
        }
        serve_group(&fixture);
        until_sleeping(&fixture, 1).await;
        let waiting_after_the_first_pass =
            fixture.backend.state_of(&fixture.admitted.call_id) == Some(CallState::Waiting);
        move_on(
            &fixture,
            &backend_time,
            interval().saturating_sub(ONE_MILLISECOND),
        );
        let still_sleeping_before_the_interval = fixture.local.sleepers() == 1;
        move_on(&fixture, &backend_time, ONE_MILLISECOND);
        let queued_by_the_second_pass = until_state(&fixture, CallState::Queued).await;
        waiting_after_the_first_pass
            && still_sleeping_before_the_interval
            && queued_by_the_second_pass
    })
    .await;

    assert!(
        seen_in_order,
        "the pass at the start did not serve a group that came after it, and the pass one interval later did"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_is_not_notified_polls_again_at_the_next_interval_when_the_first_found_no_group()
 {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.take_calls();

    let polled = serving(&fixture, &waiters, false, async {
        let mut seen = Vec::new();
        let renewal: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Wait { .. });
        if !until_asked(&fixture, &mut seen, renewal, 1).await {
            return false;
        }
        until_sleeping(&fixture, 1).await;
        move_on(&fixture, &backend_time, interval());
        if !until_asked(&fixture, &mut seen, renewal, 2).await {
            return false;
        }
        let still_waiting =
            fixture.backend.state_of(&fixture.admitted.call_id) == Some(CallState::Waiting);
        serve_group(&fixture);
        until_sleeping(&fixture, 1).await;
        move_on(&fixture, &backend_time, interval());
        still_waiting && until_state(&fixture, CallState::Queued).await
    })
    .await;

    assert!(
        polled,
        "two passes in a row found no group and kept the waiter; the third served the group that came"
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_refused_is_made_again_at_the_next_pass() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.fail(FailingMethod::Subscribe, 1);
    fixture.backend.take_calls();

    let served = serving(&fixture, &waiters, true, async {
        let mut seen = Vec::new();
        let subscription: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Subscribe(_));
        if !until_asked(&fixture, &mut seen, subscription, 1).await {
            return false;
        }
        until_sleeping(&fixture, 1).await;
        move_on(&fixture, &backend_time, interval());
        if !until_asked(&fixture, &mut seen, subscription, 2).await {
            return false;
        }
        serve_group(&fixture);
        fixture
            .backend
            .notify(
                Channel::Membership,
                Event::MembershipChanged {
                    op: fixture.admitted.op.clone(),
                },
            )
            .await
            .expect("the fake carries the notification");
        until_state(&fixture, CallState::Queued).await
    })
    .await;

    assert!(
        served,
        "the refused subscription was made again at the next pass and its notification dispatched the call"
    );
}

/// Waits, for a bounded number of turns, until the serving loop let go of the streams that were ended: it saw
/// their end.
async fn until_ended_streams_are_let_go(fixture: &Fixture) -> bool {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        if fixture.backend.ended_streams_held() == 0 {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

#[tokio::test(start_paused = true)]
async fn a_subscription_whose_end_was_seen_is_made_again_at_the_next_pass() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.take_calls();

    let made_again = serving(&fixture, &waiters, true, async {
        let mut seen = Vec::new();
        let subscription: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Subscribe(_));
        if !until_asked(&fixture, &mut seen, subscription, 1).await {
            return false;
        }
        until_sleeping(&fixture, 1).await;
        fixture.backend.end_subscriptions();
        if !until_ended_streams_are_let_go(&fixture).await {
            return false;
        }
        move_on(&fixture, &backend_time, interval());
        until_asked(&fixture, &mut seen, subscription, 2).await
    })
    .await;

    assert!(
        made_again,
        "a second subscription was made after the first ended and its end was seen"
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_that_ended_unseen_when_the_pass_is_due_is_made_again_by_that_pass() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.take_calls();

    let made_again = serving(&fixture, &waiters, true, async {
        let mut seen = Vec::new();
        let subscription: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Subscribe(_));
        if !until_asked(&fixture, &mut seen, subscription, 1).await {
            return false;
        }
        until_sleeping(&fixture, 1).await;
        fixture.backend.end_subscriptions_unannounced();
        move_on(&fixture, &backend_time, interval());
        until_asked(&fixture, &mut seen, subscription, 2).await
    })
    .await;

    assert!(
        made_again,
        "the pass that came with the end of the stream made the subscription again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_that_is_not_notified_subscribes_to_nothing() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.take_calls();

    serving(&fixture, &waiters, false, async {
        tokio::task::yield_now().await;
        true
    })
    .await;

    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Subscribe(_)))
    );
}

/// A copy of the fixture's call that is admitted as a call of `op`.
async fn another_admitted_call_of(fixture: &Fixture, op_text: &str) -> CallId {
    let mut call = fixture
        .backend
        .admitted_call(&fixture.admitted.call_id)
        .expect("the fixture's call was admitted");
    call.call_id = CallId::generate();
    call.record.call_id = call.call_id.to_string();
    call.op = op_text.parse().expect("the op id is valid");
    call.record.op_id = op_text.to_owned();
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the copy is admitted");
    call.call_id
}

/// Makes the admitted call wait, held by `waiters`.
async fn hold_call(fixture: &Fixture, waiters: &Waiters, call_id: CallId) {
    let record = fixture
        .backend
        .call(&call_id)
        .await
        .expect("the Backend answers")
        .expect("the call has a record");
    let call = DispatchableCall::of_record(call_id, &record).expect("the call dispatches");
    let dispatched = dispatcher(fixture, first())
        .holding(waiters)
        .dispatch(&call)
        .await
        .expect("the call waits");
    assert!(
        matches!(dispatched, Dispatched::Waiting { .. }),
        "{dispatched:?}"
    );
}

fn count(calls: &[FakeCall], wanted: fn(&FakeCall) -> bool) -> usize {
    calls.iter().filter(|call| wanted(call)).count()
}

/// Three waiters of one op and two of another, none of them with a usable group.
async fn five_waiters_of_two_ops() -> (Fixture, Waiters, OpId) {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    let other: OpId = OTHER_PATIENT.parse().expect("the op id is valid");
    fixture.backend.set_members(&other, Vec::new());
    hold(&fixture, &waiters).await;
    for _ in 0..2 {
        let call_id = another_admitted_call(&fixture).await;
        hold_call(&fixture, &waiters, call_id).await;
    }
    for _ in 0..2 {
        let call_id = another_admitted_call_of(&fixture, OTHER_PATIENT).await;
        hold_call(&fixture, &waiters, call_id).await;
    }
    assert_eq!(waiters.len(), 5);
    (fixture, waiters, other)
}

#[tokio::test]
async fn a_pass_reads_the_time_once_and_the_membership_of_each_op_once() {
    let (fixture, waiters, other) = Box::pin(five_waiters_of_two_ops()).await;
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    let calls = fixture.backend.take_calls();
    assert_eq!(
        count(&calls, |call| matches!(call, FakeCall::Now)),
        1,
        "{calls:?}"
    );
    let mut ops_read: Vec<OpId> = calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::Members { op, .. } = call {
                Some(op.clone())
            } else {
                None
            }
        })
        .collect();
    ops_read.sort();
    let mut ops_held = vec![fixture.admitted.op.clone(), other];
    ops_held.sort();
    assert_eq!(ops_read, ops_held, "{calls:?}");
    assert_eq!(
        count(&calls, |call| matches!(call, FakeCall::Call { .. })),
        5,
        "each waiter's call is read once: {calls:?}"
    );
    assert_eq!(
        count(&calls, |call| matches!(call, FakeCall::Wait { .. })),
        5,
        "each waiter's lease is renewed once: {calls:?}"
    );
}

#[tokio::test]
async fn a_wake_of_an_op_reads_its_membership_once_whatever_the_number_of_its_waiters() {
    let (fixture, waiters, _) = Box::pin(five_waiters_of_two_ops()).await;
    serve_group(&fixture);
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .membership_changed(&fixture.admitted.op)
        .await;

    let calls = fixture.backend.take_calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| **call
                == FakeCall::Members {
                    op: fixture.admitted.op.clone(),
                    asker: asking_node()
                })
            .count(),
        1,
        "{calls:?}"
    );
    assert_eq!(
        count(&calls, |call| matches!(call, FakeCall::Dispatch { .. })),
        3,
        "the three waiters of the op are dispatched, the two of the other op are not: {calls:?}"
    );
    assert_eq!(waiters.len(), 2);
}

#[tokio::test]
async fn a_pass_does_not_wait_for_one_waiters_read_before_it_renews_the_others() {
    let (fixture, waiters, _) = Box::pin(five_waiters_of_two_ops()).await;
    let gate = fixture.backend.hold_next_call_read();
    fixture.backend.take_calls();
    let dispatcher = dispatcher(&fixture, first()).holding(&waiters);

    let ((), renewed_meanwhile) = tokio::join!(dispatcher.renew_waiters(), async {
        gate.entered().await;
        let mut seen = Vec::new();
        let mut renewed = false;
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            seen.extend(fixture.backend.take_calls());
            if count(&seen, |call| matches!(call, FakeCall::Wait { .. })) >= 4 {
                renewed = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        gate.release();
        renewed
    });

    assert!(
        renewed_meanwhile,
        "the four waiters whose reads were not held were renewed while one read was held"
    );
}

#[tokio::test(start_paused = true)]
async fn a_membership_notification_is_served_while_a_pass_is_still_running() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    let second = another_admitted_call(&fixture).await;
    hold(&fixture, &waiters).await;
    hold_call(&fixture, &waiters, second).await;
    let gate = fixture.backend.hold_next_call_read();

    let served = serving(&fixture, &waiters, true, async {
        gate.entered().await;
        if !until_subscribed(&fixture).await {
            return false;
        }
        serve_group(&fixture);
        fixture
            .backend
            .notify(
                Channel::Membership,
                Event::MembershipChanged {
                    op: fixture.admitted.op.clone(),
                },
            )
            .await
            .expect("the fake carries the notification");
        let first_queued = until_state(&fixture, CallState::Queued).await;
        let second_queued = fixture.backend.state_of(&second) == Some(CallState::Queued);
        gate.release();
        first_queued && second_queued
    })
    .await;

    assert!(
        served,
        "both waiting calls were dispatched while one read of the pass was still held"
    );
}

#[tokio::test]
async fn two_admissions_that_find_one_place_left_do_not_both_write_the_two_interval_entry() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(1);
    let second = another_admitted_call(&fixture).await;
    let first_gate = fixture.backend.hold_next_wait();
    let second_gate = fixture.backend.hold_next_wait();
    let record = fixture
        .backend
        .call(&second)
        .await
        .expect("the Backend answers")
        .expect("the copy has a record");
    let second_call = DispatchableCall::of_record(second, &record).expect("the copy dispatches");
    let first_call = dispatchable(&fixture);
    let first_node = dispatcher(&fixture, first()).holding(&waiters);
    let second_node = dispatcher(&fixture, first()).holding(&waiters);

    let (_, _, ()) = tokio::join!(
        first_node.dispatch(&first_call),
        second_node.dispatch(&second_call),
        async {
            first_gate.entered().await;
            second_gate.entered().await;
            first_gate.release();
            second_gate.release();
        }
    );

    let mut entries = Vec::new();
    for call_id in [fixture.admitted.call_id, second] {
        let due = fixture
            .backend
            .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(call_id))
            .expect("a waiting call has a Wait entry")
            .1;
        entries.push((waiters.holds(&call_id), due));
    }
    entries.sort();
    let at = now(&fixture);
    assert_eq!(
        entries,
        vec![
            (false, after(at, interval())),
            (true, after(at, interval() * 2).min(wait_until(&fixture)))
        ],
        "the call that has the one place is leased two intervals, the other is left to the reaper at one"
    );
}

/// The longest a gate of the test waits for the pass to reach it before the test fails, saying so.
const GATE_BOUND: Duration = Duration::from_secs(30);

#[tokio::test]
async fn a_pass_serves_no_more_waiters_at_once_than_its_bound() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(SERVING_CONCURRENCY + 1);
    hold(&fixture, &waiters).await;
    for _ in 0..SERVING_CONCURRENCY {
        let call_id = another_admitted_call(&fixture).await;
        hold_call(&fixture, &waiters, call_id).await;
    }
    let gates: Vec<_> = (0..=SERVING_CONCURRENCY)
        .map(|_| fixture.backend.hold_next_call_read())
        .collect();
    let dispatcher = dispatcher(&fixture, first()).holding(&waiters);

    let ((), (started, early, late)) = tokio::join!(dispatcher.renew_waiters(), async {
        let mut started = 0;
        for gate in &gates[..SERVING_CONCURRENCY] {
            if tokio::time::timeout(GATE_BOUND, gate.entered())
                .await
                .is_err()
            {
                break;
            }
            started += 1;
        }
        let early = gates[SERVING_CONCURRENCY]
            .entered()
            .now_or_never()
            .is_some();
        gates[0].release();
        let late = tokio::time::timeout(GATE_BOUND, gates[SERVING_CONCURRENCY].entered())
            .await
            .is_ok();
        for gate in &gates {
            gate.release();
        }
        (started, early, late)
    });

    assert_eq!(
        (started, early, late),
        (SERVING_CONCURRENCY, false, true),
        "the bound's worth of reads start together, and the next one starts when one of them ends"
    );
}

/// Seeds `count` leased waiters of the fixture's op, which the node holds without the calls having been admitted.
fn seed_leased_waiters(fixture: &Fixture, waiters: &Waiters, count: usize) {
    let log_context = dispatchable(fixture).log_context();
    let mut places = waiters.places();
    for _ in 0..count {
        places.held.insert(
            CallId::generate(),
            Held {
                op: fixture.admitted.op.clone(),
                until: wait_until(fixture),
                leased: true,
                log_context: log_context.clone(),
            },
        );
    }
}

#[tokio::test]
async fn a_pass_has_at_most_twice_the_serving_bound_of_backend_calls_in_flight_one_bound_per_lane()
{
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    let leased = SERVING_CONCURRENCY * WAIT_BATCH_BOUND + 1;
    seed_leased_waiters(&fixture, &waiters, leased);
    let reads: Vec<_> = (0..=SERVING_CONCURRENCY)
        .map(|_| fixture.backend.hold_next_call_read())
        .collect();
    let renewals: Vec<_> = (0..=SERVING_CONCURRENCY)
        .map(|_| fixture.backend.hold_next_wait())
        .collect();
    let dispatcher = dispatcher(&fixture, first()).holding(&waiters);

    let ((), (reading, renewing, over_the_bound)) =
        tokio::join!(dispatcher.renew_waiters(), async {
            let mut reading = 0;
            let mut renewing = 0;
            for gate in &reads[..SERVING_CONCURRENCY] {
                if tokio::time::timeout(GATE_BOUND, gate.entered())
                    .await
                    .is_err()
                {
                    break;
                }
                reading += 1;
            }
            for gate in &renewals[..SERVING_CONCURRENCY] {
                if tokio::time::timeout(GATE_BOUND, gate.entered())
                    .await
                    .is_err()
                {
                    break;
                }
                renewing += 1;
            }
            let over_the_bound = (
                reads[SERVING_CONCURRENCY]
                    .entered()
                    .now_or_never()
                    .is_some(),
                renewals[SERVING_CONCURRENCY]
                    .entered()
                    .now_or_never()
                    .is_some(),
            );
            for gate in reads.iter().chain(&renewals) {
                gate.release();
            }
            (reading, renewing, over_the_bound)
        });

    assert_eq!(
        (reading, renewing, over_the_bound),
        (SERVING_CONCURRENCY, SERVING_CONCURRENCY, (false, false)),
        "each lane has its bound's worth of calls in flight and no more, so a pass has twice the bound"
    );
}

#[tokio::test]
async fn a_group_whose_notification_is_served_while_the_wait_is_in_flight_still_dispatches_the_call()
 {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    let in_flight = fixture.backend.hold_next_wait();
    let admitting_node = dispatcher(&fixture, first()).holding(&waiters);
    let notified_node = dispatcher(&fixture, first()).holding(&waiters);

    let (dispatched, ()) = tokio::join!(
        async {
            admitting_node
                .dispatch(&dispatchable(&fixture))
                .await
                .expect("the call waits")
        },
        async {
            in_flight.entered().await;
            serve_group(&fixture);
            notified_node.membership_changed(&fixture.admitted.op).await;
            assert!(!waiters.holds(&fixture.admitted.call_id));
            in_flight.release();
        }
    );

    assert!(
        matches!(&dispatched, Dispatched::Queued { group, .. } if group.to_string() == "eu"),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test(start_paused = true)]
async fn passes_that_would_fall_past_the_largest_time_end_after_the_first_and_say_so_once() {
    let (logs, _logger) = logging();
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture
        .local
        .set(Ts::try_from(i64::MAX).expect("the largest time is a time"))
        .expect("the clock moves forward");
    fixture.backend.take_calls();

    let seen = serving(&fixture, &waiters, true, async {
        let mut seen = Vec::new();
        let renewal: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Wait { .. });
        let subscription: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Subscribe(_));
        if !until_asked(&fixture, &mut seen, renewal, 1).await
            || !until_asked(&fixture, &mut seen, subscription, 1).await
        {
            return false;
        }
        fixture
            .backend
            .notify(
                Channel::Membership,
                Event::MembershipChanged {
                    op: fixture.admitted.op.clone(),
                },
            )
            .await
            .expect("the fake carries the notification");
        let memberships: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Members { .. });
        if !until_asked(&fixture, &mut seen, memberships, 2).await {
            return false;
        }
        count(&seen, renewal) == 1 && fixture.local.sleepers() == 0
    })
    .await;

    assert!(
        seen,
        "one pass ran, a notification was read after it, and no second pass was asked for or waited for"
    );
    let said = logs.lines_with("the waiters stopped their passes");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("ERROR"), "{}", said[0]);
}

#[tokio::test(start_paused = true)]
async fn the_next_pass_is_due_an_interval_after_the_start_of_a_pass_and_not_after_its_end() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    let renewal_in_flight = fixture.backend.hold_next_wait();
    fixture.backend.take_calls();

    let passed_again = serving(&fixture, &waiters, false, async {
        let entered = tokio::time::timeout(Duration::from_secs(60), renewal_in_flight.entered());
        if entered.await.is_err() {
            return false;
        }
        move_on(&fixture, &backend_time, interval());
        renewal_in_flight.release();
        let mut seen = Vec::new();
        let renewal: fn(&FakeCall) -> bool = |call| matches!(call, FakeCall::Wait { .. });
        until_asked(&fixture, &mut seen, renewal, 2).await
    })
    .await;

    assert!(
        passed_again,
        "a pass that took a whole interval on the clock was followed at once by the pass that was due an interval after it started"
    );
}

const CALLS_TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";

fn the_call_is_in_a_trace(fixture: &mut Fixture) {
    fixture.admitted.log_trace = Some(crate::call_log::LogTrace {
        trace_id: crate::trace_context::TraceId::from_traceparent(&format!(
            "00-{CALLS_TRACE_ID}-b7ad6b7169203331-01"
        ))
        .expect("a trace id"),
        call_span: ostrel_backend::types::SpanId::from_nonzero(
            std::num::NonZeroU64::new(0xa1).expect("a span number"),
        ),
    });
}

#[tokio::test]
async fn a_waiter_that_cannot_read_the_membership_writes_its_line_in_the_trace_and_span_of_its_call()
 {
    let (logs, _guard) = logging();
    let (mut fixture, _) = patient().await;
    the_call_is_in_a_trace(&mut fixture);
    fixture.backend.fail_after(FailingMethod::Members, 1, 1);
    let waiters = Waiters::new(ROOM);

    hold(&fixture, &waiters).await;

    let lines = logs.lines_with("a waiter did not read the membership");
    assert_eq!(lines.len(), 1, "{lines:?}");
    for expected in [
        format!("trace_id={CALLS_TRACE_ID}"),
        "span_id=00000000000000a1".to_owned(),
        format!("call_id={}", fixture.admitted.call_id),
    ] {
        assert!(
            lines[0].contains(&expected),
            "{expected} is not in {}",
            lines[0]
        );
    }
}

#[tokio::test]
async fn a_waiter_of_a_call_with_no_trace_writes_its_line_with_neither_trace_id_nor_span_id() {
    let (logs, _guard) = logging();
    let (mut fixture, _) = patient().await;
    fixture.admitted.log_trace = None;
    fixture.backend.fail_after(FailingMethod::Members, 1, 1);
    let waiters = Waiters::new(ROOM);

    hold(&fixture, &waiters).await;

    let lines = logs.lines_with("a waiter did not read the membership");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(!lines[0].contains("trace_id"), "{}", lines[0]);
    assert!(!lines[0].contains("span_id"), "{}", lines[0]);
}

fn the_line_is_in_the_trace_and_span_of_the_call(line: &str, call_id: CallId) {
    for expected in [
        format!("trace_id={CALLS_TRACE_ID}"),
        "span_id=00000000000000a1".to_owned(),
        format!("call_id={call_id}"),
    ] {
        assert!(line.contains(&expected), "{expected} is not in {line}");
    }
}

#[tokio::test]
async fn a_waiter_that_cannot_dispatch_its_call_writes_its_line_in_the_trace_and_span_of_its_call()
{
    let (logs, _guard) = logging();
    let (mut fixture, _) = patient().await;
    the_call_is_in_a_trace(&mut fixture);
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.fail_after(FailingMethod::Call, 0, 1);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    let lines = logs.lines_with("a waiter did not dispatch its call");
    assert_eq!(lines.len(), 1, "{lines:?}");
    the_line_is_in_the_trace_and_span_of_the_call(&lines[0], fixture.admitted.call_id);
}

#[tokio::test]
async fn a_waiter_whose_lease_is_not_renewed_writes_its_line_in_the_trace_and_span_of_its_call() {
    let (logs, _guard) = logging();
    let (mut fixture, _) = patient().await;
    the_call_is_in_a_trace(&mut fixture);
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    fixture.backend.script_waits([TransitionReply::NotExecuted]);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    let lines = logs.lines_with("a waiter did not renew its lease");
    assert_eq!(lines.len(), 1, "{lines:?}");
    the_line_is_in_the_trace_and_span_of_the_call(&lines[0], fixture.admitted.call_id);
}

/// What a pass over `count` waiters of one op with no usable group sent to the Backend: the number of entries of
/// each `wait` request, largest first, and the calls the entries named.
async fn pass_over(count: usize) -> (Vec<usize>, Vec<CallId>, Vec<CallId>) {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(WAIT_BATCH_BOUND * 3);
    let mut held = Vec::new();
    for _ in 0..count {
        let call_id = another_admitted_call(&fixture).await;
        hold_call(&fixture, &waiters, call_id).await;
        held.push(call_id);
    }
    assert_eq!(waiters.len(), count);
    fixture.backend.take_calls();
    fixture.backend.take_wait_batches();

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    let mut batches = fixture.backend.take_wait_batches();
    batches.sort_unstable_by(|a, b| b.cmp(a));
    let calls = fixture.backend.take_calls();
    let mut renewed: Vec<CallId> = calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::Wait { call_id, .. } = call {
                Some(*call_id)
            } else {
                None
            }
        })
        .collect();
    renewed.sort();
    held.sort();
    (batches, renewed, held)
}

#[tokio::test]
async fn a_pass_over_two_bounds_and_one_waiters_sends_three_wait_requests_naming_each_waiter_once()
{
    let (batches, renewed, held) = Box::pin(pass_over(WAIT_BATCH_BOUND * 2 + 1)).await;

    assert_eq!(batches, vec![WAIT_BATCH_BOUND, WAIT_BATCH_BOUND, 1]);
    assert_eq!(renewed, held, "each waiter's lease is renewed once");
}

#[tokio::test]
async fn a_pass_over_exactly_the_bound_of_waiters_sends_one_wait_request() {
    let (batches, renewed, held) = Box::pin(pass_over(WAIT_BATCH_BOUND)).await;

    assert_eq!(batches, vec![WAIT_BATCH_BOUND]);
    assert_eq!(renewed, held);
}

#[tokio::test]
async fn a_pass_over_one_waiter_above_the_bound_sends_two_wait_requests() {
    let (batches, renewed, held) = Box::pin(pass_over(WAIT_BATCH_BOUND + 1)).await;

    assert_eq!(batches, vec![WAIT_BATCH_BOUND, 1]);
    assert_eq!(renewed, held);
}

#[tokio::test]
async fn a_pass_over_no_waiter_sends_no_wait_request() {
    let (batches, renewed, _) = Box::pin(pass_over(0)).await;

    assert_eq!(batches, Vec::<usize>::new());
    assert_eq!(renewed, Vec::<CallId>::new());
}

#[tokio::test]
async fn waiters_whose_reads_finish_at_different_times_are_renewed_together_while_one_read_is_held()
{
    let (fixture, waiters, _) = Box::pin(five_waiters_of_two_ops()).await;
    let gate = fixture.backend.hold_next_call_read();
    fixture.backend.take_wait_batches();
    let dispatcher = dispatcher(&fixture, first()).holding(&waiters);

    let ((), batches_meanwhile) = tokio::join!(dispatcher.renew_waiters(), async {
        gate.entered().await;
        let mut batches = Vec::new();
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            batches.extend(fixture.backend.take_wait_batches());
            if !batches.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        gate.release();
        batches
    });

    assert_eq!(
        batches_meanwhile,
        vec![5],
        "the five leases went in one request while a read was held"
    );
}

#[tokio::test]
async fn a_wait_the_backend_answers_beyond_the_deadline_releases_its_waiter() {
    let (fixture, backend_time) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    backend_time.advance(Duration::from_secs(1)).unwrap();
    fixture
        .backend
        .script_wait_answers([Some(WaitAnswer::BeyondDeadline {
            deadline: wait_until(&fixture),
        })]);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    assert!(!waiters.holds(&fixture.admitted.call_id));
}

#[tokio::test]
async fn a_stale_answer_in_the_middle_of_a_batch_releases_only_the_waiter_it_answers() {
    let (fixture, _) = patient().await;
    let waiters = Waiters::new(ROOM);
    hold(&fixture, &waiters).await;
    for _ in 0..2 {
        let call_id = another_admitted_call(&fixture).await;
        hold_call(&fixture, &waiters, call_id).await;
    }
    fixture.backend.take_calls();
    fixture
        .backend
        .script_wait_answers([None, Some(WaitAnswer::Stale { state: None }), None]);

    dispatcher(&fixture, first())
        .holding(&waiters)
        .renew_waiters()
        .await;

    let sent: Vec<CallId> = fixture
        .backend
        .take_calls()
        .iter()
        .filter_map(|call| {
            if let FakeCall::Wait { call_id, .. } = call {
                Some(*call_id)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(sent.len(), 3);
    let held: Vec<bool> = sent.iter().map(|call| waiters.holds(call)).collect();
    assert_eq!(
        held,
        vec![true, false, true],
        "only the second entry's waiter is released"
    );
}
