use std::future::Future;
use std::ops::DerefMut;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;

use ostrel_backend::ManualClock;
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::metrics::BuildInfo;

const LEFT: Duration = Duration::from_secs(1);

fn clock() -> ManualClock {
    ManualClock::new(Ts::try_from(1_000_000_000).expect("a valid time"))
}

fn pacing(queue_bound: u32, max_in_flight: u32) -> AdmissionPacing {
    AdmissionPacing::new(queue_bound, max_in_flight).expect("the limits are positive")
}

/// Polls `future` once, as the runtime would: no task order and no timer decides what it answers.
async fn poll_once<P: DerefMut<Target: Future>>(
    future: &mut Pin<P>,
) -> Poll<<P::Target as Future>::Output> {
    std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await
}

async fn entered(
    pacing: &AdmissionPacing,
    clock: &ManualClock,
    left: Duration,
) -> Result<AdmissionSlot, PacingRefusal> {
    pacing.enter(clock, left).await
}

fn slot_of(answer: Poll<Result<AdmissionSlot, PacingRefusal>>) -> AdmissionSlot {
    match answer {
        Poll::Ready(Ok(slot)) => slot,
        Poll::Ready(Err(refusal)) => panic!("expected a place under the cap, got {refusal:?}"),
        Poll::Pending => panic!("expected a place under the cap, got a wait"),
    }
}

fn metrics() -> Arc<Metrics> {
    Arc::new(Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ))
}

fn series(metrics: &Metrics, name: &str) -> Option<f64> {
    metrics
        .render()
        .lines()
        .find(|line| line.starts_with(name) && !line.starts_with('#'))
        .and_then(|line| line.rsplit_once(' '))
        .and_then(|(_series, value)| value.parse().ok())
}

#[test]
fn a_zero_queue_bound_is_refused_with_its_error() {
    assert_eq!(
        AdmissionPacing::new(0, 4).err(),
        Some(PacingLimitsInvalid::ZeroQueueBound)
    );
}

#[test]
fn a_zero_cap_is_refused_with_its_error() {
    assert_eq!(
        AdmissionPacing::new(4, 0).err(),
        Some(PacingLimitsInvalid::ZeroInFlightCap)
    );
}

#[test]
fn both_limits_at_zero_name_the_queue_bound_first() {
    assert_eq!(
        AdmissionPacing::new(0, 0).err(),
        Some(PacingLimitsInvalid::ZeroQueueBound)
    );
}

#[tokio::test]
async fn admissions_under_the_cap_get_a_place_at_once_and_none_waits() {
    let clock = clock();
    let pacing = pacing(4, 2);

    let first = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let second = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);

    assert_eq!((pacing.in_flight(), pacing.queued()), (2, 0));
    drop((first, second));
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test]
async fn an_admission_at_the_cap_waits_and_the_release_of_a_place_hands_it_over() {
    let clock = clock();
    let pacing = pacing(4, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut waiting = pin!(entered(&pacing, &clock, LEFT));

    assert!(poll_once(&mut waiting).await.is_pending());
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    drop(held);
    let granted = slot_of(poll_once(&mut waiting).await);

    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    drop(granted);
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test]
async fn the_queue_serves_admissions_in_the_order_they_arrived() {
    let clock = clock();
    let pacing = pacing(8, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut first = pin!(entered(&pacing, &clock, LEFT));
    let mut second = pin!(entered(&pacing, &clock, LEFT));
    let mut third = pin!(entered(&pacing, &clock, LEFT));
    for waiting in [&mut first, &mut second, &mut third] {
        assert!(poll_once(waiting).await.is_pending());
    }

    drop(held);
    assert!(poll_once(&mut third).await.is_pending());
    assert!(poll_once(&mut second).await.is_pending());
    let first_slot = slot_of(poll_once(&mut first).await);
    drop(first_slot);
    assert!(poll_once(&mut third).await.is_pending());
    let second_slot = slot_of(poll_once(&mut second).await);
    drop(second_slot);
    let third_slot = slot_of(poll_once(&mut third).await);

    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    drop(third_slot);
}

#[tokio::test]
async fn an_admission_that_finds_the_queue_at_its_bound_is_refused_and_takes_no_place() {
    let clock = clock();
    let pacing = pacing(2, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut first = pin!(entered(&pacing, &clock, LEFT));
    let mut second = pin!(entered(&pacing, &clock, LEFT));
    assert!(poll_once(&mut first).await.is_pending());
    assert!(poll_once(&mut second).await.is_pending());

    let refused = poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await;

    assert!(
        matches!(refused, Poll::Ready(Err(PacingRefusal::QueueFull))),
        "{refused:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 2));
    drop(held);
    let granted = slot_of(poll_once(&mut first).await);
    assert!(poll_once(&mut second).await.is_pending());
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    drop(granted);
}

#[tokio::test]
async fn a_queue_of_one_holds_one_and_refuses_the_next() {
    let clock = clock();
    let pacing = pacing(1, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut waiting = pin!(entered(&pacing, &clock, LEFT));
    assert!(poll_once(&mut waiting).await.is_pending());

    let refused = poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await;

    assert!(matches!(
        refused,
        Poll::Ready(Err(PacingRefusal::QueueFull))
    ));
    drop(held);
}

#[tokio::test]
async fn an_admission_that_stops_waiting_leaves_the_queue_and_the_next_takes_its_turn() {
    let clock = clock();
    let pacing = pacing(4, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut gone = Box::pin(entered(&pacing, &clock, LEFT));
    let mut next = pin!(entered(&pacing, &clock, LEFT));
    assert!(poll_once(&mut gone).await.is_pending());
    assert!(poll_once(&mut next).await.is_pending());
    assert_eq!(pacing.queued(), 2);

    drop(gone);
    assert_eq!(pacing.queued(), 1);
    drop(held);
    let granted = slot_of(poll_once(&mut next).await);

    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    drop(granted);
}

#[tokio::test]
async fn an_admission_dropped_after_its_place_was_handed_over_gives_the_place_to_the_next() {
    let clock = clock();
    let pacing = pacing(4, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut gone = Box::pin(entered(&pacing, &clock, LEFT));
    let mut next = pin!(entered(&pacing, &clock, LEFT));
    assert!(poll_once(&mut gone).await.is_pending());
    assert!(poll_once(&mut next).await.is_pending());

    drop(held);
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    drop(gone);
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    let granted = slot_of(poll_once(&mut next).await);

    drop(granted);
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test]
async fn an_admission_with_no_time_left_is_refused_even_where_a_place_is_free() {
    let clock = clock();
    let pacing = pacing(4, 4);

    let refused = poll_once(&mut pin!(entered(&pacing, &clock, Duration::ZERO))).await;

    assert!(
        matches!(refused, Poll::Ready(Err(PacingRefusal::DeadlinePassed))),
        "{refused:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test]
async fn a_waiting_admission_is_refused_at_the_instant_its_deadline_passes_and_leaves_the_queue() {
    let clock = clock();
    let pacing = pacing(4, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut late = pin!(entered(&pacing, &clock, LEFT));
    let mut patient = pin!(entered(&pacing, &clock, Duration::from_secs(60)));
    assert!(poll_once(&mut late).await.is_pending());
    assert!(poll_once(&mut patient).await.is_pending());

    clock
        .advance(Duration::from_micros(999_999))
        .expect("the clock moves forward");
    assert!(poll_once(&mut late).await.is_pending());
    clock
        .advance(Duration::from_micros(1))
        .expect("the clock moves forward");
    let refused = poll_once(&mut late).await;

    assert!(
        matches!(refused, Poll::Ready(Err(PacingRefusal::DeadlinePassed))),
        "{refused:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    drop(held);
    let granted = slot_of(poll_once(&mut patient).await);
    drop(granted);
}

#[tokio::test]
async fn an_admission_handed_a_place_after_its_deadline_is_refused_at_dequeue_and_the_place_goes_on()
 {
    let clock = clock();
    let pacing = pacing(4, 1);
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut late = pin!(entered(&pacing, &clock, LEFT));
    let mut behind = pin!(entered(&pacing, &clock, Duration::from_secs(60)));
    assert!(poll_once(&mut late).await.is_pending());
    assert!(poll_once(&mut behind).await.is_pending());

    clock.advance(LEFT).expect("the clock moves forward");
    drop(held);
    let refused = poll_once(&mut late).await;

    assert!(
        matches!(refused, Poll::Ready(Err(PacingRefusal::DeadlinePassed))),
        "{refused:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    let granted = slot_of(poll_once(&mut behind).await);
    drop(granted);
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test]
async fn the_depth_follows_the_queue_and_the_wait_is_measured_on_the_clock_it_was_given() {
    let clock = clock();
    let metrics = metrics();
    let pacing = pacing(4, 1).measured_by(Arc::clone(&metrics));
    let held = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);
    let mut waiting = pin!(entered(&pacing, &clock, LEFT));
    assert!(poll_once(&mut waiting).await.is_pending());
    assert_eq!(series(&metrics, "ostrel_admission_queue_depth"), Some(1.0));

    clock
        .advance(Duration::from_millis(250))
        .expect("the clock moves forward");
    drop(held);
    let granted = slot_of(poll_once(&mut waiting).await);

    assert_eq!(series(&metrics, "ostrel_admission_queue_depth"), Some(0.0));
    assert_eq!(
        series(&metrics, "ostrel_admission_queue_wait_seconds_count"),
        Some(1.0)
    );
    assert_eq!(
        series(&metrics, "ostrel_admission_queue_wait_seconds_sum"),
        Some(0.25)
    );
    drop(granted);
}

#[tokio::test]
async fn an_admission_that_never_waited_adds_no_wait_to_the_histogram() {
    let clock = clock();
    let metrics = metrics();
    let pacing = pacing(4, 1).measured_by(Arc::clone(&metrics));

    let granted = slot_of(poll_once(&mut pin!(entered(&pacing, &clock, LEFT))).await);

    assert_eq!(
        series(&metrics, "ostrel_admission_queue_wait_seconds_count"),
        Some(0.0)
    );
    drop(granted);
}
