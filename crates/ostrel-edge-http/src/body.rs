//! A request body, read to its end under the limit of the listener.

use std::future::poll_fn;
use std::pin::Pin;

use axum::body::{Body, Bytes, HttpBody as _};

/// Why a request body was not read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRefusal {
    /// The body is longer than the limit: the caller sent too much.
    OverTheLimit,
    /// The body stopped arriving or could not be read: the caller did not send too much, it did not finish.
    Unreadable,
}

/// The whole of `body`, which is refused as soon as it is known to be longer than `limit` bytes.
pub(crate) async fn read_body(mut body: Body, limit: usize) -> Result<Bytes, BodyRefusal> {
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
