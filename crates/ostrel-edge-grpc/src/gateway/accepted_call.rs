//! The frames an accepted request-response call exchanges until its `Final`.

use std::collections::BTreeSet;

use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{Attachment, CallWatch, Waiting};
use ostrel_core::cancellation::CancelReason;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::InvokeServerFrame;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::frame_stream::{ClientFrames, FrameSink, next_frame};
use crate::gateway::frames::{branch_frame, final_outcome, finished_frame, keepalive, moved};
use crate::gateway::status::ProtocolViolation;

/// What a client frame of an accepted call asks for. A request-response call takes no others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    Cancel(CancelReason),
    Detach,
}

/// Whether the caller lists the `broadcast` capability, which is what it takes to be sent a frame per branch of
/// a Broadcast as the branch ends. A caller that does not is sent the `Final` frame alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BranchFrames {
    Wanted,
    Declined,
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
    branches: BranchFrames,
    sink: &FrameSink<InvokeServerFrame>,
) {
    let mut keepalives = interval_at(
        Instant::now() + service.keepalive_interval,
        service.keepalive_interval,
    );
    keepalives.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut drain = service.drain.clone();
    let mut given = Given::of(branches);
    let Some(mut watch) = open_watch_while_reading(service, &attachment, &mut given, sink).await
    else {
        return;
    };
    loop {
        let after = match read(service, &attachment, &mut given, sink).await {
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

/// Opens the watch of the call and reads it meanwhile, so the bound on opening a watch never delays an answer
/// that is already there. None where the read answered the party. The loop that follows reads once more, which
/// closes the window between the first read and the open watch.
async fn open_watch_while_reading(
    service: &GatewayService,
    attachment: &Attachment,
    given: &mut Given,
    sink: &FrameSink<InvokeServerFrame>,
) -> Option<CallWatch> {
    let mut opening = std::pin::pin!((service.calls.watch)(attachment.call_id()));
    let mut reading = std::pin::pin!(read(service, attachment, given, sink));
    let mut opened = None;
    let mut first_read_done = false;
    while opened.is_none() || !first_read_done {
        tokio::select! {
            watch = &mut opening, if opened.is_none() => opened = Some(watch),
            read = &mut reading, if !first_read_done => match read {
                Read::Answered => return None,
                Read::Again { .. } => first_read_done = true,
            },
        }
    }
    opened
}

/// What one read of the attachment's call left to do.
enum Read {
    /// The party has its answer and the call stream is closed.
    Answered,
    Again {
        after: std::time::Duration,
    },
}

/// The groups of the branches this stream was sent, kept for as long as the stream lives and so lost with it:
/// an attachment that moves to another node, or attaches again, is sent the ended branches from the start.
/// `None` for a caller that is not sent branches.
struct Given(Option<BTreeSet<String>>);

impl Given {
    fn of(branches: BranchFrames) -> Self {
        Self(match branches {
            BranchFrames::Wanted => Some(BTreeSet::new()),
            BranchFrames::Declined => None,
        })
    }
}

/// Sends the branches that ended since the last read, before the call is read again, so that a branch is
/// never sent after the `Final` frame. Whether the stream is still open to the party.
async fn send_ended_branches(
    service: &GatewayService,
    attachment: &Attachment,
    given: &mut Given,
    sink: &FrameSink<InvokeServerFrame>,
) -> Open {
    let Some(sent) = given.0.as_mut() else {
        return Open::Yes;
    };
    match (service.calls.ended_branches)(attachment.clone(), sent.clone()).await {
        Ok(ended) => {
            for result in ended {
                if sent.insert(result.group.clone())
                    && sink.send(branch_frame(result)).await.is_err()
                {
                    return Open::No;
                }
            }
            Open::Yes
        }
        Err(refused) => {
            sink.end_with(final_outcome(refused.outcome(), &[])).await;
            Open::No
        }
    }
}

enum Open {
    Yes,
    No,
}

async fn read(
    service: &GatewayService,
    attachment: &Attachment,
    given: &mut Given,
    sink: &FrameSink<InvokeServerFrame>,
) -> Read {
    if let Open::No = send_ended_branches(service, attachment, given, sink).await {
        return Read::Answered;
    }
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
