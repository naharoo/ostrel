//! The call streams and frames the unit tests of this crate build, so each test says only what it is about.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use futures_core::Stream;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    Accepted, AppError, Executed, Final, InvokeServerFrame, Keepalive, Moved, Outcome, OutcomeCode,
    Progress, invoke_server_frame,
};
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tonic::Status;

use crate::conversation::ServerFrames;

/// The point in time the tests of this crate call their wall clock's now.
pub(crate) const NOW: u64 = 1_800_000_000;

pub(crate) fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

/// Writes the server frames of one call stream, as a gateway does.
pub(crate) struct Gateway {
    frames: Sender<Result<InvokeServerFrame, Status>>,
}

impl Gateway {
    pub(crate) async fn writes(&self, frame: invoke_server_frame::Frame) {
        self.send(Ok(InvokeServerFrame { frame: Some(frame) }))
            .await;
    }

    /// Writes a server frame that carries no frame at all, which no gateway should.
    pub(crate) async fn writes_nothing(&self) {
        self.send(Ok(InvokeServerFrame { frame: None })).await;
    }

    pub(crate) async fn fails(&self, status: Status) {
        self.send(Err(status)).await;
    }

    async fn send(&self, frame: Result<InvokeServerFrame, Status>) {
        self.frames
            .send(frame)
            .await
            .expect("the test's own call stream is still read");
    }
}

/// A call stream whose server frames a test writes as it goes.
pub(crate) fn call_stream() -> (Gateway, ServerFrames) {
    let (frames, received) = channel(8);
    (Gateway { frames }, Box::pin(ReceivedFrames(received)))
}

/// A call stream that carries exactly the frames it was given and then closes.
pub(crate) fn carrying(frames: Vec<invoke_server_frame::Frame>) -> ServerFrames {
    let (sender, received) = channel(frames.len().max(1));
    for frame in frames {
        sender
            .try_send(Ok(InvokeServerFrame { frame: Some(frame) }))
            .expect("the test's own call stream has room");
    }
    Box::pin(ReceivedFrames(received))
}

struct ReceivedFrames(Receiver<Result<InvokeServerFrame, Status>>);

impl Stream for ReceivedFrames {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().0.poll_recv(context)
    }
}

pub(crate) fn accepted(call_id: CallId, deadline: SystemTime) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(Accepted {
        call_id: call_id.to_string(),
        deadline: Some(deadline.into()),
        ..Accepted::default()
    })
}

pub(crate) fn keepalive() -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Keepalive(Keepalive {})
}

pub(crate) fn progress() -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Progress(Progress {
        percent: Some(40),
        message: "exporting".to_owned(),
        at: None,
    })
}

pub(crate) fn moved(reason: &str) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Moved(Moved {
        reason: reason.to_owned(),
    })
}

pub(crate) fn responded(payload: &[u8]) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: payload.to_vec(),
        branches: Vec::new(),
    })
}

pub(crate) fn failed(code: OutcomeCode, executed: Executed) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: code.into(),
            executed: executed.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: Vec::new(),
        branches: Vec::new(),
    })
}

pub(crate) fn declared(type_name: &str) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: OutcomeCode::AppError.into(),
            executed: Executed::Yes.into(),
            app_error: Some(AppError {
                r#type: type_name.to_owned(),
                payload: b"the error".to_vec(),
                retryable: false,
                message: "declared".to_owned(),
            }),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: Vec::new(),
        branches: Vec::new(),
    })
}
