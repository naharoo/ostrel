use ostrel_config::ByteSize;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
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
    use ostrel_gateway_proto::identifiers::CallId;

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

mod first_item_key_failures {
    use std::sync::Arc;
    use std::time::Duration;

    use ostrel_backend::Clock;
    use ostrel_crypto::ProviderError;
    use ostrel_gateway_proto::identifiers::CallId;
    use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

    use super::*;
    use crate::node_clock::NodeClock;
    use crate::payload_seal::SealFailure;
    use crate::stream_seal::{ChannelPlace, StreamSealer};
    use crate::test_backend::FakeBackend;
    use crate::test_seal::{SealRig, seal_rig};
    use crate::test_support::{AutoClock, auto_local_clock, backend_clock, plain_place};

    const FIRST: &[u8] = b"the first item of the header";

    fn channel_opening() -> StreamOpening {
        StreamOpening::of(
            ExchangePattern::Channel,
            &stream(4, 100, 100),
            &CallOptions::default(),
            Some(FIRST),
        )
        .expect("a channel call has an opening")
    }

    struct Node {
        rig: SealRig,
        local: Arc<AutoClock>,
        clock: NodeClock,
    }

    impl Node {
        async fn new() -> Self {
            let backend = FakeBackend::new(backend_clock());
            let local = auto_local_clock();
            let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
                .await
                .expect("the fake Backend answers its time");
            Self {
                rig: seal_rig(),
                local,
                clock,
            }
        }

        fn place_due_in(&self, left: Duration) -> ChannelPlace {
            let now = self
                .clock
                .backend_now()
                .expect("the Backend time is in range");
            ChannelPlace {
                encrypt_payloads: true,
                deadline: ostrel_gateway_proto::identifiers::Ts::try_from(
                    now.unix_micros() + i64::try_from(left.as_micros()).expect("fits"),
                )
                .expect("a deadline"),
                ..plain_place(CallId::generate())
            }
        }

        async fn seal(
            &self,
            opening: &mut StreamOpening,
            place: &ChannelPlace,
        ) -> Result<(), SealFailure> {
            opening
                .seal_first_item(&StreamSealer::new(&self.rig.seal, &self.clock), place)
                .await
        }
    }

    fn unavailable() -> ProviderError {
        ProviderError::Unavailable {
            reason: "no route".to_owned(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_provider_that_refuses_the_key_fails_the_first_item_at_once_and_leaves_the_opening_as_it_was()
     {
        let node = Node::new().await;
        node.rig.provider.fail_next([ProviderError::Refused {
            reason: "key disabled".to_owned(),
        }]);
        let place = node.place_due_in(Duration::from_secs(10));
        let mut opening = channel_opening();
        let before = opening.clone();
        let started = node.local.now();

        let failure = node.seal(&mut opening, &place).await;

        let Err(SealFailure::KeyUnavailable { transient, .. }) = failure else {
            panic!("the first item sealed or failed otherwise: {failure:?}");
        };
        assert!(!transient, "a refusal is not a key that may still come");
        assert_eq!(node.rig.provider.asked(), 1, "a refusal is not asked again");
        assert_eq!(opening, before, "nothing of the first item was replaced");
        assert_eq!(node.local.now(), started, "no wait was made");
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_that_could_not_be_had_at_first_is_asked_again_after_the_backoff_floor_and_the_first_item_seals()
     {
        let node = Node::new().await;
        node.rig.provider.fail_next([unavailable(), unavailable()]);
        let place = node.place_due_in(Duration::from_secs(10));
        let mut opening = channel_opening();
        let started = node.local.now();

        node.seal(&mut opening, &place)
            .await
            .expect("the first item seals once the key comes");

        assert_eq!(node.rig.provider.asked(), 3);
        assert_eq!(
            node.local.now().unix_micros() - started.unix_micros(),
            100_000,
            "two waits of the backoff floor on the injected clock"
        );
        let sealed = opening
            .first_item
            .expect("the opening keeps its first item");
        assert!(
            !sealed
                .stored
                .windows(FIRST.len())
                .any(|window| window == FIRST),
            "the plaintext is in what the Backend is to hold"
        );
        assert_eq!(
            sealed.charged,
            u64::try_from(FIRST.len()).expect("a test payload fits"),
            "the item is charged the bytes the caller sent"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_provider_that_stays_unavailable_is_asked_until_a_wait_would_leave_under_a_try_floor_of_the_deadline()
     {
        for (left_ms, asked) in [(150, 2), (149, 1)] {
            let node = Node::new().await;
            node.rig.provider.fail_next(vec![unavailable(); 100]);
            let place = node.place_due_in(Duration::from_millis(left_ms));
            let mut opening = channel_opening();
            let before = opening.clone();

            let failure = node.seal(&mut opening, &place).await;

            let Err(SealFailure::KeyUnavailable { transient, .. }) = failure else {
                panic!("{left_ms} ms: {failure:?}");
            };
            assert!(transient, "{left_ms} ms");
            assert_eq!(node.rig.provider.asked(), asked, "{left_ms} ms");
            assert_eq!(opening, before, "{left_ms} ms");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_opening_without_a_first_item_asks_the_provider_for_nothing() {
        let node = Node::new().await;
        node.rig.provider.fail_next([ProviderError::Refused {
            reason: "key disabled".to_owned(),
        }]);
        let place = node.place_due_in(Duration::from_secs(10));
        let mut opening = StreamOpening::of(
            ExchangePattern::RequestStream,
            &stream(4, 100, 100),
            &CallOptions::default(),
            Some(FIRST),
        )
        .expect("a request stream has an opening");

        node.seal(&mut opening, &place)
            .await
            .expect("there is nothing to seal");

        assert_eq!(node.rig.provider.asked(), 0);
    }
}
