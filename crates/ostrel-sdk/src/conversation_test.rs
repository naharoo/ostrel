use ostrel_proto::ostrel::gateway::v1::{
    Accepted as AcceptedFrame, Credits, Item, invoke_server_frame,
};
use tokio::sync::mpsc::channel;
use tokio::time::advance;

use super::*;
use crate::outcome::{Completion, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::test_support::{
    accepted, at, call_stream, carrying, declared, failed, keepalive, moved, progress, responded,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().expect("the test's own call id")
}

/// A conversation over a call stream nothing detaches from.
fn reading(frames: ServerFrames) -> Conversation {
    let (detach, _signals) = channel(1);
    Conversation::new(frames, detach)
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_names_its_id_and_its_deadline() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![accepted(call_id(), at(1_800_000_030))]));

    let read = conversation.read().await?;

    let Read::Accepted(accepted) = read else {
        panic!("the first frame is an accepted call, got {read:?}");
    };
    assert_eq!(accepted.call_id(), call_id());
    assert_eq!(accepted.deadline(), at(1_800_000_030));
    assert!(!accepted.attached());
    assert!(!accepted.is_deprecated());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_reports_an_attachment_and_a_deprecated_op() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![invoke_server_frame::Frame::Accepted(
        AcceptedFrame {
            call_id: CALL.to_owned(),
            attached: true,
            deprecated: true,
            deadline: Some(at(1_800_000_030).into()),
            ..AcceptedFrame::default()
        },
    )]));

    let read = conversation.read().await?;

    let Read::Accepted(accepted) = read else {
        panic!("the first frame is an accepted call, got {read:?}");
    };
    assert!(accepted.attached());
    assert!(accepted.is_deprecated());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_whose_id_is_no_call_id_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![invoke_server_frame::Frame::Accepted(
        AcceptedFrame {
            call_id: "not-a-call".to_owned(),
            deadline: Some(at(1_800_000_030).into()),
            ..AcceptedFrame::default()
        },
    )]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::AcceptedNotACallId {
            call_id: "not-a-call".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_without_a_deadline_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![invoke_server_frame::Frame::Accepted(
        AcceptedFrame {
            call_id: CALL.to_owned(),
            deadline: None,
            ..AcceptedFrame::default()
        },
    )]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::AcceptedWithoutDeadline))
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_whose_deadline_is_no_point_in_time_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![invoke_server_frame::Frame::Accepted(
        AcceptedFrame {
            call_id: CALL.to_owned(),
            deadline: Some(prost_types::Timestamp {
                seconds: i64::MIN,
                nanos: -1,
            }),
            ..AcceptedFrame::default()
        },
    )]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::AcceptedDeadlineNotATime))
    );
}

#[tokio::test(start_paused = true)]
async fn a_keepalive_is_consumed_and_the_frame_after_it_is_read() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        keepalive(),
        keepalive(),
        responded(b"the response"),
    ]));

    assert_eq!(
        conversation.read().await?,
        Read::Completed(Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_carries_no_frame_for_three_keepalive_intervals_is_broken() {
    let (_gateway, frames) = call_stream();
    let mut conversation = reading(frames);

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Silent {
            without_a_frame: KEEPALIVE_INTERVAL * MISSED_KEEPALIVES
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn every_frame_restarts_the_silence_a_missed_keepalive_is_counted_by() -> Result<(), Ended> {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);

    for _two_missed_keepalives in 0..4 {
        advance(KEEPALIVE_INTERVAL * 2).await;
        gateway.writes(keepalive()).await;
    }
    gateway.writes(responded(b"the response")).await;

    assert_eq!(
        conversation.read().await?,
        Read::Completed(Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_gateway_closes_without_a_final_frame_is_broken() {
    let mut conversation = reading(carrying(Vec::new()));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Closed))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_gateway_ends_with_a_status_is_broken() {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    gateway
        .fails(Status::unavailable("the node is draining"))
        .await;

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Rpc {
            code: "UNAVAILABLE".to_owned(),
            message: "the node is draining".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_moved_call_breaks_the_stream_with_the_reason_the_node_gave() {
    let mut conversation = reading(carrying(vec![moved("DRAINING")]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Moved {
            reason: "DRAINING".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_completes_the_call() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![declared("acme.orders.v1.OutOfStock")]));

    let Read::Completed(Completion::Declared(error)) = conversation.read().await? else {
        panic!("a final frame of an app error completes the call with a declared error");
    };
    assert_eq!(error.type_name(), "acme.orders.v1.OutOfStock");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_server_frame_that_carries_no_frame_breaks_the_protocol() {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    gateway.writes_nothing().await;

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::EmptyFrame))
    );
}

#[tokio::test(start_paused = true)]
async fn no_frame_of_a_streaming_call_belongs_on_a_request_response_stream() {
    for (frame, kind) in [
        (
            invoke_server_frame::Frame::Item(Item {
                seq: 1,
                payload: b"an item".to_vec(),
            }),
            ServerFrameKind::Item,
        ),
        (
            invoke_server_frame::Frame::Credits(Credits { items: 4, bytes: 0 }),
            ServerFrameKind::Credits,
        ),
        (
            invoke_server_frame::Frame::Branch(
                ostrel_proto::ostrel::gateway::v1::BranchResult::default(),
            ),
            ServerFrameKind::Branch,
        ),
    ] {
        let mut conversation = reading(carrying(vec![frame]));

        assert_eq!(
            conversation.read().await,
            Err(Ended::Violated(ProtocolViolation::UnexpectedFrame {
                frame: kind
            }))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_progress_frame_tells_the_caller_the_call_is_alive() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![progress(), responded(b"the response")]));

    assert_eq!(conversation.read().await?, Read::Progress);
    assert_eq!(
        conversation.read().await?,
        Read::Completed(Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_failed_call_completes_the_stream_it_was_read_on() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![failed(
        OutcomeCode::NoResponders,
        Executed::No,
    )]));

    let Read::Completed(Completion::Failed(failure)) = conversation.read().await? else {
        panic!("a final frame of a failure completes the call");
    };
    assert_eq!(failure.code(), OutcomeCode::NoResponders);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn detaching_tells_the_gateway_the_caller_stops_waiting() {
    let (detach, mut signals) = channel(1);
    let conversation = Conversation::new(carrying(Vec::new()), detach);

    conversation.detach().await;

    assert_eq!(signals.recv().await, Some(()));
    assert_eq!(signals.recv().await, None, "the stream then closes");
}
