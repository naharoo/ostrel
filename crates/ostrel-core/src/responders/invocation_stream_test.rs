use ostrel_backend::types::{StreamItem, StreamRef};
use ostrel_backend::{Backend, Clock};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{
    CallSettings, ORDERS_CONTRACT, PlainSealing, backend_clock, new_call, op, orders_revision,
    synced_revisions,
};

fn stream_policy() -> policy_snapshot::Stream {
    policy_snapshot::Stream {
        window_items: 4,
        window_bytes: 100,
        max_item_bytes: 20,
        max_items: None,
        idle_timeout_ms: 0,
        validate_items: true,
    }
}

/// A call of `pattern` the Backend admitted, and the invocation a responder claimed of it.
async fn claimed_call(
    pattern: ExchangePattern,
    stream: Option<policy_snapshot::Stream>,
) -> (FakeBackend, Invocation) {
    claimed_call_carrying(pattern, stream, false).await
}

/// Like `claimed_call`, for a call whose header did, or did not, carry item 1.
async fn claimed_call_carrying(
    pattern: ExchangePattern,
    stream: Option<policy_snapshot::Stream>,
    first_item_carried: bool,
) -> (FakeBackend, Invocation) {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let mut call = new_call(CallSettings::default(), backend_clock().now());
    call.record.exchange_pattern = pattern.into();
    call.record.first_item_carried = first_item_carried;
    if let Some(policy) = call.record.policy.as_mut() {
        policy.stream = stream;
    }
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    let claimed = invocation_of(call_id, pattern);
    backend.take_calls();
    (backend, claimed)
}

fn invocation_of(call_id: CallId, pattern: ExchangePattern) -> Invocation {
    let now = backend_clock().now();
    Invocation {
        forwarded_token: None,
        attempt_ref: ostrel_proto::identifiers::AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: op("acme.orders.v1.Orders/Create"),
        revision: ostrel_backend::types::RevisionNumber::try_from(1).expect("a revision number"),
        attempt_span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        encrypt_payloads: false,
        exchange_pattern: pattern,
        deadline: now,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: now,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
    }
}

fn stream_of(claimed: &Invocation, direction: StreamDirection) -> StreamRef {
    StreamRef {
        call_id: claimed.attempt_ref.call_id,
        direction,
    }
}

async fn grant(
    backend: &FakeBackend,
    claimed: &Invocation,
    direction: StreamDirection,
    n: (u64, u64),
) {
    backend
        .grant(&stream_of(claimed, direction), n.0, n.1)
        .await
        .expect("the test grant is taken");
}

async fn append(backend: &FakeBackend, claimed: &Invocation, item: StreamItem) {
    let appended = backend
        .append(&stream_of(claimed, StreamDirection::Up), item)
        .await
        .expect("the test item is appended");
    assert_eq!(appended, ostrel_backend::types::AppendResult::Ok);
}

/// What the node reads of the streams of `claimed`, with the revisions it holds.
async fn read_of(
    backend: &FakeBackend,
    claimed: &Invocation,
) -> Result<Option<InvocationStream>, StreamUnreadable> {
    let latest = synced_revisions(backend).await;
    backend.take_calls();
    let plain = PlainSealing::new().await;
    invocation_stream(backend, &latest, &plain.sealer(), claimed).await
}

/// The judge of the Responder's items of the orders contract: its `Order` message, the limits of `stream_policy`.
fn order_judge(max_items: Option<u64>, validate: bool) -> ItemJudge {
    let revision = orders_revision(ORDERS_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("the descriptor set decodes");
    let schema = ostrel_registry::schema_validation::PayloadSchema::new(
        pool.get_message_by_name("acme.orders.v1.Order")
            .expect("Order is declared"),
    )
    .expect("the schema is built");
    ItemJudge::new(
        ItemRules {
            max_item_bytes: 20,
            max_items,
            validate,
            schema,
        },
        Sender::Responder,
        0,
    )
}

fn limits(
    initial_credits: u32,
    initial_credit_bytes: u64,
    first_item: Option<&'static [u8]>,
) -> InvocationStream {
    InvocationStream {
        window_items: 4,
        window_bytes: 100,
        max_item_bytes: 20,
        max_items: None,
        initial_credits,
        initial_credit_bytes,
        first_item: first_item.map(Bytes::from_static),
        down_judge: None,
    }
}

/// `limits` for a pattern that sends items: the judge of them is there.
fn limits_with_judge(stream: InvocationStream, judge: ItemJudge) -> InvocationStream {
    InvocationStream {
        down_judge: Some(judge),
        ..stream
    }
}

#[tokio::test]
async fn an_invocation_of_a_unary_call_has_no_stream_and_reads_nothing() {
    let (backend, claimed) = claimed_call(ExchangePattern::RequestResponse, None).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(read.expect("nothing is read"), None);
    assert_eq!(backend.take_calls(), Vec::new());
}

#[tokio::test]
async fn a_request_stream_carries_the_grant_of_down_and_the_limits_of_its_policy() {
    let (backend, claimed) =
        claimed_call(ExchangePattern::RequestStream, Some(stream_policy())).await;
    grant(&backend, &claimed, StreamDirection::Down, (2, 30)).await;
    backend.take_calls();

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read"),
        Some(limits_with_judge(
            limits(2, 30, None),
            order_judge(None, true)
        ))
    );
    assert_eq!(
        backend.take_calls(),
        [
            FakeCall::Call {
                call_id: claimed.attempt_ref.call_id
            },
            FakeCall::StreamState {
                stream: stream_of(&claimed, StreamDirection::Down)
            },
        ]
    );
}

#[tokio::test]
async fn a_stream_request_carries_no_grant_and_the_first_item_of_up() {
    let (backend, claimed) =
        claimed_call_carrying(ExchangePattern::StreamRequest, Some(stream_policy()), true).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    append(
        &backend,
        &claimed,
        StreamItem::Item {
            seq: 1,
            payload: Bytes::from_static(b"abc"),
            charged: 3,
        },
    )
    .await;
    backend.take_calls();

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read"),
        Some(limits(0, 0, Some(b"abc")))
    );
    assert_eq!(
        backend.take_calls(),
        [
            FakeCall::Call {
                call_id: claimed.attempt_ref.call_id
            },
            FakeCall::StreamState {
                stream: stream_of(&claimed, StreamDirection::Up)
            },
            FakeCall::Read {
                stream: stream_of(&claimed, StreamDirection::Up),
                from_seq: 1,
                max: 1
            },
        ]
    );
}

#[tokio::test]
async fn a_channel_carries_the_grant_of_down_and_the_first_item_of_up() {
    let (backend, claimed) =
        claimed_call_carrying(ExchangePattern::Channel, Some(stream_policy()), true).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    grant(&backend, &claimed, StreamDirection::Down, (3, 60)).await;
    append(
        &backend,
        &claimed,
        StreamItem::Item {
            seq: 1,
            payload: Bytes::new(),
            charged: 0,
        },
    )
    .await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read"),
        Some(limits_with_judge(
            limits(3, 60, Some(b"")),
            order_judge(None, true)
        ))
    );
}

#[tokio::test]
async fn a_channel_whose_caller_sent_no_item_yet_has_no_first_item() {
    let (backend, claimed) = claimed_call(ExchangePattern::Channel, Some(stream_policy())).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read"),
        Some(limits_with_judge(
            limits(4, 100, None),
            order_judge(None, true)
        ))
    );
}

#[tokio::test]
async fn a_caller_that_half_closed_before_any_item_leaves_no_first_item() {
    let (backend, claimed) =
        claimed_call(ExchangePattern::StreamRequest, Some(stream_policy())).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    append(&backend, &claimed, StreamItem::End { seq: 1 }).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(read.expect("the stream is read"), Some(limits(0, 0, None)));
}

#[tokio::test]
async fn the_limit_on_the_number_of_items_is_carried_as_the_policy_states_it() {
    let policy = policy_snapshot::Stream {
        max_items: Some(7),
        ..stream_policy()
    };
    let (backend, claimed) = claimed_call(ExchangePattern::RequestStream, Some(policy)).await;
    grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read")
            .map(|stream| stream.max_items),
        Some(Some(7))
    );
}

#[tokio::test]
async fn a_channel_nobody_granted_is_not_open_and_its_invocation_is_not_told() {
    let cases = [
        (
            ExchangePattern::RequestStream,
            Vec::new(),
            StreamDirection::Down,
        ),
        (
            ExchangePattern::StreamRequest,
            Vec::new(),
            StreamDirection::Up,
        ),
        (ExchangePattern::Channel, Vec::new(), StreamDirection::Up),
        (
            ExchangePattern::Channel,
            vec![StreamDirection::Up],
            StreamDirection::Down,
        ),
        (
            ExchangePattern::Channel,
            vec![StreamDirection::Down],
            StreamDirection::Up,
        ),
    ];
    for (pattern, granted, missing) in cases {
        let (backend, claimed) = claimed_call(pattern, Some(stream_policy())).await;
        for direction in &granted {
            grant(&backend, &claimed, *direction, (4, 100)).await;
        }

        let read = read_of(&backend, &claimed).await;

        assert_eq!(
            read.expect_err("a channel is not open").to_string(),
            format!(
                "the {missing:?} channel of the streaming call {} was never granted",
                claimed.attempt_ref.call_id
            ),
            "{pattern:?} granted {granted:?}"
        );
    }
}

#[tokio::test]
async fn a_streaming_call_the_backend_does_not_hold_is_not_told() {
    let (backend, mut claimed) =
        claimed_call(ExchangePattern::RequestStream, Some(stream_policy())).await;
    claimed.attempt_ref.call_id = CallId::generate();

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect_err("the call is unknown").to_string(),
        format!(
            "the Backend holds no record of the streaming call {}",
            claimed.attempt_ref.call_id
        )
    );
}

#[tokio::test]
async fn a_streaming_call_whose_record_holds_no_stream_policy_is_not_told() {
    let (backend, claimed) = claimed_call(ExchangePattern::RequestStream, None).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect_err("the policy has no stream").to_string(),
        format!(
            "the record of the streaming call {} holds no stream policy",
            claimed.attempt_ref.call_id
        )
    );
}

#[tokio::test]
async fn a_backend_that_fails_a_read_of_the_streams_leaves_the_invocation_untold() {
    for failing in [
        FailingMethod::Call,
        FailingMethod::StreamState,
        FailingMethod::Read,
    ] {
        let (backend, claimed) =
            claimed_call_carrying(ExchangePattern::Channel, Some(stream_policy()), true).await;
        grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
        grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;
        backend.fail(failing, 1);

        let read = read_of(&backend, &claimed).await;

        assert!(
            matches!(read, Err(StreamUnreadable::Backend(_))),
            "{failing:?}: {read:?}"
        );
    }
}

#[tokio::test]
async fn a_header_that_carried_item_one_whose_append_never_landed_is_not_told() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let (backend, claimed) = claimed_call_carrying(pattern, Some(stream_policy()), true).await;
        grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
        if pattern == ExchangePattern::Channel {
            grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;
        }

        let read = read_of(&backend, &claimed).await;

        assert_eq!(
            read.expect_err("the first item is missing").to_string(),
            format!(
                "the header of the streaming call {} carried a first item that its channel does not hold",
                claimed.attempt_ref.call_id
            ),
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn a_header_that_carried_item_one_is_not_told_when_up_holds_only_an_end_at_seq_one() {
    let (backend, claimed) =
        claimed_call_carrying(ExchangePattern::StreamRequest, Some(stream_policy()), true).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    append(&backend, &claimed, StreamItem::End { seq: 1 }).await;

    let read = read_of(&backend, &claimed).await;

    assert!(
        matches!(read, Err(StreamUnreadable::FirstItemMissing { .. })),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_header_without_item_one_is_told_no_first_item_whatever_up_holds_by_then() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let (backend, claimed) = claimed_call_carrying(pattern, Some(stream_policy()), false).await;
        grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
        if pattern == ExchangePattern::Channel {
            grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;
        }
        append(
            &backend,
            &claimed,
            StreamItem::Item {
                seq: 1,
                payload: Bytes::from_static(b"sent after admission"),
                charged: 20,
            },
        )
        .await;

        let read = read_of(&backend, &claimed).await;

        assert_eq!(
            read.expect("the stream is read")
                .map(|stream| stream.first_item),
            Some(None),
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn a_header_that_carried_an_empty_item_one_is_told_an_empty_first_item() {
    let (backend, claimed) =
        claimed_call_carrying(ExchangePattern::StreamRequest, Some(stream_policy()), true).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;
    append(
        &backend,
        &claimed,
        StreamItem::Item {
            seq: 1,
            payload: Bytes::new(),
            charged: 0,
        },
    )
    .await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read")
            .map(|stream| stream.first_item),
        Some(Some(Bytes::new()))
    );
}

#[tokio::test]
async fn the_judge_of_the_items_a_responder_sends_follows_the_policy_of_the_call() {
    for (max_items, validate, expected) in [
        (Some(7), true, Some(7)),
        (Some(7), false, Some(7)),
        (Some(0), true, None),
        (None, false, None),
    ] {
        let policy = policy_snapshot::Stream {
            max_items,
            validate_items: validate,
            ..stream_policy()
        };
        let (backend, claimed) = claimed_call(ExchangePattern::RequestStream, Some(policy)).await;
        grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;

        let read = read_of(&backend, &claimed).await;

        assert_eq!(
            read.expect("the stream is read")
                .and_then(|stream| stream.down_judge),
            Some(order_judge(expected, validate)),
            "{max_items:?} {validate}"
        );
    }
}

#[tokio::test]
async fn a_call_whose_responder_sends_no_items_has_no_judge_of_them() {
    let (backend, claimed) =
        claimed_call_carrying(ExchangePattern::StreamRequest, Some(stream_policy()), false).await;
    grant(&backend, &claimed, StreamDirection::Up, (4, 100)).await;

    let read = read_of(&backend, &claimed).await;

    assert_eq!(
        read.expect("the stream is read")
            .and_then(|stream| stream.down_judge),
        None
    );
}

#[tokio::test]
async fn a_call_whose_response_type_the_node_cannot_read_is_not_delivered() {
    let (backend, claimed) =
        claimed_call(ExchangePattern::RequestStream, Some(stream_policy())).await;
    grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;
    let call_id = claimed.attempt_ref.call_id;
    let unknown = Invocation {
        op: op("acme.orders.v1.Orders/Missing"),
        ..claimed
    };

    let read = read_of(&backend, &unknown).await;

    assert!(
        matches!(read, Err(StreamUnreadable::SchemaMissing { call_id: named }) if named == call_id),
        "{read:?}"
    );
}

mod first_item_log {
    use super::*;
    use crate::test_support::logging;

    const LINE: &str = "the first item of the response stream of a call";

    /// An encoded `Order` whose id is `id`.
    fn order(id: &str) -> Vec<u8> {
        let mut encoded = vec![0x0a, u8::try_from(id.len()).expect("a short id")];
        encoded.extend_from_slice(id.as_bytes());
        encoded
    }

    async fn judge_of_call_logging(log_payloads: bool) -> (Invocation, ItemJudge) {
        let backend = FakeBackend::new(backend_clock());
        backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
        let mut call = new_call(CallSettings::default(), backend_clock().now());
        call.record.exchange_pattern = ExchangePattern::RequestStream.into();
        let policy = call.record.policy.as_mut().expect("the call has a policy");
        policy.stream = Some(stream_policy());
        policy.log_payloads = log_payloads;
        let call_id = call.call_id;
        backend
            .admit(call)
            .await
            .expect("the test call is admitted");
        let claimed = invocation_of(call_id, ExchangePattern::RequestStream);
        grant(&backend, &claimed, StreamDirection::Down, (4, 100)).await;
        let judge = read_of(&backend, &claimed)
            .await
            .expect("the stream is read")
            .and_then(|stream| stream.down_judge)
            .expect("a request stream has a judge of its responses");
        (claimed, judge)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_first_item_a_responder_sends_is_logged_from_its_plaintext_and_the_later_ones_are_not()
     {
        let (logs, _guard) = logging();
        let (claimed, mut judge) = judge_of_call_logging(true).await;

        judge.judge(&order("o-1")).expect("the first item passes");
        judge.judge(&order("o-2")).expect("the second item passes");

        let lines = logs.lines_with(LINE);
        assert_eq!(lines.len(), 1, "{lines:?}");
        for expected in [
            "DEBUG".to_owned(),
            format!("call_id={}", claimed.attempt_ref.call_id),
            r#"json={"id":"o-1"}"#.to_owned(),
            "bytes=5".to_owned(),
        ] {
            assert!(
                lines[0].contains(&expected),
                "{expected} is not in {}",
                lines[0]
            );
        }
        assert!(
            logs.lines_with("o-2").is_empty(),
            "no line shows a later item"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_op_that_does_not_log_payloads_writes_no_line_for_its_first_item() {
        let (logs, _guard) = logging();
        let (_claimed, mut judge) = judge_of_call_logging(false).await;

        judge.judge(&order("o-1")).expect("the first item passes");

        assert_eq!(logs.lines_with(LINE), Vec::<String>::new());
        assert!(logs.lines_with("o-1").is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_item_the_judge_refuses_is_not_logged() {
        let (logs, _guard) = logging();
        let (_claimed, mut judge) = judge_of_call_logging(true).await;

        let refused = judge.judge(&[0xff, 0xff]);

        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(logs.lines_with(LINE), Vec::<String>::new());
    }
}
