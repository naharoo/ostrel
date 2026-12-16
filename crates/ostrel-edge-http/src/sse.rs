//! The server-sent events a call is followed with: how an event is written, and how the writer learns that the
//! body it writes into was dropped.

use std::convert::Infallible;

use axum::body::{Body, Bytes};
use ostrel_core::stream_reader::Credits;
use serde_json::Value;
use tokio::sync::mpsc;

/// How many written chunks wait for the connection before a write waits for it. One: what the connection has
/// not taken is what the next write waits behind, so a slow reader slows what is written to it.
const CHUNKS_IN_FLIGHT: usize = 1;

/// An event as the client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    id: Option<u64>,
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
            id: None,
            name,
            data: text.to_owned(),
        }
    }

    /// This event, numbered for the client.
    #[must_use]
    pub(crate) fn with_id(mut self, id: u64) -> Self {
        self.id = Some(id);
        self
    }

    pub(crate) fn to_bytes(&self) -> Bytes {
        let mut text = String::new();
        if let Some(id) = self.id {
            text.push_str("id: ");
            text.push_str(&id.to_string());
            text.push('\n');
        }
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
    chunks: mpsc::Sender<Chunk>,
    taken: mpsc::UnboundedReceiver<Credits>,
}

/// What the body is written: the bytes, and the credit the connection taking them gives back.
struct Chunk {
    bytes: Bytes,
    credit: Option<Credits>,
}

/// A writer and the body it writes into. The body is bounded: a write waits for the connection to take what was
/// written before it.
#[cfg(test)]
pub(crate) fn sse_channel() -> (SseWriter, Body) {
    sse_channel_holding(())
}

/// [`sse_channel`], whose body holds `held` until the body is dropped or has ended, whichever comes first: it is
/// given up before the end of the body is read.
pub(crate) fn sse_channel_holding<Held: Send + 'static>(held: Held) -> (SseWriter, Body) {
    let (chunks, queued) = mpsc::channel(CHUNKS_IN_FLIGHT);
    let (taken_by, taken) = mpsc::unbounded_channel();
    let stream = futures_util::stream::unfold(
        (queued, taken_by, None, held),
        |(mut queued, taken_by, owed, held): (mpsc::Receiver<Chunk>, _, Option<Credits>, Held)| async move {
            if let Some(credit) = owed
                && taken_by.send(credit).is_err()
            {
                tracing::trace!("the credit of a chunk was taken after its conversation ended");
            }
            queued.recv().await.map(|chunk| {
                (
                    Ok::<_, Infallible>(chunk.bytes),
                    (queued, taken_by, chunk.credit, held),
                )
            })
        },
    );
    (SseWriter { chunks, taken }, Body::from_stream(stream))
}

impl SseWriter {
    pub(crate) async fn event(&self, event: &SseEvent) -> Sent {
        self.write(event.to_bytes(), None).await
    }

    /// An event whose `credit` is reported by [`Self::taken`] once the connection asks the body for what follows
    /// it, which is when it has taken the event.
    pub(crate) async fn event_with_credit(&self, event: &SseEvent, credit: Credits) -> Sent {
        self.write(event.to_bytes(), Some(credit)).await
    }

    /// A comment, which keeps the connection from being taken for an idle one.
    pub(crate) async fn keepalive(&self) -> Sent {
        self.write(Bytes::from_static(b": ka\n\n"), None).await
    }

    /// The credit of the next event the connection took, or `None` once the body was dropped, with no write
    /// having to find out. Dropped while waiting, it loses nothing.
    pub(crate) async fn taken(&mut self) -> Option<Credits> {
        tokio::select! {
            () = self.chunks.closed() => None,
            credit = self.taken.recv() => credit,
        }
    }

    async fn write(&self, bytes: Bytes, credit: Option<Credits>) -> Sent {
        match self.chunks.send(Chunk { bytes, credit }).await {
            Ok(()) => Sent::Delivered,
            Err(_dropped) => Sent::BodyDropped,
        }
    }
}

#[cfg(test)]
#[path = "sse_test.rs"]
mod sse_test;
