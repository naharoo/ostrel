use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use futures_util::{FutureExt as _, StreamExt as _};
use serde_json::json;

use ostrel_core::stream_reader::Credits;

use super::{Sent, SseEvent, sse_channel, sse_channel_holding};

const FAILURE_BOUND: Duration = Duration::from_secs(30);

async fn next_chunk(
    body: &mut (impl futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
) -> String {
    let chunk = tokio::time::timeout(FAILURE_BOUND, body.next())
        .await
        .expect("a chunk arrives")
        .expect("the body is open")
        .expect("a chunk");
    String::from_utf8(chunk.to_vec()).expect("text")
}

fn stream_of(
    body: Body,
) -> impl futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin {
    body.into_data_stream()
}

#[test]
fn an_event_is_its_name_and_its_data_and_a_blank_line() {
    let event = SseEvent::new("progress", &json!({"percent": 40}));

    assert_eq!(
        event.to_bytes().as_ref(),
        b"event: progress\ndata: {\"percent\":40}\n\n"
    );
}

#[test]
fn data_that_holds_a_line_break_is_sent_one_data_line_each_so_that_it_cannot_end_the_event() {
    let event = SseEvent::from_text("note", "first\nsecond\r\nthird");

    assert_eq!(
        event.to_bytes().as_ref(),
        b"event: note\ndata: first\ndata: second\ndata: third\n\n"
    );
}

#[test]
fn json_data_is_compact_so_a_string_with_a_newline_stays_on_one_line() {
    let event = SseEvent::new("final", &json!({"detail": "a\nb"}));

    assert_eq!(
        event.to_bytes().as_ref(),
        b"event: final\ndata: {\"detail\":\"a\\nb\"}\n\n"
    );
}

#[tokio::test(start_paused = true)]
async fn the_body_carries_what_the_writer_wrote_in_order_and_a_keepalive_is_a_comment() {
    let (writer, body) = sse_channel();
    let mut body = stream_of(body);

    assert_eq!(
        writer.event(&SseEvent::new("a", &json!(1))).await,
        Sent::Delivered
    );
    assert_eq!(next_chunk(&mut body).await, "event: a\ndata: 1\n\n");
    assert_eq!(writer.keepalive().await, Sent::Delivered);
    assert_eq!(next_chunk(&mut body).await, ": ka\n\n");
}

#[tokio::test(start_paused = true)]
async fn the_body_ends_once_the_writer_is_gone() {
    let (writer, body) = sse_channel();
    let mut body = stream_of(body);
    writer.keepalive().await;
    drop(writer);

    assert_eq!(next_chunk(&mut body).await, ": ka\n\n");
    assert!(
        tokio::time::timeout(FAILURE_BOUND, body.next())
            .await
            .expect("the body ends")
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn a_write_waits_while_the_body_is_not_read_and_goes_on_once_a_chunk_was_read() {
    let (writer, body) = sse_channel();
    let mut body = stream_of(body);
    let first = SseEvent::new("a", &json!(1));
    let second = SseEvent::new("b", &json!(2));
    let third = SseEvent::new("c", &json!(3));

    assert_eq!(writer.event(&first).now_or_never(), Some(Sent::Delivered));
    assert_eq!(writer.event(&second).now_or_never(), None);
    assert_eq!(next_chunk(&mut body).await, "event: a\ndata: 1\n\n");
    assert_eq!(
        tokio::time::timeout(FAILURE_BOUND, writer.event(&second))
            .await
            .expect("the write goes on"),
        Sent::Delivered
    );
    assert_eq!(writer.event(&third).now_or_never(), None);
    assert_eq!(next_chunk(&mut body).await, "event: b\ndata: 2\n\n");
}

#[tokio::test(start_paused = true)]
async fn a_body_that_was_dropped_is_reported_at_once_and_by_every_later_write() {
    let (mut writer, body) = sse_channel();
    assert_eq!(writer.taken().now_or_never(), None);

    drop(body);

    assert_eq!(
        tokio::time::timeout(FAILURE_BOUND, writer.taken())
            .await
            .expect("the writer sees the body was dropped"),
        None
    );
    assert_eq!(writer.keepalive().await, Sent::BodyDropped);
    assert_eq!(
        writer.event(&SseEvent::new("a", &json!(1))).await,
        Sent::BodyDropped
    );
}

#[tokio::test(start_paused = true)]
async fn a_write_that_waited_for_the_body_is_reported_when_the_body_is_dropped_meanwhile() {
    let (writer, body) = sse_channel();
    writer.keepalive().await;
    let event = SseEvent::new("a", &json!(1));
    let waiting = writer.event(&event);
    let mut waiting = std::pin::pin!(waiting);
    assert!(futures_util::FutureExt::now_or_never(&mut waiting).is_none());

    drop(body);

    assert_eq!(
        tokio::time::timeout(FAILURE_BOUND, waiting)
            .await
            .expect("the write ends"),
        Sent::BodyDropped
    );
}

#[test]
fn an_event_with_an_id_names_it_before_its_name() {
    let event = SseEvent::new("item", &json!({"a": 1})).with_id(7);

    assert_eq!(
        event.to_bytes().as_ref(),
        b"id: 7\nevent: item\ndata: {\"a\":1}\n\n"
    );
}

#[tokio::test(start_paused = true)]
async fn the_credit_of_a_chunk_is_reported_when_the_body_is_polled_past_it_and_not_before() {
    let (mut writer, body) = sse_channel();
    let mut body = stream_of(body);
    let credit = Credits { items: 1, bytes: 5 };
    let event = SseEvent::new("item", &json!(1));

    assert_eq!(
        writer.event_with_credit(&event, credit).await,
        Sent::Delivered
    );
    assert_eq!(next_chunk(&mut body).await, "event: item\ndata: 1\n\n");
    assert_eq!(
        writer.taken().now_or_never(),
        None,
        "the chunk was handed to the connection, which has not asked for another"
    );
    assert!(body.next().now_or_never().is_none());

    assert_eq!(writer.taken().await, Some(credit));
}

#[tokio::test(start_paused = true)]
async fn a_chunk_that_carries_no_credit_reports_none_when_the_body_is_polled_past_it() {
    let (mut writer, body) = sse_channel();
    let mut body = stream_of(body);

    writer.keepalive().await;
    next_chunk(&mut body).await;
    assert!(body.next().now_or_never().is_none());

    assert_eq!(writer.taken().now_or_never(), None);
}

#[tokio::test(start_paused = true)]
async fn the_credits_of_a_body_that_was_dropped_end_with_none() {
    let (mut writer, body) = sse_channel();

    drop(body);

    assert_eq!(writer.taken().await, None);
}

/// Says it was dropped.
struct Held(Arc<AtomicBool>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn held() -> (Held, Arc<AtomicBool>) {
    let dropped = Arc::new(AtomicBool::new(false));
    (Held(Arc::clone(&dropped)), dropped)
}

#[tokio::test]
async fn what_a_body_holds_is_held_while_the_body_is_open_and_written_to() {
    let (holding, dropped) = held();
    let (writer, body) = sse_channel_holding(holding);
    let mut chunks = stream_of(body);

    assert_eq!(writer.keepalive().await, Sent::Delivered);
    assert_eq!(next_chunk(&mut chunks).await, ": ka\n\n");

    assert!(!dropped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn what_a_body_holds_is_dropped_with_the_body_that_the_client_left() {
    let (holding, dropped) = held();
    let (_writer, body) = sse_channel_holding(holding);

    drop(body);

    assert!(dropped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn what_a_body_holds_is_dropped_before_the_end_of_the_body_is_read() {
    let (holding, dropped) = held();
    let (writer, body) = sse_channel_holding(holding);
    let mut chunks = stream_of(body);
    drop(writer);

    let end = tokio::time::timeout(FAILURE_BOUND, chunks.next())
        .await
        .expect("the body ends");

    assert!(end.is_none());
    assert!(dropped.load(Ordering::SeqCst));
}
