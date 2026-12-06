//! The frames an accepted request-response call exchanges until its `Final`.

use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{Attachment, Waiting};
use ostrel_core::cancellation::CancelReason;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::InvokeServerFrame;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::frame_stream::{ClientFrames, FrameSink, next_frame};
use crate::gateway::frames::{final_outcome, finished_frame, keepalive, moved};
use crate::gateway::status::ProtocolViolation;

/// What a client frame of an accepted call asks for. A request-response call takes no others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    Cancel(CancelReason),
    Detach,
}

/// Reads the call for the party waiting on it until it has its outcome, serving the frames of its stream
/// meanwhile: a cancel or a detach from the caller, a `Keepalive` every interval, and a `Moved` when the
/// node starts draining. The `Final` frame is the last one in every case, after which the RPC completes
/// `OK`; only a frame the protocol does not allow fails the stream instead.
pub(crate) async fn serve<F>(
    service: &GatewayService,
    party: &Caller,
    attachment: Attachment,
    mut frames: ClientFrames<F>,
    asked: fn(F) -> Result<Request, ProtocolViolation>,
    sink: &FrameSink<InvokeServerFrame>,
) {
    let mut keepalives = interval_at(
        Instant::now() + service.keepalive_interval,
        service.keepalive_interval,
    );
    keepalives.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut drain = service.drain.clone();
    let mut watch = (service.calls.watch)(attachment.call_id()).await;
    loop {
        let after = match read(service, &attachment, sink).await {
            Read::Answered => return,
            Read::Again { after } => after,
        };
        tokio::select! {
            () = sleep(after) => {}
            () = watch.changed() => {}
            () = drain.drained() => return sink.end_with(moved()).await,
            _ = keepalives.tick() => {
                if sink.send(keepalive()).await.is_err() {
                    return;
                }
            }
            frame = next_frame(&mut frames) => match client_asked(frame, asked) {
                ClientAsked::Cancel(reason) => {
                    request_cancel(service, party, attachment.call_id(), reason).await;
                }
                ClientAsked::Gone => return,
                ClientAsked::Violated(violation) => return sink.fail(violation.status()).await,
            },
        }
    }
}

/// What one read of the attachment's call left to do.
enum Read {
    /// The party has its answer and the call stream is closed.
    Answered,
    Again {
        after: std::time::Duration,
    },
}

async fn read(
    service: &GatewayService,
    attachment: &Attachment,
    sink: &FrameSink<InvokeServerFrame>,
) -> Read {
    match (service.calls.poll)(attachment.clone()).await {
        Ok(Waiting::Answered(finished)) => {
            sink.end_with(finished_frame(finished)).await;
            Read::Answered
        }
        Ok(Waiting::Poll { after }) => Read::Again { after },
        Err(refused) => {
            sink.end_with(final_outcome(refused.outcome(), &[])).await;
            Read::Answered
        }
    }
}

/// What the client of an accepted call did with its stream.
enum ClientAsked {
    Cancel(CancelReason),
    /// The party stopped waiting: it detached, closed its stream, or its connection broke. The call itself
    /// is not affected.
    Gone,
    Violated(ProtocolViolation),
}

fn client_asked<F>(
    frame: Option<Result<F, Status>>,
    asked: fn(F) -> Result<Request, ProtocolViolation>,
) -> ClientAsked {
    match frame {
        None => ClientAsked::Gone,
        Some(Err(status)) => {
            tracing::debug!(%status, "the stream of a party waiting on a call broke");
            ClientAsked::Gone
        }
        Some(Ok(frame)) => match asked(frame) {
            Ok(Request::Cancel(reason)) => ClientAsked::Cancel(reason),
            Ok(Request::Detach) => ClientAsked::Gone,
            Err(violation) => ClientAsked::Violated(violation),
        },
    }
}

/// Asks that the call stop. The party keeps waiting for the outcome: a cancelled call answers every party
/// attached to it, which this stream's own reads deliver.
async fn request_cancel(
    service: &GatewayService,
    party: &Caller,
    call_id: CallId,
    reason: CancelReason,
) {
    match (service.calls.cancel)(party.clone(), call_id, reason).await {
        Ok(result) => {
            tracing::debug!(?result, %call_id, "a party cancelled the call it waits on");
        }
        Err(refused) => {
            tracing::warn!(reason = %refused, %call_id, "a cancel from a call's own stream failed");
        }
    }
}

#[cfg(test)]
#[path = "accepted_call_test.rs"]
mod accepted_call_test;
