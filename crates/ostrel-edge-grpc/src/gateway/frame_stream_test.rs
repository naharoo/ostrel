use ostrel_gateway_proto::ostrel::gateway::v1::{
    InvokeServerFrame, Keepalive, invoke_server_frame::Frame,
};
use tonic::Code;

use super::*;

fn keepalive() -> InvokeServerFrame {
    InvokeServerFrame {
        frame: Some(Frame::Keepalive(Keepalive {})),
    }
}

#[tokio::test]
async fn the_frames_a_conversation_writes_reach_the_caller_in_order() {
    let (sink, mut stream) = frame_channel::<u32>();

    sink.send(1).await.expect("the caller reads");
    sink.send(2).await.expect("the caller reads");
    drop(sink);

    assert_eq!(
        next_frame(&mut stream)
            .await
            .expect("a frame")
            .expect("a frame, not a status"),
        1
    );
    assert_eq!(
        next_frame(&mut stream)
            .await
            .expect("a frame")
            .expect("a frame, not a status"),
        2
    );
    assert!(next_frame(&mut stream).await.is_none());
}

#[tokio::test]
async fn a_server_frame_reaches_the_caller_unchanged() {
    let (sink, mut stream) = frame_channel::<InvokeServerFrame>();

    sink.send(keepalive()).await.expect("the caller reads");

    assert_eq!(
        next_frame(&mut stream)
            .await
            .expect("a frame")
            .expect("a frame, not a status"),
        keepalive()
    );
}

#[tokio::test]
async fn a_broken_protocol_ends_the_call_stream_with_its_status() {
    let (sink, mut stream) = frame_channel::<InvokeServerFrame>();

    sink.fail(Status::invalid_argument("a broken protocol"))
        .await;
    drop(sink);

    let status = next_frame(&mut stream)
        .await
        .expect("a status")
        .expect_err("the stream fails");
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(status.message(), "a broken protocol");
    assert!(next_frame(&mut stream).await.is_none());
}

#[tokio::test]
async fn a_caller_that_stopped_reading_is_gone() {
    let (sink, stream) = frame_channel::<InvokeServerFrame>();
    drop(stream);

    assert_eq!(sink.send(keepalive()).await, Err(StreamReaderGone));
}

#[tokio::test]
async fn the_last_frame_of_a_call_stream_reaches_the_caller_and_closes_it() {
    let (sink, mut stream) = frame_channel::<InvokeServerFrame>();

    sink.end_with(keepalive()).await;
    drop(sink);

    assert_eq!(
        next_frame(&mut stream)
            .await
            .expect("a frame")
            .expect("a frame, not a status"),
        keepalive()
    );
    assert!(next_frame(&mut stream).await.is_none());
}

#[tokio::test]
async fn the_last_frame_of_a_call_stream_whose_caller_is_gone_is_dropped() {
    let (sink, stream) = frame_channel::<InvokeServerFrame>();
    drop(stream);

    sink.end_with(keepalive()).await;
}

#[tokio::test]
async fn failing_a_call_stream_whose_caller_is_gone_changes_nothing() {
    let (sink, stream) = frame_channel::<InvokeServerFrame>();
    drop(stream);

    sink.fail(Status::internal("nobody reads this")).await;
}

#[tokio::test]
async fn the_client_frames_of_a_call_stream_are_read_one_by_one() {
    let (client, frames) = frame_channel::<u32>();
    let mut frames: ClientFrames<u32> = Box::pin(frames);

    client.send(7).await.expect("the conversation reads");
    drop(client);

    assert_eq!(
        next_frame(&mut frames)
            .await
            .expect("a frame")
            .expect("a frame, not a status"),
        7
    );
    assert!(next_frame(&mut frames).await.is_none());
}

#[tokio::test]
async fn a_frame_sent_with_a_maker_is_made_only_when_the_stream_has_room_for_it() {
    let (sink, mut stream) = frame_channel::<u32>();
    for filling in 0..u32::try_from(FRAME_BUFFER).expect("a few frames") {
        sink.send(filling).await.expect("the caller reads");
    }
    let made = std::cell::Cell::new(false);
    let while_full = {
        let sending = sink.send_with(|| {
            made.set(true);
            Some(100)
        });
        tokio::pin!(sending);
        tokio::select! {
            biased;
            _ = &mut sending => panic!("the stream is full"),
            () = std::future::ready(()) => {}
        }
        let while_full = made.get();
        next_frame(&mut stream)
            .await
            .expect("a frame")
            .expect("not a status");
        sending.await.expect("the caller reads");
        while_full
    };

    assert!(!while_full, "nothing was made while the stream had no room");
    assert!(made.get(), "the frame was made once there was room");
    drop(sink);
    let mut last = None;
    while let Some(frame) = next_frame(&mut stream).await {
        last = Some(frame.expect("not a status"));
    }
    assert_eq!(last, Some(100));
}

#[tokio::test]
async fn a_maker_that_makes_nothing_writes_nothing() {
    let (sink, mut stream) = frame_channel::<u32>();

    sink.send_with(|| None).await.expect("the caller reads");
    drop(sink);

    assert!(next_frame(&mut stream).await.is_none());
}

#[tokio::test]
async fn a_frame_sent_with_a_maker_to_a_caller_that_is_gone_is_never_made() {
    let (sink, stream) = frame_channel::<u32>();
    drop(stream);
    let made = std::cell::Cell::new(false);

    let sent = sink
        .send_with(|| {
            made.set(true);
            Some(1)
        })
        .await;

    assert_eq!((sent, made.get()), (Err(StreamReaderGone), false));
}
