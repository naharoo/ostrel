//! The frames an accepted request-response call exchanges until its `Final`.

use ostrel_config::ListenerKind;
use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{Attachment, Finished};
use ostrel_core::call_conversation::{
    Answered, Asked, BranchSink, Cause, Drained, Over, PartyLink, Seams, converse_until_settled,
};
pub(crate) use ostrel_core::call_conversation::{BranchFrames, Given, Open, ProgressFrames};
use ostrel_core::caller_stream::{CallerStream, StreamFrame, Takes};
use ostrel_core::cancellation::{CallRole, CancelReason};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, InvokeServerFrame, Outcome, Progress,
};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::caller_stream::CallerFrames;
use crate::gateway::frame_stream::{ClientFrames, FrameSink, next_frame};
use crate::gateway::frames::{
    branch_frame, final_outcome, finished_frame, keepalive, moved, progress_frame,
};
use crate::gateway::status::{ProtocolViolation, refused_write};
use crate::gateway::user_streams::UserStreamSlot;

/// What a caller is told when the items its Responder wrote could not all be read before the call ended.
const ITEMS_NOT_FORWARDED: &str = "not every item the Responder sent could be forwarded";

/// What a client frame of an accepted call asks for. A request-response call takes no others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    Cancel(CancelReason),
    Detach,
    Stream(StreamFrame),
}

/// What the client of an accepted call sends: the frames of its stream, how each one is read given what the
/// call takes of its caller, and the channels of a streaming call.
pub(crate) struct Client<F> {
    pub(crate) frames: ClientFrames<F>,
    pub(crate) asked: fn(F, Takes) -> Result<Request, ProtocolViolation>,
    pub(crate) stream: Option<CallerStream>,
    pub(crate) role: CallRole,
    /// The stream slot the user of the call holds, given back before the stream is seen to end.
    pub(crate) slot: Option<UserStreamSlot>,
}

/// Reads the call for the party waiting on it until it has its outcome, serving the frames of its stream
/// meanwhile: a cancel or a detach from the caller, a `Keepalive` every interval, and a `Moved` when the
/// node starts draining. The `Final` frame is the last one in every case, after which the RPC completes
/// `OK`; only a frame the protocol does not allow fails the stream instead.
pub(crate) async fn serve<F: Send>(
    service: &GatewayService,
    party: &Caller,
    attachment: Attachment,
    client: Client<F>,
    frames: (BranchFrames, ProgressFrames),
    sink: &FrameSink<InvokeServerFrame>,
) {
    let role = client.role;
    let mut link = GrpcLink {
        service,
        takes: Takes::of_stream(client.stream.as_ref()),
        client,
        sink,
    };
    let seams = Seams {
        calls: &service.calls,
        waits: &service.waits,
        drain: &service.drain,
        keepalive_interval: service.keepalive_interval,
        surface: ListenerKind::Grpc,
    };
    converse_until_settled(seams, party, attachment, role, frames, &mut link).await;
}

/// The party of an accepted call as its gRPC stream reaches it.
struct GrpcLink<'a, F> {
    service: &'a GatewayService,
    client: Client<F>,
    takes: Takes,
    sink: &'a FrameSink<InvokeServerFrame>,
}

impl<F> GrpcLink<'_, F> {
    /// Gives the user's stream slot back: the client that sees the stream end may open the next one at once.
    fn release_slot(&mut self) {
        drop(self.client.slot.take());
    }
}

/// What the client of an accepted call did with its stream that only this listener acts on.
enum ClientAsked {
    Stream(StreamFrame),
    Violated(ProtocolViolation),
}

/// Sends the branches of a Broadcast to the party as `Branch` frames.
pub(crate) struct BranchFrameSink<'a>(pub(crate) &'a FrameSink<InvokeServerFrame>);

impl BranchSink for BranchFrameSink<'_> {
    async fn branch(&mut self, result: BranchResult) -> Open {
        open_if_sent(self.0.send(branch_frame(result)).await.is_ok())
    }
}

fn open_if_sent(sent: bool) -> Open {
    if sent { Open::Yes } else { Open::No }
}

impl<F: Send> BranchSink for GrpcLink<'_, F> {
    async fn branch(&mut self, result: BranchResult) -> Open {
        BranchFrameSink(self.sink).branch(result).await
    }
}

impl<F: Send> PartyLink for GrpcLink<'_, F> {
    type Other = ClientAsked;

    async fn progress(&mut self, report: Progress) -> Open {
        open_if_sent(self.sink.send(progress_frame(report)).await.is_ok())
    }

    async fn keepalive(&mut self) -> Open {
        open_if_sent(self.sink.send(keepalive()).await.is_ok())
    }

    async fn end_finished(&mut self, finished: Finished) {
        self.release_slot();
        self.sink
            .end_with(finished_frame(finished, self.service.largest_message()))
            .await;
    }

    async fn end_refused(&mut self, outcome: Outcome) {
        self.release_slot();
        self.sink.end_with(final_outcome(outcome, &[])).await;
    }

    async fn end_moved(&mut self) {
        self.release_slot();
        self.sink.end_with(moved()).await;
    }

    async fn end_items_not_forwarded(&mut self) {
        self.release_slot();
        self.sink
            .fail(Status::unavailable(ITEMS_NOT_FORWARDED))
            .await;
    }

    async fn next_asked(&mut self) -> Asked<ClientAsked> {
        let frame = next_frame(&mut self.client.frames).await;
        client_asked(frame, self.client.asked, self.takes)
    }

    async fn answer_other(&mut self, other: ClientAsked) -> Answered {
        match other {
            ClientAsked::Stream(frame) => {
                if let Some(stream) = self.client.stream.as_mut()
                    && let Err(refused) = stream.take(&self.service.calls, frame).await
                {
                    self.release_slot();
                    self.sink.fail(refused_write(&refused)).await;
                    return Answered::Over(Over::PartyLeft);
                }
                Answered::Go
            }
            ClientAsked::Violated(violation) => {
                self.release_slot();
                self.sink.fail(violation.status()).await;
                Answered::Over(Over::PartyLeft)
            }
        }
    }

    fn streaming(&self) -> bool {
        self.client.stream.is_some()
    }

    async fn forward_stream(&mut self, cause: Cause) -> Open {
        match self.client.stream.as_mut() {
            Some(stream) => {
                stream
                    .forward(&self.service.calls, cause, &mut CallerFrames(self.sink))
                    .await
            }
            None => Open::Yes,
        }
    }

    fn stream_polls(&self) -> bool {
        self.client.stream.as_ref().is_some_and(CallerStream::polls)
    }

    async fn drain_stream(&mut self) -> Drained {
        match self.client.stream.as_mut() {
            Some(stream) => {
                stream
                    .drain(&self.service.calls, &mut CallerFrames(self.sink))
                    .await
            }
            None => Drained::Complete,
        }
    }
}

fn client_asked<F>(
    frame: Option<Result<F, Status>>,
    asked: fn(F, Takes) -> Result<Request, ProtocolViolation>,
    takes: Takes,
) -> Asked<ClientAsked> {
    match frame {
        None => Asked::Gone,
        Some(Err(status)) => {
            tracing::debug!(%status, "the stream of a party waiting on a call broke");
            Asked::Gone
        }
        Some(Ok(frame)) => match asked(frame, takes) {
            Ok(Request::Cancel(reason)) => Asked::Cancel(reason),
            Ok(Request::Detach) => Asked::Gone,
            Ok(Request::Stream(frame)) => Asked::Other(ClientAsked::Stream(frame)),
            Err(violation) => Asked::Other(ClientAsked::Violated(violation)),
        },
    }
}

#[cfg(test)]
#[path = "accepted_call_test.rs"]
mod accepted_call_test;
