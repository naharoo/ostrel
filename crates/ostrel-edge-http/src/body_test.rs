use axum::body::{Body, Bytes};
use futures_util::StreamExt as _;
use ostrel_core::waits::Sleeping;
use tokio::sync::oneshot;

use super::*;

fn never() -> Sleeping {
    Box::pin(std::future::pending())
}

fn ran_out() -> Sleeping {
    Box::pin(std::future::ready(()))
}

/// A body that delivers `chunks` and then stalls for ever, which is a caller that stopped sending.
fn stalling_after(chunks: Vec<&'static [u8]>) -> Body {
    let chunks = chunks
        .into_iter()
        .map(|chunk| Ok::<_, std::io::Error>(Bytes::from_static(chunk)));
    Body::from_stream(futures_util::stream::iter(chunks).chain(futures_util::stream::pending()))
}

fn arriving(chunks: Vec<Result<&'static [u8], std::io::Error>>) -> Body {
    let chunks = chunks
        .into_iter()
        .map(|chunk| chunk.map(Bytes::from_static));
    Body::from_stream(futures_util::stream::iter(chunks))
}

fn lost() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset")
}

#[tokio::test]
async fn a_body_is_read_whole_from_however_many_chunks_it_arrives_in() {
    let body = arriving(vec![Ok(b"ab"), Ok(b""), Ok(b"cd")]);

    assert_eq!(
        read_body(body, 4, never()).await,
        Ok(Bytes::from_static(b"abcd"))
    );
}

#[tokio::test]
async fn a_body_with_nothing_in_it_is_read_under_a_limit_of_nothing() {
    assert_eq!(read_body(Body::empty(), 0, never()).await, Ok(Bytes::new()));
}

#[tokio::test]
async fn a_body_longer_than_the_limit_by_one_byte_is_over_it_in_one_chunk_or_in_two() {
    assert_eq!(
        read_body(arriving(vec![Ok(b"abcde")]), 4, never()).await,
        Err(BodyRefusal::OverTheLimit)
    );
    assert_eq!(
        read_body(arriving(vec![Ok(b"abc"), Ok(b"de")]), 4, never()).await,
        Err(BodyRefusal::OverTheLimit)
    );
    assert_eq!(
        read_body(Body::from("a"), 0, never()).await,
        Err(BodyRefusal::OverTheLimit)
    );
}

#[tokio::test]
async fn a_body_that_fails_to_arrive_is_unreadable_whether_it_failed_first_or_after_data() {
    assert_eq!(
        read_body(arriving(vec![Err(lost())]), 4, never()).await,
        Err(BodyRefusal::Unreadable)
    );
    assert_eq!(
        read_body(arriving(vec![Ok(b"ab"), Err(lost())]), 4, never()).await,
        Err(BodyRefusal::Unreadable)
    );
}

#[tokio::test]
async fn a_body_that_is_over_the_limit_is_refused_for_that_before_what_follows_it_is_read() {
    assert_eq!(
        read_body(arriving(vec![Ok(b"abcde"), Err(lost())]), 4, never()).await,
        Err(BodyRefusal::OverTheLimit)
    );
}

#[tokio::test]
async fn a_body_that_stalls_is_too_slow_once_its_time_has_run_out_whether_it_stalled_at_once_or_after_data()
 {
    assert_eq!(
        read_body(stalling_after(vec![]), 4, ran_out()).await,
        Err(BodyRefusal::TooSlow)
    );
    assert_eq!(
        read_body(stalling_after(vec![b"ab"]), 4, ran_out()).await,
        Err(BodyRefusal::TooSlow)
    );
}

#[tokio::test]
async fn a_body_that_stalls_is_read_on_until_the_time_runs_out_and_not_before() {
    let (out_of_time, time) = oneshot::channel::<()>();
    let (first_read, reading) = oneshot::channel::<()>();
    let body = {
        let chunks = futures_util::stream::once(async move {
            first_read.send(()).expect("the reader is waiting");
            Ok::<_, std::io::Error>(Bytes::from_static(b"ab"))
        })
        .chain(futures_util::stream::pending());
        Body::from_stream(chunks)
    };
    let timeout: Sleeping = Box::pin(async move {
        drop(time.await);
    });
    let read = tokio::spawn(read_body(body, 4, timeout));

    reading.await.expect("the body was read from");
    assert!(!read.is_finished());
    out_of_time.send(()).expect("the time is awaited");

    assert_eq!(
        read.await.expect("the read ends"),
        Err(BodyRefusal::TooSlow)
    );
}

#[tokio::test]
async fn a_body_that_is_whole_is_read_even_when_its_time_has_run_out_already() {
    assert_eq!(
        read_body(arriving(vec![Ok(b"ab"), Ok(b"cd")]), 4, ran_out()).await,
        Ok(Bytes::from_static(b"abcd"))
    );
}

#[tokio::test]
async fn a_body_over_the_limit_or_lost_is_refused_for_that_when_it_stalls_after() {
    let over = Body::from_stream(
        futures_util::stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"abcde"))])
            .chain(futures_util::stream::pending()),
    );
    assert_eq!(
        read_body(over, 4, never()).await,
        Err(BodyRefusal::OverTheLimit)
    );
}
