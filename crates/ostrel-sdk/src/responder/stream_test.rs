use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::task::Poll;

use super::*;
use crate::codes::OutcomeCode;
use crate::test_support::within_real_time;

/// The ends of a port a test holds: the handler's, and what the runtime does to it.
struct Ends {
    port: Arc<Port>,
    stop: watch::Sender<Option<Cancelled>>,
    wake: Arc<Notify>,
}

fn open(kind: StreamKind, first_item: Option<&[u8]>, credits: u32, credit_bytes: u64) -> Ends {
    open_limited(kind, first_item, (credits, credit_bytes), (u64::MAX, None))
}

/// [`open`] for an op whose items may be `max_item_bytes` long, and `max_items` in all.
fn open_limited(
    kind: StreamKind,
    first_item: Option<&[u8]>,
    (credits, credit_bytes): (u32, u64),
    (max_item_bytes, max_items): (u64, Option<u64>),
) -> Ends {
    let (stop, stopped) = watch::channel(None);
    let wake = Arc::new(Notify::new());
    let port = Port::open(
        StreamStart {
            kind,
            first_item_carried: first_item.is_some(),
            credits,
            credit_bytes,
            max_item_bytes,
            max_items,
        },
        first_item.map(<[u8]>::to_vec),
        stopped,
        Arc::clone(&wake),
    );
    Ends { port, stop, wake }
}

impl Ends {
    fn incoming(&self) -> RawIncoming {
        RawIncoming::of(Arc::clone(&self.port))
    }

    fn sender(&self) -> RawSender {
        RawSender::of(Arc::clone(&self.port))
    }

    fn stop_with(&self, why: Cancelled) {
        self.stop.send_replace(Some(why));
    }
}

/// Polls `future` once and answers what it said, without waiting for it.
async fn polled_once<F: Future>(future: &mut Pin<&mut F>) -> Poll<F::Output> {
    poll_fn(|context| Poll::Ready(future.as_mut().poll(context))).await
}

fn item(seq: u64, bytes: &[u8]) -> Outbound {
    Outbound::Item {
        seq,
        payload: bytes.to_vec(),
    }
}

fn text(read: Option<Result<Vec<u8>, IncomingError>>) -> Result<String, IncomingError> {
    read.expect("an item")
        .map(|bytes| String::from_utf8(bytes).expect("text"))
}

// ---- the caller's items

#[tokio::test]
async fn the_first_item_the_invocation_carried_is_read_before_the_items_after_it() {
    let ends = open(StreamKind::StreamRequest, Some(b"one"), 0, 0);
    let mut incoming = ends.incoming();
    ends.port.item(2, b"two".to_vec());
    ends.port.item(3, b"three".to_vec());
    ends.port.half_close(4);

    assert_eq!(text(incoming.next().await), Ok("one".to_owned()));
    assert_eq!(text(incoming.next().await), Ok("two".to_owned()));
    assert_eq!(text(incoming.next().await), Ok("three".to_owned()));
    assert_eq!(incoming.next().await, None);
    assert_eq!(incoming.next().await, None, "the end stays the end");
}

#[tokio::test]
async fn without_a_carried_item_the_items_are_numbered_from_one() {
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    ends.port.item(1, b"a".to_vec());
    ends.port.half_close(2);

    assert_eq!(text(incoming.next().await), Ok("a".to_owned()));
    assert_eq!(incoming.next().await, None);
}

#[tokio::test]
async fn a_caller_that_sent_nothing_and_half_closed_ends_the_stream_empty() {
    let ends = open(StreamKind::StreamRequest, None, 0, 0);
    let mut incoming = ends.incoming();
    ends.port.half_close(1);

    assert_eq!(incoming.next().await, None);
}

#[tokio::test]
async fn taking_an_item_grants_one_item_and_its_bytes_and_receiving_it_grants_nothing() {
    let ends = open(StreamKind::StreamRequest, Some(b"abc"), 0, 0);
    let mut incoming = ends.incoming();
    ends.port.item(2, b"".to_vec());
    ends.port.item(3, b"never taken".to_vec());
    assert_eq!(
        ends.port.take_outbound(10),
        Vec::new(),
        "nothing was taken yet"
    );

    assert_eq!(text(incoming.next().await), Ok("abc".to_owned()));
    assert_eq!(text(incoming.next().await), Ok(String::new()));

    assert_eq!(
        ends.port.take_outbound(10),
        vec![Outbound::Credits { items: 2, bytes: 3 }],
        "two items taken, 3 + 0 bytes, in one frame"
    );
    assert_eq!(
        ends.port.take_outbound(10),
        Vec::new(),
        "a grant is written once"
    );
}

#[tokio::test]
async fn taking_an_item_wakes_the_session_that_writes_the_grant() {
    let ends = open(StreamKind::StreamRequest, Some(b"abc"), 0, 0);
    let mut incoming = ends.incoming();
    let mut woken = pin!(ends.wake.notified());
    assert_eq!(polled_once(&mut woken).await, Poll::Pending);

    assert_eq!(text(incoming.next().await), Ok("abc".to_owned()));

    assert_eq!(polled_once(&mut woken).await, Poll::Ready(()));
}

#[tokio::test]
async fn a_read_waits_for_an_item_and_is_woken_by_it() {
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    let mut next = pin!(incoming.next());
    assert_eq!(polled_once(&mut next).await, Poll::Pending);

    ends.port.item(1, b"late".to_vec());

    assert_eq!(
        text(within_real_time("the item", next).await),
        Ok("late".to_owned())
    );
}

#[tokio::test]
async fn a_read_waits_for_the_half_close_and_is_woken_by_it() {
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    let mut next = pin!(incoming.next());
    assert_eq!(polled_once(&mut next).await, Poll::Pending);

    ends.port.half_close(1);

    assert_eq!(within_real_time("the end", next).await, None);
}

#[tokio::test]
async fn a_gap_a_repeat_and_an_item_after_the_half_close_each_end_the_items_with_an_error_once() {
    for (what, expected) in [
        (
            "gap",
            IncomingError::OutOfOrder {
                expected: 2,
                got: 3,
            },
        ),
        (
            "repeat",
            IncomingError::OutOfOrder {
                expected: 2,
                got: 1,
            },
        ),
        ("after", IncomingError::ItemAfterHalfClose),
        (
            "half-close at the wrong place",
            IncomingError::OutOfOrder {
                expected: 2,
                got: 5,
            },
        ),
    ] {
        let ends = open(StreamKind::StreamRequest, Some(b"one"), 0, 0);
        let mut incoming = ends.incoming();
        match what {
            "gap" => ends.port.item(3, b"x".to_vec()),
            "repeat" => ends.port.item(1, b"x".to_vec()),
            "after" => {
                ends.port.half_close(2);
                ends.port.item(2, b"x".to_vec());
            }
            _wrong_marker => ends.port.half_close(5),
        }

        assert_eq!(
            text(incoming.next().await),
            Ok("one".to_owned()),
            "{what}: the items before the violation are read"
        );
        assert_eq!(text(incoming.next().await), Err(expected), "{what}");
        assert_eq!(incoming.next().await, None, "{what}");
        assert_eq!(
            ends.port.take_outbound(10),
            vec![Outbound::Credits { items: 1, bytes: 3 }],
            "{what}: only the item that was read grants"
        );
    }
}

#[tokio::test]
async fn a_half_close_repeated_with_its_own_number_changes_nothing() {
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    ends.port.item(1, b"a".to_vec());
    ends.port.half_close(2);
    ends.port.half_close(2);

    assert_eq!(text(incoming.next().await), Ok("a".to_owned()));
    assert_eq!(incoming.next().await, None);
}

#[tokio::test]
async fn a_stopped_attempt_reads_the_reason_once_drops_the_items_it_held_and_ends() {
    let ends = open(StreamKind::StreamRequest, Some(b"held"), 0, 0);
    let mut incoming = ends.incoming();
    ends.stop_with(Cancelled::Gone);

    assert_eq!(
        text(incoming.next().await),
        Err(IncomingError::Stopped(Cancelled::Gone))
    );
    assert_eq!(incoming.next().await, None);
    assert_eq!(ends.port.take_outbound(10), Vec::new());
}

#[tokio::test]
async fn a_read_that_waits_is_woken_by_the_stop() {
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    let mut next = pin!(incoming.next());
    assert_eq!(polled_once(&mut next).await, Poll::Pending);

    ends.stop_with(Cancelled::SessionLost);

    assert_eq!(
        text(within_real_time("the stop", next).await),
        Err(IncomingError::Stopped(Cancelled::SessionLost))
    );
}

#[tokio::test]
async fn an_item_that_does_not_decode_is_one_error_in_its_place_and_the_items_after_it_are_read() {
    let ends = open(StreamKind::Channel, None, 4, 100);
    let mut typed = ends
        .incoming()
        .decoding(|bytes| String::from_utf8(bytes.to_vec()).map_err(|error| error.to_string()));
    ends.port.item(1, vec![0xff, 0xfe]);
    ends.port.item(2, b"fine".to_vec());
    ends.port.half_close(3);

    assert_eq!(
        typed.next().await,
        Some(Err(IncomingError::Undecodable(
            "invalid utf-8 sequence of 1 bytes from index 0".to_owned()
        )))
    );
    assert_eq!(typed.next().await, Some(Ok("fine".to_owned())));
    assert_eq!(typed.next().await, None);
    assert_eq!(
        ends.port.take_outbound(10),
        vec![Outbound::Credits { items: 2, bytes: 6 }],
        "an item that does not decode was taken all the same"
    );
}

#[tokio::test]
async fn a_request_stream_has_no_items_from_its_caller_so_one_that_arrives_is_ignored() {
    let ends = open(StreamKind::RequestStream, None, 1, 1);
    ends.port.item(1, b"x".to_vec());
    ends.port.half_close(1);
    let mut incoming = ends.incoming();
    let mut next = pin!(incoming.next());

    assert_eq!(
        polled_once(&mut next).await,
        Poll::Pending,
        "nothing to read, nothing ended"
    );
    assert_eq!(ends.port.take_outbound(10), Vec::new());
    assert!(!ends.port.has_outbound());
}

#[tokio::test]
async fn items_come_as_a_stream_too() {
    use std::future::poll_fn;
    let ends = open(StreamKind::Channel, None, 1, 1);
    let mut incoming = ends.incoming();
    ends.port.item(1, b"s".to_vec());
    ends.port.half_close(2);

    let first = poll_fn(|context| Pin::new(&mut incoming).poll_next(context)).await;
    let second = poll_fn(|context| Pin::new(&mut incoming).poll_next(context)).await;

    assert_eq!(text(first), Ok("s".to_owned()));
    assert_eq!(second, None);
}

// ---- the handler's items

#[tokio::test]
async fn an_item_is_written_with_the_next_number_once_the_grant_covers_it() {
    let ends = open(StreamKind::RequestStream, None, 2, 10);
    let sender = ends.sender();
    let mut woken = pin!(ends.wake.notified());
    assert_eq!(polled_once(&mut woken).await, Poll::Pending);

    assert_eq!(sender.send(b"ab".to_vec()).await, Ok(()));
    assert_eq!(sender.send(Vec::new()).await, Ok(()));

    assert_eq!(
        ends.port.take_outbound(10),
        vec![item(1, b"ab"), item(2, b"")]
    );
    assert_eq!(polled_once(&mut woken).await, Poll::Ready(()));
}

#[tokio::test]
async fn a_send_without_credit_waits_and_completes_when_the_caller_grants_it() {
    let ends = open(StreamKind::Channel, None, 0, 0);
    let sender = ends.sender();
    let mut sending = pin!(sender.send(b"held".to_vec()));
    assert_eq!(polled_once(&mut sending).await, Poll::Pending);
    assert_eq!(ends.port.take_outbound(10), Vec::new());

    ends.port.credits(1, 4);

    assert_eq!(within_real_time("the send", sending).await, Ok(()));
    assert_eq!(ends.port.take_outbound(10), vec![item(1, b"held")]);
}

#[tokio::test]
async fn a_send_waits_for_bytes_when_the_items_are_there_and_for_items_when_the_bytes_are_there() {
    let ends = open(StreamKind::Channel, None, 3, 5);
    let sender = ends.sender();
    assert_eq!(sender.send(b"123".to_vec()).await, Ok(()));
    {
        let mut sending = pin!(sender.send(b"abc".to_vec()));
        assert_eq!(
            polled_once(&mut sending).await,
            Poll::Pending,
            "2 items, 2 bytes"
        );
        ends.port.credits(0, 0);
        assert_eq!(
            polled_once(&mut sending).await,
            Poll::Pending,
            "a grant of nothing"
        );
        ends.port.credits(0, 1);

        assert_eq!(within_real_time("the send", sending).await, Ok(()));
    }
    assert_eq!(sender.send(Vec::new()).await, Ok(()));
    {
        let mut sending = pin!(sender.send(b"x".to_vec()));
        assert_eq!(
            polled_once(&mut sending).await,
            Poll::Pending,
            "no item left"
        );
        ends.port.credits(1, 1);

        assert_eq!(within_real_time("the send", sending).await, Ok(()));
    }
    assert_eq!(
        ends.port.take_outbound(10),
        vec![
            item(1, b"123"),
            item(2, b"abc"),
            item(3, b""),
            item(4, b"x")
        ]
    );
}

#[tokio::test]
async fn the_credits_of_a_stream_request_are_ignored_as_it_has_no_down() {
    let ends = open(StreamKind::StreamRequest, None, 0, 0);
    ends.port.credits(5, 50);

    let sender = ends.sender();
    let mut sending = pin!(sender.send(b"x".to_vec()));

    assert_eq!(polled_once(&mut sending).await, Poll::Pending);
}

#[tokio::test]
async fn two_senders_that_wait_are_each_numbered_once_in_the_order_they_were_written() {
    let ends = open(StreamKind::Channel, None, 0, 0);
    let (first, second) = (ends.sender(), ends.sender());
    let mut a = pin!(first.send(b"a".to_vec()));
    let mut b = pin!(second.send(b"b".to_vec()));
    assert_eq!(polled_once(&mut a).await, Poll::Pending);
    assert_eq!(polled_once(&mut b).await, Poll::Pending);

    ends.port.credits(2, 2);
    assert_eq!(within_real_time("a", a).await, Ok(()));
    assert_eq!(within_real_time("b", b).await, Ok(()));

    let written = ends.port.take_outbound(10);
    let numbers: Vec<u64> = written
        .iter()
        .map(|frame| match frame {
            Outbound::Item { seq, .. } => *seq,
            Outbound::Credits { .. } => panic!("no credit was granted"),
        })
        .collect();
    assert_eq!(numbers, [1, 2]);
    let mut payloads: Vec<_> = written
        .into_iter()
        .map(|frame| match frame {
            Outbound::Item { payload, .. } => payload,
            Outbound::Credits { .. } => Vec::new(),
        })
        .collect();
    payloads.sort();
    assert_eq!(payloads, [b"a".to_vec(), b"b".to_vec()]);
}

#[tokio::test]
async fn a_stopped_attempt_refuses_a_send_even_with_credit_and_writes_nothing() {
    let ends = open(StreamKind::Channel, None, 5, 50);
    let sender = ends.sender();
    ends.stop_with(Cancelled::StreamEnded {
        code: OutcomeCode::StreamInterrupted,
        detail_code: "SEQ_GAP".to_owned(),
    });

    assert_eq!(
        sender.send(b"x".to_vec()).await,
        Err(SendError::Stopped(Cancelled::StreamEnded {
            code: OutcomeCode::StreamInterrupted,
            detail_code: "SEQ_GAP".to_owned()
        }))
    );
    assert_eq!(ends.port.take_outbound(10), Vec::new());
}

#[tokio::test]
async fn a_send_that_waits_is_woken_by_the_stop_and_writes_nothing() {
    let ends = open(StreamKind::Channel, None, 0, 0);
    let sender = ends.sender();
    let mut sending = pin!(sender.send(b"x".to_vec()));
    assert_eq!(polled_once(&mut sending).await, Poll::Pending);

    ends.stop_with(Cancelled::SessionLost);
    ends.port.credits(1, 1);

    assert_eq!(
        within_real_time("the send", sending).await,
        Err(SendError::Stopped(Cancelled::SessionLost))
    );
    assert_eq!(ends.port.take_outbound(10), Vec::new());
}

#[tokio::test]
async fn a_typed_sender_encodes_the_item_it_is_given() {
    let ends = open(StreamKind::RequestStream, None, 1, 100);
    let sender: Sender<String> = ends
        .sender()
        .encoding(|text: &String| text.to_uppercase().into_bytes());

    assert_eq!(sender.send("shout".to_owned()).await, Ok(()));

    assert_eq!(ends.port.take_outbound(10), vec![item(1, b"SHOUT")]);
}

// ---- what the session writes

#[tokio::test]
async fn the_session_takes_no_more_frames_than_it_has_room_for_and_the_rest_wait_in_order() {
    let ends = open(StreamKind::Channel, Some(b"carried"), 4, 100);
    let sender = ends.sender();
    let mut incoming = ends.incoming();
    for text in ["a", "b", "c"] {
        assert_eq!(sender.send(text.as_bytes().to_vec()).await, Ok(()));
    }
    assert_eq!(text(incoming.next().await), Ok("carried".to_owned()));

    assert_eq!(ends.port.take_outbound(0), Vec::new());
    assert!(ends.port.has_outbound());
    assert_eq!(
        ends.port.take_outbound(2),
        vec![item(1, b"a"), item(2, b"b")]
    );
    assert!(ends.port.has_outbound());
    assert_eq!(
        ends.port.take_outbound(2),
        vec![item(3, b"c"), Outbound::Credits { items: 1, bytes: 7 }]
    );
    assert!(!ends.port.has_outbound());
}

#[tokio::test]
async fn an_item_over_the_largest_the_op_allows_is_refused_before_it_waits_for_credit_and_writes_nothing()
 {
    let ends = open_limited(StreamKind::Channel, None, (0, 0), (10, None));
    let sender = ends.sender();

    let refused = within_real_time("the refusal", sender.send(vec![0; 11])).await;

    assert_eq!(
        refused,
        Err(SendError::ItemTooLarge {
            size: 11,
            limit: 10
        })
    );
    assert_eq!(ends.port.take_outbound(10), Vec::new());
    assert!(!ends.port.has_outbound());
}

#[tokio::test]
async fn an_item_of_exactly_the_largest_the_op_allows_is_sent_and_a_refused_one_costs_no_credit() {
    let ends = open_limited(StreamKind::Channel, None, (1, 10), (10, None));
    let sender = ends.sender();

    let refused = sender.send(vec![0; 11]).await;
    let sent = within_real_time("the send", sender.send(vec![1; 10])).await;

    assert_eq!(
        refused,
        Err(SendError::ItemTooLarge {
            size: 11,
            limit: 10
        })
    );
    assert_eq!(sent, Ok(()));
    assert_eq!(ends.port.take_outbound(10), vec![item(1, &[1; 10])]);
}

#[tokio::test]
async fn an_item_past_the_items_the_op_allows_is_refused_and_does_not_count() {
    let ends = open_limited(StreamKind::Channel, None, (9, 900), (100, Some(2)));
    let sender = ends.sender();

    let first = sender.send(b"a".to_vec()).await;
    let second = sender.send(b"b".to_vec()).await;
    let third = sender.send(b"c".to_vec()).await;
    let fourth = sender.send(b"d".to_vec()).await;

    assert_eq!((first, second), (Ok(()), Ok(())));
    assert_eq!(third, Err(SendError::TooManyItems { limit: 2 }));
    assert_eq!(fourth, Err(SendError::TooManyItems { limit: 2 }));
    assert_eq!(
        ends.port.take_outbound(10),
        vec![item(1, b"a"), item(2, b"b")]
    );
}
