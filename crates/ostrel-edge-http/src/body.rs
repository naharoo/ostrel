//! A request body, read to its end under the limit and the time bound of the listener.

use std::future::poll_fn;
use std::pin::Pin;

use axum::body::{Body, Bytes, HttpBody as _};
use ostrel_core::waits::Sleeping;

/// Why a request body was not read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRefusal {
    /// The body is longer than the limit: the caller sent too much.
    OverTheLimit,
    /// The body stopped arriving or could not be read: the caller did not send too much, it did not finish.
    Unreadable,
    /// The body was still arriving when the time the listener gives a body ran out.
    TooSlow,
}

/// The whole of `body`, which is refused as soon as it is known to be longer than `limit` bytes, and refused as
/// too slow once `timeout` has ended before the body has. A body that is whole when it is first looked at is
/// read, whatever `timeout` says.
pub(crate) async fn read_body(
    body: Body,
    limit: usize,
    timeout: Sleeping,
) -> Result<Bytes, BodyRefusal> {
    tokio::select! {
        biased;
        read = read_to_end(body, limit) => read,
        () = timeout => Err(BodyRefusal::TooSlow),
    }
}

async fn read_to_end(mut body: Body, limit: usize) -> Result<Bytes, BodyRefusal> {
    let mut read = Vec::new();
    while let Some(frame) = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await {
        let frame = frame.map_err(|_aborted| BodyRefusal::Unreadable)?;
        if let Ok(data) = frame.into_data() {
            if data.len() > limit - read.len() {
                return Err(BodyRefusal::OverTheLimit);
            }
            read.extend_from_slice(&data);
        }
    }
    Ok(Bytes::from(read))
}

#[cfg(test)]
#[path = "body_test.rs"]
mod body_test;
