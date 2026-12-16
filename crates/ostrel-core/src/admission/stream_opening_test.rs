use ostrel_config::ByteSize;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::{EffectiveStream, SourceLayer, Sourced, builtin_policy};

use super::*;

fn stream(window_items: u32, window_bytes: u64, max_item_bytes: u64) -> EffectiveStream {
    let mut stream = builtin_policy().stream;
    stream.window_items = Sourced::new(window_items, SourceLayer::Op);
    stream.window_bytes = Sourced::new(ByteSize::from_bytes(window_bytes), SourceLayer::Op);
    stream.max_item_bytes = Sourced::new(ByteSize::from_bytes(max_item_bytes), SourceLayer::Op);
    stream
}

fn credits(items: u32, bytes: u64) -> CallOptions {
    CallOptions {
        initial_credits: items,
        initial_credit_bytes: bytes,
        ..CallOptions::default()
    }
}

fn window(items: u64, bytes: u64) -> Window {
    Window { items, bytes }
}

#[test]
fn each_exchange_pattern_opens_the_channels_it_has() {
    let stream = stream(4, 100, 20);
    let options = CallOptions::default();

    let opened = [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ]
    .map(|pattern| StreamOpening::of(pattern, &stream, &options, None));

    assert_eq!(
        opened,
        [
            Some(StreamOpening {
                up: None,
                down: Some(window(4, 100)),
                first_item: None
            }),
            Some(StreamOpening {
                up: Some(window(4, 100)),
                down: None,
                first_item: None
            }),
            Some(StreamOpening {
                up: Some(window(4, 100)),
                down: Some(window(4, 100)),
                first_item: None
            }),
        ]
    );
}

#[test]
fn a_call_that_is_not_streaming_opens_no_channel() {
    let stream = stream(4, 100, 20);

    for pattern in [
        ExchangePattern::RequestResponse,
        ExchangePattern::Unspecified,
    ] {
        assert_eq!(
            StreamOpening::of(pattern, &stream, &credits(2, 2), Some(b"item")),
            None,
            "{pattern:?}"
        );
    }
}

#[test]
fn the_header_payload_is_item_one_only_where_the_caller_sends_items() {
    let stream = stream(4, 100, 20);
    let options = CallOptions::default();

    let first_items = [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ]
    .map(|pattern| {
        StreamOpening::of(pattern, &stream, &options, Some(b"abc"))
            .and_then(|opening| opening.first_item)
            .map(|first| first.stored)
    });

    assert_eq!(
        first_items,
        [
            None,
            Some(Bytes::from_static(b"abc")),
            Some(Bytes::from_static(b"abc"))
        ]
    );
}

#[test]
fn a_payload_of_no_bytes_is_an_item() {
    let stream = stream(4, 100, 20);

    let opening = StreamOpening::of(
        ExchangePattern::Channel,
        &stream,
        &CallOptions::default(),
        Some(b""),
    );

    assert_eq!(
        opening
            .and_then(|opening| opening.first_item)
            .map(|first| first.stored),
        Some(Bytes::new())
    );
}

#[test]
fn what_the_caller_can_hold_is_lowered_to_the_window_item_by_item_and_byte_by_byte() {
    let stream = stream(4, 100, 20);
    let cases = [
        ((0, 0), (4, 100)),
        ((2, 30), (2, 30)),
        ((4, 100), (4, 100)),
        ((5, 101), (4, 100)),
        ((1, 0), (1, 100)),
        ((0, 1), (4, 1)),
        ((u32::MAX, u64::MAX), (4, 100)),
    ];

    for ((items, bytes), (granted_items, granted_bytes)) in cases {
        let opening = StreamOpening::of(
            ExchangePattern::RequestStream,
            &stream,
            &credits(items, bytes),
            None,
        );

        assert_eq!(
            opening.map(|opening| opening.down),
            Some(Some(window(granted_items, granted_bytes))),
            "credits {items} items, {bytes} bytes"
        );
    }
}

#[test]
fn the_credits_of_a_caller_never_change_the_window_of_up() {
    let opening = StreamOpening::of(
        ExchangePattern::StreamRequest,
        &stream(4, 100, 20),
        &credits(1, 1),
        None,
    );

    assert_eq!(
        opening.map(|opening| opening.up),
        Some(Some(window(4, 100)))
    );
}

#[test]
fn the_first_item_is_limited_by_the_smaller_of_the_item_limit_and_the_window_of_bytes() {
    let limits = [
        (stream(4, 100, 20), 20),
        (stream(4, 8, 20), 8),
        (stream(4, 20, 20), 20),
        (stream(4, 0, 20), 0),
    ];

    for (stream, limit) in limits {
        assert_eq!(first_item_limit(&stream), ByteSize::from_bytes(limit));
    }
}

mod sealed_first_item {
    use bytes::Bytes;
    use ostrel_backend::types::{StreamDirection, StreamItem, StreamRef};
    use ostrel_backend::{Backend, Clock};
    use ostrel_proto::identifiers::CallId;

    use super::*;
    use crate::stream_seal::ChannelPlace;
    use crate::test_backend::FakeBackend;
    use crate::test_seal::seal_rig;
    use crate::test_support::{CallSettings, PlainSealing, backend_clock, new_call, plain_place};

    const FIRST: &[u8] = b"the first item of the header";

    async fn admitted_channel_call() -> (FakeBackend, CallId) {
        let backend = FakeBackend::new(backend_clock());
        let mut call = new_call(CallSettings::default(), backend_clock().now());
        call.record.exchange_pattern = ExchangePattern::Channel.into();
        let call_id = call.call_id;
        backend
            .admit(call)
            .await
            .expect("the test call is admitted");
        (backend, call_id)
    }

    fn up(call_id: CallId) -> StreamRef {
        StreamRef {
            call_id,
            direction: StreamDirection::Up,
        }
    }

    async fn opened_with(
        encrypt_payloads: bool,
        window_bytes: u64,
    ) -> (FakeBackend, CallId, Result<(), OpeningFailed>) {
        let (backend, call_id) = admitted_channel_call().await;
        let mut opening = StreamOpening::of(
            ExchangePattern::Channel,
            &stream(4, window_bytes, 100),
            &CallOptions::default(),
            Some(FIRST),
        )
        .expect("a channel call has an opening");
        let rig = seal_rig();
        let node = PlainSealing::sealing_by(std::sync::Arc::clone(&rig.seal)).await;
        let place = ChannelPlace {
            encrypt_payloads,
            ..plain_place(call_id)
        };
        opening
            .seal_first_item(&node.sealer(), &place)
            .await
            .expect("the first item seals");
        let opened = opening.open(&backend, call_id).await;
        (backend, call_id, opened)
    }

    #[tokio::test]
    async fn the_first_item_is_an_envelope_in_the_backend_and_charged_the_bytes_the_header_carried()
    {
        let length = u64::try_from(FIRST.len()).expect("a test payload fits");

        let (backend, call_id, opened) = opened_with(true, length).await;

        opened.expect("a first item of exactly the window of bytes is taken sealed");
        let stored = backend
            .read(&up(call_id), 1, 1)
            .await
            .expect("the first item reads");
        let [
            StreamItem::Item {
                seq: 1,
                payload,
                charged,
            },
        ] = stored.as_slice()
        else {
            panic!("the channel holds {stored:?}");
        };
        assert!(
            !payload.windows(FIRST.len()).any(|window| window == FIRST),
            "the plaintext is in the Backend"
        );
        assert_eq!(*charged, length);
    }

    #[tokio::test]
    async fn the_first_item_of_an_op_that_does_not_encrypt_is_stored_as_it_came() {
        let length = u64::try_from(FIRST.len()).expect("a test payload fits");

        let (backend, call_id, opened) = opened_with(false, length).await;

        opened.expect("the first item is taken");
        assert_eq!(
            backend.read(&up(call_id), 1, 1).await.expect("it reads"),
            vec![StreamItem::Item {
                seq: 1,
                payload: Bytes::from_static(FIRST),
                charged: length,
            }]
        );
    }
}
