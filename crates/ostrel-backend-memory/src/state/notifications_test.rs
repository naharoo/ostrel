use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

use ostrel_backend::types::Seq;
use ostrel_proto::identifiers::OpId;

use super::*;

#[derive(Default)]
struct CountingWaker {
    wakes: AtomicUsize,
}

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

fn poll(events: &mut EventStream, waker: &Arc<CountingWaker>) -> Poll<Option<Event>> {
    let waker = Waker::from(Arc::clone(waker));
    events.as_mut().poll_next(&mut Context::from_waker(&waker))
}

fn next(events: &mut EventStream) -> Poll<Option<Event>> {
    poll(events, &Arc::new(CountingWaker::default()))
}

fn changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

fn membership_changed() -> Event {
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();
    Event::MembershipChanged { op }
}

#[test]
fn a_subscription_receives_the_events_of_its_channels_in_order() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .unwrap();

    notifications.publish(&Channel::Contracts, &changed(1));
    notifications.publish(&Channel::Membership, &membership_changed());

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(1))));
    assert_eq!(next(&mut events), Poll::Ready(Some(membership_changed())));
    assert_eq!(next(&mut events), Poll::Pending);
}

#[test]
fn a_subscription_ignores_other_channels() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Membership]).unwrap();

    notifications.publish(&Channel::Contracts, &changed(1));

    assert_eq!(next(&mut events), Poll::Pending);
}

#[test]
fn a_subscription_misses_events_published_before_it() {
    let mut notifications = NotificationsState::default();
    notifications.publish(&Channel::Contracts, &changed(1));

    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();

    assert_eq!(next(&mut events), Poll::Pending);
}

#[test]
fn every_subscription_of_a_channel_receives_its_events() {
    let mut notifications = NotificationsState::default();
    let mut first = notifications.subscribe(&[Channel::Contracts]).unwrap();
    let mut second = notifications.subscribe(&[Channel::Contracts]).unwrap();

    notifications.publish(&Channel::Contracts, &changed(1));

    assert_eq!(next(&mut first), Poll::Ready(Some(changed(1))));
    assert_eq!(next(&mut second), Poll::Ready(Some(changed(1))));
}

#[test]
fn a_waiting_subscriber_is_woken_by_an_event() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();
    let waker = Arc::new(CountingWaker::default());
    assert_eq!(poll(&mut events, &waker), Poll::Pending);

    notifications.publish(&Channel::Contracts, &changed(1));
    notifications.publish(&Channel::Contracts, &changed(2));

    assert_eq!(waker.wakes.load(Ordering::SeqCst), 1);
    assert_eq!(poll(&mut events, &waker), Poll::Ready(Some(changed(1))));
}

#[test]
fn a_full_inbox_drops_its_oldest_event() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();

    for seq in 0..=u64::try_from(INBOX_CAPACITY).unwrap() {
        notifications.publish(&Channel::Contracts, &changed(seq));
    }

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(1))));
}

#[test]
fn a_dropped_subscription_is_forgotten_at_the_next_publish() {
    let mut notifications = NotificationsState::default();
    let kept = notifications.subscribe(&[Channel::Contracts]).unwrap();
    drop(notifications.subscribe(&[Channel::Contracts]).unwrap());

    notifications.publish(&Channel::Contracts, &changed(1));

    assert_eq!(notifications.subscriptions.len(), 1);
    drop(kept);
}

#[test]
fn a_subscription_without_channels_is_rejected_as_an_invalid_argument() {
    let mut notifications = NotificationsState::default();

    let error = notifications.subscribe(&[]).err().unwrap();

    assert_eq!(error, NotificationsError::NoChannels);
    assert!(
        matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == "a subscription needs at least one channel")
    );
}

#[test]
fn a_poisoned_inbox_still_delivers() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();
    let subscription = notifications.subscriptions[0].upgrade().unwrap();
    std::thread::spawn(move || {
        let _held = subscription.inbox.lock();
        panic!("a delivery panicked while holding the inbox");
    })
    .join()
    .unwrap_err();

    notifications.publish(&Channel::Contracts, &changed(1));

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(1))));
}
