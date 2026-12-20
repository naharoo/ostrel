use ostrel_backend::types::StreamItem;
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

fn item(seq: u64, payload: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from_static(payload.as_bytes()),
        charged: u64::try_from(payload.len()).expect("a test payload fits"),
    }
}

async fn state_of(
    backend: &FakeBackend,
    call_id: CallId,
    direction: StreamDirection,
) -> ostrel_backend::types::StreamState {
    backend
        .stream_state(&stream(call_id, direction))
        .await
        .expect("the stream state is read")
}

async fn send(
    writer: &ChannelWriter,
    backend: &FakeBackend,
    seq: u64,
    payload: &'static str,
) -> Result<(), WriteRefused> {
    writer
        .item(
            backend,
            &PlainSealing::new().await.sealer(),
            seq,
            Bytes::from_static(payload.as_bytes()),
        )
        .await
}

#[tokio::test]
async fn an_item_within_the_grant_is_appended_with_the_seq_the_client_gave() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);

    let written = send(&writer, &backend, 1, "abc").await;

    assert!(written.is_ok(), "{written:?}");
    assert_eq!(
        backend.take_calls(),
        [FakeCall::Append {
            stream: stream(call_id, StreamDirection::Up),
            item: item(1, "abc")
        }]
    );
    let state = state_of(&backend, call_id, StreamDirection::Up).await;
    assert_eq!((state.last_seq, state.cum_bytes), (1, 3));
}

#[tokio::test]
async fn an_item_past_the_grant_of_items_is_refused_for_credit() {
    let (backend, call_id) = channel_call((1, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "a")
        .await
        .expect("item 1 is taken");

    let written = send(&writer, &backend, 2, "b").await;

    assert!(
        matches!(written, Err(WriteRefused::NoCredit)),
        "{written:?}"
    );
    let state = state_of(&backend, call_id, StreamDirection::Up).await;
    assert_eq!(state.last_seq, 1);
}

#[tokio::test]
async fn an_item_past_the_grant_of_bytes_is_refused_for_credit() {
    let (backend, call_id) = channel_call((4, 4)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");

    let written = send(&writer, &backend, 2, "ab").await;

    assert!(
        matches!(written, Err(WriteRefused::NoCredit)),
        "{written:?}"
    );
}

#[tokio::test]
async fn an_item_exactly_at_the_grant_is_taken() {
    let (backend, call_id) = channel_call((2, 5)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");

    let written = send(&writer, &backend, 2, "de").await;

    assert!(written.is_ok(), "{written:?}");
}

#[tokio::test]
async fn an_item_that_skips_a_seq_is_out_of_order_and_writes_nothing() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);

    let written = send(&writer, &backend, 2, "a").await;

    assert!(
        matches!(written, Err(WriteRefused::OutOfOrder)),
        "{written:?}"
    );
    let state = state_of(&backend, call_id, StreamDirection::Up).await;
    assert_eq!(state.last_seq, 0);
}

#[tokio::test]
async fn an_item_sent_twice_is_taken_once() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");

    let again = send(&writer, &backend, 1, "abc").await;

    assert!(again.is_ok(), "{again:?}");
    let state = state_of(&backend, call_id, StreamDirection::Up).await;
    assert_eq!((state.last_seq, state.cum_bytes), (1, 3));
}

#[tokio::test]
async fn another_payload_at_a_taken_seq_is_out_of_order() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");

    let written = send(&writer, &backend, 1, "abd").await;

    assert!(
        matches!(written, Err(WriteRefused::OutOfOrder)),
        "{written:?}"
    );
}

#[tokio::test]
async fn a_half_close_is_appended_with_the_seq_the_client_gave() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");
    backend.take_calls();

    let closed = writer.half_close(&backend, 2).await;

    assert!(closed.is_ok(), "{closed:?}");
    assert_eq!(
        backend.take_calls(),
        [FakeCall::Append {
            stream: stream(call_id, StreamDirection::Up),
            item: StreamItem::End { seq: 2 }
        }]
    );
    assert!(
        state_of(&backend, call_id, StreamDirection::Up)
            .await
            .closed
    );
}

#[tokio::test]
async fn a_half_close_that_skips_an_item_is_out_of_order() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");

    let closed = writer.half_close(&backend, 3).await;

    assert!(
        matches!(closed, Err(WriteRefused::OutOfOrder)),
        "{closed:?}"
    );
    assert!(
        !state_of(&backend, call_id, StreamDirection::Up)
            .await
            .closed
    );
}

#[tokio::test]
async fn a_half_close_below_the_next_seq_is_out_of_order() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "abc")
        .await
        .expect("item 1 is taken");
    send(&writer, &backend, 2, "abc")
        .await
        .expect("item 2 is taken");

    let closed = writer.half_close(&backend, 2).await;

    assert!(
        matches!(closed, Err(WriteRefused::OutOfOrder)),
        "{closed:?}"
    );
}

#[tokio::test]
async fn a_half_close_sent_twice_changes_nothing() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    writer
        .half_close(&backend, 1)
        .await
        .expect("the first is taken");

    let again = writer.half_close(&backend, 1).await;

    assert!(again.is_ok(), "{again:?}");
    let state = state_of(&backend, call_id, StreamDirection::Up).await;
    assert_eq!((state.last_seq, state.closed), (1, true));
}

#[tokio::test]
async fn a_half_close_needs_no_credit() {
    let (backend, call_id) = channel_call((1, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    send(&writer, &backend, 1, "a")
        .await
        .expect("item 1 is taken");

    let closed = writer.half_close(&backend, 2).await;

    assert!(closed.is_ok(), "{closed:?}");
}

#[tokio::test]
async fn an_item_after_the_half_close_is_refused_as_closed() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    writer
        .half_close(&backend, 1)
        .await
        .expect("the end is taken");

    let written = send(&writer, &backend, 2, "a").await;

    assert!(matches!(written, Err(WriteRefused::Closed)), "{written:?}");
}

#[tokio::test]
async fn an_append_the_backend_fails_is_not_repeated() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);
    backend.fail(FailingMethod::Append, 1);

    let written = send(&writer, &backend, 1, "a").await;

    assert!(
        matches!(written, Err(WriteRefused::Backend(_))),
        "{written:?}"
    );
    assert_eq!(backend.take_calls().len(), 1);
}

#[tokio::test]
async fn a_channel_the_call_does_not_have_is_the_backends_to_refuse() {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call(CallSettings::default(), backend_clock().now());
    call.record.exchange_pattern = ExchangePattern::RequestStream.into();
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    let writer = ChannelWriter::new(plain_place(call_id), StreamDirection::Up);

    let written = send(&writer, &backend, 1, "a").await;

    assert!(
        matches!(
            written,
            Err(WriteRefused::Backend(BackendError::Invalid { .. }))
        ),
        "{written:?}"
    );
}

fn grant_call(call_id: CallId, items: u64, bytes: u64) -> FakeCall {
    FakeCall::Grant {
        stream: stream(call_id, StreamDirection::Down),
        granted_seq: items,
        granted_bytes: bytes,
    }
}

fn state_call(call_id: CallId) -> FakeCall {
    FakeCall::StreamState {
        stream: stream(call_id, StreamDirection::Down),
    }
}

#[tokio::test]
async fn the_first_credits_add_to_the_grant_the_backend_holds() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);

    let granted = grants.add(&backend, 2, 10).await;

    assert!(granted.is_ok(), "{granted:?}");
    assert_eq!(
        backend.take_calls(),
        [state_call(call_id), grant_call(call_id, 6, 110)]
    );
}

#[tokio::test]
async fn later_credits_add_to_the_total_kept_without_reading_the_backend_again() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    grants
        .add(&backend, 2, 10)
        .await
        .expect("the first is granted");
    backend.take_calls();

    grants
        .add(&backend, 3, 5)
        .await
        .expect("the second is granted");

    assert_eq!(backend.take_calls(), [grant_call(call_id, 9, 115)]);
}

#[tokio::test]
async fn credits_of_nothing_send_nothing() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);

    let granted = grants.add(&backend, 0, 0).await;

    assert!(granted.is_ok(), "{granted:?}");
    assert_eq!(backend.take_calls(), []);
}

#[tokio::test]
async fn credits_of_items_alone_and_of_bytes_alone_are_granted() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    grants.add(&backend, 1, 0).await.expect("items are granted");
    grants.add(&backend, 0, 7).await.expect("bytes are granted");

    assert_eq!(
        backend.take_calls(),
        [
            state_call(call_id),
            grant_call(call_id, 5, 100),
            grant_call(call_id, 5, 107)
        ]
    );
}

#[tokio::test]
async fn a_total_saturates_instead_of_wrapping() {
    let (backend, call_id) = channel_call((4, u64::MAX - 1)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);

    grants
        .add(&backend, 1, 5)
        .await
        .expect("the credits are granted");

    assert_eq!(
        backend.take_calls(),
        [state_call(call_id), grant_call(call_id, 5, u64::MAX)]
    );
}

#[tokio::test]
async fn a_grant_the_backend_failed_is_in_the_total_the_next_credits_grant() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    backend.fail(FailingMethod::Grant, 1);

    let failed = grants.add(&backend, 2, 10).await;
    let repaired = grants.add(&backend, 1, 5).await;

    assert!(failed.is_err(), "{failed:?}");
    assert!(repaired.is_ok(), "{repaired:?}");
    assert_eq!(
        backend.take_calls(),
        [
            state_call(call_id),
            grant_call(call_id, 6, 110),
            grant_call(call_id, 7, 115)
        ]
    );
}

#[tokio::test]
async fn a_grant_the_backend_failed_is_granted_again_by_credits_of_nothing_and_only_once_it_is_taken()
 {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    backend.fail(FailingMethod::Grant, 1);
    let failed = grants.add(&backend, 2, 10).await;
    assert!(failed.is_err(), "{failed:?}");
    assert!(grants.is_unconfirmed());

    let again = grants.add(&backend, 0, 0).await;
    let nothing_more = grants.add(&backend, 0, 0).await;

    assert!(again.is_ok(), "{again:?}");
    assert!(nothing_more.is_ok(), "{nothing_more:?}");
    assert!(!grants.is_unconfirmed());
    assert_eq!(
        backend.take_calls(),
        [
            state_call(call_id),
            grant_call(call_id, 6, 110),
            grant_call(call_id, 6, 110)
        ],
        "the whole total is granted again, once"
    );
}

#[tokio::test]
async fn credits_whose_state_the_backend_failed_to_read_are_part_of_the_next_grant() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    backend.fail(FailingMethod::StreamState, 1);

    let failed = grants.add(&backend, 2, 10).await;
    let next = grants.add(&backend, 3, 5).await;

    assert!(failed.is_err(), "{failed:?}");
    assert!(next.is_ok(), "{next:?}");
    assert_eq!(
        backend.take_calls(),
        [
            state_call(call_id),
            state_call(call_id),
            grant_call(call_id, 9, 115)
        ],
        "the credits of the frame whose state read failed are in the total the next frame grants"
    );
}

#[tokio::test]
async fn pending_credits_are_not_lost_when_the_next_state_read_fails_too() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    backend.fail(FailingMethod::StreamState, 2);

    grants
        .add(&backend, 1, 1)
        .await
        .expect_err("first read fails");
    grants
        .add(&backend, 1, 1)
        .await
        .expect_err("second read fails");
    grants
        .add(&backend, 1, 1)
        .await
        .expect("third frame is granted");

    assert_eq!(
        backend.take_calls().last(),
        Some(&grant_call(call_id, 7, 103))
    );
}

#[tokio::test]
async fn a_frame_of_nothing_grants_what_an_earlier_state_failure_left_pending() {
    let (backend, call_id) = channel_call((4, 100)).await;
    let mut grants = ChannelGrants::new(call_id, StreamDirection::Down);
    backend.fail(FailingMethod::StreamState, 1);
    grants
        .add(&backend, 2, 10)
        .await
        .expect_err("the read fails");
    backend.take_calls();

    grants
        .add(&backend, 0, 0)
        .await
        .expect("pending credits are granted");

    assert_eq!(
        backend.take_calls(),
        [state_call(call_id), grant_call(call_id, 6, 110)]
    );
}

#[test]
fn the_directions_are_named_from_the_side_that_sends() {
    let call_id = CallId::generate();

    assert_eq!(
        ChannelWriter::up(plain_place(call_id)),
        ChannelWriter::new(plain_place(call_id), StreamDirection::Up)
    );
    assert_eq!(
        ChannelWriter::down(plain_place(call_id)),
        ChannelWriter::new(plain_place(call_id), StreamDirection::Down)
    );
    assert_eq!(
        ChannelGrants::up(call_id),
        ChannelGrants::new(call_id, StreamDirection::Up)
    );
    assert_eq!(
        ChannelGrants::down(call_id),
        ChannelGrants::new(call_id, StreamDirection::Down)
    );
    assert_ne!(
        ChannelWriter::up(plain_place(call_id)),
        ChannelWriter::down(plain_place(call_id))
    );
    assert_ne!(ChannelGrants::up(call_id), ChannelGrants::down(call_id));
}

mod sealed_items {
    use super::*;
    use crate::stream_seal::ChannelPlace;
    use crate::test_seal::seal_rig;

    const PLAINTEXT: &str = "the item marker";

    fn sealed_place(call_id: CallId) -> ChannelPlace {
        ChannelPlace {
            encrypt_payloads: true,
            ..plain_place(call_id)
        }
    }

    async fn send_sealed(
        writer: &ChannelWriter,
        backend: &FakeBackend,
        sealing: &PlainSealing,
        seq: u64,
        plaintext: &'static str,
    ) -> Result<(), WriteRefused> {
        writer
            .item(
                backend,
                &sealing.sealer(),
                seq,
                Bytes::from_static(plaintext.as_bytes()),
            )
            .await
    }

    fn appended_payloads(backend: &FakeBackend) -> Vec<Bytes> {
        backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                let FakeCall::Append {
                    item: StreamItem::Item { payload, .. },
                    ..
                } = call
                else {
                    return None;
                };
                Some(payload)
            })
            .collect()
    }

    #[tokio::test]
    async fn a_sealed_item_sent_twice_is_appended_as_the_same_bytes_and_taken_once() {
        let (backend, call_id) = channel_call((4, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);
        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");

        let again = send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT).await;

        assert!(again.is_ok(), "{again:?}");
        let payloads = appended_payloads(&backend);
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0], payloads[1]);
        assert_ne!(payloads[0].as_ref(), PLAINTEXT.as_bytes());
        let state = state_of(&backend, call_id, StreamDirection::Up).await;
        assert_eq!(
            (state.last_seq, state.cum_bytes),
            (1, u64::try_from(PLAINTEXT.len()).expect("a length"))
        );
    }

    #[tokio::test]
    async fn a_clone_of_a_writer_resends_what_the_other_sealed() {
        let (backend, call_id) = channel_call((4, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);
        let clone = writer.clone();
        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");

        let again = send_sealed(&clone, &backend, &sealing, 1, PLAINTEXT).await;

        assert!(again.is_ok(), "{again:?}");
        assert!(writer.shares_item_memory(&clone));
    }

    #[tokio::test]
    async fn another_plaintext_of_the_same_length_at_a_taken_seq_of_a_sealed_channel_is_out_of_order()
     {
        let (backend, call_id) = channel_call((4, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);
        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");

        let written = send_sealed(&writer, &backend, &sealing, 1, "THE ITEM MARKER").await;

        assert!(
            matches!(written, Err(WriteRefused::OutOfOrder)),
            "{written:?}"
        );
    }

    #[tokio::test]
    async fn the_next_item_is_sealed_afresh_and_the_one_before_it_is_no_longer_remembered() {
        let (backend, call_id) = channel_call((4, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);
        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");
        send_sealed(&writer, &backend, &sealing, 2, PLAINTEXT)
            .await
            .expect("item 2 is taken");
        appended_payloads(&backend);

        let resent_first = send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT).await;

        assert!(
            matches!(resent_first, Err(WriteRefused::OutOfOrder)),
            "{resent_first:?}"
        );
        let resent_second = send_sealed(&writer, &backend, &sealing, 2, PLAINTEXT).await;
        assert!(resent_second.is_ok(), "{resent_second:?}");
    }

    #[tokio::test]
    async fn two_items_of_one_plaintext_are_sealed_apart_for_their_seqs() {
        let (backend, call_id) = channel_call((4, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);

        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");
        send_sealed(&writer, &backend, &sealing, 2, PLAINTEXT)
            .await
            .expect("item 2 is taken");

        let payloads = appended_payloads(&backend);
        assert_eq!(payloads.len(), 2);
        assert_ne!(payloads[0], payloads[1]);
    }

    #[tokio::test]
    async fn an_item_that_took_no_credit_is_resent_as_the_bytes_it_was_first_sealed_as() {
        let (backend, call_id) = channel_call((1, 100)).await;
        let sealing = PlainSealing::sealing_by(seal_rig().seal).await;
        let writer = ChannelWriter::new(sealed_place(call_id), StreamDirection::Up);
        send_sealed(&writer, &backend, &sealing, 1, PLAINTEXT)
            .await
            .expect("item 1 is taken");
        let refused = send_sealed(&writer, &backend, &sealing, 2, PLAINTEXT).await;
        assert!(
            matches!(refused, Err(WriteRefused::NoCredit)),
            "{refused:?}"
        );
        backend
            .grant(&stream(call_id, StreamDirection::Up), 4, 100)
            .await
            .expect("the grant is taken");
        appended_payloads(&backend);

        let resent = send_sealed(&writer, &backend, &sealing, 2, PLAINTEXT).await;

        assert!(resent.is_ok(), "{resent:?}");
        let state = state_of(&backend, call_id, StreamDirection::Up).await;
        assert_eq!(state.last_seq, 2);
    }
}
