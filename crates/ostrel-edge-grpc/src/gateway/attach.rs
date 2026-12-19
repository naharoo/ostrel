//! One `Attach`: a party joining a call that already exists, answered with the frames of its stream.

use std::time::Duration;

use ostrel_core::admission::caller::Caller;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::attachments::Attached;
use ostrel_core::call_log::{CallLogContext, LogTrace};
use ostrel_core::cancellation::CallRole;
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, AttachHeader, InvokeServerFrame, attach_client_frame,
};
use tonic::Status;
use tracing::Instrument as _;

use crate::gateway::GatewayService;
use crate::gateway::accepted_call::{
    self, BranchFrameSink, BranchFrames, Client, Given, Open, ProgressFrames, Request,
};
use crate::gateway::authentication::AuthenticatedCaller;
use crate::gateway::frame_stream::{
    ClientFrames, FrameSink, FrameStream, frame_channel, next_frame,
};
use crate::gateway::frames::{attached, final_outcome, finished_frame};
use crate::gateway::status::{
    ProtocolViolation, parse_call_id, parse_cancel_reason, parse_expected_op,
};
use crate::gateway::user_streams::UserStreamSlot;
use ostrel_core::caller_stream::Takes;

/// Serves one `Attach` of a caller the node authenticated: it reads the attach header and waits on the call
/// it names for the party, with a deadline of the attachment's own. A frame the protocol does not allow fails
/// the RPC, and so does a user who holds the most streams the Listener allows, each with a status; every other
/// refusal of the attachment travels in a `Final` frame.
pub(crate) async fn serve(
    service: &GatewayService,
    authenticated: AuthenticatedCaller,
    branches: BranchFrames,
    progress: ProgressFrames,
    mut frames: ClientFrames<AttachClientFrame>,
) -> Result<FrameStream<InvokeServerFrame>, Status> {
    let header = first_header(&mut frames).await?;
    let call_id = parse_call_id(&header.call_id).map_err(|not_a_call| not_a_call.status())?;
    let expected_op =
        parse_expected_op(&header.expected_op).map_err(|not_an_op| not_an_op.status())?;
    let slot = service
        .hold_user_stream(&authenticated, &header.on_behalf_of)
        .await?;
    let (sink, stream) = frame_channel();
    let service = service.clone();
    tokio::spawn(async move {
        converse(
            &service,
            &authenticated,
            header,
            (call_id, expected_op),
            (branches, progress),
            (frames, slot),
            &sink,
        )
        .await;
    });
    Ok(stream)
}

/// What a client frame of an attachment asks for: a cancel or a detach and nothing else.
fn asked_of_attach(frame: AttachClientFrame, _takes: Takes) -> Result<Request, ProtocolViolation> {
    match frame.frame {
        Some(attach_client_frame::Frame::Cancel(cancel)) => {
            Ok(Request::Cancel(parse_cancel_reason(&cancel.reason)?))
        }
        Some(attach_client_frame::Frame::Detach(_)) => Ok(Request::Detach),
        Some(attach_client_frame::Frame::Header(_)) | None => {
            Err(ProtocolViolation::FrameAfterAccepted)
        }
    }
}

async fn first_header(
    frames: &mut ClientFrames<AttachClientFrame>,
) -> Result<AttachHeader, Status> {
    match next_frame(frames).await {
        None => Err(ProtocolViolation::NoHeader.status()),
        Some(Err(status)) => Err(status),
        Some(Ok(frame)) => match frame.frame {
            Some(attach_client_frame::Frame::Header(header)) => Ok(header),
            Some(attach_client_frame::Frame::Cancel(_) | attach_client_frame::Frame::Detach(_))
            | None => Err(ProtocolViolation::FirstFrameNotHeader.status()),
        },
    }
}

async fn converse(
    service: &GatewayService,
    authenticated: &AuthenticatedCaller,
    header: AttachHeader,
    named_call: (CallId, Option<OpId>),
    caller_frames: (BranchFrames, ProgressFrames),
    (frames, slot): (ClientFrames<AttachClientFrame>, Option<UserStreamSlot>),
    sink: &FrameSink<InvokeServerFrame>,
) {
    let party = match service
        .authentication
        .party(authenticated, &header.on_behalf_of)
        .await
    {
        Ok(party) => party,
        Err(rejection) => {
            drop(slot);
            return refuse(sink, rejection).await;
        }
    };
    let timeout = match attachment_timeout(header.timeout) {
        Ok(timeout) => timeout,
        Err(rejection) => {
            drop(slot);
            return refuse(sink, rejection).await;
        }
    };
    wait(
        service,
        party,
        named_call,
        timeout,
        caller_frames,
        (frames, slot),
        sink,
    )
    .await;
}

async fn wait(
    service: &GatewayService,
    party: Caller,
    (call_id, expected_op): (CallId, Option<OpId>),
    timeout: Option<Duration>,
    (branches, progress): (BranchFrames, ProgressFrames),
    (frames, slot): (ClientFrames<AttachClientFrame>, Option<UserStreamSlot>),
    sink: &FrameSink<InvokeServerFrame>,
) {
    match (service.calls.attach)(
        party.clone(),
        call_id,
        timeout,
        expected_op,
        service.authentication.listener().clone(),
    )
    .await
    {
        Ok((Attached::Finished(finished), _trace)) => {
            let mut given = Given::of(branches);
            let owed = given.owed_by(&finished);
            if let Open::No = ostrel_core::call_conversation::send_branches(
                &mut given,
                owed,
                &mut BranchFrameSink(sink),
            )
            .await
            {
                return;
            }
            drop(slot);
            sink.end_with(finished_frame(finished, service.largest_message()))
                .await;
        }
        Ok((Attached::Waiting(attachment), trace)) => {
            if sink
                .send(attached(&attachment, service.keepalive_interval))
                .await
                .is_err()
            {
                return;
            }
            accepted_call::serve(
                service,
                &party,
                attachment,
                Client {
                    frames,
                    asked: asked_of_attach,
                    stream: None,
                    role: CallRole::Attached,
                    slot,
                },
                (branches, progress),
                sink,
            )
            .instrument(of_the_call(call_id, &party, trace.as_ref()).span())
            .await;
        }
        Err(refused) => {
            drop(slot);
            sink.end_with(final_outcome(refused.outcome(), &[])).await;
        }
    }
}

/// The context of the lines written for a party waiting on a call, in the call's trace where its record kept one.
fn of_the_call(call_id: CallId, party: &Caller, trace: Option<&LogTrace>) -> CallLogContext {
    let context = CallLogContext::of(call_id).caller(party);
    match trace {
        Some(trace) => context.in_call_trace(trace),
        None => context,
    }
}

/// How long the attachment asks to wait; none asks for the call's own timeout, which tightens any other.
/// A timeout that is not positive is no wait at all, which is refused as a caller's own timeout is.
fn attachment_timeout(
    timeout: Option<prost_types::Duration>,
) -> Result<Option<Duration>, Rejection> {
    match timeout {
        None => Ok(None),
        Some(timeout) => Duration::try_from(timeout)
            .ok()
            .filter(|timeout| !timeout.is_zero())
            .map(Some)
            .ok_or(Rejection::TimeoutNotPositive),
    }
}

async fn refuse(sink: &FrameSink<InvokeServerFrame>, rejection: Rejection) {
    sink.end_with(final_outcome(
        AdmissionError::Rejected(rejection).outcome(),
        &[],
    ))
    .await;
}

#[cfg(test)]
#[path = "attach_test.rs"]
mod attach_test;
