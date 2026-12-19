//! One `Invoke` or `Attach` stream as a request-response caller reads it: the frames it acts on, the
//! keepalives that only prove the gateway is alive, and the reasons the stream carries nothing more.

use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::time::{Duration, SystemTime};

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::invoke_server_frame::Frame;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted as AcceptedFrame, BranchResult as BranchFrame, Credits, InvokeServerFrame, Item,
    Progress as ProgressFrame,
};
use tokio::sync::mpsc::Sender;
use tonic::Status;

use crate::channel::Generation;
use crate::gateway::carries_transport_error;
use crate::outcome::{Completion, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::rpc_code::RpcCode;
use crate::time::{Time, waits};

/// How often a gateway carries a `Keepalive` on an open call stream
/// (`housekeeping.invoke_keepalive_interval`).
pub(crate) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// The shortest keepalive interval a caller believes: a node that names less is read as naming this, so no
/// caller spins on a silence of no time.
const SHORTEST_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// The longest keepalive interval a caller believes: a node that names more is read as naming this, so no
/// caller waits days on a stream whose node is gone.
const LONGEST_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(3_600);
/// How many keepalives in a row may be missed before the stream counts as broken.
pub(crate) const MISSED_KEEPALIVES: u32 = 3;
/// How long a detaching caller waits for the gateway to close the stream after the detach.
const DETACH_GRACE: Duration = Duration::from_secs(5);

/// The server frames of one call stream. `Invoke` and `Attach` answer with the same frames, so a caller
/// reads both the same way.
pub(crate) type ServerFrames =
    Pin<Box<dyn Stream<Item = Result<InvokeServerFrame, Status>> + Send>>;

/// One call stream, with the detach that tells the gateway this caller stops reading it.
pub(crate) struct Conversation {
    frames: ServerFrames,
    detach: Sender<()>,
    keepalive_interval: Duration,
    time: Time,
    /// The connection the stream was opened on, which is the one to give up when the stream breaks.
    connection: Option<Generation>,
}

/// What one frame of a call stream told a request-response caller.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Accepted(AcceptedCall),
    /// The latest report of the call's responder.
    Progress(ProgressReport),
    /// One branch of a Broadcast, as its frame carried it.
    Branch(BranchFrame),
    /// How a call that lists no branch ended.
    Completed(Completion),
    /// How a call ended, with the branches its final frame lists, which only a Broadcast has.
    Decided(Completion, Vec<BranchFrame>),
}

/// What one frame of a streaming call's stream told its caller.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StreamRead {
    Accepted(AcceptedCall),
    /// One item the Responder sent.
    Item(Item),
    /// What the node added to the grant of `up`.
    Credits(Credits),
    /// How the call ended: the last frame of the stream.
    Final(Completion),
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

/// Why a stream ended with `status`. A status that carries the error of the connection under it, which a
/// transport reports as `UNKNOWN` or `CANCELLED` whatever broke, is a stream that closed: the gateway answered
/// nothing. Only a status the gateway wrote is its answer.
fn broken_by(status: &Status) -> StreamBroken {
    if carries_transport_error(status) {
        StreamBroken::Closed
    } else {
        StreamBroken::Rpc {
            code: RpcCode::of(status.code()),
            message: status.message().to_owned(),
        }
    }
}

impl Conversation {
    pub(crate) fn new(frames: ServerFrames, detach: Sender<()>, time: Time) -> Self {
        Self {
            frames,
            detach,
            keepalive_interval: KEEPALIVE_INTERVAL,
            time,
            connection: None,
        }
    }

    /// The same conversation, opened on `connection`.
    #[must_use]
    pub(crate) fn on(self, connection: Option<Generation>) -> Self {
        Self { connection, ..self }
    }

    /// The connection the stream was opened on, as far as the channel could tell.
    pub(crate) fn connection(&self) -> Option<Generation> {
        self.connection
    }

    /// A conversation over the stream of a streaming call, which is never detached from: its caller ends it by
    /// dropping it.
    pub(crate) fn streaming(frames: ServerFrames, time: Time) -> Self {
        let (detach, _unused) = tokio::sync::mpsc::channel(1);
        Self::new(frames, detach, time)
    }

    /// The next frame of the stream that is not a keepalive: a keepalive says only that the gateway is alive,
    /// which every other frame says too, so it is read and dropped. A stream that stays silent for
    /// `MISSED_KEEPALIVES` intervals is broken.
    async fn next_frame(&mut self) -> Result<Frame, Ended> {
        loop {
            let silence = self.keepalive_interval * MISSED_KEEPALIVES;
            let next = poll_fn(|context| self.frames.as_mut().poll_next(context));
            let frame = match self
                .time
                .timeout(waits::KEEPALIVE_SILENCE, silence, next)
                .await
            {
                Err(_elapsed) => {
                    return Err(Ended::Broken(StreamBroken::Silent {
                        without_a_frame: silence,
                    }));
                }
                Ok(None) => return Err(Ended::Broken(StreamBroken::Closed)),
                Ok(Some(Err(status))) => return Err(Ended::Broken(broken_by(&status))),
                Ok(Some(Ok(frame))) => frame,
            };
            match frame.frame {
                None => return Err(Ended::Violated(ProtocolViolation::EmptyFrame)),
                Some(Frame::Keepalive(_alive)) => {}
                Some(frame) => return Ok(frame),
            }
        }
    }

    /// The next frame a request-response caller acts on.
    pub(crate) async fn read(&mut self) -> Result<Read, Ended> {
        match self.next_frame().await? {
            Frame::Accepted(accepted) => {
                let call = AcceptedCall::of(&accepted).map_err(Ended::Violated)?;
                self.keepalive_interval = call.keepalive_interval();
                Ok(Read::Accepted(call))
            }
            Frame::Progress(progress) => ProgressReport::of(progress)
                .map(Read::Progress)
                .map_err(Ended::Violated),
            Frame::Final(mut ending) => {
                let branches = std::mem::take(&mut ending.branches);
                let completion = Completion::of_final(ending);
                Ok(if branches.is_empty() {
                    Read::Completed(completion)
                } else {
                    Read::Decided(completion, branches)
                })
            }
            Frame::Moved(moved) => Err(Ended::Broken(StreamBroken::Moved {
                reason: moved.reason,
            })),
            Frame::Item(_item) => Err(unexpected(ServerFrameKind::Item)),
            Frame::Credits(_credits) => Err(unexpected(ServerFrameKind::Credits)),
            Frame::Branch(branch) => Ok(Read::Branch(branch)),
            Frame::Keepalive(_alive) => Err(unexpected(ServerFrameKind::Keepalive)),
        }
    }

    /// The next frame a streaming caller acts on, with the keepalives read and dropped as `read` does.
    pub(crate) async fn read_streaming(&mut self) -> Result<StreamRead, Ended> {
        match self.next_frame().await? {
            Frame::Accepted(accepted) => {
                let call = AcceptedCall::of(&accepted).map_err(Ended::Violated)?;
                self.keepalive_interval = call.keepalive_interval();
                Ok(StreamRead::Accepted(call))
            }
            Frame::Item(item) => Ok(StreamRead::Item(item)),
            Frame::Credits(credits) => Ok(StreamRead::Credits(credits)),
            Frame::Final(ending) => Ok(StreamRead::Final(Completion::of_final(ending))),
            Frame::Moved(moved) => Err(Ended::Broken(StreamBroken::Moved {
                reason: moved.reason,
            })),
            Frame::Progress(_progress) => Err(unexpected(ServerFrameKind::Progress)),
            Frame::Branch(_branch) => Err(unexpected(ServerFrameKind::Branch)),
            Frame::Keepalive(_alive) => Err(unexpected(ServerFrameKind::Keepalive)),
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
        if self
            .time
            .timeout(waits::DETACH_GRACE, DETACH_GRACE, closed)
            .await
            .is_err()
        {
            tracing::debug!("the gateway did not close a call stream after its caller detached");
        }
    }
}

fn unexpected(frame: ServerFrameKind) -> Ended {
    Ended::Violated(ProtocolViolation::UnexpectedFrame { frame })
}

/// What a call's responder reported about how far it is, as a caller that asked for progress reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressReport {
    percent: Option<u8>,
    message: String,
    at: Option<SystemTime>,
}

impl ProgressReport {
    /// A report of `percent` (0 to 100, if the responder gave one) and `message`.
    #[cfg(test)]
    pub(crate) fn new(percent: Option<u8>, message: &str, at: Option<SystemTime>) -> Self {
        Self {
            percent,
            message: message.to_owned(),
            at,
        }
    }

    fn of(frame: ProgressFrame) -> Result<Self, ProtocolViolation> {
        let percent = match frame.percent {
            None => None,
            Some(percent) => Some(
                u8::try_from(percent)
                    .ok()
                    .filter(|percent| *percent <= 100)
                    .ok_or(ProtocolViolation::ProgressOutOfRange { percent })?,
            ),
        };
        Ok(Self {
            percent,
            message: frame.message,
            at: frame.at.and_then(|at| SystemTime::try_from(at).ok()),
        })
    }

    /// How far the call is, from 0 to 100, if the responder said.
    pub fn percent(&self) -> Option<u8> {
        self.percent
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// When the node recorded the report, if it said.
    pub fn at(&self) -> Option<SystemTime> {
        self.at
    }
}

/// The call Ostrel accepted, as a caller acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptedCall {
    call_id: CallId,
    deadline: SystemTime,
    attached: bool,
    deprecated: bool,
    keepalive_interval: Duration,
    up_credits: u32,
    up_credit_bytes: u64,
}

impl AcceptedCall {
    /// The grant of `up` in items the node gave the call at admission: 0 for a call that has no `up`.
    pub(crate) fn up_credits(&self) -> u32 {
        self.up_credits
    }

    /// The grant of `up` in bytes the node gave the call at admission.
    pub(crate) fn up_credit_bytes(&self) -> u64 {
        self.up_credit_bytes
    }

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

    /// How often the node serving the call sends a keepalive on its stream, as the node said, kept between
    /// the shortest and the longest interval a caller believes; the default of an older node that said none.
    pub(crate) fn keepalive_interval(&self) -> Duration {
        self.keepalive_interval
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
            keepalive_interval: frame
                .keepalive_interval
                .and_then(|named| Duration::try_from(named).ok())
                .filter(|named| !named.is_zero())
                .map_or(KEEPALIVE_INTERVAL, |named| {
                    named.clamp(SHORTEST_KEEPALIVE_INTERVAL, LONGEST_KEEPALIVE_INTERVAL)
                }),
            up_credits: frame.up_credits,
            up_credit_bytes: frame.up_credit_bytes,
        })
    }
}

#[cfg(test)]
#[path = "conversation_test.rs"]
mod conversation_test;
