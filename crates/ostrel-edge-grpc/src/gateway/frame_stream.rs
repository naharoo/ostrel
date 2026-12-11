//! The frames of one call stream: what a conversation writes, and what tonic reads.

use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tonic::Status;

/// How many frames a conversation may be ahead of the caller reading them. A caller that falls behind makes
/// the conversation wait rather than letting the node buffer a call's frames without bound.
pub(crate) const FRAME_BUFFER: usize = 8;

/// The frames the client of a call stream sends, as the conversation reads them.
pub type ClientFrames<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

/// The side that reads a call stream, a caller or a responder, stopped reading it, so nothing more reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the other side is no longer reading the call stream")]
pub struct StreamReaderGone;

/// Where a conversation writes the frames of its call stream.
pub struct FrameSink<T> {
    frames: Sender<Result<T, Status>>,
}

/// The frames of one call stream, as tonic reads them to the client.
pub struct FrameStream<T> {
    frames: Receiver<Result<T, Status>>,
}

pub fn frame_channel<T>() -> (FrameSink<T>, FrameStream<T>) {
    let (sender, receiver) = channel(FRAME_BUFFER);
    (
        FrameSink { frames: sender },
        FrameStream { frames: receiver },
    )
}

impl<T> FrameSink<T> {
    /// Writes one frame, waiting while the caller is behind.
    pub async fn send(&self, frame: T) -> Result<(), StreamReaderGone> {
        self.frames
            .send(Ok(frame))
            .await
            .map_err(|_gone| StreamReaderGone)
    }

    /// Writes the frame `make` returns, building it only once the stream has room for it, so that what the
    /// frame says about the instant it is written is true of that instant. `make` returning nothing writes
    /// nothing.
    pub async fn send_with(
        &self,
        make: impl FnOnce() -> Option<T>,
    ) -> Result<(), StreamReaderGone> {
        let room = self
            .frames
            .reserve()
            .await
            .map_err(|_gone| StreamReaderGone)?;
        if let Some(frame) = make() {
            room.send(Ok(frame));
        }
        Ok(())
    }

    /// Resolves when the side that reads this sink's stream is gone: the conversation it was sent to has ended.
    #[cfg(test)]
    pub async fn closed(&self) {
        self.frames.closed().await;
    }

    /// Writes the last frame of the call stream, which the client reads before the RPC completes `OK`.
    pub async fn end_with(&self, frame: T) {
        if self.send(frame).await.is_err() {
            tracing::debug!("a call stream ended after its caller stopped reading");
        }
    }

    /// Ends the call stream with a status instead of a frame. A caller that stopped reading needs no
    /// answer, so a status nobody reads is dropped.
    pub async fn fail(&self, status: Status) {
        if self.frames.send(Err(status)).await.is_err() {
            tracing::debug!("a call stream failed after its caller stopped reading");
        }
    }
}

impl<T> Stream for FrameStream<T> {
    type Item = Result<T, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().frames.poll_recv(context)
    }
}

/// A call stream that carries one frame and closes, which an RPC refused before its first client frame
/// answers with.
pub async fn single_frame<T>(frame: T) -> FrameStream<T> {
    let (sink, stream) = frame_channel();
    sink.end_with(frame).await;
    stream
}

/// The next frame of a stream, which `futures_core::Stream` has no method of its own for.
pub async fn next_frame<S: Stream + Unpin>(frames: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|context| Pin::new(&mut *frames).poll_next(context)).await
}

#[cfg(test)]
#[path = "frame_stream_test.rs"]
mod frame_stream_test;
