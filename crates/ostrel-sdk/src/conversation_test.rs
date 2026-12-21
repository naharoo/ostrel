use ostrel_gateway_proto::ostrel::gateway::v1::{Accepted as AcceptedFrame, Credits, Item};
use prost_types::Timestamp;
use tokio::sync::mpsc::channel;
use tokio::time::advance;

use super::*;
use crate::codes::{Executed, OutcomeCode};
use crate::outcome::{Completion, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::rpc_code::RpcCode;
use crate::test_support::{
    accepted, accepted_every, at, branch, branch_result, call_stream, carrying, decided, declared,
    failed, keepalive, moved, progress, progress_of, responded, then_silent, within_real_time,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().expect("the test's own call id")
}

/// A conversation over a call stream nothing detaches from.
/// Reads the next frame of a stream that is to be called broken, which fails the test when the stream is
/// waited on for ever instead of hanging it: a pending read on a paused clock has no timer to wake it.
async fn read_within_the_silence(conversation: &mut Conversation) -> Result<Read, Ended> {
    within_real_time(
        "a silent stream is called broken instead of being waited on for ever",
        conversation.read(),
    )
    .await
}

fn reading(frames: ServerFrames) -> Conversation {
    let (detach, _signals) = channel(1);
    Conversation::new(frames, detach, Time::runtime())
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
    let mut conversation = reading(carrying(vec![Frame::Accepted(AcceptedFrame {
        call_id: CALL.to_owned(),
        attached: true,
        deprecated: true,
        deadline: Some(at(1_800_000_030).into()),
        ..AcceptedFrame::default()
    })]));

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
    let mut conversation = reading(carrying(vec![Frame::Accepted(AcceptedFrame {
        call_id: "not-a-call".to_owned(),
        deadline: Some(at(1_800_000_030).into()),
        ..AcceptedFrame::default()
    })]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::AcceptedNotACallId {
            call_id: "not-a-call".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_without_a_deadline_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![Frame::Accepted(AcceptedFrame {
        call_id: CALL.to_owned(),
        deadline: None,
        ..AcceptedFrame::default()
    })]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::AcceptedWithoutDeadline))
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_whose_deadline_is_no_point_in_time_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![Frame::Accepted(AcceptedFrame {
        call_id: CALL.to_owned(),
        deadline: Some(Timestamp {
            seconds: i64::MIN,
            nanos: -1,
        }),
        ..AcceptedFrame::default()
    })]));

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
        read_within_the_silence(&mut conversation).await,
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
            code: RpcCode::Unavailable,
            message: "the node is draining".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_a_broken_connection_ended_is_closed_whatever_status_the_transport_gave_it() {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
    gateway.fails(Status::from_error(Box::new(reset))).await;

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Closed))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_node_ends_with_an_unknown_status_is_broken_with_that_status_and_not_closed() {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    gateway.fails(Status::unknown("the node failed")).await;

    assert_eq!(
        conversation.read().await,
        Err(Ended::Broken(StreamBroken::Rpc {
            code: RpcCode::Unknown,
            message: "the node failed".to_owned()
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
            Frame::Item(Item {
                seq: 1,
                payload: b"an item".to_vec(),
            }),
            ServerFrameKind::Item,
        ),
        (
            Frame::Credits(Credits { items: 4, bytes: 0 }),
            ServerFrameKind::Credits,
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
async fn a_progress_frame_carries_its_percent_message_and_time() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        progress(),
        progress_of(Some(75), "almost", Some(at(1_800_000_007))),
        responded(b"the response"),
    ]));

    assert_eq!(
        conversation.read().await?,
        Read::Progress(ProgressReport::new(Some(40), "exporting", None))
    );
    assert_eq!(
        conversation.read().await?,
        Read::Progress(ProgressReport::new(
            Some(75),
            "almost",
            Some(at(1_800_000_007))
        ))
    );
    assert_eq!(
        conversation.read().await?,
        Read::Completed(Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_report_without_a_percent_and_one_at_each_end_of_the_scale_are_read_as_written()
-> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        progress_of(None, "starting", None),
        progress_of(Some(0), "", None),
        progress_of(Some(100), "done", None),
    ]));

    assert_eq!(
        conversation.read().await?,
        Read::Progress(ProgressReport::new(None, "starting", None))
    );
    assert_eq!(
        conversation.read().await?,
        Read::Progress(ProgressReport::new(Some(0), "", None))
    );
    assert_eq!(
        conversation.read().await?,
        Read::Progress(ProgressReport::new(Some(100), "done", None))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_progress_percent_above_a_hundred_breaks_the_protocol() {
    let mut conversation = reading(carrying(vec![progress_of(Some(101), "too far", None)]));

    assert_eq!(
        conversation.read().await,
        Err(Ended::Violated(ProtocolViolation::ProgressOutOfRange {
            percent: 101
        }))
    );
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
    let conversation = Conversation::new(carrying(Vec::new()), detach, Time::runtime());

    conversation.detach().await;

    assert_eq!(signals.recv().await, Some(()));
    assert_eq!(signals.recv().await, None, "the stream then closes");
}

#[tokio::test(start_paused = true)]
async fn a_conversation_prints_itself_without_the_frames_it_carries() {
    let conversation = reading(carrying(Vec::new()));

    assert_eq!(format!("{conversation:?}"), "Conversation");
}

fn every(seconds: i64, nanos: i32) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos }
}

/// How long a conversation that read an `Accepted` carrying `interval` waits in silence before it calls its
/// stream broken, on the paused clock of the test.
async fn silence_after_accepted(interval: Option<prost_types::Duration>) -> Duration {
    let frame = match interval {
        Some(interval) => accepted_every(call_id(), at(1_800_000_030), interval),
        None => accepted(call_id(), at(1_800_000_030)),
    };
    let mut conversation = reading(then_silent(vec![frame]));
    conversation.read().await.expect("the call was accepted");
    let started = tokio::time::Instant::now();
    let Err(Ended::Broken(StreamBroken::Silent { without_a_frame })) =
        read_within_the_silence(&mut conversation).await
    else {
        panic!("the stream is silent");
    };
    assert_eq!(
        started.elapsed(),
        without_a_frame,
        "the conversation waited exactly the silence it reports"
    );
    without_a_frame
}

#[tokio::test(start_paused = true)]
async fn a_stream_is_broken_after_three_of_the_keepalive_intervals_its_accepted_frame_named() {
    assert_eq!(
        silence_after_accepted(Some(every(10, 0))).await,
        Duration::from_secs(30)
    );
    assert_eq!(
        silence_after_accepted(Some(every(0, 250_000_000))).await,
        Duration::from_secs(3),
        "an interval below the floor of one second is read as the floor"
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_frame_that_names_no_interval_leaves_the_default_of_an_older_node() {
    assert_eq!(
        silence_after_accepted(None).await,
        KEEPALIVE_INTERVAL * MISSED_KEEPALIVES
    );
}

#[tokio::test(start_paused = true)]
async fn an_interval_of_zero_or_below_zero_is_read_as_none_and_the_floor_is_one_second_exactly() {
    let default = KEEPALIVE_INTERVAL * MISSED_KEEPALIVES;
    assert_eq!(silence_after_accepted(Some(every(0, 0))).await, default);
    assert_eq!(silence_after_accepted(Some(every(-5, 0))).await, default);
    assert_eq!(
        silence_after_accepted(Some(every(1, 0))).await,
        Duration::from_secs(3)
    );
    assert_eq!(
        silence_after_accepted(Some(every(0, 999_999_000))).await,
        Duration::from_secs(3)
    );
}

#[tokio::test(start_paused = true)]
async fn an_interval_of_a_day_is_read_as_an_hour_so_no_stream_waits_for_days() {
    assert_eq!(
        silence_after_accepted(Some(every(3_600, 0))).await,
        Duration::from_hours(3)
    );
    assert_eq!(
        silence_after_accepted(Some(every(86_400, 0))).await,
        Duration::from_hours(3)
    );
}

#[tokio::test(start_paused = true)]
async fn the_silence_before_the_accepted_frame_is_the_default_whatever_the_frame_will_name() {
    let (_gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    let started = tokio::time::Instant::now();

    let read = read_within_the_silence(&mut conversation).await;

    assert_eq!(
        read,
        Err(Ended::Broken(StreamBroken::Silent {
            without_a_frame: KEEPALIVE_INTERVAL * MISSED_KEEPALIVES
        }))
    );
    assert_eq!(started.elapsed(), KEEPALIVE_INTERVAL * MISSED_KEEPALIVES);
}

#[tokio::test(start_paused = true)]
async fn a_branch_frame_is_read_as_the_branch_it_carries() {
    let mut conversation = reading(carrying(vec![
        keepalive(),
        branch(branch_result("east", b"one")),
    ]));

    assert_eq!(
        conversation.read().await,
        Ok(Read::Branch(branch_result("east", b"one")))
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_that_lists_branches_is_read_with_them_in_its_order() {
    let mut conversation = reading(carrying(vec![decided(
        b"one",
        vec![branch_result("west", b"two"), branch_result("east", b"one")],
    )]));

    assert_eq!(
        conversation.read().await,
        Ok(Read::Decided(
            Completion::Response(b"one".to_vec()),
            vec![branch_result("west", b"two"), branch_result("east", b"one")]
        ))
    );
}

mod on_a_time_source {
    use std::pin::pin;
    use std::task::Poll;

    use super::*;
    use crate::manual_time::{ManualTime, poll_now};
    use crate::time::{Moment, waits};

    #[tokio::test]
    async fn a_stream_that_carries_no_frame_is_broken_exactly_when_the_source_reaches_three_default_keepalive_intervals()
     {
        let manual = ManualTime::new();
        let (detach, _signals) = channel(1);
        let mut conversation = Conversation::new(then_silent(Vec::new()), detach, manual.time());
        let mut read = pin!(conversation.read());
        manual
            .driven_until_asleep(&mut read, waits::KEEPALIVE_SILENCE, 1)
            .await;
        let silence = KEEPALIVE_INTERVAL * MISSED_KEEPALIVES;
        assert_eq!(
            manual.due(waits::KEEPALIVE_SILENCE),
            vec![Moment::START + silence]
        );

        manual.advance(silence.saturating_sub(Duration::from_nanos(1)));
        assert_eq!(poll_now(&mut read), Poll::Pending);
        manual.advance(Duration::from_nanos(1));

        assert_eq!(
            poll_now(&mut read),
            Poll::Ready(Err(Ended::Broken(StreamBroken::Silent {
                without_a_frame: silence
            })))
        );
    }

    #[tokio::test]
    async fn a_frame_restarts_the_silence_from_the_moment_it_was_read() {
        let manual = ManualTime::new();
        let one_second = prost_types::Duration {
            seconds: 1,
            nanos: 0,
        };
        let (detach, _signals) = channel(1);
        let mut conversation = Conversation::new(
            then_silent(vec![
                accepted_every(call_id(), at(1_800_000_030), one_second),
                keepalive(),
            ]),
            detach,
            manual.time(),
        );
        assert!(matches!(conversation.read().await, Ok(Read::Accepted(_))));
        manual.advance(Duration::from_millis(2_500));
        let mut read = pin!(conversation.read());
        manual
            .driven_until_asleep(&mut read, waits::KEEPALIVE_SILENCE, 1)
            .await;

        assert_eq!(
            manual.due(waits::KEEPALIVE_SILENCE),
            vec![Moment::START + Duration::from_millis(2_500) + Duration::from_secs(3)],
            "the keepalive that was read at 2.5 s starts a silence of the three intervals Accepted named"
        );
    }

    #[tokio::test]
    async fn a_detach_waits_for_the_gateway_to_close_the_stream_for_exactly_the_grace_and_then_returns()
     {
        let manual = ManualTime::new();
        let (detach, mut signals) = channel(1);
        let conversation = Conversation::new(then_silent(Vec::new()), detach, manual.time());
        let mut detaching = pin!(conversation.detach());
        manual
            .driven_until_asleep(&mut detaching, waits::DETACH_GRACE, 1)
            .await;
        assert_eq!(signals.try_recv(), Ok(()), "the gateway was told first");
        assert_eq!(
            manual.due(waits::DETACH_GRACE),
            vec![Moment::START + DETACH_GRACE]
        );

        manual.advance(DETACH_GRACE.saturating_sub(Duration::from_nanos(1)));
        assert_eq!(poll_now(&mut detaching), Poll::Pending);
        manual.advance(Duration::from_nanos(1));

        assert_eq!(poll_now(&mut detaching), Poll::Ready(()));
    }
}

fn streaming_accepted(up_credits: u32, up_credit_bytes: u64) -> Frame {
    Frame::Accepted(AcceptedFrame {
        call_id: CALL.to_owned(),
        deadline: Some(at(1_800_000_030).into()),
        up_credits,
        up_credit_bytes,
        ..AcceptedFrame::default()
    })
}

fn item(seq: u64, payload: &[u8]) -> Frame {
    Frame::Item(Item {
        seq,
        payload: payload.to_vec(),
    })
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_reads_the_grant_of_up_the_node_gave_the_call() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![streaming_accepted(16, 65_536)]));

    let StreamRead::Accepted(call) = conversation.read_streaming().await? else {
        panic!("the first frame is an accepted call");
    };

    assert_eq!(call.call_id(), call_id());
    assert_eq!((call.up_credits(), call.up_credit_bytes()), (16, 65_536));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_reads_items_credits_and_the_end_in_the_order_they_came()
-> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        streaming_accepted(1, 1),
        item(1, b"first"),
        Frame::Credits(Credits { items: 4, bytes: 9 }),
        item(2, b""),
        responded(b""),
    ]));

    assert!(matches!(
        conversation.read_streaming().await?,
        StreamRead::Accepted(_)
    ));
    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Item(Item {
            seq: 1,
            payload: b"first".to_vec()
        })
    );
    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Credits(Credits { items: 4, bytes: 9 })
    );
    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Item(Item {
            seq: 2,
            payload: Vec::new()
        })
    );
    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Final(Completion::Response(Vec::new()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_reads_how_the_call_ended_as_a_request_response_caller_does()
-> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        declared("acme.orders.v1.OutOfStock"),
        failed(OutcomeCode::StreamInterrupted, Executed::Yes),
    ]));

    let StreamRead::Final(Completion::Declared(error)) = conversation.read_streaming().await?
    else {
        panic!("an app error ends the call with a declared error");
    };
    assert_eq!(error.type_name(), "acme.orders.v1.OutOfStock");
    let StreamRead::Final(Completion::Failed(failure)) = conversation.read_streaming().await?
    else {
        panic!("a failed outcome ends the call with a failure");
    };
    assert_eq!(failure.code(), OutcomeCode::StreamInterrupted);
    assert_eq!(failure.executed(), Executed::Yes);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_keepalive_is_dropped_between_the_frames_of_a_streaming_call() -> Result<(), Ended> {
    let mut conversation = reading(carrying(vec![
        keepalive(),
        item(1, b"a"),
        keepalive(),
        keepalive(),
        responded(b""),
    ]));

    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Item(Item {
            seq: 1,
            payload: b"a".to_vec()
        })
    );
    assert_eq!(
        conversation.read_streaming().await?,
        StreamRead::Final(Completion::Response(Vec::new()))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_stream_that_is_silent_for_three_keepalive_intervals_is_broken() {
    let mut conversation = reading(then_silent(vec![streaming_accepted(1, 1)]));
    assert!(matches!(
        conversation.read_streaming().await,
        Ok(StreamRead::Accepted(_))
    ));

    let ended = within_real_time(
        "a silent stream is called broken instead of being waited on for ever",
        conversation.read_streaming(),
    )
    .await;

    assert_eq!(
        ended,
        Err(Ended::Broken(StreamBroken::Silent {
            without_a_frame: KEEPALIVE_INTERVAL * MISSED_KEEPALIVES
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_stream_that_closes_or_fails_or_moves_is_broken_as_it_ended() {
    let mut closed = reading(carrying(vec![]));
    assert_eq!(
        closed.read_streaming().await,
        Err(Ended::Broken(StreamBroken::Closed))
    );

    let (gateway, frames) = call_stream();
    let mut failing = reading(frames);
    gateway
        .fails(Status::unavailable("the node went away"))
        .await;
    assert_eq!(
        failing.read_streaming().await,
        Err(Ended::Broken(StreamBroken::Rpc {
            code: RpcCode::Unavailable,
            message: "the node went away".to_owned()
        }))
    );

    let mut moved_away = reading(carrying(vec![moved("DRAINING")]));
    assert_eq!(
        moved_away.read_streaming().await,
        Err(Ended::Broken(StreamBroken::Moved {
            reason: "DRAINING".to_owned()
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn a_streaming_caller_refuses_the_frames_only_another_kind_of_call_is_sent() {
    for (frame, kind) in [
        (progress(), ServerFrameKind::Progress),
        (
            branch(branch_result("billing", b"a branch")),
            ServerFrameKind::Branch,
        ),
    ] {
        let mut conversation = reading(carrying(vec![frame]));

        assert_eq!(
            conversation.read_streaming().await,
            Err(Ended::Violated(ProtocolViolation::UnexpectedFrame {
                frame: kind
            }))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_frame_of_a_streaming_call_that_carries_no_frame_breaks_the_protocol() {
    let (gateway, frames) = call_stream();
    let mut conversation = reading(frames);
    gateway.writes_nothing().await;

    assert_eq!(
        conversation.read_streaming().await,
        Err(Ended::Violated(ProtocolViolation::EmptyFrame))
    );
}
