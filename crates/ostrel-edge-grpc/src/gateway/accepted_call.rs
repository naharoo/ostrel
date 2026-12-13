//! The frames an accepted request-response call exchanges until its `Final`.

use std::collections::BTreeSet;

use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{
    Attachment, CallWatch, Finished, Offer, Polled, ProgressFeed, Reported, Waiting, Woken,
};
use ostrel_core::cancellation::{CancelReason, Standing};
use ostrel_core::stream_reader::STREAM_POLL_INTERVAL;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{BranchResult, InvokeServerFrame};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::caller_stream::{CallerStream, Drained, StreamFrame, Takes};
use crate::gateway::frame_stream::{ClientFrames, FrameSink, next_frame};
use crate::gateway::frames::{
    branch_frame, final_outcome, finished_frame, keepalive, moved, progress_frame,
};
use crate::gateway::status::{ProtocolViolation, refused_write};
use crate::gateway::stream_forward::Cause;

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
    pub(crate) standing: Standing,
}

/// Whether the caller lists the `broadcast` capability, which is what it takes to be sent a frame per branch of
/// a Broadcast as the branch ends. A caller that does not is sent the `Final` frame alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BranchFrames {
    Wanted,
    Declined,
}

/// Whether the caller lists the `progress` capability, which is what it takes to be sent the call's latest
/// progress report. A caller that does not is never sent one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgressFrames {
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
    client: Client<F>,
    frames: (BranchFrames, ProgressFrames),
    sink: &FrameSink<InvokeServerFrame>,
) {
    let call_id = attachment.call_id();
    let streaming = client.stream.is_some();
    let over = converse(service, party, attachment, client, frames, sink).await;
    if streaming && over == Over::PartyLeft {
        cancel_of_departed_caller(service, party, call_id).await;
    }
}

/// How the conversation with the party of an accepted call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    /// The party has its outcome, or the node moved it: the call is not its to cancel.
    Settled,
    /// The party detached, closed its stream, broke it, or was failed by the node. A streaming call cannot be
    /// attached again, so nobody waits for it any more.
    PartyLeft,
}

/// The reason a streaming call is cancelled with when its caller left without cancelling it.
#[expect(
    clippy::expect_used,
    reason = "the reason is a constant short text, which a cancel reason always takes"
)]
fn caller_detached() -> CancelReason {
    CancelReason::try_from(CALLER_DETACHED.to_owned())
        .expect("the reason of a detach is a short text")
}

/// What the cancel of a streaming call whose caller left is named, as the Responder is told.
const CALLER_DETACHED: &str = "CALLER_DETACHED";

/// Serves the frames of the party of an accepted call until the call settles or the party leaves.
async fn converse<F>(
    service: &GatewayService,
    party: &Caller,
    attachment: Attachment,
    mut client: Client<F>,
    (branches, progress): (BranchFrames, ProgressFrames),
    sink: &FrameSink<InvokeServerFrame>,
) -> Over {
    let takes = Takes::of_stream(client.stream.as_ref());
    let streaming = client.stream.is_some();
    let keepalive_wait = service.waits.keepalive.for_instance(attachment.call_id());
    let poll_wait = service
        .waits
        .attachment_poll
        .for_instance(attachment.call_id());
    let mut stream_poll = StreamPoll::of(service, attachment.call_id());
    let mut keepalive_due = keepalive_wait.sleep(service.keepalive_interval);
    let mut drain = service.drain.clone();
    let mut sent = Sent {
        given: Given::of(branches),
        feed: Feed::of(progress),
    };
    let Some(watch) = open_watch_while_reading(
        service,
        &attachment,
        &mut sent,
        client.stream.as_mut(),
        sink,
    )
    .await
    else {
        return Over::Settled;
    };
    let mut watch = match &service.waits.call_watch {
        Some(call_watch) => {
            watch.marked_while_subscribed(|| call_watch.for_instance(attachment.call_id()))
        }
        None => watch,
    };
    let mut poll_due = None;
    let initial = stream_poll.forward(service, client.stream.as_mut(), Cause::Woken, sink);
    if let Open::No = initial.await {
        return Over::PartyLeft;
    }
    loop {
        if poll_due.is_none() {
            poll_due = match read(
                service,
                &attachment,
                &mut sent,
                client.stream.as_mut(),
                sink,
            )
            .await
            {
                Read::Answered => return Over::Settled,
                Read::Again { after } => Some(poll_wait.sleep(after)),
            };
        }
        tokio::select! {
            () = async {
                match poll_due.as_mut() {
                    Some(due) => due.await,
                    None => std::future::pending().await,
                }
            } => poll_due = None,
            () = stream_poll.due() => {
                let due = stream_poll.forward(service, client.stream.as_mut(), Cause::Due, sink);
                if let Open::No = due.await {
                    return Over::PartyLeft;
                }
            }
            woken = watch.woken() => match woken {
                Woken::Call => poll_due = None,
                Woken::Stream => {
                    let woken = stream_poll.forward(service, client.stream.as_mut(), Cause::Woken, sink);
                    if let Open::No = woken.await {
                        return Over::PartyLeft;
                    }
                }
            },
            () = drain.drained(), if !streaming => {
                sink.end_with(moved()).await;
                return Over::Settled;
            }
            () = &mut keepalive_due => {
                keepalive_due = keepalive_wait.sleep(service.keepalive_interval);
                poll_due = None;
                if sink.send(keepalive()).await.is_err() {
                    return Over::PartyLeft;
                }
            }
            frame = next_frame(&mut client.frames) => {
                let asked = client_asked(frame, client.asked, takes);
                match answer_client(service, party, attachment.call_id(), client.standing, client.stream.as_mut(), asked, sink).await {
                    Answered::Go => {}
                    Answered::ReadAgain => poll_due = None,
                    Answered::Over(over) => return over,
                }
            }
        }
    }
}

/// What the conversation does after it answered a frame of the party.
enum Answered {
    Go,
    /// The call changed or may have: read it again before waiting on.
    ReadAgain,
    Over(Over),
}

/// Does what a frame of the party asks: a cancel is asked of the node, a frame of a stream is written to its
/// channel.
async fn answer_client(
    service: &GatewayService,
    party: &Caller,
    call_id: CallId,
    standing: Standing,
    stream: Option<&mut CallerStream>,
    asked: ClientAsked,
    sink: &FrameSink<InvokeServerFrame>,
) -> Answered {
    match asked {
        ClientAsked::Cancel(reason) => {
            request_cancel(service, party, call_id, standing, reason).await;
            Answered::ReadAgain
        }
        ClientAsked::Stream(frame) => {
            if let Some(stream) = stream
                && let Err(refused) = stream.take(service, frame).await
            {
                sink.fail(refused_write(&refused)).await;
                return Answered::Over(Over::PartyLeft);
            }
            Answered::Go
        }
        ClientAsked::Gone => Answered::Over(Over::PartyLeft),
        ClientAsked::Violated(violation) => {
            sink.fail(violation.status()).await;
            Answered::Over(Over::PartyLeft)
        }
    }
}

/// Opens the watch of the call and reads it meanwhile, so the bound on opening a watch never delays an answer
/// that is already there. None where the read answered the party. The loop that follows reads once more, which
/// closes the window between the first read and the open watch.
async fn open_watch_while_reading(
    service: &GatewayService,
    attachment: &Attachment,
    sent: &mut Sent,
    stream: Option<&mut CallerStream>,
    sink: &FrameSink<InvokeServerFrame>,
) -> Option<CallWatch> {
    let mut opening = std::pin::pin!((service.calls.watch)(attachment.call_id()));
    let mut reading = std::pin::pin!(read(service, attachment, sent, stream, sink));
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
pub(crate) struct Given(Option<BTreeSet<String>>);

impl Given {
    pub(crate) fn of(branches: BranchFrames) -> Self {
        Self(match branches {
            BranchFrames::Wanted => Some(BTreeSet::new()),
            BranchFrames::Declined => None,
        })
    }

    /// The branches of a finished call this stream owes its party before the `Final` frame: every one for a
    /// party that is sent branches, as it was given none, and none for one that is not.
    pub(crate) fn owed_by(&self, finished: &Finished) -> Vec<BranchResult> {
        self.0
            .as_ref()
            .map_or_else(Vec::new, |sent| finished.unsent_branches(sent))
    }
}

/// What this stream has sent its party: the branches and the progress reports.
struct Sent {
    given: Given,
    feed: Feed,
}

/// The progress frames of a stream, none for a caller that is not sent them.
struct Feed(Option<ProgressFeed>);

impl Feed {
    fn of(progress: ProgressFrames) -> Self {
        Self(match progress {
            ProgressFrames::Wanted => Some(ProgressFeed::new()),
            ProgressFrames::Declined => None,
        })
    }
}

/// Reads the call once for the party, and sends it the branches the read says it is owed before anything the
/// read answers with, so that no branch is sent after the `Final` frame and every branch the `Final` frame
/// carries was sent before it.
async fn read(
    service: &GatewayService,
    attachment: &Attachment,
    sent: &mut Sent,
    stream: Option<&mut CallerStream>,
    sink: &FrameSink<InvokeServerFrame>,
) -> Read {
    let polled = if let Some(given) = &sent.given.0 {
        (service.calls.poll_branches)(attachment.clone(), given.clone()).await
    } else if sent.feed.0.is_some() {
        (service.calls.poll_progress)(attachment.clone()).await
    } else {
        (service.calls.poll)(attachment.clone())
            .await
            .map(|waiting| Polled {
                branches: Vec::new(),
                waiting,
                progress: None,
            })
    };
    let Polled {
        branches,
        waiting,
        progress,
    } = match polled {
        Ok(polled) => polled,
        Err(refused) => {
            sink.end_with(final_outcome(refused.outcome(), &[])).await;
            return Read::Answered;
        }
    };
    if let Open::No = send_branches(&mut sent.given, branches, sink).await {
        return Read::Answered;
    }
    match waiting {
        Waiting::Answered(finished) => {
            if let Some(stream) = stream {
                match stream.drain(service, sink).await {
                    Drained::Complete => {}
                    Drained::Incomplete => {
                        sink.fail(Status::unavailable(ITEMS_NOT_FORWARDED)).await;
                        return Read::Answered;
                    }
                    Drained::Gone => return Read::Answered,
                }
            }
            sink.end_with(finished_frame(finished)).await;
            Read::Answered
        }
        Waiting::Poll { after } => match send_progress(&mut sent.feed, progress, sink).await {
            Err(Closed) => Read::Answered,
            Ok(held_for) => Read::Again {
                after: held_for.map_or(after, |opens_in| after.min(opens_in)),
            },
        },
    }
}

/// The poll of the stream of a call, which makes a pass over its channels due when the notifications that wake it
/// were lost.
struct StreamPoll {
    wait: crate::gateway::waits::Wait,
    due: Option<crate::gateway::waits::Sleeping>,
}

impl StreamPoll {
    fn of(service: &GatewayService, call_id: CallId) -> Self {
        Self {
            wait: service.waits.stream_poll.for_instance(call_id),
            due: None,
        }
    }

    /// Ready once the poll is due, and then no more until a pass armed it again.
    async fn due(&mut self) {
        match self.due.as_mut() {
            Some(due) => {
                due.await;
                self.due = None;
            }
            None => std::future::pending().await,
        }
    }

    /// Forwards the stream of the call, if it has one, and arms the poll that follows. Whether the stream is still
    /// open to the caller.
    async fn forward(
        &mut self,
        service: &GatewayService,
        stream: Option<&mut CallerStream>,
        cause: Cause,
        sink: &FrameSink<InvokeServerFrame>,
    ) -> Open {
        let Some(stream) = stream else {
            return Open::Yes;
        };
        let open = stream.forward(service, cause, sink).await;
        self.due = stream
            .polls()
            .then(|| self.wait.sleep(STREAM_POLL_INTERVAL));
        open
    }
}

/// The stream is closed to the party.
struct Closed;

/// Sends the report the wake found if the feed owes it, marking it sent only after its frame was. How long the
/// window holds back a report that changed, so the stream reads the call again when it opens.
async fn send_progress(
    feed: &mut Feed,
    found: Option<Reported>,
    sink: &FrameSink<InvokeServerFrame>,
) -> Result<Option<std::time::Duration>, Closed> {
    let Some(feed) = feed.0.as_mut() else {
        return Ok(None);
    };
    match feed.offer(found.as_ref()) {
        Offer::Nothing => Ok(None),
        Offer::Hold { opens_in } => Ok(Some(opens_in)),
        Offer::Send(report) => {
            sink.send(progress_frame(report))
                .await
                .map_err(|_gone| Closed)?;
            if let Some(found) = &found {
                feed.sent(found);
            }
            Ok(None)
        }
    }
}

/// Sends the branches in the order given, each marked as given once its frame was sent. Whether the stream is
/// still open to the party.
pub(crate) async fn send_branches(
    given: &mut Given,
    branches: Vec<BranchResult>,
    sink: &FrameSink<InvokeServerFrame>,
) -> Open {
    for result in branches {
        let group = result.group.clone();
        if sink.send(branch_frame(result)).await.is_err() {
            return Open::No;
        }
        if let Some(sent) = given.0.as_mut() {
            sent.insert(group);
        }
    }
    Open::Yes
}

pub(crate) enum Open {
    Yes,
    No,
}

/// What the client of an accepted call did with its stream.
enum ClientAsked {
    Cancel(CancelReason),
    /// The party stopped waiting: it detached, closed its stream, or its connection broke. The call itself
    /// is not affected.
    Gone,
    Stream(StreamFrame),
    Violated(ProtocolViolation),
}

fn client_asked<F>(
    frame: Option<Result<F, Status>>,
    asked: fn(F, Takes) -> Result<Request, ProtocolViolation>,
    takes: Takes,
) -> ClientAsked {
    match frame {
        None => ClientAsked::Gone,
        Some(Err(status)) => {
            tracing::debug!(%status, "the stream of a party waiting on a call broke");
            ClientAsked::Gone
        }
        Some(Ok(frame)) => match asked(frame, takes) {
            Ok(Request::Cancel(reason)) => ClientAsked::Cancel(reason),
            Ok(Request::Detach) => ClientAsked::Gone,
            Ok(Request::Stream(frame)) => ClientAsked::Stream(frame),
            Err(violation) => ClientAsked::Violated(violation),
        },
    }
}

/// Asks that the call stop. The party keeps waiting for the outcome: a cancelled call answers every party
/// attached to it, which this stream's own reads deliver.
/// Cancels the streaming call whose caller left. The node does it, so the cancel rule of the op, which an
/// anonymous or scope-less caller no rule names, does not stand in its way.
async fn cancel_of_departed_caller(service: &GatewayService, party: &Caller, call_id: CallId) {
    match (service.calls.cancel_unruled)(call_id, party.client.id.clone(), caller_detached()).await
    {
        Ok(result) => {
            tracing::debug!(?result, %call_id, "the call whose caller left was cancelled");
        }
        Err(refused) => {
            tracing::warn!(reason = %refused, %call_id, "the call whose caller left could not be cancelled");
        }
    }
}

async fn request_cancel(
    service: &GatewayService,
    party: &Caller,
    call_id: CallId,
    standing: Standing,
    reason: CancelReason,
) {
    match (service.calls.cancel)(party.clone(), call_id, reason, standing).await {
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
