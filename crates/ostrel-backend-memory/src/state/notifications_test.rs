use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

use ostrel_backend::types::{Delivery, Seq};
use ostrel_gateway_proto::identifiers::OpId;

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
fn an_inbox_that_dropped_events_ends_what_it_kept_with_resumed_and_then_says_nothing_more() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();
    let kept = u64::try_from(INBOX_CAPACITY).unwrap();

    for seq in 0..=kept {
        notifications.publish(&Channel::Contracts, &changed(seq));
    }
    for seq in 1..=kept {
        assert_eq!(next(&mut events), Poll::Ready(Some(changed(seq))));
    }

    assert_eq!(
        next(&mut events),
        Poll::Ready(Some(Event::Delivery(Delivery::Resumed)))
    );
    assert_eq!(next(&mut events), Poll::Pending);
}

#[test]
fn an_inbox_that_dropped_nothing_tells_no_delivery_notice() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();
    let kept = u64::try_from(INBOX_CAPACITY).unwrap();

    for seq in 1..=kept {
        notifications.publish(&Channel::Contracts, &changed(seq));
    }
    for seq in 1..=kept {
        assert_eq!(next(&mut events), Poll::Ready(Some(changed(seq))));
    }

    assert_eq!(next(&mut events), Poll::Pending);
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

#[test]
fn unsubscribing_stops_every_subscription_receiving_those_channels() {
    let mut notifications = NotificationsState::default();
    let mut first = notifications
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .unwrap();
    let mut second = notifications.subscribe(&[Channel::Contracts]).unwrap();

    notifications.unsubscribe(&[Channel::Contracts]).unwrap();
    notifications.publish(&Channel::Contracts, &changed(1));
    notifications.publish(&Channel::Membership, &membership_changed());

    assert_eq!(next(&mut first), Poll::Ready(Some(membership_changed())));
    assert_eq!(next(&mut first), Poll::Pending);
    assert_eq!(next(&mut second), Poll::Pending);
}

#[test]
fn unsubscribing_keeps_the_events_already_delivered() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();
    notifications.publish(&Channel::Contracts, &changed(1));

    notifications.unsubscribe(&[Channel::Contracts]).unwrap();

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(1))));
}

#[test]
fn a_subscription_after_unsubscribing_receives_the_channel_again() {
    let mut notifications = NotificationsState::default();
    notifications.unsubscribe(&[Channel::Contracts]).unwrap();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();

    notifications.publish(&Channel::Contracts, &changed(1));

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(1))));
}

#[test]
fn unsubscribing_from_no_channel_is_rejected_as_an_invalid_argument() {
    let mut notifications = NotificationsState::default();

    let error = notifications.unsubscribe(&[]).unwrap_err();

    assert_eq!(error, NotificationsError::NothingToUnsubscribe);
    assert!(
        matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == "an unsubscribe needs at least one channel")
    );
}

#[test]
fn notify_publishes_an_event_on_its_channel() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();

    notifications
        .notify(&Channel::Contracts, &changed(4))
        .unwrap();

    assert_eq!(next(&mut events), Poll::Ready(Some(changed(4))));
}

#[test]
fn notify_rejects_an_event_its_channel_does_not_carry_and_publishes_nothing() {
    let mut notifications = NotificationsState::default();
    let mut events = notifications.subscribe(&[Channel::Contracts]).unwrap();

    let error = notifications
        .notify(&Channel::Contracts, &membership_changed())
        .unwrap_err();

    assert_eq!(
        error,
        NotificationsError::NotCarried {
            channel: Channel::Contracts,
            event: Box::new(membership_changed()),
        }
    );
    assert!(
        matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == format!("channel contracts does not carry {:?}", membership_changed())),
    );
    assert_eq!(next(&mut events), Poll::Pending);
}
