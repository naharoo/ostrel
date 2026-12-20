use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::task::Poll;

use ostrel_gateway_proto::ostrel::gateway::v1::invoke_client_frame::Frame as Sent;
use ostrel_gateway_proto::ostrel::gateway::v1::invoke_server_frame::Frame as Told;
use ostrel_gateway_proto::ostrel::gateway::v1::{CancelCall, Credits, HalfClose, Item};
use tonic::{Code, Status};

use super::*;
use crate::codes::{Executed, OutcomeCode};
use crate::outcome::{Interruption, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::rpc_code::RpcCode;
use crate::test_support::{
    FakeGateway, Gateway as Server, NOW, StreamAnswer, accepted, accepted_granting, at,
    call_stream, declared, failed, issuing_client, moved, progress, responded, within_real_time,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.orders.v1.Orders/Watch";

fn call_id() -> CallId {
    CALL.parse().expect("the test's own call id")
}

fn watch() -> Call {
    Call::of(OP.parse().expect("an op id"), b"the request".to_vec())
}

fn upload() -> Call {
    Call::opening(OP.parse().expect("an op id"))
}

fn item(seq: u64, payload: &[u8]) -> Told {
    Told::Item(Item {
        seq,
        payload: payload.to_vec(),
    })
}

fn credits(items: u32, bytes: u64) -> Told {
    Told::Credits(Credits { items, bytes })
}

/// A gateway that answers one streaming `Invoke`, the server frames of which the test writes.
fn gateway() -> (Server, Arc<FakeGateway>, Client) {
    let (server, frames) = call_stream();
    let fake = FakeGateway::streaming(vec![StreamAnswer::Frames(frames)]);
    let client = issuing_client(&fake);
    (server, fake, client)
}

/// Polls `future` once and answers what it said, without waiting for it.
async fn polled_once<F: Future>(future: &mut Pin<&mut F>) -> Poll<F::Output> {
    poll_fn(|context| Poll::Ready(future.as_mut().poll(context))).await
}

fn sent_item(seq: u64, payload: &[u8]) -> Sent {
    Sent::Item(Item {
        seq,
        payload: payload.to_vec(),
    })
}

fn sent_credits(items: u32, bytes: u64) -> Sent {
    Sent::Credits(Credits { items, bytes })
}

async fn ended_with(stream: &mut ItemStream) -> Failure {
    match within_real_time("the stream ended", stream.next()).await {
        Some(Err(StreamEnded::Failed(failure))) => failure,
        other => panic!("the stream ended with a failure, got {other:?}"),
    }
}

// ---- a request-stream

#[tokio::test(start_paused = true)]
async fn a_request_stream_yields_its_items_in_order_and_ends_when_the_call_ends_ok() {
    let (server, fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(item(1, b"one")).await;
    server.writes(item(2, b"two")).await;
    server.writes(responded(b"")).await;

    let mut stream = client.request_stream(watch()).await.expect("accepted");

    assert_eq!(stream.call_id(), call_id());
    assert_eq!(stream.next().await, Some(Ok(b"one".to_vec())));
    assert_eq!(stream.next().await, Some(Ok(b"two".to_vec())));
    assert_eq!(stream.next().await, None);
    assert_eq!(stream.next().await, None, "an ended stream stays ended");
    let headers = fake.stream_headers();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].op, OP);
    assert_eq!(headers[0].payload, Some(b"the request".to_vec()));
    assert_eq!(
        (headers[0].initial_credits, headers[0].initial_credit_bytes),
        (0, 0)
    );
}

#[tokio::test(start_paused = true)]
async fn an_item_grants_one_item_and_its_bytes_when_the_consumer_takes_it_and_not_before() {
    let (server, fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(item(1, b"abc")).await;
    server.writes(item(2, b"")).await;
    server.writes(item(3, b"never taken")).await;
    server.writes(responded(b"")).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");
    let mut up = fake.up_frames();

    assert_eq!(stream.next().await, Some(Ok(b"abc".to_vec())));
    assert_eq!(stream.next().await, Some(Ok(Vec::new())));
    drop(stream);

    assert_eq!(
        up.until_closed().await,
        vec![sent_credits(1, 3), sent_credits(1, 0)],
        "one grant per item taken, in the order taken: the empty item costs one item and no bytes, and the \
         item that arrived and was never taken grants nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_declared_error_ends_the_stream_once_and_the_stream_stays_ended() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(item(1, b"one")).await;
    server.writes(declared("acme.orders.v1.OutOfStock")).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    assert_eq!(stream.next().await, Some(Ok(b"one".to_vec())));
    let Some(Err(StreamEnded::Declared(error))) = stream.next().await else {
        panic!("the call ended with the error the op declares");
    };
    assert_eq!(error.type_name(), "acme.orders.v1.OutOfStock");
    assert_eq!(stream.next().await, None);
}

#[tokio::test(start_paused = true)]
async fn any_other_outcome_ends_the_stream_with_the_failure_the_node_decided() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server
        .writes(failed(OutcomeCode::Cancelled, Executed::Yes))
        .await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    assert_eq!(failure.executed(), Executed::Yes);
    assert_eq!(failure.interruption(), None, "the node decided it");
    assert_eq!(stream.next().await, None);
}

#[tokio::test(start_paused = true)]
async fn an_ok_end_that_carries_a_payload_breaks_the_protocol() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server
        .writes(responded(b"a response nobody asked for"))
        .await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(failure.code(), OutcomeCode::Internal);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::PayloadOnAStreamEnd
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_breaks_ends_interrupted_once_and_is_never_recovered() {
    let breaks: [(&str, StreamBroken); 3] = [
        ("closed", StreamBroken::Closed),
        (
            "failed",
            StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "the node went away".to_owned(),
            },
        ),
        (
            "moved",
            StreamBroken::Moved {
                reason: "DRAINING".to_owned(),
            },
        ),
    ];
    for (how, cause) in breaks {
        let (server, fake, client) = gateway();
        server.writes(accepted(call_id(), at(NOW + 30))).await;
        server.writes(item(1, b"one")).await;
        let mut stream = client.request_stream(watch()).await.expect("accepted");
        assert_eq!(stream.next().await, Some(Ok(b"one".to_vec())));
        match how {
            "closed" => drop(server),
            "failed" => {
                server
                    .fails(Status::unavailable("the node went away"))
                    .await;
            }
            _moved => server.writes(moved("DRAINING")).await,
        }

        let failure = ended_with(&mut stream).await;

        assert_eq!(failure.code(), OutcomeCode::StreamInterrupted, "{how}");
        assert_eq!(failure.executed(), Executed::Unknown, "{how}");
        assert_eq!(
            failure.interruption(),
            Some(&Interruption::StreamLost { cause }),
            "{how}"
        );
        assert_eq!(stream.next().await, None, "{how}");
        assert_eq!(
            fake.stream_headers().len(),
            1,
            "{how}: never submitted again"
        );
        assert!(fake.attachments().is_empty(), "{how}: never re-attached");
        assert!(fake.headers().is_empty(), "{how}: no unary submission");
        assert!(fake.cancels().is_empty(), "{how}: nothing cancelled it");
    }
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_falls_silent_ends_interrupted_after_three_missed_keepalives() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(failure.code(), OutcomeCode::StreamInterrupted);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::StreamLost {
            cause: StreamBroken::Silent {
                without_a_frame: crate::conversation::KEEPALIVE_INTERVAL
                    * crate::conversation::MISSED_KEEPALIVES
            }
        })
    );
    drop(server);
}

#[tokio::test(start_paused = true)]
async fn a_frame_a_request_stream_is_never_sent_breaks_the_protocol() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(credits(1, 1)).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Credits
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_second_accepted_breaks_the_protocol() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::AcceptedTwice))
    );
}

#[tokio::test(start_paused = true)]
async fn a_progress_frame_breaks_the_protocol_of_a_streaming_call() {
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(progress()).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");

    let failure = ended_with(&mut stream).await;

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Progress
            }
        ))
    );
}

// ---- before Ostrel accepted the call

#[tokio::test(start_paused = true)]
async fn a_streaming_call_whose_stream_closes_before_it_was_accepted_is_unavailable_and_sent_once()
{
    let (server, frames) = call_stream();
    drop(server);
    let fake = FakeGateway::streaming(vec![StreamAnswer::Frames(frames)]);
    let client = issuing_client(&fake);
    let call = Call::of(OP.parse().expect("an op id"), b"x".to_vec())
        .idempotency_key("k".to_owned())
        .deduplicating_on_its_key();

    let failure = client
        .request_stream(call)
        .await
        .expect_err("never accepted");

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Closed
        })
    );
    assert_eq!(
        fake.stream_headers().len(),
        1,
        "a keyed stream is not submitted again either"
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_the_rpc_refuses_ends_with_the_status_the_node_gave() {
    let fake = FakeGateway::streaming(vec![StreamAnswer::Refused(Code::Unavailable, "draining")]);
    let client = issuing_client(&fake);

    let failure = client.request_stream(watch()).await.expect_err("refused");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "draining".to_owned()
            }
        })
    );
    assert_eq!(fake.stream_headers().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_the_node_rejects_at_admission_ends_with_the_outcome_it_decided() {
    let (server, _fake, client) = gateway();
    server
        .writes(failed(OutcomeCode::Rejected, Executed::No))
        .await;

    let failure = client.request_stream(watch()).await.expect_err("rejected");

    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.executed(), Executed::No);
}

#[tokio::test(start_paused = true)]
async fn an_item_or_credits_before_the_call_was_accepted_break_the_protocol() {
    for (frame, kind) in [
        (item(1, b"early"), ServerFrameKind::Item),
        (credits(1, 1), ServerFrameKind::Credits),
    ] {
        let (server, _fake, client) = gateway();
        server.writes(frame).await;

        let failure = client.request_stream(watch()).await.expect_err("broken");

        assert_eq!(
            failure.interruption(),
            Some(&Interruption::Protocol(ProtocolViolation::BeforeAccepted {
                frame: kind
            }))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_op_error_before_the_call_was_accepted_breaks_the_protocol() {
    let (server, _fake, client) = gateway();
    server.writes(declared("acme.orders.v1.OutOfStock")).await;

    let failure = client.request_stream(watch()).await.expect_err("broken");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::CompletedBeforeAccepted
        ))
    );
}

// ---- cancelling and dropping

#[tokio::test(start_paused = true)]
async fn cancelling_a_stream_asks_ostrel_to_stop_its_call_with_the_reason() {
    let (server, fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    let stream = client.request_stream(watch()).await.expect("accepted");
    let reason = CancelReason::try_from("enough".to_owned()).expect("a reason");

    let answer = stream.cancel(reason).await;

    assert_eq!(
        answer,
        Err(RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "no status left".to_owned()
        })
    );
    let cancels = fake.cancels();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].reason, "enough");
}

#[tokio::test(start_paused = true)]
async fn dropping_a_stream_closes_the_call_stream_and_writes_no_detach_or_cancel() {
    let (server, fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    let stream = client.request_stream(watch()).await.expect("accepted");
    let mut up = fake.up_frames();

    drop(stream);

    assert_eq!(up.until_closed().await, Vec::<Sent>::new());
    assert!(server.is_dropped(), "the stream the node reads is dropped");
}

// ---- a stream-request and a channel: the sender

#[tokio::test(start_paused = true)]
async fn items_are_numbered_from_one_and_written_while_the_grant_covers_them() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 2, 100))
        .await;
    let (mut sender, _response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();

    assert_eq!(sender.send(b"ab".to_vec()).await, Ok(()));
    assert_eq!(sender.send(Vec::new()).await, Ok(()));

    assert_eq!(up.next().await, sent_item(1, b"ab"));
    assert_eq!(up.next().await, sent_item(2, b""));
    assert_eq!(
        fake.stream_headers()[0].payload,
        None,
        "no first item in the header"
    );
}

#[tokio::test(start_paused = true)]
async fn a_first_item_in_the_header_is_item_one_and_costs_the_grant_of_one_item() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 2, 100))
        .await;
    let call = upload().first_item(b"xyz".to_vec());
    let (mut sender, _response) = client.stream_request(call).await.expect("accepted");
    let mut up = fake.up_frames();
    assert_eq!(fake.stream_headers()[0].payload, Some(b"xyz".to_vec()));

    assert_eq!(sender.send(b"next".to_vec()).await, Ok(()));
    assert_eq!(sender.close(), Ok(()));

    assert_eq!(up.next().await, sent_item(2, b"next"));
    assert_eq!(up.next().await, Sent::HalfClose(HalfClose { seq: 3 }));
    let mut waiting = pin!(sender.send(b"over".to_vec()));
    assert_eq!(
        polled_once(&mut waiting).await,
        Poll::Ready(Err(SendError::Closed))
    );
}

#[tokio::test(start_paused = true)]
async fn a_send_without_credit_waits_and_completes_when_credit_arrives() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 0, 0))
        .await;
    let (mut sender, _response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();
    {
        let mut waiting = pin!(sender.send(b"held".to_vec()));
        assert_eq!(polled_once(&mut waiting).await, Poll::Pending);

        server.writes(credits(1, 4)).await;

        assert_eq!(
            within_real_time("the send completed", waiting).await,
            Ok(())
        );
    }

    assert_eq!(up.next().await, sent_item(1, b"held"));
}

#[tokio::test(start_paused = true)]
async fn a_send_waits_for_bytes_when_the_items_are_there_and_for_items_when_the_bytes_are_there() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 3, 10))
        .await;
    let (mut sender, mut stream) = client.channel(upload()).await.expect("accepted");
    let mut up = fake.up_frames();
    assert_eq!(sender.send(b"123456".to_vec()).await, Ok(()));
    {
        let mut waiting = pin!(sender.send(b"abcdef".to_vec()));
        assert_eq!(
            polled_once(&mut waiting).await,
            Poll::Pending,
            "2 items but 4 bytes"
        );
        server.writes(credits(0, 1)).await;
        server.writes(item(1, b"marker")).await;
        assert_eq!(stream.next().await, Some(Ok(b"marker".to_vec())));
        assert_eq!(
            polled_once(&mut waiting).await,
            Poll::Pending,
            "2 items but 5 bytes"
        );

        server.writes(credits(0, 1)).await;

        assert_eq!(
            within_real_time("the send completed", waiting).await,
            Ok(())
        );
    }
    server.writes(credits(0, 2)).await;
    assert_eq!(sender.send(b"x".to_vec()).await, Ok(()));
    {
        let mut waiting = pin!(sender.send(b"y".to_vec()));
        assert_eq!(
            polled_once(&mut waiting).await,
            Poll::Pending,
            "1 byte but no item"
        );
        server.writes(credits(1, 0)).await;
        assert_eq!(
            within_real_time("the send completed", waiting).await,
            Ok(())
        );
    }

    assert_eq!(up.next().await, sent_item(1, b"123456"));
    assert_eq!(up.next().await, sent_credits(1, 6), "the marker taken");
    assert_eq!(up.next().await, sent_item(2, b"abcdef"));
    assert_eq!(up.next().await, sent_item(3, b"x"));
    assert_eq!(up.next().await, sent_item(4, b"y"));
}

#[tokio::test(start_paused = true)]
async fn an_item_larger_than_the_window_is_refused_and_takes_neither_credit_nor_a_number() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 5, 4))
        .await;
    let (mut sender, _response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();

    assert_eq!(
        sender.send(b"12345".to_vec()).await,
        Err(SendError::LargerThanTheWindow {
            length: 5,
            window: 4
        })
    );
    assert_eq!(sender.send(b"1234".to_vec()).await, Ok(()));

    assert_eq!(up.next().await, sent_item(1, b"1234"));
}

#[tokio::test(start_paused = true)]
async fn closing_numbers_the_half_close_one_past_the_last_item_and_a_closed_sender_refuses_more() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 4, 100))
        .await;
    let (mut empty, _response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();

    assert_eq!(empty.close(), Ok(()));
    assert_eq!(up.next().await, Sent::HalfClose(HalfClose { seq: 1 }));
    assert_eq!(empty.close(), Err(SendError::Closed));
}

#[tokio::test(start_paused = true)]
async fn the_half_close_follows_the_items_sent() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 4, 100))
        .await;
    let (mut sender, _response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();
    assert_eq!(sender.send(b"a".to_vec()).await, Ok(()));
    assert_eq!(sender.send(b"b".to_vec()).await, Ok(()));

    assert_eq!(sender.close(), Ok(()));

    assert_eq!(up.next().await, sent_item(1, b"a"));
    assert_eq!(up.next().await, sent_item(2, b"b"));
    assert_eq!(up.next().await, Sent::HalfClose(HalfClose { seq: 3 }));
}

#[tokio::test(start_paused = true)]
async fn a_sender_dropped_before_it_was_closed_cancels_the_call_and_one_closed_does_not() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 1, 10))
        .await;
    let (sender, response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();

    drop(sender);
    drop(response);

    assert_eq!(
        up.until_closed().await,
        vec![Sent::Cancel(CancelCall {
            reason: DROPPED_SENDER.to_owned()
        })]
    );

    let (server, frames) = call_stream();
    let fake = FakeGateway::streaming(vec![StreamAnswer::Frames(frames)]);
    let client = issuing_client(&fake);
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 1, 10))
        .await;
    let (mut sender, response) = client.stream_request(upload()).await.expect("accepted");
    let mut up = fake.up_frames();
    assert_eq!(sender.close(), Ok(()));

    drop(sender);
    drop(response);

    assert_eq!(
        up.until_closed().await,
        vec![Sent::HalfClose(HalfClose { seq: 1 })]
    );
}

#[tokio::test(start_paused = true)]
async fn a_send_after_the_call_ended_fails_and_a_send_that_waits_is_woken_by_the_end() {
    let (server, _fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 0, 0))
        .await;
    let (mut sender, response) = client.stream_request(upload()).await.expect("accepted");
    {
        let mut waiting = pin!(sender.send(b"held".to_vec()));
        assert_eq!(polled_once(&mut waiting).await, Poll::Pending);

        server.writes(responded(b"the response")).await;

        assert_eq!(
            within_real_time("the send ended", waiting).await,
            Err(SendError::Ended)
        );
    }
    assert_eq!(
        within_real_time("the response", response).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(sender.send(Vec::new()).await, Err(SendError::Ended));
    assert_eq!(sender.close(), Err(SendError::Ended));
}

#[tokio::test(start_paused = true)]
async fn dropping_the_response_abandons_the_call_and_wakes_a_waiting_send() {
    let (server, _fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 0, 0))
        .await;
    let (mut sender, response) = client.stream_request(upload()).await.expect("accepted");
    let mut waiting = pin!(sender.send(b"held".to_vec()));
    assert_eq!(polled_once(&mut waiting).await, Poll::Pending);

    drop(response);

    assert_eq!(
        within_real_time("the send ended", waiting).await,
        Err(SendError::Ended)
    );
    assert!(server.is_dropped());
}

// ---- the response of a stream-request

#[tokio::test(start_paused = true)]
async fn the_response_of_a_stream_request_is_what_the_call_ended_with() {
    for (end, expected) in [
        (responded(b"done"), "response"),
        (declared("acme.orders.v1.OutOfStock"), "declared"),
        (
            failed(OutcomeCode::ResponderFailed, Executed::Yes),
            "failed",
        ),
    ] {
        let (server, _fake, client) = gateway();
        server
            .writes(accepted_granting(call_id(), at(NOW + 30), 1, 10))
            .await;
        server.writes(end).await;
        let (_sender, response) = client.stream_request(upload()).await.expect("accepted");

        let completion = within_real_time("the response", response).await;

        match (expected, completion) {
            ("response", Completion::Response(bytes)) => assert_eq!(bytes, b"done".to_vec()),
            ("declared", Completion::Declared(error)) => {
                assert_eq!(error.type_name(), "acme.orders.v1.OutOfStock");
            }
            ("failed", Completion::Failed(failure)) => {
                assert_eq!(failure.code(), OutcomeCode::ResponderFailed);
            }
            (expected, other) => panic!("expected {expected}, got {other:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_item_a_stream_request_is_sent_breaks_the_protocol() {
    let (server, _fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 1, 10))
        .await;
    server.writes(item(1, b"not for a stream-request")).await;
    let (_sender, response) = client.stream_request(upload()).await.expect("accepted");

    let Completion::Failed(failure) = within_real_time("the response", response).await else {
        panic!("the call failed");
    };

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Item
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_request_whose_stream_breaks_ends_interrupted_and_is_never_recovered() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 1, 10))
        .await;
    let (_sender, response) = client.stream_request(upload()).await.expect("accepted");
    drop(server);

    let Completion::Failed(failure) = within_real_time("the response", response).await else {
        panic!("the call failed");
    };

    assert_eq!(failure.code(), OutcomeCode::StreamInterrupted);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::StreamLost {
            cause: StreamBroken::Closed
        })
    );
    assert_eq!(fake.stream_headers().len(), 1);
    assert!(fake.attachments().is_empty(), "never re-attached");
}

// ---- a channel

#[tokio::test(start_paused = true)]
async fn a_channel_reads_while_it_writes_and_closing_the_sender_does_not_end_the_stream() {
    let (server, fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 2, 100))
        .await;
    let (mut sender, mut stream) = client.channel(upload()).await.expect("accepted");
    let mut up = fake.up_frames();

    assert_eq!(sender.send(b"up".to_vec()).await, Ok(()));
    assert_eq!(sender.close(), Ok(()));
    server.writes(item(1, b"down")).await;
    server.writes(responded(b"")).await;

    assert_eq!(stream.next().await, Some(Ok(b"down".to_vec())));
    assert_eq!(stream.next().await, None);
    assert_eq!(up.next().await, sent_item(1, b"up"));
    assert_eq!(up.next().await, Sent::HalfClose(HalfClose { seq: 2 }));
    assert_eq!(up.next().await, sent_credits(1, 4));
}

#[tokio::test(start_paused = true)]
async fn the_bytes_of_a_first_item_in_the_header_are_spent_from_the_grant_too() {
    let (server, _fake, client) = gateway();
    server
        .writes(accepted_granting(call_id(), at(NOW + 30), 5, 10))
        .await;
    let call = upload().first_item(b"123456".to_vec());
    let (mut sender, _response) = client.stream_request(call).await.expect("accepted");

    let mut waiting = pin!(sender.send(b"12345".to_vec()));

    assert_eq!(
        polled_once(&mut waiting).await,
        Poll::Pending,
        "4 bytes are left of 10"
    );
    server.writes(credits(0, 1)).await;
    assert_eq!(
        within_real_time("the send completed", waiting).await,
        Ok(())
    );
}

#[test]
fn the_end_of_a_stream_is_the_completion_the_node_decided() {
    let Told::Final(ending) = declared("acme.orders.v1.OutOfStock") else {
        panic!("a declared error is a final frame");
    };
    let Completion::Declared(error) = Completion::of_final(ending) else {
        panic!("a final frame of an app error is a declared error");
    };

    assert_eq!(
        StreamEnded::Declared(error.clone()).into_completion(),
        Completion::Declared(error)
    );
    assert_eq!(
        StreamEnded::Failed(Failure::interrupted(Interruption::DeadlinePassed)).into_completion(),
        Completion::Failed(Failure::interrupted(Interruption::DeadlinePassed))
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_sends_its_span_in_the_header_and_keeps_it_open_until_the_stream_ends() {
    let exporter = crate::test_support::recording();
    let (server, fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    server.writes(item(1, b"one")).await;

    let mut stream = client.request_stream(watch()).await.expect("accepted");

    assert_eq!(stream.next().await, Some(Ok(b"one".to_vec())));
    assert_eq!(
        exporter.get_finished_spans().expect("readable"),
        Vec::new(),
        "the stream still runs"
    );
    server.writes(responded(b"")).await;
    assert_eq!(stream.next().await, None);
    let spans = exporter.get_finished_spans().expect("readable");
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].name, format!("ostrel.call {OP}"));
    assert_eq!(
        crate::test_support::attribute(&spans[0], "ostrel.call_id").as_deref(),
        Some(CALL)
    );
    assert_eq!(spans[0].status, opentelemetry::trace::Status::Unset);
    let trace = fake.stream_headers()[0].trace.clone().expect("a context");
    assert_eq!(
        trace.traceparent,
        format!(
            "00-{}-{}-01",
            spans[0].span_context.trace_id(),
            spans[0].span_context.span_id()
        )
    );
}

#[tokio::test(start_paused = true)]
async fn the_span_of_a_streaming_call_whose_stream_breaks_ends_as_an_error_with_the_stream() {
    let exporter = crate::test_support::recording();
    let (server, _fake, client) = gateway();
    server.writes(accepted(call_id(), at(NOW + 30))).await;
    let mut stream = client.request_stream(watch()).await.expect("accepted");
    assert_eq!(exporter.get_finished_spans().expect("readable"), Vec::new());

    drop(server);
    let _failure = ended_with(&mut stream).await;

    let spans = exporter.get_finished_spans().expect("readable");
    assert_eq!(spans.len(), 1);
    assert!(
        matches!(spans[0].status, opentelemetry::trace::Status::Error { .. }),
        "{:?}",
        spans[0].status
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_the_rpc_refuses_ends_its_span_as_an_error_after_sending_it_in_the_header()
{
    let exporter = crate::test_support::recording();
    let fake = FakeGateway::streaming(vec![StreamAnswer::Refused(Code::Unavailable, "draining")]);
    let client = issuing_client(&fake);

    let _failure = client.request_stream(watch()).await.expect_err("refused");

    let spans = exporter.get_finished_spans().expect("readable");
    assert_eq!(spans.len(), 1);
    assert!(
        matches!(spans[0].status, opentelemetry::trace::Status::Error { .. }),
        "{:?}",
        spans[0].status
    );
    assert!(fake.stream_headers()[0].trace.is_some());
}
