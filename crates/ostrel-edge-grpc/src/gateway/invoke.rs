//! One `Invoke`: the call its header asks for, admitted and answered with the frames of its stream.

use ostrel_core::admission::caller_options::CallOptions;
use ostrel_core::admission::{AdmissionRequest, PayloadForm};
use ostrel_core::attachments::Attachment;
use ostrel_core::call_log::CallLogContext;
use ostrel_core::cancellation::CallRole;
use ostrel_core::capabilities::StreamsCapability;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, InvokeClientFrame, InvokeServerFrame, invoke_client_frame,
};
use tonic::Status;
use tracing::Instrument as _;

use crate::gateway::GatewayService;
use crate::gateway::accepted_call::{self, BranchFrames, Client, ProgressFrames, Request};
use crate::gateway::authentication::AuthenticatedCaller;
use crate::gateway::frame_stream::{
    ClientFrames, FrameSink, FrameStream, frame_channel, next_frame,
};
use crate::gateway::frames::{accepted, final_outcome};
use crate::gateway::status::{ProtocolViolation, parse_cancel_reason};
use crate::gateway::user_streams::UserStreamSlot;
use ostrel_core::caller_stream::{CallerStream, StreamFrame, Takes};

/// Serves one `Invoke` of a caller the node authenticated: it reads the call header, admits the call and
/// answers with the frames of its stream. A frame the protocol does not allow fails the RPC, and so does a user
/// who holds the most streams the Listener allows, each with a status; every other refusal of the call travels
/// in a `Final` frame.
pub(crate) async fn serve(
    service: &GatewayService,
    authenticated: AuthenticatedCaller,
    branches: BranchFrames,
    progress: ProgressFrames,
    streams: StreamsCapability,
    mut frames: ClientFrames<InvokeClientFrame>,
) -> Result<FrameStream<InvokeServerFrame>, Status> {
    let header = first_header(&mut frames).await?;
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
            (branches, progress),
            streams,
            (frames, slot),
            &sink,
        )
        .await;
    });
    Ok(stream)
}

/// What a client frame of an accepted `Invoke` asks for. A call takes the frames of its pattern besides a cancel
/// and a detach, and refuses every other frame by name.
pub(crate) fn asked_of_invoke(
    frame: InvokeClientFrame,
    takes: Takes,
) -> Result<Request, ProtocolViolation> {
    match frame.frame {
        Some(invoke_client_frame::Frame::Cancel(cancel)) => {
            Ok(Request::Cancel(parse_cancel_reason(&cancel.reason)?))
        }
        Some(invoke_client_frame::Frame::Detach(_)) => Ok(Request::Detach),
        Some(invoke_client_frame::Frame::Item(item)) if takes.items() => {
            Ok(Request::Stream(StreamFrame::Item {
                seq: item.seq,
                payload: item.payload,
            }))
        }
        Some(invoke_client_frame::Frame::HalfClose(half_close)) if takes.items() => {
            Ok(Request::Stream(StreamFrame::HalfClose {
                seq: half_close.seq,
            }))
        }
        Some(invoke_client_frame::Frame::Credits(credits)) if takes.credits() => {
            Ok(Request::Stream(StreamFrame::Credits {
                items: credits.items,
                bytes: credits.bytes,
            }))
        }
        Some(
            invoke_client_frame::Frame::Item(_)
            | invoke_client_frame::Frame::Credits(_)
            | invoke_client_frame::Frame::HalfClose(_),
        ) if takes != Takes::Nothing => Err(ProtocolViolation::StreamFrameNotTaken),
        Some(
            invoke_client_frame::Frame::Header(_)
            | invoke_client_frame::Frame::Item(_)
            | invoke_client_frame::Frame::Credits(_)
            | invoke_client_frame::Frame::HalfClose(_),
        )
        | None => Err(ProtocolViolation::FrameAfterAccepted),
    }
}

async fn first_header(frames: &mut ClientFrames<InvokeClientFrame>) -> Result<CallHeader, Status> {
    match next_frame(frames).await {
        None => Err(ProtocolViolation::NoHeader.status()),
        Some(Err(status)) => Err(status),
        Some(Ok(frame)) => match frame.frame {
            Some(invoke_client_frame::Frame::Header(header)) => Ok(header),
            Some(
                invoke_client_frame::Frame::Item(_)
                | invoke_client_frame::Frame::Credits(_)
                | invoke_client_frame::Frame::HalfClose(_)
                | invoke_client_frame::Frame::Cancel(_)
                | invoke_client_frame::Frame::Detach(_),
            )
            | None => Err(ProtocolViolation::FirstFrameNotHeader.status()),
        },
    }
}

async fn converse(
    service: &GatewayService,
    authenticated: &AuthenticatedCaller,
    header: CallHeader,
    (branches, progress): (BranchFrames, ProgressFrames),
    streams: StreamsCapability,
    (frames, slot): (ClientFrames<InvokeClientFrame>, Option<UserStreamSlot>),
    sink: &FrameSink<InvokeServerFrame>,
) {
    let (party, admitted) =
        match (service.calls.admit)(admission(service, authenticated, header, streams)).await {
            Ok(admitted) => admitted,
            Err(refused) => {
                drop(slot);
                return sink.end_with(final_outcome(refused.outcome(), &[])).await;
            }
        };
    if sink
        .send(accepted(&admitted, service.keepalive_interval))
        .await
        .is_err()
    {
        return;
    }
    let context = CallLogContext::of_admitted(&admitted)
        .caller(&party)
        .user_attributes(&party.user, &service.logged_user_attributes);
    accepted_call::serve(
        service,
        &party,
        Attachment::of_caller(&admitted),
        Client {
            frames,
            asked: asked_of_invoke,
            stream: CallerStream::of(&admitted),
            role: if admitted.attached {
                CallRole::Attached
            } else {
                CallRole::MadeTheCall
            },
            slot,
        },
        (branches, progress),
        sink,
    )
    .instrument(context.span())
    .await;
}

/// The call the header asks for, as the core decides about it. The admission authenticates the caller and
/// applies every rule, so the header's own values travel unchanged.
fn admission(
    service: &GatewayService,
    authenticated: &AuthenticatedCaller,
    header: CallHeader,
    streams: StreamsCapability,
) -> AdmissionRequest {
    AdmissionRequest {
        op: header.op,
        listener: service.authentication.listener().clone(),
        client_token: authenticated.client_token().map(str::to_owned),
        user_token: named(header.on_behalf_of),
        payload: header.payload,
        payload_form: PayloadForm::Protobuf,
        type_name: named(header.type_name),
        metadata: header.metadata.into_iter().collect(),
        options: CallOptions {
            timeout: header.timeout,
            wait_for_responder: header.wait_for_responder,
            max_attempts: Some(header.max_attempts),
            target_group: named(header.target_group),
            idempotency_key: named(header.idempotency_key),
            initial_credits: header.initial_credits,
            initial_credit_bytes: header.initial_credit_bytes,
        },
        node_id: service.node_id,
        trace: header.trace.unwrap_or_default(),
        streams,
    }
}

/// The value a header carries, or none where it leaves the field empty: proto3 writes an unset string as an
/// empty one, which no option of a call is.
fn named(value: String) -> Option<String> {
    Some(value).filter(|value| !value.is_empty())
}

#[cfg(test)]
#[path = "invoke_test.rs"]
mod invoke_test;
