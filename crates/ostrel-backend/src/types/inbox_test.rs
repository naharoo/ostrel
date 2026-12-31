use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use super::*;
use crate::types::Seq;

#[derive(Default)]
struct CountingWaker {
    wakes: AtomicUsize,
}

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
    }
}

fn poll(inbox: &Inbox, waker: &Arc<CountingWaker>) -> Poll<Option<Event>> {
    let waker = Waker::from(Arc::clone(waker));
    inbox.poll_next(&mut Context::from_waker(&waker))
}

fn next(inbox: &Inbox) -> Poll<Option<Event>> {
    poll(inbox, &Arc::new(CountingWaker::default()))
}

fn changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

#[test]
fn an_inbox_gives_what_was_delivered_oldest_first_and_then_waits() {
    let inbox = Inbox::default();
    inbox.deliver(&changed(1));
    inbox.deliver(&changed(2));

    assert_eq!(next(&inbox), Poll::Ready(Some(changed(1))));
    assert_eq!(next(&inbox), Poll::Ready(Some(changed(2))));
    assert_eq!(next(&inbox), Poll::Pending);
}

#[test]
fn an_inbox_that_holds_exactly_its_capacity_drops_nothing_and_says_nothing() {
    let inbox = Inbox::default();
    for seq in 0..INBOX_CAPACITY as u64 {
        inbox.deliver(&changed(seq));
    }

    assert_eq!(inbox.queued().len(), INBOX_CAPACITY);
    for seq in 0..INBOX_CAPACITY as u64 {
        assert_eq!(next(&inbox), Poll::Ready(Some(changed(seq))));
    }
    assert_eq!(next(&inbox), Poll::Pending);
}

#[test]
fn an_inbox_one_event_over_its_capacity_drops_the_oldest_and_ends_what_it_kept_with_resumed() {
    let inbox = Inbox::default();
    for seq in 0..=INBOX_CAPACITY as u64 {
        inbox.deliver(&changed(seq));
    }

    for seq in 1..=INBOX_CAPACITY as u64 {
        assert_eq!(next(&inbox), Poll::Ready(Some(changed(seq))));
    }
    assert_eq!(
        next(&inbox),
        Poll::Ready(Some(Event::Delivery(Delivery::Resumed)))
    );
    assert_eq!(next(&inbox), Poll::Pending);
}

#[test]
fn an_inbox_tells_of_a_drop_once_and_again_after_the_next_drop() {
    let inbox = Inbox::default();
    for seq in 0..=INBOX_CAPACITY as u64 {
        inbox.deliver(&changed(seq));
    }
    while !matches!(next(&inbox), Poll::Pending) {}

    for seq in 0..=INBOX_CAPACITY as u64 {
        inbox.deliver(&changed(seq));
    }
    let mut told = 0;
    while let Poll::Ready(Some(event)) = next(&inbox) {
        if event == Event::Delivery(Delivery::Resumed) {
            told += 1;
        }
    }
    assert_eq!(told, 1);
}

#[test]
fn a_delivery_wakes_the_waiting_poll_once() {
    let inbox = Inbox::default();
    let waker = Arc::new(CountingWaker::default());
    assert_eq!(poll(&inbox, &waker), Poll::Pending);

    inbox.deliver(&changed(1));
    inbox.deliver(&changed(2));

    assert_eq!(waker.wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn an_inbox_whose_lock_was_poisoned_by_a_panic_is_used_as_it_is() {
    let inbox = Arc::new(Inbox::default());
    let held = Arc::clone(&inbox);
    let panicked = std::thread::spawn(move || {
        let _held = held.state.lock();
        panic!("a panic while the lock is held");
    })
    .join();
    assert!(panicked.is_err());

    inbox.deliver(&changed(1));

    assert_eq!(next(&inbox), Poll::Ready(Some(changed(1))));
}
