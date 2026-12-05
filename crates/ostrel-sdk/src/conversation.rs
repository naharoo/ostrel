//! One `Invoke` or `Attach` stream as a request-response caller reads it: the frames it acts on, the
//! keepalives that only prove the gateway is alive, and the reasons the stream carries nothing more.

use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::time::SystemTime;

use futures_core::Stream;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::invoke_server_frame::Frame;
use ostrel_proto::ostrel::gateway::v1::{Accepted as AcceptedFrame, InvokeServerFrame};
use tokio::sync::mpsc::Sender;
use tokio::time::{Duration, timeout};
use tonic::Status;

use crate::outcome::{Completion, ProtocolViolation, ServerFrameKind, StreamBroken};

/// How often a gateway carries a `Keepalive` on an open call stream
/// (`housekeeping.invoke_keepalive_interval`).
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// How many keepalives in a row may be missed before the stream counts as broken.
pub const MISSED_KEEPALIVES: u32 = 3;
/// How long a detaching caller waits for the gateway to close the stream after the detach.
const DETACH_GRACE: Duration = Duration::from_secs(5);

/// The server frames of one call stream. `Invoke` and `Attach` answer with the same frames, so a caller
/// reads both the same way.
pub type ServerFrames = Pin<Box<dyn Stream<Item = Result<InvokeServerFrame, Status>> + Send>>;

/// One call stream, with the detach that tells the gateway this caller stops reading it.
pub(crate) struct Conversation {
    frames: ServerFrames,
    detach: Sender<()>,
}

/// What one frame of a call stream told a request-response caller.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Accepted(AcceptedCall),
    /// The call is alive. The caller api has nowhere to report a percentage while it waits for the call, so
    /// nothing of the frame is kept.
    Progress,
    Completed(Completion),
}

/// Why a call stream carries nothing more, with no outcome of the call on it.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Ended {
    #[error(transparent)]
    Broken(StreamBroken),
    #[error(transparent)]
    Violated(ProtocolViolation),
}

impl fmt::Debug for Conversation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Conversation")
    }
}

impl Conversation {
    pub(crate) fn new(frames: ServerFrames, detach: Sender<()>) -> Self {
        Self { frames, detach }
    }

    /// The next frame a request-response caller acts on. A keepalive is read and dropped: it says only that
    /// the gateway is alive, which every other frame says too.
    pub(crate) async fn read(&mut self) -> Result<Read, Ended> {
        let silence = KEEPALIVE_INTERVAL * MISSED_KEEPALIVES;
        loop {
            let next = poll_fn(|context| self.frames.as_mut().poll_next(context));
            let frame = match timeout(silence, next).await {
                Err(_elapsed) => {
                    return Err(Ended::Broken(StreamBroken::Silent {
                        without_a_frame: silence,
                    }));
                }
                Ok(None) => return Err(Ended::Broken(StreamBroken::Closed)),
                Ok(Some(Err(status))) => {
                    return Err(Ended::Broken(StreamBroken::Rpc {
                        code: status.code(),
                        message: status.message().to_owned(),
                    }));
                }
                Ok(Some(Ok(frame))) => frame,
            };
            match frame.frame {
                None => return Err(Ended::Violated(ProtocolViolation::EmptyFrame)),
                Some(Frame::Keepalive(_alive)) => {}
                Some(Frame::Accepted(accepted)) => {
                    return AcceptedCall::of(&accepted)
                        .map(Read::Accepted)
                        .map_err(Ended::Violated);
                }
                Some(Frame::Progress(_progress)) => return Ok(Read::Progress),
                Some(Frame::Final(ending)) => {
                    return Ok(Read::Completed(Completion::of_final(ending)));
                }
                Some(Frame::Moved(moved)) => {
                    return Err(Ended::Broken(StreamBroken::Moved {
                        reason: moved.reason,
                    }));
                }
                Some(Frame::Item(_item)) => return Err(unexpected(ServerFrameKind::Item)),
                Some(Frame::Credits(_credits)) => return Err(unexpected(ServerFrameKind::Credits)),
                Some(Frame::Branch(_branch)) => return Err(unexpected(ServerFrameKind::Branch)),
            }
        }
    }

    /// Tells the gateway this caller stops waiting and closes the stream, which leaves the call running.
    /// Returns once the gateway closed the stream or the grace passed: dropping the stream earlier resets it
    /// before the detach frame is written.
    pub(crate) async fn detach(mut self) {
        if self.detach.send(()).await.is_err() {
            tracing::debug!("a call stream was already closed when its caller detached");
            return;
        }
        let frames = &mut self.frames;
        let closed = async {
            while poll_fn(|context| frames.as_mut().poll_next(context))
                .await
                .is_some()
            {}
        };
        if timeout(DETACH_GRACE, closed).await.is_err() {
            tracing::debug!("the gateway did not close a call stream after its caller detached");
        }
    }
}

fn unexpected(frame: ServerFrameKind) -> Ended {
    Ended::Violated(ProtocolViolation::UnexpectedFrame { frame })
}

/// The call Ostrel accepted, as a caller acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptedCall {
    call_id: CallId,
    deadline: SystemTime,
    attached: bool,
    deprecated: bool,
}

impl AcceptedCall {
    /// The call a re-attach names and a cancel selects.
    pub fn call_id(&self) -> CallId {
        self.call_id
    }

    /// When the call ends whatever happens, which bounds every re-attach of it.
    pub fn deadline(&self) -> SystemTime {
        self.deadline
    }

    /// Whether the call joined one an earlier caller had already made.
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Whether the contract marks the op deprecated.
    pub fn is_deprecated(&self) -> bool {
        self.deprecated
    }

    pub(crate) fn of(frame: &AcceptedFrame) -> Result<Self, ProtocolViolation> {
        let call_id =
            frame
                .call_id
                .parse()
                .map_err(|_not_a_call| ProtocolViolation::AcceptedNotACallId {
                    call_id: frame.call_id.clone(),
                })?;
        let deadline = frame
            .deadline
            .ok_or(ProtocolViolation::AcceptedWithoutDeadline)?;
        let deadline = SystemTime::try_from(deadline)
            .map_err(|_not_a_time| ProtocolViolation::AcceptedDeadlineNotATime)?;
        Ok(Self {
            call_id,
            deadline,
            attached: frame.attached,
            deprecated: frame.deprecated,
        })
    }
}

#[cfg(test)]
#[path = "conversation_test.rs"]
mod conversation_test;
