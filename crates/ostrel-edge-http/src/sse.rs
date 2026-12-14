//! The server-sent events a call is followed with: how an event is written, and how the writer learns that the
//! body it writes into was dropped.

use std::convert::Infallible;

use axum::body::{Body, Bytes};
use serde_json::Value;
use tokio::sync::mpsc;

/// How many written chunks wait for the connection before a write waits for it. One: what the connection has
/// not taken is what the next write waits behind, so a slow reader slows what is written to it.
const CHUNKS_IN_FLIGHT: usize = 1;

/// An event as the client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    name: &'static str,
    data: String,
}

impl SseEvent {
    /// An event whose data is the compact JSON of `data`.
    pub(crate) fn new(name: &'static str, data: &Value) -> Self {
        Self::from_text(name, &data.to_string())
    }

    /// An event whose data is `text`, each of its lines a `data` field of its own: a line break in the text can
    /// never end the event.
    pub(crate) fn from_text(name: &'static str, text: &str) -> Self {
        Self {
            name,
            data: text.to_owned(),
        }
    }

    pub(crate) fn to_bytes(&self) -> Bytes {
        let mut text = String::new();
        text.push_str("event: ");
        text.push_str(self.name);
        text.push('\n');
        for line in self.data.replace("\r\n", "\n").split(['\n', '\r']) {
            text.push_str("data: ");
            text.push_str(line);
            text.push('\n');
        }
        text.push('\n');
        Bytes::from(text)
    }
}

/// Whether a write reached the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sent {
    Delivered,
    /// The body was dropped: the client left, or the connection was cut. What that means is for whoever sees
    /// the whole of the node, not for the writer.
    BodyDropped,
}

/// Writes into the body of a response.
#[derive(Debug)]
pub(crate) struct SseWriter {
    chunks: mpsc::Sender<Bytes>,
}

/// A writer and the body it writes into. The body is bounded: a write waits for the connection to take what was
/// written before it.
pub(crate) fn sse_channel() -> (SseWriter, Body) {
    let (chunks, taken) = mpsc::channel(CHUNKS_IN_FLIGHT);
    let stream = futures_util::stream::unfold(taken, |mut taken| async move {
        taken
            .recv()
            .await
            .map(|chunk| (Ok::<_, Infallible>(chunk), taken))
    });
    (SseWriter { chunks }, Body::from_stream(stream))
}

impl SseWriter {
    pub(crate) async fn event(&self, event: &SseEvent) -> Sent {
        self.write(event.to_bytes()).await
    }

    /// A comment, which keeps the connection from being taken for an idle one.
    pub(crate) async fn keepalive(&self) -> Sent {
        self.write(Bytes::from_static(b": ka\n\n")).await
    }

    /// Resolves once the body was dropped, without a write having to find out.
    pub(crate) async fn closed(&self) {
        self.chunks.closed().await;
    }

    async fn write(&self, chunk: Bytes) -> Sent {
        match self.chunks.send(chunk).await {
            Ok(()) => Sent::Delivered,
            Err(_dropped) => Sent::BodyDropped,
        }
    }
}

#[cfg(test)]
#[path = "sse_test.rs"]
mod sse_test;
