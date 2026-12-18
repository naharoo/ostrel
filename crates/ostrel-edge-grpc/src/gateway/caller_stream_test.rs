use ostrel_core::admission::AdmittedCall;
use ostrel_core::admission::stream_opening::Window;
use ostrel_core::attachments::{Finished, Polled, Reported, Waiting};
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::responders::BackendError;
use ostrel_core::stream_reader::{
    Batch, ChannelReader, CreditForwarder, Credits as ToldCredits, Forward, StreamItem,
};
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, CancelCall, Credits, Detach, ExchangePattern, HalfClose, InvokeClientFrame,
    InvokeServerFrame, Item, Progress, invoke_client_frame, invoke_server_frame::Frame,
};
use std::time::Duration;
use tonic::{Code, Status};

use crate::gateway::accepted_call::{BranchFrames, ProgressFrames};
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel, next_frame};
use crate::gateway::frames::{credits_frame, final_outcome, item_frame};
use crate::gateway::handed_waits::HandedWait;
use crate::gateway::invoke::serve;
use crate::gateway::test_support::{
    CallChanges, ChannelWrite, FakeNode, access_token, admitted_call, authenticated_client,
    authentication_trusting_users, cancel_stopping, ok_outcome, within_real_time,
};
use ostrel_core::call_use_cases::ItemDirection;
use ostrel_core::waits::Waits;

/// One streaming `Invoke` after its `Accepted` frame.
struct Streaming {
    client: FrameSink<InvokeClientFrame>,
    server: FrameStream<InvokeServerFrame>,
}

/// The node keeps every call waiting for an hour, which no test reaches.
fn waiting_for_an_hour(node: &FakeNode) {
    for _ in 0..4 {
        node.will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(3_600),
        }));
    }
}

async fn streaming(node: &FakeNode, call: AdmittedCall) -> Streaming {
    streaming_naming(node, call, "").await
}

/// A streaming `Invoke` whose header names `on_behalf_of` as the user token it acts for.
async fn streaming_naming(node: &FakeNode, call: AdmittedCall, on_behalf_of: &str) -> Streaming {
    streaming_sent(node, call, on_behalf_of, ProgressFrames::Declined).await
}

/// A streaming `Invoke` whose caller is sent the progress of its call, if `progress` says so.
async fn streaming_sent(
    node: &FakeNode,
    call: AdmittedCall,
    on_behalf_of: &str,
    progress: ProgressFrames,
) -> Streaming {
    streaming_judged_by(node, call, on_behalf_of, progress, &node.service()).await
}

/// A streaming `Invoke` of the user the fixtures' token names, on a listener that trusts its issuer.
async fn streaming_as_user(node: &FakeNode, call: AdmittedCall) -> Streaming {
    streaming_judged_by(
        node,
        call,
        &access_token().await,
        ProgressFrames::Declined,
        &node.service_authenticating(authentication_trusting_users()),
    )
    .await
}

async fn streaming_judged_by(
    node: &FakeNode,
    call: AdmittedCall,
    on_behalf_of: &str,
    progress: ProgressFrames,
    service: &crate::gateway::GatewayService,
) -> Streaming {
    waiting_for_an_hour(node);
    node.will_admit(Ok(call));
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(frame(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            on_behalf_of: on_behalf_of.to_owned(),
            ..CallHeader::default()
        })))
        .await
        .expect("the conversation reads");
    let server = serve(
        service,
        authenticated_client().await,
        BranchFrames::Declined,
        progress,
        StreamsCapability::Listed,
        Box::pin(frames),
    )
    .await
    .expect("the invoke was accepted");
    let mut streaming = Streaming { client, server };
    let accepted = streaming
        .next()
        .await
        .expect("a frame")
        .expect("not a status");
    assert!(
        matches!(accepted.frame, Some(Frame::Accepted(_))),
        "{accepted:?}"
    );
    streaming
}

fn frame(frame: invoke_client_frame::Frame) -> InvokeClientFrame {
    InvokeClientFrame { frame: Some(frame) }
}

fn call_of(pattern: ExchangePattern, call_id: CallId) -> AdmittedCall {
    AdmittedCall {
        exchange_pattern: pattern,
        ..admitted_call(call_id)
    }
}

impl Streaming {
    async fn next(&mut self) -> Option<Result<InvokeServerFrame, Status>> {
        within_real_time("the next frame of the stream", next_frame(&mut self.server)).await
    }

    async fn send(&self, frame: invoke_client_frame::Frame) {
        self.client
            .send(InvokeClientFrame { frame: Some(frame) })
            .await
            .expect("the conversation reads");
    }

    async fn item(&self, seq: u64, payload: &str) {
        self.send(invoke_client_frame::Frame::Item(Item {
            seq,
            payload: payload.as_bytes().to_vec(),
        }))
        .await;
    }

    /// The status the stream failed with, once the conversation ended: nothing is read after it.
    async fn failure(&mut self) -> Status {
        loop {
            match self.next().await {
                Some(Err(status)) => {
                    assert!(
                        self.next().await.is_none(),
                        "a failed stream carries nothing after its status"
                    );
                    return status;
                }
                Some(Ok(_)) => {}
                None => panic!("the stream ended without a status"),
            }
        }
    }
}

fn item_write(call_id: CallId, seq: u64, payload: &str) -> ChannelWrite {
    ChannelWrite::Item {
        channel: ChannelWriter::up(admitted_call(call_id).stream_place()),
        seq,
        payload: payload.as_bytes().to_vec(),
    }
}

#[tokio::test]
async fn the_items_of_a_caller_are_written_to_the_up_channel_as_it_numbered_them() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let streaming = streaming(&node, call_of(pattern, call_id)).await;

        streaming.item(2, "second").await;
        streaming.item(3, "third").await;
        node.until_writes(2).await;

        assert_eq!(
            node.asked().written,
            [
                item_write(call_id, 2, "second"),
                item_write(call_id, 3, "third")
            ],
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn the_half_close_of_a_caller_is_written_as_the_end_it_numbered() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let streaming = streaming(&node, call_of(pattern, call_id)).await;

        streaming.item(2, "last").await;
        streaming
            .send(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 3 }))
            .await;
        node.until_writes(2).await;

        assert_eq!(
            node.asked().written,
            [
                item_write(call_id, 2, "last"),
                ChannelWrite::End {
                    channel: ChannelWriter::up(admitted_call(call_id).stream_place()),
                    seq: 3
                }
            ],
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn the_credits_of_a_caller_are_granted_on_the_down_channel() {
    for pattern in [ExchangePattern::RequestStream, ExchangePattern::Channel] {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let streaming = streaming(&node, call_of(pattern, call_id)).await;

        streaming
            .send(invoke_client_frame::Frame::Credits(Credits {
                items: 5,
                bytes: 4_096,
            }))
            .await;
        node.until_writes(1).await;

        assert_eq!(
            node.asked().written,
            [ChannelWrite::Grant {
                grants: ChannelGrants::down(call_id),
                items: 5,
                bytes: 4_096
            }],
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn a_frame_for_a_direction_the_pattern_does_not_have_fails_the_stream_by_name() {
    let refused_by_pattern = "the exchange pattern of the call takes no such item, credit or half-close frame from its caller";
    let item = || {
        invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: b"x".to_vec(),
        })
    };
    let half_close = || invoke_client_frame::Frame::HalfClose(HalfClose { seq: 2 });
    let credits = || invoke_client_frame::Frame::Credits(Credits { items: 1, bytes: 1 });
    let cases = [
        (ExchangePattern::RequestStream, item(), refused_by_pattern),
        (
            ExchangePattern::RequestStream,
            half_close(),
            refused_by_pattern,
        ),
        (
            ExchangePattern::StreamRequest,
            credits(),
            refused_by_pattern,
        ),
        (
            ExchangePattern::RequestResponse,
            item(),
            "an accepted request-response call takes only a cancel or a detach frame",
        ),
        (
            ExchangePattern::RequestResponse,
            credits(),
            "an accepted request-response call takes only a cancel or a detach frame",
        ),
    ];
    for (pattern, offending, message) in cases {
        let node = FakeNode::new();
        let mut streaming = streaming(&node, call_of(pattern, CallId::generate())).await;

        streaming.send(offending.clone()).await;
        let status = streaming.failure().await;

        assert_eq!(
            status.code(),
            Code::InvalidArgument,
            "{pattern:?} {offending:?}"
        );
        assert_eq!(status.message(), message, "{pattern:?} {offending:?}");
        assert!(node.asked().written.is_empty(), "{pattern:?} {offending:?}");
    }
}

#[tokio::test]
async fn a_caller_that_joined_a_streaming_call_sends_it_no_item() {
    let node = FakeNode::new();
    let mut streaming = streaming(
        &node,
        AdmittedCall {
            attached: true,
            ..call_of(ExchangePattern::Channel, CallId::generate())
        },
    )
    .await;

    streaming.item(2, "an item of another caller's call").await;
    let status = streaming.failure().await;

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "an accepted request-response call takes only a cancel or a detach frame"
    );
    assert!(
        node.asked().written.is_empty(),
        "a call that joined another writes nothing of its own"
    );
}

#[tokio::test]
async fn an_entry_the_channel_refuses_fails_the_stream_with_what_the_caller_did_and_writes_no_more()
{
    let cases = [
        (
            WriteRefused::NoCredit,
            Code::ResourceExhausted,
            "an item was sent beyond the credit granted",
        ),
        (
            WriteRefused::OutOfOrder,
            Code::InvalidArgument,
            "the entry does not follow the last entry of the stream",
        ),
        (
            WriteRefused::Closed,
            Code::FailedPrecondition,
            "the stream is closed",
        ),
        (
            WriteRefused::Backend(BackendError::Internal {
                source: "the Backend is down".into(),
            }),
            Code::Unavailable,
            "the entry could not be stored",
        ),
    ];
    for (refused, code, message) in cases {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let mut streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;
        node.will_refuse_a_write(refused);

        streaming.item(2, "refused").await;
        streaming.item(3, "never read").await;
        let status = streaming.failure().await;

        assert_eq!(status.code(), code, "{message}");
        assert_eq!(status.message(), message);
        assert_eq!(
            node.asked().written,
            [item_write(call_id, 2, "refused")],
            "nothing is written after the entry that was refused: {message}"
        );
    }
}

#[tokio::test]
async fn a_half_close_the_channel_refuses_fails_the_stream_too() {
    let node = FakeNode::new();
    let mut streaming = streaming(
        &node,
        call_of(ExchangePattern::StreamRequest, CallId::generate()),
    )
    .await;
    node.will_refuse_a_write(WriteRefused::OutOfOrder);

    streaming
        .send(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 9 }))
        .await;
    let status = streaming.failure().await;

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the entry does not follow the last entry of the stream"
    );
}

/// Resolves once every task of the runtime is idle: on a paused clock the next instant is reached only then.
async fn until_the_conversation_waits() {
    tokio::time::sleep(Duration::from_nanos(1)).await;
}

#[tokio::test(start_paused = true)]
async fn the_writes_of_a_caller_are_one_at_a_time_and_in_the_order_it_sent_them() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;
    let gate = node.will_hold_the_writes();

    streaming.item(2, "first").await;
    streaming.item(3, "second").await;
    streaming
        .send(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 4 }))
        .await;
    node.until_writes(1).await;
    until_the_conversation_waits().await;
    assert_eq!(
        node.asked().written,
        [item_write(call_id, 2, "first")],
        "the second item waits for the answer of the first"
    );
    gate.open_one();
    node.until_writes(2).await;
    until_the_conversation_waits().await;
    assert_eq!(
        node.asked().written.len(),
        2,
        "the half-close waits for the second item"
    );
    gate.open_one();
    node.until_writes(3).await;
    gate.open_one();

    assert_eq!(
        node.asked().written,
        [
            item_write(call_id, 2, "first"),
            item_write(call_id, 3, "second"),
            ChannelWrite::End {
                channel: ChannelWriter::up(admitted_call(call_id).stream_place()),
                seq: 4
            }
        ]
    );
    assert_eq!(node.asked().overlapped_writes, 0);
}

#[tokio::test(start_paused = true)]
async fn a_cancel_after_an_item_is_asked_after_the_item_was_written() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::StreamRequest, call_id)).await;
    node.will_cancel(Ok(cancel_stopping(call_id)));
    let gate = node.will_hold_the_writes();

    streaming.item(2, "before the cancel").await;
    streaming
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "CALLER_CANCELLED".to_owned(),
        }))
        .await;
    node.until_writes(1).await;
    until_the_conversation_waits().await;
    assert!(
        node.asked().cancelled.is_empty(),
        "the conversation reads no frame while the item it read is being written"
    );
    gate.open_one();
    node.until_cancels(1).await;

    assert_eq!(
        node.asked().written,
        [item_write(call_id, 2, "before the cancel")]
    );
}

#[tokio::test]
async fn an_item_of_a_caller_does_not_make_the_conversation_read_its_call_again() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;

    streaming.item(2, "first").await;
    streaming.item(3, "second").await;
    node.until_writes(2).await;

    assert_eq!(
        node.asked().polled.len(),
        2,
        "the call was read when the stream opened and once more as its loop began, and by no item after"
    );
}

fn entry(seq: u64, payload: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: payload.into(),
        charged: u64::try_from(payload.len()).expect("a test payload fits"),
    }
}

fn batch(entries: Vec<StreamItem>, more: bool) -> Batch {
    Batch {
        entries,
        more,
        gap: false,
    }
}

/// A streaming call whose node hands the poll of its streams to the test, with the handle that wakes it.
struct Forwarding {
    node: FakeNode,
    polls: HandedWait,
    changes: CallChanges,
    call_id: CallId,
    streaming: Streaming,
}

const WINDOW: Window = Window {
    items: 4,
    bytes: 100,
};

async fn forwarding(pattern: ExchangePattern) -> Forwarding {
    let polls = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        stream_poll: polls.wait(),
        ..Waits::on_runtime()
    });
    let call_id = CallId::generate();
    let changes = node.will_watch(call_id);
    let call = AdmittedCall {
        up_window: Some(WINDOW),
        ..call_of(pattern, call_id)
    };
    let streaming = streaming(&node, call).await;
    Forwarding {
        node,
        polls,
        changes,
        call_id,
        streaming,
    }
}

impl Forwarding {
    /// The frame after the ones read, which must be an item.
    async fn next_item(&mut self) -> (u64, Vec<u8>) {
        let frame = self
            .streaming
            .next()
            .await
            .expect("a frame")
            .expect("not a status");
        match frame.frame {
            Some(Frame::Item(item)) => (item.seq, item.payload),
            other => panic!("expected an item, got {other:?}"),
        }
    }

    /// Resolves once the conversation has handled every frame the caller sent before it, as it reads them one at a
    /// time: the caller sends an item, which every call that takes items writes.
    async fn until_the_items_of_the_caller_are_read(&mut self) {
        self.streaming.item(2, "marker").await;
        self.node.until_writes(1).await;
    }

    /// The same, for a call that takes credits and no items.
    async fn until_the_credits_of_the_caller_are_read(&mut self) {
        self.streaming
            .send(invoke_client_frame::Frame::Credits(Credits {
                items: 1,
                bytes: 1,
            }))
            .await;
        self.node.until_writes(1).await;
    }
}

#[tokio::test]
async fn an_item_the_responder_wrote_is_sent_to_the_caller_when_the_stream_is_woken() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.node
        .will_read(batch(vec![entry(1, "a"), entry(2, "b")], false));

    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    assert_eq!(call.next_item().await, (2, b"b".to_vec()));
    assert_eq!(
        call.node.asked().read[0],
        ChannelReader::down(admitted_call(call.call_id).stream_place()),
        "the reader starts at the first entry of down"
    );
}

#[tokio::test]
async fn an_item_the_responder_wrote_is_sent_to_the_caller_when_the_poll_comes_due() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.polls.asked_at_least(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], false));

    call.polls.end(0);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    assert_eq!(
        call.polls.asked_at_least(2).await,
        vec![Duration::from_millis(200), Duration::from_millis(200)],
        "the poll is armed again after each read, for the interval of a stream poll"
    );
    assert_eq!(call.polls.instances(), vec![call.call_id.to_string(); 1]);
}

#[tokio::test]
async fn a_read_that_filled_the_batch_is_followed_by_another_at_once() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.node.will_read(batch(vec![entry(1, "a")], true));
    call.node.will_read(batch(vec![entry(2, "b")], false));

    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    assert_eq!(call.next_item().await, (2, b"b".to_vec()));
    call.node.until_reads(3).await;
}

#[tokio::test]
async fn a_read_the_backend_failed_leaves_the_stream_to_its_next_wake() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.node.will_fail_a_read();
    call.node.will_read(batch(vec![entry(1, "a")], false));

    call.changes.stream_active(call.call_id);
    call.node.until_reads(2).await;
    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
}

#[tokio::test]
async fn the_end_marker_is_not_a_frame_and_ends_the_polling_of_a_stream_that_waits_for_no_credit() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.polls.asked_at_least(1).await;
    call.node.will_read(batch(
        vec![entry(1, "a"), StreamItem::End { seq: 2 }],
        false,
    ));

    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    call.streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    call.node.until_writes(1).await;
    assert_eq!(
        call.polls.durations().len(),
        1,
        "no poll was armed once the end marker was forwarded: the first sleep is the one before it"
    );
}

#[tokio::test]
async fn nothing_is_read_past_a_gap() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.node.will_read(Batch {
        entries: vec![entry(1, "a")],
        more: false,
        gap: true,
    });

    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    call.streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    call.node.until_writes(1).await;
    call.changes.stream_active(call.call_id);
    call.streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    call.node.until_writes(2).await;
    assert_eq!(
        call.node.asked().read.len(),
        2,
        "the initial read and the read that found the gap"
    );
}

#[tokio::test]
async fn an_interruption_for_a_gap_the_node_failed_to_take_is_asked_again_at_the_next_pass_and_not_after_it_was_taken()
 {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.node.will_fail_interrupts(1);
    call.node.will_read(Batch {
        entries: vec![entry(1, "a")],
        more: false,
        gap: true,
    });

    call.changes.stream_active(call.call_id);

    assert_eq!(call.next_item().await, (1, b"a".to_vec()));
    call.node.until_interrupts(1).await;
    call.changes.stream_active(call.call_id);
    call.node.until_interrupts(2).await;
    call.changes.stream_active(call.call_id);
    call.streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    call.node.until_writes(1).await;
    assert_eq!(
        call.node.asked().interrupt_details,
        vec![Some("SEQ_GAP"), Some("SEQ_GAP")],
        "asked again after the node failed it, and once it was taken, no more"
    );
}

#[tokio::test]
async fn a_call_that_has_no_down_channel_reads_nothing() {
    let mut call = forwarding(ExchangePattern::StreamRequest).await;
    call.node.until_tells(1).await;
    call.changes.stream_active(call.call_id);
    call.node.until_tells(2).await;

    call.until_the_items_of_the_caller_are_read().await;

    assert_eq!(
        call.node.asked().read,
        [],
        "the wake was handled: it asked for the grant a second time"
    );
}

#[tokio::test]
async fn the_credits_the_responder_granted_are_told_to_the_caller_on_a_wake() {
    for pattern in [ExchangePattern::StreamRequest, ExchangePattern::Channel] {
        let mut call = forwarding(pattern).await;
        call.node.until_tells(1).await;
        call.node.will_tell(Forward {
            credits: Some(ToldCredits {
                items: 2,
                bytes: 30,
            }),
            blocked: false,
        });

        call.changes.stream_active(call.call_id);

        let frame = call
            .streaming
            .next()
            .await
            .expect("a frame")
            .expect("not a status");
        assert_eq!(frame, credits_frame(2, 30), "{pattern:?}");
        assert_eq!(
            call.node.asked().told[0],
            CreditForwarder::up(call.call_id, 4, 100),
            "{pattern:?}: the caller was told the window of up to begin with"
        );
    }
}

#[tokio::test]
async fn a_call_that_has_no_up_channel_tells_no_credits() {
    let mut call = forwarding(ExchangePattern::RequestStream).await;
    call.node.until_reads(1).await;
    call.changes.stream_active(call.call_id);
    call.node.until_reads(2).await;

    call.until_the_credits_of_the_caller_are_read().await;

    assert_eq!(
        call.node.asked().told,
        [],
        "the wake was handled: it read the channel a second time"
    );
}

#[tokio::test]
async fn a_caller_with_credit_left_is_told_nothing_on_a_poll() {
    let call = forwarding(ExchangePattern::Channel).await;
    call.node.until_tells(1).await;
    call.polls.asked_at_least(1).await;

    call.polls.end(0);
    call.polls.asked_at_least(2).await;

    assert_eq!(call.node.asked().read.len(), 2, "the poll read the channel");
    assert_eq!(
        call.node.asked().told.len(),
        1,
        "and asked nothing of the grant"
    );
}

#[tokio::test]
async fn a_caller_that_used_all_its_credit_has_its_grant_read_on_every_poll() {
    let mut call = forwarding(ExchangePattern::Channel).await;
    call.node.until_tells(1).await;
    call.node.will_tell(Forward {
        credits: None,
        blocked: true,
    });
    call.changes.stream_active(call.call_id);
    call.node.until_tells(2).await;
    call.polls.asked_at_least(2).await;
    call.node.will_tell(Forward {
        credits: Some(ToldCredits { items: 1, bytes: 0 }),
        blocked: false,
    });

    call.polls.end(1);

    let frame = call
        .streaming
        .next()
        .await
        .expect("a frame")
        .expect("not a status");
    assert_eq!(frame, credits_frame(1, 0));
    assert_eq!(call.node.asked().told.len(), 3);
}

#[tokio::test]
async fn the_items_the_responder_wrote_before_its_result_are_sent_before_the_final_frame() {
    let polls = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        stream_poll: polls.wait(),
        ..Waits::on_runtime()
    });
    let call_id = CallId::generate();
    for _ in 0..2 {
        node.will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(3_600),
        }));
    }
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "done".into(),
        branches: Vec::new(),
    })));
    let changes = node.will_watch(call_id);
    node.will_read(batch(vec![], false));
    node.will_read(batch(vec![entry(1, "last")], false));
    node.will_admit(Ok(call_of(ExchangePattern::RequestStream, call_id)));
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(frame(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            ..CallHeader::default()
        })))
        .await
        .expect("the conversation reads");
    let mut server = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::Listed,
        Box::pin(frames),
    )
    .await
    .expect("the invoke was accepted");
    let _accepted = within_real_time("accepted", next_frame(&mut server)).await;
    node.until_reads(1).await;

    changes.changed(call_id);

    let item = within_real_time("the item", next_frame(&mut server)).await;
    let last = within_real_time("the final", next_frame(&mut server)).await;
    assert_eq!(
        (
            item.map(|frame| frame.expect("not a status")),
            last.map(|frame| frame.expect("not a status"))
        ),
        (
            Some(item_frame(1, b"last".to_vec())),
            Some(final_outcome(ok_outcome(), b"done"))
        )
    );
    drop(client);
}

#[tokio::test]
async fn each_grant_of_credits_of_a_caller_is_made_on_the_grants_the_last_one_kept() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_keep_grants(ChannelGrants::up(call_id));
    let streaming = streaming(&node, call_of(ExchangePattern::RequestStream, call_id)).await;

    for _ in 0..2 {
        streaming
            .send(invoke_client_frame::Frame::Credits(Credits {
                items: 1,
                bytes: 10,
            }))
            .await;
    }
    node.until_writes(2).await;

    assert_eq!(
        node.asked().written,
        [
            ChannelWrite::Grant {
                grants: ChannelGrants::down(call_id),
                items: 1,
                bytes: 10
            },
            ChannelWrite::Grant {
                grants: ChannelGrants::up(call_id),
                items: 1,
                bytes: 10
            }
        ],
        "the second grant is given what the first came back holding, not the grants the stream began with"
    );
}

const STREAMING_PATTERNS: [ExchangePattern; 3] = [
    ExchangePattern::RequestStream,
    ExchangePattern::StreamRequest,
    ExchangePattern::Channel,
];

/// What the node was asked to cancel: the call and the reason it was given.
fn cancelled_calls(node: &FakeNode) -> Vec<(CallId, String)> {
    node.asked()
        .cancelled
        .iter()
        .map(|(_client, call_id, reason)| (*call_id, reason.as_str().to_owned()))
        .collect()
}

#[tokio::test]
async fn a_streaming_caller_that_detaches_cancels_its_call_as_detached() {
    for pattern in STREAMING_PATTERNS {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let mut streaming = streaming(&node, call_of(pattern, call_id)).await;
        node.will_cancel(Ok(cancel_stopping(call_id)));

        streaming
            .send(invoke_client_frame::Frame::Detach(Detach {}))
            .await;
        node.until_cancels(1).await;

        assert_eq!(
            cancelled_calls(&node),
            vec![(call_id, "CALLER_DETACHED".to_owned())],
            "{pattern:?}"
        );
        assert_eq!(
            node.asked().unruled,
            vec![call_id],
            "{pattern:?}: the node cancels it, no party's rule judges the cancel"
        );
        assert!(
            streaming.next().await.is_none(),
            "{pattern:?}: the stream closes with no final frame"
        );
    }
}

#[tokio::test]
async fn a_streaming_caller_that_closes_its_stream_cancels_its_call_as_detached() {
    for pattern in STREAMING_PATTERNS {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let streaming = streaming(&node, call_of(pattern, call_id)).await;
        node.will_cancel(Ok(cancel_stopping(call_id)));

        drop(streaming.client);
        node.until_cancels(1).await;

        assert_eq!(
            cancelled_calls(&node),
            vec![(call_id, "CALLER_DETACHED".to_owned())],
            "{pattern:?}"
        );
        assert_eq!(
            node.asked().unruled,
            vec![call_id],
            "{pattern:?}: the node cancels it, no party's rule judges the cancel"
        );
    }
}

#[tokio::test]
async fn an_admitted_streaming_call_is_accepted_and_cancelled_when_its_caller_leaves_whatever_a_second_read_of_the_user_token_would_say()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming_naming(
        &node,
        call_of(ExchangePattern::Channel, call_id),
        "a.user.jwt",
    )
    .await;
    node.will_cancel(Ok(cancel_stopping(call_id)));

    drop(streaming.client);
    node.until_cancels(1).await;

    assert_eq!(
        cancelled_calls(&node),
        vec![(call_id, "CALLER_DETACHED".to_owned())]
    );
    assert_eq!(node.asked().unruled, vec![call_id]);
}

#[tokio::test]
async fn a_streaming_caller_that_cancels_is_not_also_cancelled_as_detached() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;
    node.will_cancel(Ok(cancel_stopping(call_id)));

    streaming
        .send(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer wanted".to_owned(),
        }))
        .await;
    node.until_cancels(1).await;
    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: b"marker".to_vec(),
        }))
        .await;
    node.until_writes(1).await;

    assert_eq!(
        cancelled_calls(&node),
        vec![(call_id, "no longer wanted".to_owned())],
        "the caller is still waiting for the outcome, so it has not left"
    );
}

#[tokio::test]
async fn a_draining_node_does_not_move_a_streaming_call_and_goes_on_forwarding_its_items() {
    for pattern in [ExchangePattern::RequestStream, ExchangePattern::Channel] {
        let mut call = forwarding(pattern).await;
        call.node.until_reads(1).await;
        call.node.will_read(batch(vec![entry(1, "a")], false));

        call.node.drain();
        call.changes.stream_active(call.call_id);

        assert_eq!(
            call.next_item().await,
            (1, b"a".to_vec()),
            "{pattern:?}: a stream cannot be re-attached elsewhere, so it is ended by the node, not moved"
        );
    }
}

fn orders_create() -> ostrel_proto::identifiers::OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

#[tokio::test]
async fn an_item_of_a_caller_is_counted_once_it_was_written_and_nothing_else_it_sends_is() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;

    streaming.item(2, "counted").await;
    node.until_writes(1).await;
    streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    node.until_writes(2).await;
    streaming
        .send(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 3 }))
        .await;
    node.until_writes(3).await;
    streaming.item(4, "second").await;
    node.until_writes(4).await;
    streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    node.until_writes(5).await;

    assert_eq!(
        node.asked().counted,
        vec![
            (orders_create(), ItemDirection::Up),
            (orders_create(), ItemDirection::Up)
        ],
        "the two items, not the credits or the half-close"
    );
}

#[tokio::test]
async fn an_item_the_channel_refused_is_not_counted() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut streaming = streaming(&node, call_of(ExchangePattern::StreamRequest, call_id)).await;
    node.will_refuse_a_write(WriteRefused::NoCredit);

    streaming.item(2, "refused").await;
    let _failure = streaming.failure().await;

    assert_eq!(node.asked().written.len(), 1);
    assert_eq!(node.asked().counted, Vec::new());
}

use crate::gateway::test_support::{encoded_item, item_judge};
use ostrel_core::stream_items::Sender;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, RejectReason};

/// A call whose caller sends items of at most 7 bytes (an `id` of 5), at most 2 in all, the first of which the
/// header carried already.
fn call_judging_items(call_id: CallId) -> AdmittedCall {
    AdmittedCall {
        up_judge: Some(item_judge(Sender::Caller, 7, Some(2), 1)),
        ..call_of(ExchangePattern::Channel, call_id)
    }
}

fn violation_of(node: &FakeNode) -> Vec<(CallId, Outcome)> {
    node.asked().ended_violating.clone()
}

#[tokio::test]
async fn an_item_of_a_caller_over_the_size_limit_ends_the_call_rejected_and_is_not_written() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_judging_items(call_id)).await;

    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: encoded_item("abcdef"),
        }))
        .await;
    node.until_violations(1).await;

    assert_eq!(
        violation_of(&node),
        vec![(
            call_id,
            Outcome {
                code: OutcomeCode::Rejected.into(),
                reject_reason: RejectReason::PayloadTooLarge.into(),
                detail: "an item of 8 bytes is over the limit of 7 bytes".to_owned(),
                ..Outcome::default()
            }
        )]
    );
    assert_eq!(node.asked().written, Vec::new(), "nothing was appended");
}

#[tokio::test]
async fn the_third_item_of_two_ends_the_call_rejected_with_max_items_and_the_second_is_written() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_judging_items(call_id)).await;

    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: encoded_item("ab"),
        }))
        .await;
    node.until_writes(1).await;
    assert_eq!(violation_of(&node), Vec::new());
    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 3,
            payload: encoded_item("ab"),
        }))
        .await;
    node.until_violations(1).await;

    let ended = violation_of(&node);
    assert_eq!(
        ended
            .iter()
            .map(|(call, outcome)| (*call, outcome.code(), outcome.detail_code.as_str()))
            .collect::<Vec<_>>(),
        vec![(call_id, OutcomeCode::Rejected, "MAX_ITEMS")]
    );
    assert_eq!(
        node.asked().written.len(),
        1,
        "only the second item was appended"
    );
}

#[tokio::test]
async fn an_item_of_a_caller_that_does_not_decode_ends_the_call_invalid_argument() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_judging_items(call_id)).await;

    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: vec![0xff, 0xff, 0xff],
        }))
        .await;
    node.until_violations(1).await;

    assert_eq!(
        violation_of(&node)
            .iter()
            .map(|(_call, outcome)| (outcome.code(), outcome.reject_reason()))
            .collect::<Vec<_>>(),
        vec![(OutcomeCode::Rejected, RejectReason::InvalidArgument)]
    );
    assert_eq!(node.asked().written, Vec::new());
}

#[tokio::test]
async fn what_a_caller_sends_after_its_call_was_ended_for_its_items_is_dropped_and_ends_nothing_more()
 {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let mut streaming = streaming(&node, call_judging_items(call_id)).await;
    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: encoded_item("abcdef"),
        }))
        .await;
    node.until_violations(1).await;

    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 3,
            payload: encoded_item("ab"),
        }))
        .await;
    streaming
        .send(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 4 }))
        .await;
    streaming
        .send(invoke_client_frame::Frame::Credits(Credits {
            items: 1,
            bytes: 1,
        }))
        .await;
    streaming
        .send(invoke_client_frame::Frame::Detach(Detach {}))
        .await;
    node.until_cancels(1).await;

    assert_eq!(violation_of(&node).len(), 1, "the call was ended once");
    assert_eq!(
        node.asked().written,
        Vec::new(),
        "nothing after it was appended"
    );
    assert!(
        streaming.next().await.is_none(),
        "the stream closed on the detach"
    );
}

#[tokio::test]
async fn the_items_of_a_caller_that_the_policy_allows_are_written_and_counted() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_judging_items(call_id)).await;

    streaming
        .send(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: encoded_item("abcde"),
        }))
        .await;
    node.until_writes(1).await;

    assert_eq!(violation_of(&node), Vec::new());
    assert_eq!(
        node.asked().written.len(),
        1,
        "a 7 byte item is at the limit"
    );
}

fn backend_down() -> WriteRefused {
    WriteRefused::Backend(BackendError::Internal {
        source: "the Backend is down".into(),
    })
}

#[tokio::test]
async fn a_grant_the_backend_failed_does_not_end_the_stream_and_the_next_credits_are_granted() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    let streaming = streaming(&node, call_of(ExchangePattern::Channel, call_id)).await;
    node.will_refuse_a_write(backend_down());
    let credits = |items| invoke_client_frame::Frame::Credits(Credits { items, bytes: 10 });

    streaming.send(credits(1)).await;
    node.until_writes(1).await;
    streaming.send(credits(2)).await;
    streaming.item(2, "after the failed grant").await;
    node.until_writes(3).await;

    assert_eq!(node.asked().written.len(), 3);
    assert_eq!(
        node.asked().written[2],
        item_write(call_id, 2, "after the failed grant"),
        "the stream went on reading frames after the grant failed"
    );
}

/// A request-stream call whose first read finds nothing and whose second read, the drain before its `Final`, is
/// `drain`, after the watch announced a change. What the stream sent after `Accepted`, up to its end.
async fn frames_of_a_call_answered_with_a_drain(
    drain: impl FnOnce(&FakeNode),
) -> Vec<Result<InvokeServerFrame, Status>> {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    for _ in 0..2 {
        node.will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(3_600),
        }));
    }
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "done".into(),
        branches: Vec::new(),
    })));
    let changes = node.will_watch(call_id);
    node.will_read(batch(vec![], false));
    drain(&node);
    node.will_admit(Ok(call_of(ExchangePattern::RequestStream, call_id)));
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(frame(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            ..CallHeader::default()
        })))
        .await
        .expect("the conversation reads");
    let mut server = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::Listed,
        Box::pin(frames),
    )
    .await
    .expect("the invoke was accepted");
    let _accepted = within_real_time("accepted", next_frame(&mut server)).await;
    node.until_reads(1).await;
    changes.changed(call_id);
    let mut seen = Vec::new();
    while let Some(next) = within_real_time("the end of the stream", next_frame(&mut server)).await
    {
        seen.push(next);
    }
    drop(client);
    seen
}

#[tokio::test]
async fn a_drain_whose_read_failed_is_never_followed_by_a_final_frame() {
    let seen = frames_of_a_call_answered_with_a_drain(|node| {
        node.will_fail_a_read();
    })
    .await;

    let [Err(status)] = seen.as_slice() else {
        panic!("expected the status alone, got {seen:?}");
    };
    assert_eq!(status.code(), Code::Unavailable);
    assert_eq!(
        status.message(),
        "not every item the Responder sent could be forwarded"
    );
}

#[tokio::test]
async fn a_drain_that_found_a_gap_is_never_followed_by_a_final_frame() {
    let seen = frames_of_a_call_answered_with_a_drain(|node| {
        node.will_read(Batch {
            entries: vec![entry(1, "before the gap")],
            more: false,
            gap: true,
        });
    })
    .await;

    let [Ok(item), Err(status)] = seen.as_slice() else {
        panic!("expected the item and a status, got {seen:?}");
    };
    assert_eq!(item, &item_frame(1, b"before the gap".to_vec()));
    assert_eq!(status.code(), Code::Unavailable);
}

#[tokio::test]
async fn a_drain_that_read_to_the_end_of_the_channel_is_followed_by_the_final_frame() {
    let seen = frames_of_a_call_answered_with_a_drain(|node| {
        node.will_read(batch(vec![], false));
    })
    .await;

    assert_eq!(
        seen.into_iter()
            .map(|frame| frame.expect("not a status"))
            .collect::<Vec<_>>(),
        [final_outcome(ok_outcome(), b"done")]
    );
}

#[tokio::test]
async fn a_gap_found_before_the_call_was_answered_is_never_followed_by_a_final_frame() {
    let node = FakeNode::new();
    let call_id = CallId::generate();
    node.will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(3_600),
    }));
    node.will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(3_600),
    }));
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "done".into(),
        branches: Vec::new(),
    })));
    let changes = node.will_watch(call_id);
    node.will_read(batch(vec![], false));
    node.will_read(Batch {
        entries: vec![entry(1, "before the gap")],
        more: false,
        gap: true,
    });
    node.will_admit(Ok(call_of(ExchangePattern::RequestStream, call_id)));
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(frame(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            ..CallHeader::default()
        })))
        .await
        .expect("the conversation reads");
    let mut server = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        StreamsCapability::Listed,
        Box::pin(frames),
    )
    .await
    .expect("the invoke was accepted");
    let _accepted = within_real_time("accepted", next_frame(&mut server)).await;
    node.until_reads(1).await;
    changes.stream_active(call_id);
    let item = within_real_time("the item", next_frame(&mut server)).await;
    node.until_reads(2).await;
    changes.changed(call_id);
    let end = within_real_time("the end", next_frame(&mut server)).await;
    let after = within_real_time("nothing more", next_frame(&mut server)).await;

    assert_eq!(
        item.expect("a frame").expect("not a status"),
        item_frame(1, b"before the gap".to_vec())
    );
    let status = end.expect("a status").expect_err("the stream failed");
    assert_eq!(status.code(), Code::Unavailable);
    assert!(after.is_none());
    drop(client);
}

fn a_report(percent: u32, micros_after_start: i64) -> Polled {
    Polled {
        branches: Vec::new(),
        waiting: Waiting::Poll {
            after: Duration::from_secs(3_600),
        },
        progress: Some(Reported {
            report: Progress {
                percent: Some(percent),
                message: String::new(),
                at: None,
            },
            read_at: Ts::try_from(1_800_000_000_000_000 + micros_after_start).expect("an instant"),
        }),
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_stream_caller_first_found_gone_by_a_progress_frame_has_its_call_cancelled_as_detached()
 {
    let polls = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: polls.wait(),
        ..Waits::on_runtime()
    });
    let call_id = CallId::generate();
    for (percent, seconds) in [(40, 0), (50, 10), (60, 20)] {
        node.will_poll_with_progress(Ok(a_report(percent, seconds * 1_000_000)));
    }
    let mut streaming = streaming_sent(
        &node,
        call_of(ExchangePattern::RequestStream, call_id),
        "",
        ProgressFrames::Wanted,
    )
    .await;
    for _ in 0..2 {
        let sent = streaming
            .next()
            .await
            .expect("a frame")
            .expect("not a status");
        assert!(matches!(sent.frame, Some(Frame::Progress(_))), "{sent:?}");
    }
    polls.asked_at_least(1).await;
    node.will_cancel(Ok(cancel_stopping(call_id)));
    drop(streaming.server);

    polls.end(0);
    node.until_cancels(1).await;

    assert_eq!(
        cancelled_calls(&node),
        vec![(call_id, "CALLER_DETACHED".to_owned())]
    );
    drop(streaming.client);
}

#[tokio::test]
async fn a_streaming_caller_that_leaves_a_draining_node_is_not_cancelled_as_detached() {
    for pattern in STREAMING_PATTERNS {
        let node = FakeNode::new();
        let call_id = CallId::generate();
        let mut streaming = streaming(&node, call_of(pattern, call_id)).await;
        node.will_cancel(Ok(cancel_stopping(call_id)));
        node.drain();

        drop(streaming.client);

        assert!(
            within_real_time("the end of the stream", next_frame(&mut streaming.server))
                .await
                .is_none(),
            "{pattern:?}: the conversation ended"
        );
        assert_eq!(
            cancelled_calls(&node),
            Vec::new(),
            "{pattern:?}: a connection the drain cut is not a caller that left"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_gateway_failed_has_given_its_slot_back_before_the_node_has_cancelled_its_call()
 {
    let node = FakeNode::capping_user_streams(1);
    let held_cancel = node.will_hold_the_departed_cancels();
    node.will_cancel(Ok(cancel_stopping(CallId::generate())));
    let first_call = CallId::generate();
    let mut first = streaming_as_user(&node, call_of(ExchangePattern::Channel, first_call)).await;

    first
        .send(invoke_client_frame::Frame::Header(CallHeader::default()))
        .await;
    let status = loop {
        match first.next().await {
            Some(Err(status)) => break status,
            Some(Ok(_)) => {}
            None => panic!("the stream ended without a status"),
        }
    };
    node.until_cancels(1).await;
    let mut second =
        streaming_as_user(&node, call_of(ExchangePattern::Channel, CallId::generate())).await;

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(node.asked().unruled, [first_call]);
    assert_eq!(
        node.asked().cancelled.len(),
        1,
        "the cancel of the failed stream is still held when its user opens the next"
    );
    held_cancel.open_one();
    drop(second.next().await);
}
