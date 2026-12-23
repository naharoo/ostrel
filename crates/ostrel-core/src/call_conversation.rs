//! The conversation of the party of an accepted call, as an event source each listener frames for itself: the
//! watch opened while reading, the reads of the call, the branches sent before the outcome, the progress
//! reports, the keepalive, the reaction to a drain and the cancel of a caller that left.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use ostrel_config::ListenerKind;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Outcome, Progress};

use crate::admission::caller::Caller;
use crate::attachments::{
    Attachment, CallWatch, Finished, Offer, Polled, ProgressFeed, Reported, Waiting, Woken,
};
use crate::call_use_cases::CallUseCases;
use crate::cancellation::{CallRole, CancelReason};
use crate::drain::DrainSignal;
use crate::stream_reader::STREAM_POLL_INTERVAL;
use crate::waits::{Sleeping, Wait, Waits};

/// Whether the party lists the `broadcast` capability, which is what it takes to be sent a result per branch of
/// a Broadcast as the branch ends. A party that does not is sent the final result alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchFrames {
    Wanted,
    Declined,
}

/// Whether the party lists the `progress` capability, which is what it takes to be sent the call's latest
/// progress report. A party that does not is never sent one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressFrames {
    Wanted,
    Declined,
}

/// Whether what the party is sent can still reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    Yes,
    No,
}

/// Why a stream is forwarded: something told the conversation of activity, or the poll came due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Woken,
    Due,
}

impl Cause {
    /// The cause that carries both: a wake and a poll that came due together are one pass, and a pass for a wake
    /// reads the grant too.
    #[must_use]
    pub fn merged(self, other: Self) -> Self {
        if self == Self::Woken || other == Self::Woken {
            Self::Woken
        } else {
            Self::Due
        }
    }
}

/// What a drain of the channel the Responder wrote found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drained {
    /// Every item was forwarded, so the final result may follow.
    Complete,
    /// A read failed or the channel holds a gap: items are missing.
    Incomplete,
    /// The party is gone.
    Gone,
}

/// How the conversation with the party of an accepted call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// The party has its outcome, or the node moved it: the call is not its to cancel.
    Settled,
    /// The party detached, closed its stream, broke it, or was failed by the node. A streaming call cannot be
    /// attached again, so nobody waits for it any more.
    PartyLeft,
}

/// What the conversation does after it answered something the party sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    Go,
    /// The call changed or may have: read it again before waiting on.
    ReadAgain,
    Over(Over),
}

/// What the party of an accepted call sent, as far as the conversation itself acts on it. `Other` is what only
/// the listener reads: the frames of a stream, and a frame the protocol does not allow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked<Other> {
    Cancel(CancelReason),
    /// The party stopped waiting: it detached, closed its stream, or its connection broke. The call itself
    /// is not affected.
    Gone,
    Other(Other),
}

/// Where the results of the branches of a Broadcast that ended while the call goes on are sent to the party.
pub trait BranchSink: Send {
    /// Sends the party the result of a branch.
    fn branch(&mut self, result: BranchResult) -> impl Future<Output = Open> + Send;
}

/// The party of an accepted call as its listener reaches it: what it is sent, and what it sends.
pub trait PartyLink: BranchSink {
    /// What the party sends that only its listener acts on.
    type Other: Send;

    /// Sends the party the latest progress report of its call.
    fn progress(&mut self, report: Progress) -> impl Future<Output = Open> + Send;

    /// Tells the party the node is still answering.
    fn keepalive(&mut self) -> impl Future<Output = Open> + Send;

    /// Ends the conversation with the result the call finished with.
    fn end_finished(&mut self, finished: Finished) -> impl Future<Output = ()> + Send;

    /// Ends the conversation with the outcome of a question about the call that was refused.
    fn end_refused(&mut self, outcome: Outcome) -> impl Future<Output = ()> + Send;

    /// Ends the conversation because the node is draining and the call goes on elsewhere.
    fn end_moved(&mut self) -> impl Future<Output = ()> + Send;

    /// Ends the conversation because the items the Responder wrote could not all be read before the call
    /// ended.
    fn end_items_not_forwarded(&mut self) -> impl Future<Output = ()> + Send;

    /// What the party sends next. It is dropped, unread, when something else is ready first, so it holds no
    /// state beyond what it has read.
    fn next_asked(&mut self) -> impl Future<Output = Asked<Self::Other>> + Send;

    /// Does what the party asked that only the listener acts on.
    fn answer_other(&mut self, other: Self::Other) -> impl Future<Output = Answered> + Send;

    /// Whether the call has a stream the party sends or reads.
    fn streaming(&self) -> bool;

    /// Whether the node itself ended the call, for something it failed to tell the party: the party that is then
    /// found gone did not leave a call to cancel.
    fn call_ended_by_node(&self) -> bool {
        false
    }

    /// Sends the party what the Responder wrote to its stream since the last time. Whether the party can
    /// still be reached; a call with no stream is open.
    fn forward_stream(&mut self, cause: Cause) -> impl Future<Output = Open> + Send;

    /// Whether the channels of the stream are read again at the poll.
    fn stream_polls(&self) -> bool;

    /// Sends the party every item the Responder wrote, which is all of them once the Responder has its result.
    /// A call with no stream has nothing to send.
    fn drain_stream(&mut self) -> impl Future<Output = Drained> + Send;
}

/// What the conversation of an accepted call reads and waits on, which the node owns.
#[derive(Clone, Copy)]
pub struct Seams<'a> {
    pub calls: &'a CallUseCases,
    pub waits: &'a Waits,
    pub drain: &'a DrainSignal,
    pub keepalive_interval: Duration,
    /// The kind of listener the party is connected through, which its cancels are audited under.
    pub surface: ListenerKind,
}

/// Reads the call for the party waiting on it until it has its outcome, serving what the party sends
/// meanwhile: a cancel or a detach, a keepalive every interval, and a move when the node starts draining. The
/// final result is the last thing it sends in every case.
pub async fn converse_until_settled<L: PartyLink>(
    seams: Seams<'_>,
    party: &Caller,
    attachment: Attachment,
    role: CallRole,
    frames: (BranchFrames, ProgressFrames),
    link: &mut L,
) {
    let call_id = attachment.call_id();
    let streaming = link.streaming();
    let over = converse(seams, party, attachment, role, frames, link).await;
    if streaming && over == Over::PartyLeft && !link.call_ended_by_node() {
        cancel_departed_caller(seams, party, call_id).await;
    }
}

impl Seams<'_> {
    fn departure_is_a_drain(&self) -> bool {
        self.drain.is_draining()
    }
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

/// Serves the party of an accepted call until the call settles or the party leaves.
async fn converse<L: PartyLink>(
    seams: Seams<'_>,
    party: &Caller,
    attachment: Attachment,
    role: CallRole,
    (branches, progress): (BranchFrames, ProgressFrames),
    link: &mut L,
) -> Over {
    let streaming = link.streaming();
    let keepalive_wait = seams.waits.keepalive.for_instance(attachment.call_id());
    let poll_wait = seams
        .waits
        .attachment_poll
        .for_instance(attachment.call_id());
    let mut stream_poll = StreamPoll::of(seams.waits, attachment.call_id());
    let mut keepalive_due = keepalive_wait.sleep(seams.keepalive_interval);
    let mut drain = seams.drain.clone();
    let mut sent = Sent {
        given: Given::of(branches),
        feed: Feed::of(progress),
    };
    let (watch, mut opening, first_poll) =
        match open_watch_while_reading(seams, &attachment, &mut sent, link).await {
            Ok(opening) => opening,
            Err(over) => return over,
        };
    let mut watch = marked(seams, attachment.call_id(), watch);
    let mut poll_due = opening.is_some().then(|| poll_wait.sleep(first_poll));
    let initial = stream_poll.forward(link, Cause::Woken);
    if let Open::No = initial.await {
        return Over::PartyLeft;
    }
    let mut idle_reads = 0_u32;
    loop {
        if poll_due.is_none() {
            poll_due = match read_idle(
                seams,
                &attachment,
                watch.is_delivering(),
                &mut idle_reads,
                &mut sent,
                link,
            )
            .await
            {
                Read::Over(over) => return over,
                Read::Again { after, .. } => Some(poll_wait.sleep(after)),
            };
        }
        tokio::select! {
            () = pending_unless_set(&mut poll_due) => poll_due = None,
            () = stream_poll.due() => {
                let due = stream_poll.forward(link, Cause::Due);
                if let Open::No = due.await {
                    return Over::PartyLeft;
                }
            }
            opened = pending_unless_set(&mut opening) => {
                opening = None;
                watch = marked(seams, attachment.call_id(), opened);
                poll_due = None;
                idle_reads = 0;
                let woken = stream_poll.forward(link, Cause::Woken);
                if let Open::No = woken.await {
                    return Over::PartyLeft;
                }
            }
            woken = watch.woken() => match woken {
                Woken::Call => {
                    poll_due = None;
                    idle_reads = 0;
                }
                Woken::Stream => {
                    let woken = stream_poll.forward(link, Cause::Woken);
                    if let Open::No = woken.await {
                        return Over::PartyLeft;
                    }
                }
            },
            () = drain.drained(), if !streaming => {
                link.end_moved().await;
                return Over::Settled;
            }
            () = &mut keepalive_due => {
                keepalive_due = keepalive_wait.sleep(seams.keepalive_interval);
                poll_due = None;
                if let Open::No = link.keepalive().await {
                    return Over::PartyLeft;
                }
            }
            asked = link.next_asked() => {
                match answer(seams, party, attachment.call_id(), role, asked, link).await {
                    Answered::Go => {}
                    Answered::ReadAgain => {
                        poll_due = None;
                        idle_reads = 0;
                    }
                    Answered::Over(over) => return over,
                }
            }
        }
    }
}

/// Resolves with what `slot` holds once it does, and never while it is empty.
async fn pending_unless_set<F: Future + Unpin>(slot: &mut Option<F>) -> F::Output {
    match slot.as_mut() {
        Some(held) => held.await,
        None => std::future::pending().await,
    }
}

/// Reads the call for a party that has read it `idle_reads` times in a row without news, which the read is told
/// of only while the notifications of the call are delivered, since otherwise the poll is the party's only way
/// to learn; counts the read when it found the call going on and sent the party nothing, and starts the count
/// over when it sent something, which a call whose wake was lost would have left unsent until now.
async fn read_idle<L: PartyLink>(
    seams: Seams<'_>,
    attachment: &Attachment,
    delivering: bool,
    idle_reads: &mut u32,
    sent: &mut Sent,
    link: &mut L,
) -> Read {
    let told = attachment
        .clone()
        .after_idle_reads(if delivering { *idle_reads } else { 0 });
    let read = read(seams, &told, sent, link).await;
    if let Read::Again { news, .. } = &read {
        *idle_reads = match news {
            News::Found => 0,
            News::None => idle_reads.saturating_add(1),
        };
    }
    read
}

/// Does what the party asked: a cancel is asked of the node, anything else is left to the listener.
async fn answer<L: PartyLink>(
    seams: Seams<'_>,
    party: &Caller,
    call_id: CallId,
    role: CallRole,
    asked: Asked<L::Other>,
    link: &mut L,
) -> Answered {
    match asked {
        Asked::Cancel(reason) => {
            request_cancel(seams, party, call_id, role, reason).await;
            Answered::ReadAgain
        }
        Asked::Other(other) => link.answer_other(other).await,
        Asked::Gone => Answered::Over(Over::PartyLeft),
    }
}

/// Opens the watch of the call and reads it meanwhile, so the bound on opening a watch never delays an answer
/// that is already there. It answers when the first read has, with the watch if it opened by then and otherwise
/// with the opening still to finish, and a call that is not over is not held for it: its poll reads it
/// meanwhile, and the read the opening makes when it ends closes the window between the first read and the open
/// watch. The third part is the wait the first read asked for.
async fn open_watch_while_reading<L: PartyLink>(
    seams: Seams<'_>,
    attachment: &Attachment,
    sent: &mut Sent,
    link: &mut L,
) -> Result<
    (
        CallWatch,
        Option<Pin<Box<dyn Future<Output = CallWatch> + Send>>>,
        Duration,
    ),
    Over,
> {
    let mut opening = (seams.calls.watch)(attachment.call_id());
    let mut opened = None;
    let mut reading = std::pin::pin!(read(seams, attachment, sent, link));
    loop {
        tokio::select! {
            biased;
            watch = &mut opening, if opened.is_none() => opened = Some(watch),
            read = &mut reading => return match read {
                Read::Over(over) => Err(over),
                Read::Again { after, .. } => Ok(match opened {
                    Some(watch) => (watch, None, after),
                    None => (
                        CallWatch::unwatched(attachment.call_id()),
                        Some(opening),
                        after,
                    ),
                }),
            },
        }
    }
}

/// The watch with the mark the node counts open watches by, which only a watch that holds a subscription takes.
fn marked(seams: Seams<'_>, call_id: CallId, watch: CallWatch) -> CallWatch {
    match &seams.waits.call_watch {
        Some(call_watch) => watch.marked_while_subscribed(|| call_watch.for_instance(call_id)),
        None => watch,
    }
}

/// What one read of the attachment's call left to do.
enum Read {
    /// The conversation is over: the party has its answer, or a write found it gone.
    Over(Over),
    Again {
        after: Duration,
        news: News,
    },
}

/// Whether a read of a call that goes on sent the party anything.
enum News {
    Found,
    None,
}

/// The groups of the branches this conversation sent, kept for as long as it lives and so lost with it: an
/// attachment that moves to another node, or attaches again, is sent the ended branches from the start. `None`
/// for a party that is not sent branches.
pub struct Given(Option<BTreeSet<String>>);

impl Given {
    pub fn of(branches: BranchFrames) -> Self {
        Self(match branches {
            BranchFrames::Wanted => Some(BTreeSet::new()),
            BranchFrames::Declined => None,
        })
    }

    /// The branches of a finished call this conversation owes its party before the final result: every one for
    /// a party that is sent branches, as it was given none, and none for one that is not.
    pub fn owed_by(&self, finished: &Finished) -> Vec<BranchResult> {
        self.0
            .as_ref()
            .map_or_else(Vec::new, |sent| finished.unsent_branches(sent))
    }
}

/// What this conversation has sent its party: the branches and the progress reports.
struct Sent {
    given: Given,
    feed: Feed,
}

/// The progress reports of a conversation, none for a party that is not sent them.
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
/// read answers with, so that no branch is sent after the final result and every branch the final result
/// carries was sent before it.
async fn read<L: PartyLink>(
    seams: Seams<'_>,
    attachment: &Attachment,
    sent: &mut Sent,
    link: &mut L,
) -> Read {
    let polled = if let Some(given) = &sent.given.0 {
        (seams.calls.poll_branches)(attachment.clone(), given.clone()).await
    } else if sent.feed.0.is_some() {
        (seams.calls.poll_progress)(attachment.clone()).await
    } else {
        (seams.calls.poll)(attachment.clone())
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
            link.end_refused(refused.outcome()).await;
            return Read::Over(Over::Settled);
        }
    };
    let branches_found = !branches.is_empty();
    if let Open::No = send_branches(&mut sent.given, branches, link).await {
        return Read::Over(Over::PartyLeft);
    }
    match waiting {
        Waiting::Answered(finished) => {
            match link.drain_stream().await {
                Drained::Complete => {}
                Drained::Incomplete => {
                    link.end_items_not_forwarded().await;
                    return Read::Over(Over::Settled);
                }
                Drained::Gone => return Read::Over(Over::Settled),
            }
            link.end_finished(finished).await;
            Read::Over(Over::Settled)
        }
        Waiting::Poll { after } => match send_progress(&mut sent.feed, progress, link).await {
            Err(Closed) => Read::Over(Over::PartyLeft),
            Ok(progressed) => Read::Again {
                after: progressed
                    .held_for
                    .map_or(after, |opens_in| after.min(opens_in)),
                news: if progressed.sent || branches_found {
                    News::Found
                } else {
                    News::None
                },
            },
        },
    }
}

/// The poll of the stream of a call, which makes a pass over its channels due when the notifications that wake it
/// were lost.
struct StreamPoll {
    wait: Wait,
    due: Option<Sleeping>,
}

impl StreamPoll {
    fn of(waits: &Waits, call_id: CallId) -> Self {
        Self {
            wait: waits.stream_poll.for_instance(call_id),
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
    /// open to the party.
    async fn forward<L: PartyLink>(&mut self, link: &mut L, cause: Cause) -> Open {
        if !link.streaming() {
            return Open::Yes;
        }
        let open = link.forward_stream(cause).await;
        self.due = link
            .stream_polls()
            .then(|| self.wait.sleep(STREAM_POLL_INTERVAL));
        open
    }
}

/// The party can no longer be reached.
struct Closed;

/// Sends the report the wake found if the feed owes it, marking it sent only after it was. How long the window
/// holds back a report that changed, so the conversation reads the call again when it opens.
async fn send_progress<L: PartyLink>(
    feed: &mut Feed,
    found: Option<Reported>,
    link: &mut L,
) -> Result<Progressed, Closed> {
    let Some(feed) = feed.0.as_mut() else {
        return Ok(Progressed::NOTHING);
    };
    match feed.offer(found.as_ref()) {
        Offer::Nothing => Ok(Progressed::NOTHING),
        Offer::Hold { opens_in } => Ok(Progressed {
            held_for: Some(opens_in),
            sent: false,
        }),
        Offer::Send(report) => {
            if let Open::No = link.progress(report).await {
                return Err(Closed);
            }
            if let Some(found) = &found {
                feed.sent(found);
            }
            Ok(Progressed {
                held_for: None,
                sent: true,
            })
        }
    }
}

/// What offering the progress a read found came to.
struct Progressed {
    /// How long until the window that holds a report back opens.
    held_for: Option<Duration>,
    /// Whether a report was sent.
    sent: bool,
}

impl Progressed {
    const NOTHING: Self = Self {
        held_for: None,
        sent: false,
    };
}

/// Sends the branches in the order given, each marked as given once it was sent, and says whether the party can
/// still be reached.
pub async fn send_branches<S: BranchSink>(
    given: &mut Given,
    branches: Vec<BranchResult>,
    sink: &mut S,
) -> Open {
    for result in branches {
        let group = result.group.clone();
        if let Open::No = sink.branch(result).await {
            return Open::No;
        }
        if let Some(sent) = given.0.as_mut() {
            sent.insert(group);
        }
    }
    Open::Yes
}

/// Cancels the streaming call whose caller left, unless the departure is the drain's: a drain of the node cuts the
/// connections of every listener it serves once its grace is over, so a caller found gone while the node drains may
/// be one the node cut. The node does it, so the cancel rule of the op, which an anonymous or scope-less caller
/// no rule names, does not stand in its way.
pub async fn cancel_departed_caller(seams: Seams<'_>, party: &Caller, call_id: CallId) {
    if seams.departure_is_a_drain() {
        return;
    }
    match (seams.calls.cancel_unruled)(call_id, party.client.id.clone(), caller_detached()).await {
        Ok(result) => {
            tracing::debug!(?result, %call_id, "the call whose caller left was cancelled");
        }
        Err(refused) => {
            tracing::warn!(reason = %refused, %call_id, "the call whose caller left could not be cancelled");
        }
    }
}

/// Asks that the call stop. The party keeps waiting for the outcome: a cancelled call answers every party
/// attached to it, which this conversation's own reads deliver.
async fn request_cancel(
    seams: Seams<'_>,
    party: &Caller,
    call_id: CallId,
    role: CallRole,
    reason: CancelReason,
) {
    match (seams.calls.cancel)(party.clone(), call_id, reason, role, seams.surface).await {
        Ok(result) => {
            tracing::debug!(?result, %call_id, "a party cancelled the call it waits on");
        }
        Err(refused) => {
            tracing::warn!(reason = %refused, %call_id, "a cancel from a call's own stream failed");
        }
    }
}

#[cfg(test)]
#[path = "call_conversation_test.rs"]
mod call_conversation_test;
