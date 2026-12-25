use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use crate::responders::BackendError;
use crate::stream_reader::{Batch, Forward, ReadFailed};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::test_support::plain_place;

/// The answers a test scripted for the reads and the grant reads, and how many of each were asked.
#[derive(Clone, Default)]
struct Script {
    reads: Arc<Mutex<VecDeque<Result<Batch, ReadFailed>>>>,
    tells: Arc<Mutex<VecDeque<Result<Forward, ReadFailed>>>>,
    asked_reads: Arc<Mutex<usize>>,
    asked_tells: Arc<Mutex<usize>>,
}

fn failed() -> ReadFailed {
    ReadFailed::from(BackendError::Invalid {
        detail: "the test's read failed".to_owned(),
    })
}

impl Script {
    fn reading(&self) -> ReadStream {
        let script = self.clone();
        Arc::new(move |reader| {
            let script = script.clone();
            Box::pin(async move {
                *script
                    .asked_reads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) += 1;
                let found = script
                    .reads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or_else(|| Ok(batch(vec![], false)));
                (reader, found)
            })
        })
    }

    fn telling(&self) -> TellCredits {
        let script = self.clone();
        Arc::new(move |forwarder| {
            let script = script.clone();
            Box::pin(async move {
                *script
                    .asked_tells
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) += 1;
                let found = script
                    .tells
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(Ok(Forward {
                        credits: None,
                        blocked: false,
                        closed: false,
                    }));
                (forwarder, found)
            })
        })
    }

    fn read(&self, answer: Result<Batch, ReadFailed>) {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(answer);
    }

    fn tell(&self, answer: Result<Forward, ReadFailed>) {
        self.tells
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(answer);
    }

    fn reads(&self) -> usize {
        *self
            .asked_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn tells(&self) -> usize {
        *self
            .asked_tells
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn entry(seq: u64) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: "x".into(),
        charged: 1,
    }
}

fn batch(entries: Vec<StreamItem>, more: bool) -> Batch {
    Batch {
        entries,
        more,
        gap: false,
    }
}

fn forwarding() -> StreamForward {
    let call_id = CallId::generate();
    StreamForward::new(
        Some(ChannelReader::down(plain_place(call_id))),
        Some(CreditForwarder::up(call_id, 4, 100)),
    )
}

fn grant(items: u32, blocked: bool) -> Forward {
    Forward {
        credits: Some(Credits { items, bytes: 0 }),
        blocked,
        closed: false,
    }
}

#[tokio::test]
async fn the_entries_of_a_batch_are_passed_in_order() {
    let script = Script::default();
    script.read(Ok(batch(vec![entry(1), entry(2)], false)));

    let (_forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed.entries, [entry(1), entry(2)]);
    assert_eq!(script.reads(), 1);
}

#[tokio::test]
async fn a_batch_that_filled_is_followed_by_another_read_in_the_same_pass() {
    let script = Script::default();
    script.read(Ok(batch(vec![entry(1)], true)));
    script.read(Ok(batch(vec![entry(2)], true)));
    script.read(Ok(batch(vec![entry(3)], false)));

    let (_forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(passed.entries, [entry(1), entry(2), entry(3)]);
    assert_eq!(script.reads(), 3);
}

#[tokio::test]
async fn the_end_marker_ends_the_reading_and_is_passed_last() {
    let script = Script::default();
    script.read(Ok(batch(vec![entry(1), StreamItem::End { seq: 2 }], true)));

    let call_id = CallId::generate();
    let (forward, passed) =
        StreamForward::new(Some(ChannelReader::down(plain_place(call_id))), None)
            .pass(script.reading(), script.telling(), Cause::Woken)
            .await;
    let (forward, again) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed.entries, [entry(1), StreamItem::End { seq: 2 }]);
    assert_eq!(again.entries, []);
    assert_eq!(script.reads(), 1, "nothing is read after the end marker");
    assert!(!forward.polls());
}

#[tokio::test]
async fn the_entries_before_a_gap_are_passed_and_nothing_is_read_after_it() {
    let script = Script::default();
    script.read(Ok(Batch {
        entries: vec![entry(1)],
        more: true,
        gap: true,
    }));

    let (forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    let (_forward, again) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed.entries, [entry(1)]);
    assert_eq!(again.entries, []);
    assert_eq!(script.reads(), 1);
    assert!(passed.gap, "the pass that found the gap says so");
    assert!(
        again.gap,
        "and so does every pass after it: the stream is broken for good"
    );
}

#[tokio::test]
async fn a_pass_that_found_no_gap_and_a_failed_read_say_no_gap() {
    let script = Script::default();
    script.read(Ok(batch(vec![entry(1)], false)));
    script.read(Err(failed()));

    let (forward, clean) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    let (_forward, failing) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert!(!clean.gap);
    assert!(
        failing.incomplete && !failing.gap,
        "an unreadable channel is not a gap"
    );
}

#[tokio::test]
async fn a_failed_read_keeps_the_entries_before_it_and_is_read_again_by_the_next_pass() {
    let script = Script::default();
    script.read(Ok(batch(vec![entry(1)], true)));
    script.read(Err(failed()));
    script.read(Ok(batch(vec![entry(2)], false)));

    let (forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    let (_forward, next) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed.entries, [entry(1)]);
    assert_eq!(next.entries, [entry(2)]);
}

#[tokio::test]
async fn the_grant_is_read_on_a_wake_and_its_credits_are_passed() {
    let script = Script::default();
    script.tell(Ok(grant(2, false)));

    let (_forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed.credits, Some(Credits { items: 2, bytes: 0 }));
    assert_eq!(script.tells(), 1);
}

#[tokio::test]
async fn the_grant_is_read_at_a_poll_while_the_client_has_credit_left() {
    let script = Script::default();
    script.tell(Ok(grant(2, false)));

    let (_forward, passed) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(passed.credits, Some(Credits { items: 2, bytes: 0 }));
    assert_eq!(script.tells(), 1);
}

#[tokio::test]
async fn the_grant_is_read_at_every_poll_whether_or_not_the_client_was_blocked_when_it_was_last_read()
 {
    let script = Script::default();
    script.tell(Ok(grant(0, true)));
    script.tell(Ok(grant(3, false)));
    let (forward, first) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    assert_eq!(first.credits, Some(Credits { items: 0, bytes: 0 }));

    let (forward, second) = forward
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;
    let (_forward, third) = forward
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(second.credits, Some(Credits { items: 3, bytes: 0 }));
    assert_eq!(third.credits, None);
    assert_eq!(script.tells(), 3, "the poll after credit came reads too");
}

#[tokio::test]
async fn credit_granted_after_a_read_that_found_the_client_unblocked_is_passed_at_the_next_poll() {
    let script = Script::default();
    script.tell(Ok(grant(0, false)));
    script.tell(Ok(grant(4, false)));
    let (forward, woken) = StreamForward::new(
        None,
        Some(CreditForwarder::down(CallId::generate(), 4, 100)),
    )
    .pass(script.reading(), script.telling(), Cause::Woken)
    .await;
    assert_eq!(woken.credits, Some(Credits { items: 0, bytes: 0 }));
    assert!(forward.polls(), "a stream that may be granted credit polls");

    let (_forward, due) = forward
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(due.credits, Some(Credits { items: 4, bytes: 0 }));
}

#[tokio::test]
async fn a_grant_read_that_found_the_channel_closed_ends_the_polls_but_a_wake_still_reads() {
    let script = Script::default();
    script.tell(Ok(Forward {
        credits: None,
        blocked: false,
        closed: true,
    }));
    script.tell(Ok(grant(3, false)));
    let (forward, _woken) = StreamForward::new(
        None,
        Some(CreditForwarder::down(CallId::generate(), 4, 100)),
    )
    .pass(script.reading(), script.telling(), Cause::Woken)
    .await;
    assert!(!forward.polls());

    let (_forward, woken) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(
        woken.credits,
        Some(Credits { items: 3, bytes: 0 }),
        "a Responder may still add to the window of a channel the caller half-closed, and the caller is told"
    );
}

#[tokio::test]
async fn a_failed_read_of_the_grant_keeps_the_stream_polling_and_the_next_poll_reads_it() {
    let script = Script::default();
    script.tell(Err(failed()));
    script.tell(Ok(grant(2, false)));
    let (forward, first) = StreamForward::new(
        None,
        Some(CreditForwarder::down(CallId::generate(), 4, 100)),
    )
    .pass(script.reading(), script.telling(), Cause::Due)
    .await;
    assert!(
        forward.polls(),
        "a grant whose read failed is still wanted, so the stream keeps polling"
    );

    let (_forward, second) = forward
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(first.credits, None);
    assert_eq!(second.credits, Some(Credits { items: 2, bytes: 0 }));
    assert_eq!(script.tells(), 2);
}

#[tokio::test]
async fn a_poll_after_a_closed_grant_read_still_reads_the_grant_while_the_reader_lives() {
    let script = Script::default();
    script.tell(Ok(Forward {
        credits: None,
        blocked: false,
        closed: true,
    }));
    script.tell(Ok(grant(3, false)));
    let (forward, _first) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    assert!(
        forward.polls(),
        "the reader still lives, so the stream polls"
    );

    let (_forward, due) = forward
        .pass(script.reading(), script.telling(), Cause::Due)
        .await;

    assert_eq!(due.credits, Some(Credits { items: 3, bytes: 0 }));
    assert_eq!(
        script.tells(),
        2,
        "every pass reads the grant; only a closed grant read ends the polling"
    );
}

#[tokio::test]
async fn a_failed_read_of_the_grant_changes_nothing_and_is_tried_at_the_next_wake() {
    let script = Script::default();
    script.tell(Err(failed()));
    script.tell(Ok(grant(1, false)));

    let (forward, first) = forwarding()
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;
    let (_forward, second) = forward
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(first.credits, None);
    assert_eq!(second.credits, Some(Credits { items: 1, bytes: 0 }));
}

#[tokio::test]
async fn a_stream_with_neither_reader_nor_grant_to_read_passes_nothing() {
    let script = Script::default();

    let (forward, passed) = StreamForward::new(None, None)
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert_eq!(passed, Passed::default());
    assert!(!forward.polls());
    assert_eq!((script.reads(), script.tells()), (0, 0));
}

#[tokio::test]
async fn a_stream_polls_while_it_reads_or_waits_for_credit() {
    let script = Script::default();
    script.read(Ok(batch(vec![StreamItem::End { seq: 1 }], false)));
    script.tell(Ok(grant(0, true)));
    let reading = forwarding();
    assert!(reading.polls());

    let (ended_but_blocked, _passed) = reading
        .pass(script.reading(), script.telling(), Cause::Woken)
        .await;

    assert!(ended_but_blocked.polls());
}

#[test]
fn a_wake_and_a_poll_that_came_together_make_a_wake() {
    assert_eq!(Cause::Due.merged(Cause::Woken), Cause::Woken);
    assert_eq!(Cause::Woken.merged(Cause::Due), Cause::Woken);
    assert_eq!(Cause::Due.merged(Cause::Due), Cause::Due);
}
