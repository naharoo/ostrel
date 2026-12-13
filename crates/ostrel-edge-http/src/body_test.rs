use axum::body::{Body, Bytes};

use super::*;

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

    assert_eq!(read_body(body, 4).await, Ok(Bytes::from_static(b"abcd")));
}

#[tokio::test]
async fn a_body_with_nothing_in_it_is_read_under_a_limit_of_nothing() {
    assert_eq!(read_body(Body::empty(), 0).await, Ok(Bytes::new()));
}

#[tokio::test]
async fn a_body_longer_than_the_limit_by_one_byte_is_over_it_in_one_chunk_or_in_two() {
    assert_eq!(
        read_body(arriving(vec![Ok(b"abcde")]), 4).await,
        Err(BodyRefusal::OverTheLimit)
    );
    assert_eq!(
        read_body(arriving(vec![Ok(b"abc"), Ok(b"de")]), 4).await,
        Err(BodyRefusal::OverTheLimit)
    );
    assert_eq!(
        read_body(Body::from("a"), 0).await,
        Err(BodyRefusal::OverTheLimit)
    );
}

#[tokio::test]
async fn a_body_that_fails_to_arrive_is_unreadable_whether_it_failed_first_or_after_data() {
    assert_eq!(
        read_body(arriving(vec![Err(lost())]), 4).await,
        Err(BodyRefusal::Unreadable)
    );
    assert_eq!(
        read_body(arriving(vec![Ok(b"ab"), Err(lost())]), 4).await,
        Err(BodyRefusal::Unreadable)
    );
}

#[tokio::test]
async fn a_body_that_is_over_the_limit_is_refused_for_that_before_what_follows_it_is_read() {
    assert_eq!(
        read_body(arriving(vec![Ok(b"abcde"), Err(lost())]), 4).await,
        Err(BodyRefusal::OverTheLimit)
    );
}
