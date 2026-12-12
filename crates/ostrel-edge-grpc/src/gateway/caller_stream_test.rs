use ostrel_core::admission::AdmittedCall;
use ostrel_core::attachments::Waiting;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_core::responders::BackendError;
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, CancelCall, Credits, ExchangePattern, HalfClose, InvokeClientFrame,
    InvokeServerFrame, Item, invoke_client_frame, invoke_server_frame::Frame,
};
use std::time::Duration;
use tonic::{Code, Status};

use crate::gateway::accepted_call::{BranchFrames, ProgressFrames};
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel, next_frame};
use crate::gateway::invoke::serve;
use crate::gateway::test_support::{
    ChannelWrite, FakeNode, admitted_call, authenticated_client, cancel_stopping, within_real_time,
};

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
    waiting_for_an_hour(node);
    node.will_admit(Ok(call));
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    client
        .send(frame(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            ..CallHeader::default()
        })))
        .await
        .expect("the conversation reads");
    let server = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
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
        channel: ChannelWriter::up(call_id),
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
                    channel: ChannelWriter::up(call_id),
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

#[tokio::test]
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
    gate.open_one();
    node.until_writes(2).await;
    gate.open_one();
    node.until_writes(3).await;
    gate.open_one();

    assert_eq!(
        node.asked().written,
        [
            item_write(call_id, 2, "first"),
            item_write(call_id, 3, "second"),
            ChannelWrite::End {
                channel: ChannelWriter::up(call_id),
                seq: 4
            }
        ]
    );
    assert_eq!(node.asked().overlapped_writes, 0);
}

#[tokio::test]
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
