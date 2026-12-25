use bytes::Bytes;
use ostrel_backend::types::{CallSelector, CancelRequest, StreamItem, StreamState};
use ostrel_backend::{Backend, Clock};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{CallSettings, PlainSealing, backend_clock, new_call, plain_place};

/// A channel call of the Backend with both channels granted `window`.
async fn channel_call(window: (u64, u64)) -> (FakeBackend, CallId) {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call(CallSettings::default(), backend_clock().now());
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    for direction in [StreamDirection::Up, StreamDirection::Down] {
        backend
            .grant(&StreamRef { call_id, direction }, window.0, window.1)
            .await
            .expect("the test grant is taken");
    }
    backend.take_calls();
    (backend, call_id)
}

fn stream(call_id: CallId, direction: StreamDirection) -> StreamRef {
    StreamRef { call_id, direction }
}

fn item(seq: u64) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from(format!("item {seq}")),
        charged: u64::try_from(format!("item {seq}").len()).expect("a test payload fits"),
    }
}

async fn append_items(
    backend: &FakeBackend,
    stream: &StreamRef,
    seqs: std::ops::RangeInclusive<u64>,
) {
    for seq in seqs {
        let answered = backend
            .append(stream, item(seq))
            .await
            .expect("the test item is appended");
        assert_eq!(
            answered,
            ostrel_backend::types::AppendResult::Ok,
            "item {seq}"
        );
    }
    backend.take_calls();
}

fn read_call(call_id: CallId, direction: StreamDirection, from_seq: u64) -> FakeCall {
    FakeCall::Read {
        stream: stream(call_id, direction),
        from_seq,
        max: STREAM_READ_BATCH,
    }
}

fn state_call(call_id: CallId, direction: StreamDirection) -> FakeCall {
    FakeCall::StreamState {
        stream: stream(call_id, direction),
    }
}

async fn state_of(backend: &FakeBackend, stream: &StreamRef) -> StreamState {
    backend
        .stream_state(stream)
        .await
        .expect("the stream state is read")
}

#[tokio::test]
async fn a_read_returns_the_entries_from_its_position_in_order() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=3).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(
        batch,
        Batch {
            entries: vec![item(1), item(2), item(3)],
            more: false,
            gap: false
        }
    );
    assert_eq!(
        backend.take_calls(),
        [read_call(call_id, StreamDirection::Up, 1)]
    );
}

#[tokio::test]
async fn a_reader_of_up_that_starts_at_two_leaves_item_one_to_the_header() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=3).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 2);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(batch.entries, vec![item(2), item(3)]);
    assert_eq!(
        backend.take_calls(),
        [read_call(call_id, StreamDirection::Up, 2)]
    );
}

#[tokio::test]
async fn the_reader_of_down_starts_at_the_first_entry() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    append_items(&backend, &stream(call_id, StreamDirection::Down), 1..=2).await;
    let mut reader = ChannelReader::down(plain_place(call_id));

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(batch.entries, vec![item(1), item(2)]);
    assert_eq!(
        backend.take_calls(),
        [read_call(call_id, StreamDirection::Down, 1)]
    );
}

#[tokio::test]
async fn a_full_batch_says_there_may_be_more_and_the_next_read_goes_on_from_the_last_entry() {
    let (backend, call_id) = channel_call((40, 100_000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=20).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let first = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the first read");
    let second = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the second read");

    assert_eq!(
        first,
        Batch {
            entries: (1..=16).map(item).collect(),
            more: true,
            gap: false
        }
    );
    assert_eq!(
        second,
        Batch {
            entries: (17..=20).map(item).collect(),
            more: false,
            gap: false
        }
    );
    assert_eq!(
        backend.take_calls(),
        [
            read_call(call_id, StreamDirection::Up, 1),
            read_call(call_id, StreamDirection::Up, 17)
        ]
    );
}

#[tokio::test]
async fn exactly_one_batch_of_entries_says_there_may_be_more() {
    let (backend, call_id) = channel_call((40, 100_000)).await;
    append_items(&backend, &stream(call_id, StreamDirection::Up), 1..=16).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(batch.entries.len(), 16);
    assert!(batch.more);
}

#[tokio::test]
async fn an_entry_is_never_forwarded_twice() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=2).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);
    reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the first read");
    append_items(&backend, &up, 3..=3).await;

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the second read");

    assert_eq!(batch.entries, vec![item(3)]);
}

#[tokio::test]
async fn a_channel_with_nothing_new_gives_an_empty_batch_and_keeps_its_position() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let empty = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the empty channel");
    append_items(&backend, &stream(call_id, StreamDirection::Up), 1..=1).await;
    let found = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel after");

    assert_eq!(
        empty,
        Batch {
            entries: Vec::new(),
            more: false,
            gap: false
        }
    );
    assert_eq!(found.entries, vec![item(1)]);
}

#[tokio::test]
async fn the_end_marker_is_forwarded_last_and_ends_the_reader() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=2).await;
    backend
        .append(&up, StreamItem::End { seq: 3 })
        .await
        .expect("the end marker is appended");
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(
        batch.entries,
        vec![item(1), item(2), StreamItem::End { seq: 3 }]
    );
    assert!(reader.is_ended());
}

#[tokio::test]
async fn a_reader_that_forwarded_the_end_marker_reads_nothing_more() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    backend
        .append(&up, StreamItem::End { seq: 1 })
        .await
        .expect("the end marker is appended");
    let mut reader = ChannelReader::up(plain_place(call_id), 1);
    reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the first read");
    backend.take_calls();

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the read after the end");

    assert_eq!(
        batch,
        Batch {
            entries: Vec::new(),
            more: false,
            gap: false
        }
    );
    assert_eq!(backend.take_calls(), []);
}

#[tokio::test]
async fn a_reader_that_is_not_at_the_first_entry_the_channel_holds_forwards_nothing_past_the_gap() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=4).await;
    ChannelReader::up(plain_place(call_id), 3)
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("another reader trims the channel");
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(
        batch,
        Batch {
            entries: Vec::new(),
            more: false,
            gap: true
        }
    );
}

#[tokio::test]
async fn a_reader_ahead_of_the_trimmed_part_of_the_log_finds_no_gap() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    let up = stream(call_id, StreamDirection::Up);
    append_items(&backend, &up, 1..=5).await;
    ChannelReader::up(plain_place(call_id), 4)
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("another reader trims the channel");
    let mut reader = ChannelReader::up(plain_place(call_id), 5);

    let batch = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the channel is read");

    assert_eq!(
        batch,
        Batch {
            entries: vec![item(5)],
            more: false,
            gap: false
        }
    );
}

#[tokio::test]
async fn a_read_the_backend_failed_leaves_the_position_where_it_was() {
    let (backend, call_id) = channel_call((8, 1000)).await;
    append_items(&backend, &stream(call_id, StreamDirection::Up), 1..=2).await;
    let mut reader = ChannelReader::up(plain_place(call_id), 1);
    backend.fail(FailingMethod::Read, 1);

    let failed = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await;
    let again = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await
        .expect("the second read");

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(again.entries, vec![item(1), item(2)]);
}

#[tokio::test]
async fn a_channel_the_call_does_not_have_is_an_error() {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call(CallSettings::default(), backend_clock().now());
    call.record.exchange_pattern = ExchangePattern::RequestStream.into();
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    let mut reader = ChannelReader::up(plain_place(call_id), 1);

    let failed = reader
        .read(&backend, &PlainSealing::new().await.sealer())
        .await;

    assert!(failed.is_err(), "{failed:?}");
}

fn credits(items: u32, bytes: u64) -> Credits {
    Credits { items, bytes }
}

#[tokio::test]
async fn nothing_is_told_while_the_grant_is_what_the_client_was_told() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::up(call_id, 4, 100);

    let grant = forwarder
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert_eq!(grant.credits, None);
    assert_eq!(
        backend.take_calls(),
        [state_call(call_id, StreamDirection::Up)]
    );
}

#[tokio::test]
async fn the_credits_told_are_what_the_grant_grew_by_in_items_and_in_bytes() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::up(call_id, 4, 100);
    backend
        .grant(&stream(call_id, StreamDirection::Up), 7, 130)
        .await
        .expect("the grant is raised");

    let grant = forwarder
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert_eq!(grant.credits, Some(credits(3, 30)));
}

#[tokio::test]
async fn credits_are_told_once() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::down(call_id, 4, 100);
    backend
        .grant(&stream(call_id, StreamDirection::Down), 6, 100)
        .await
        .expect("the grant is raised");

    let first = forwarder.forward(&backend).await.expect("the first read");
    let second = forwarder.forward(&backend).await.expect("the second read");

    assert_eq!(first.credits, Some(credits(2, 0)));
    assert_eq!(second.credits, None);
}

#[tokio::test]
async fn a_grant_in_bytes_alone_is_told() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::down(call_id, 4, 100);
    backend
        .grant(&stream(call_id, StreamDirection::Down), 4, 164)
        .await
        .expect("the grant is raised");

    let grant = forwarder
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert_eq!(grant.credits, Some(credits(0, 64)));
}

#[tokio::test]
async fn a_grant_the_client_was_told_of_before_it_began_is_not_told_again() {
    let (backend, call_id) = channel_call((4, 100)).await;
    backend
        .grant(&stream(call_id, StreamDirection::Up), 9, 100)
        .await
        .expect("the grant is raised");
    let mut forwarder = CreditForwarder::up(call_id, 9, 100);

    let grant = forwarder
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert_eq!(grant.credits, None);
}

#[tokio::test]
async fn a_grant_more_than_a_frame_can_say_is_told_in_two_frames() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::up(call_id, 0, 100);
    let over = u64::from(u32::MAX) + 10;
    backend
        .grant(&stream(call_id, StreamDirection::Up), over, 100)
        .await
        .expect("the grant is raised");

    let first = forwarder.forward(&backend).await.expect("the first read");
    let second = forwarder.forward(&backend).await.expect("the second read");

    assert_eq!(first.credits, Some(credits(u32::MAX, 0)));
    assert_eq!(second.credits, Some(credits(10, 0)));
}

#[tokio::test]
async fn the_grant_of_a_live_channel_of_a_running_call_reads_as_open() {
    let (backend, call_id) = channel_call((4, 100)).await;

    let grant = CreditForwarder::up(call_id, 4, 100)
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert!(!grant.closed);
}

#[tokio::test]
async fn the_grant_of_a_channel_the_client_closed_reads_as_closed() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let up = stream(call_id, StreamDirection::Up);
    backend
        .append(&up, StreamItem::End { seq: 1 })
        .await
        .expect("the end marker is appended");
    assert!(state_of(&backend, &up).await.closed);

    let grant = CreditForwarder::up(call_id, 4, 100)
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert!(grant.closed);
}

#[tokio::test]
async fn the_grant_of_a_channel_of_a_call_that_ended_reads_as_closed() {
    let (backend, call_id) = channel_call((4, 100)).await;
    backend
        .cancel(
            CallSelector::CallId(call_id),
            CancelRequest {
                reason: "the caller went away".to_owned(),
                by: "orders-app".to_owned(),
            },
        )
        .await
        .expect("the call is cancelled");
    let up = stream(call_id, StreamDirection::Up);
    let state = state_of(&backend, &up).await;
    assert!(state.call_terminal);
    assert!(!state.closed, "the cancel ends the call, not the channel");

    let grant = CreditForwarder::up(call_id, 4, 100)
        .forward(&backend)
        .await
        .expect("the grant is read");

    assert!(grant.closed);
}

#[tokio::test]
async fn a_grant_the_backend_failed_to_read_is_read_again_and_told_then() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut forwarder = CreditForwarder::up(call_id, 4, 100);
    backend
        .grant(&stream(call_id, StreamDirection::Up), 6, 100)
        .await
        .expect("the grant is raised");
    backend.fail(FailingMethod::StreamState, 1);

    let failed = forwarder.forward(&backend).await;
    let again = forwarder.forward(&backend).await.expect("the second read");

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(again.credits, Some(credits(2, 0)));
}
