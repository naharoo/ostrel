//! A call Ostrel accepted: waiting for how it ends, re-attaching while its deadline leaves room, cancelling
//! it and stopping to wait.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use futures_core::Stream;

use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::TraceContext;
use ostrel_proto::ostrel::gateway::v1::{
    AttachHeader, BranchResult as WireBranch, CancelRequest, Final, cancel_request,
};

use crate::call::{CancelReason, CancelReasonError};
use crate::conversation::Ended;
use crate::conversation::{AcceptedCall, Conversation, ProgressReport, Read};
use crate::gateway::{Following, Gateway, RpcFailed, remaining};
use crate::outcome::{
    Completion, Failure, Interruption, ProtocolViolation, ServerFrameKind, StreamBroken,
};
use crate::snapshot::CallSnapshot;
use crate::time::waits;

/// One stream of a call, and whether Ostrel has already accepted the call on it. An `Invoke` stream is
/// accepted by the time a handle holds it; an `Attach` stream carries its own `Accepted` first.
struct Attachment {
    stream: Conversation,
    accepted: bool,
}

/// A call Ostrel accepted. Waiting on it re-attaches through whatever breaks, transparently, for as long as
/// the call's own deadline leaves room.
pub struct CallHandle {
    gateway: Arc<Gateway>,
    call: AcceptedCall,
    attachment: Attachment,
    /// The context the call was submitted with, which every re-attach names so that its spans join the call's.
    trace: Option<TraceContext>,
}

impl fmt::Debug for CallHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallHandle")
            .field("call", &self.call)
            .finish_non_exhaustive()
    }
}

impl CallHandle {
    pub(crate) fn accepted(
        gateway: Arc<Gateway>,
        call: AcceptedCall,
        stream: Conversation,
    ) -> Self {
        Self {
            gateway,
            call,
            attachment: Attachment {
                stream,
                accepted: true,
            },
            trace: None,
        }
    }

    /// The same handle, re-attaching with the context `trace` names.
    #[must_use]
    pub(crate) fn tracing(self, trace: Option<TraceContext>) -> Self {
        Self { trace, ..self }
    }

    /// The call a re-attach names and a cancel selects.
    pub fn call_id(&self) -> CallId {
        self.call.call_id()
    }

    /// When the call ends whatever happens, which bounds every re-attach of it.
    pub fn deadline(&self) -> SystemTime {
        self.call.deadline()
    }

    /// Whether the call joined one an earlier caller had already made.
    pub fn attached(&self) -> bool {
        self.call.attached()
    }

    /// Whether the contract marks the op deprecated.
    pub fn is_deprecated(&self) -> bool {
        self.call.is_deprecated()
    }

    /// How the call ended. A stream that breaks is re-attached to by call id with what is left of the
    /// original deadline, in a window that widens with every failure, until the call answers or its deadline
    /// passes.
    pub async fn result(self) -> Completion {
        self.result_reporting(|_report| {}).await
    }

    /// [`CallHandle::result`], handing `observe` every report the call's responder makes while it is waited
    /// on, in order and never after the result. A report a re-attached stream repeats, because the node sends
    /// the latest one to every new stream, is handed over once.
    pub async fn result_reporting(self, mut observe: impl FnMut(ProgressReport)) -> Completion {
        let mut waiting = Waiting::on(self, Following::Result);
        match waiting.next(&mut observe).await {
            Ok(Followed::Decided(completion, _listed)) => completion,
            Ok(Followed::Branch(_)) => {
                failed(Interruption::Protocol(ProtocolViolation::UnexpectedFrame {
                    frame: ServerFrameKind::Branch,
                }))
            }
            Err(completion) => completion,
        }
    }

    /// Reads the call as a Broadcast: its branches as they end, and the call decided with all of them.
    pub(crate) fn broadcasting(self) -> BroadcastHandle {
        BroadcastHandle {
            waiting: Waiting::on(self, Following::Branches),
            received: Vec::new(),
            unyielded: VecDeque::new(),
            carried: (0, Vec::new()),
            ended: None,
        }
    }

    /// Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards.
    /// The request is its own rpc, so a cancel reaches the gateway even while the call's stream is broken.
    pub async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        cancel(&self.gateway, &self.call, reason).await
    }

    /// [`CallHandle::cancel`] for a reason given as text, which is refused when it is longer than the
    /// gateway keeps, before anything is sent.
    pub async fn cancel_because(&self, reason: &str) -> Result<CallSnapshot, CancelError> {
        let reason = CancelReason::try_from(reason.to_owned())?;
        Ok(self.cancel(reason).await?)
    }

    /// Stops waiting for the call without affecting it: it keeps running, and another attachment can wait
    /// for it.
    pub async fn detach(self) {
        self.attachment.stream.detach().await;
    }
}

/// Why a cancel was not made, or did not get an answer.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CancelError {
    #[error("the reason of the cancel is not valid: {0}")]
    InvalidReason(#[from] CancelReasonError),
    #[error(transparent)]
    Rpc(#[from] RpcFailed),
}

pub(crate) async fn cancel(
    gateway: &Gateway,
    call: &AcceptedCall,
    reason: CancelReason,
) -> Result<CallSnapshot, RpcFailed> {
    gateway
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call.call_id().to_string())),
            reason: reason.as_str().to_owned(),
            on_behalf_of: String::new(),
        })
        .await
}

/// What one reading of a call's streams ended with.
enum Followed {
    Branch(WireBranch),
    Decided(Completion, Vec<WireBranch>),
}

/// A call Ostrel accepted, followed through the streams of it: the one it was accepted on, and every one a
/// break replaced it with.
struct Waiting {
    gateway: Arc<Gateway>,
    call: AcceptedCall,
    open: Option<Attachment>,
    following: Following,
    /// How many streams of the call were opened, which tells a frame of the stream already read from one a
    /// re-attached stream repeats.
    streams: u32,
    failures: u32,
    last_reported: Option<ProgressReport>,
    trace: Option<TraceContext>,
}

impl Waiting {
    fn on(handle: CallHandle, following: Following) -> Self {
        Self {
            gateway: handle.gateway,
            call: handle.call,
            open: Some(handle.attachment),
            following,
            streams: 1,
            failures: 0,
            last_reported: None,
            trace: handle.trace,
        }
    }

    /// The next branch or the decision of the call, re-attaching through whatever breaks. The reports of the
    /// call go to `observe` on the way, a repeat of the one delivered last dropped. A call that cannot be
    /// followed any further ends as the completion that says why.
    async fn next(
        &mut self,
        observe: &mut impl FnMut(ProgressReport),
    ) -> Result<Followed, Completion> {
        loop {
            if let Some(attachment) = self.open.as_mut() {
                let last_reported = &mut self.last_reported;
                let mut deliver = |report: ProgressReport| {
                    if last_reported.as_ref() != Some(&report) {
                        *last_reported = Some(report.clone());
                        observe(report);
                    }
                };
                match follow(attachment, self.call.call_id(), &mut deliver).await {
                    Ok(followed) => return Ok(followed),
                    Err(Ended::Violated(violation)) => {
                        return Err(failed(Interruption::Protocol(violation)));
                    }
                    Err(Ended::Broken(broken)) => {
                        tracing::debug!(
                            call_id = %self.call.call_id(),
                            "re-attaching to a call whose stream broke: {broken}"
                        );
                        self.open = None;
                    }
                }
            }
            self.failures = self.failures.saturating_add(1);
            match re_attach(
                &self.gateway,
                &self.call,
                self.failures,
                (self.following, self.trace.as_ref()),
            )
            .await
            {
                Ok(attachment) => {
                    self.streams = self.streams.saturating_add(1);
                    self.open = Some(attachment);
                }
                Err(Retry::Again) => {}
                Err(Retry::Never(interruption)) => return Err(failed(interruption)),
            }
        }
    }
}

/// What a caller gave to observe the progress of a call it starts later: nothing, or a function that is
/// handed every report.
#[derive(Default)]
pub struct ProgressObserver(Option<Box<dyn FnMut(ProgressReport) + Send>>);

impl fmt::Debug for ProgressObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProgressObserver")
    }
}

impl ProgressObserver {
    pub fn new(observe: impl FnMut(ProgressReport) + Send + 'static) -> Self {
        Self(Some(Box::new(observe)))
    }

    /// The function a wait is handed: it passes every report on to the function given, if one was.
    pub fn observer(&mut self) -> impl FnMut(ProgressReport) + '_ {
        move |report| {
            if let Some(observe) = self.0.as_mut() {
                observe(report);
            }
        }
    }
}

/// One branch of a Broadcast: the group that served it and how it ended.
#[derive(Debug, PartialEq, Eq)]
pub struct BranchResult {
    group: String,
    completion: Completion,
}

impl BranchResult {
    #[cfg(test)]
    pub(crate) fn new(group: &str, completion: Completion) -> Self {
        Self {
            group: group.to_owned(),
            completion,
        }
    }

    fn of(frame: &WireBranch) -> Result<Self, ProtocolViolation> {
        if frame.outcome.is_none() {
            return Err(ProtocolViolation::BranchWithoutOutcome {
                group: frame.group.clone(),
            });
        }
        Ok(Self {
            group: frame.group.clone(),
            completion: Completion::of_final(Final {
                outcome: frame.outcome.clone(),
                payload: frame.payload.clone(),
                branches: Vec::new(),
            }),
        })
    }

    /// The group of Responders that served the branch.
    pub fn group(&self) -> &str {
        &self.group
    }

    /// How the branch ended, which reads as the end of a call of one Responder.
    pub fn completion(&self) -> &Completion {
        &self.completion
    }

    pub fn into_completion(self) -> Completion {
        self.completion
    }
}

/// How a Broadcast ended: the outcome of the call, and every branch the decision lists, in the order of the
/// dispatch. A call that ended without a decision of Ostrel has no branch.
#[derive(Debug, PartialEq, Eq)]
pub struct Collected {
    outcome: Completion,
    branches: Vec<BranchResult>,
}

impl Collected {
    #[cfg(test)]
    pub(crate) fn new(outcome: Completion, branches: Vec<BranchResult>) -> Self {
        Self { outcome, branches }
    }

    pub(crate) fn of_outcome(outcome: Completion) -> Self {
        Self {
            outcome,
            branches: Vec::new(),
        }
    }

    /// How the call as a whole ended, which carries the response the collect rule chose.
    pub fn outcome(&self) -> &Completion {
        &self.outcome
    }

    pub fn branches(&self) -> &[BranchResult] {
        &self.branches
    }

    pub fn into_parts(self) -> (Completion, Vec<BranchResult>) {
        (self.outcome, self.branches)
    }
}

/// A Broadcast Ostrel accepted. Branches come as their frames arrive; the decided call comes last, from the
/// final frame, which lists every branch. Waiting re-attaches through whatever breaks, as for any call.
pub struct BroadcastHandle {
    waiting: Waiting,
    received: Vec<WireBranch>,
    /// The branches the final frame lists that no frame of the stream carried, yielded once it is read.
    unyielded: VecDeque<WireBranch>,
    /// The groups the stream numbered `stream` has carried.
    carried: (u32, Vec<String>),
    ended: Option<Collected>,
}

impl fmt::Debug for BroadcastHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BroadcastHandle")
            .field("call", &self.waiting.call)
            .finish_non_exhaustive()
    }
}

impl BroadcastHandle {
    /// The call a re-attach names and a cancel selects.
    pub fn call_id(&self) -> CallId {
        self.waiting.call.call_id()
    }

    /// When the call ends whatever happens, which bounds every re-attach of it.
    pub fn deadline(&self) -> SystemTime {
        self.waiting.call.deadline()
    }

    /// Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards.
    pub async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        cancel(&self.waiting.gateway, &self.waiting.call, reason).await
    }

    /// The next branch to end, or nothing once the call is decided or cannot be followed any further.
    pub async fn next_branch(&mut self) -> Option<BranchResult> {
        self.next_branch_reporting(|_report| {}).await
    }

    /// [`BroadcastHandle::next_branch`], handing `observe` every report the call makes while it waits, as
    /// [`CallHandle::result_reporting`] does. A branch a re-attached stream repeats, because the node sends
    /// every branch to every new stream from the start, is yielded once.
    pub async fn next_branch_reporting(
        &mut self,
        mut observe: impl FnMut(ProgressReport),
    ) -> Option<BranchResult> {
        loop {
            if let Some(frame) = self.unyielded.pop_front() {
                return BranchResult::of(&frame).ok();
            }
            if self.ended.is_some() {
                return None;
            }
            match self.waiting.next(&mut observe).await {
                Ok(Followed::Branch(frame)) => {
                    if self.carried.0 != self.waiting.streams {
                        self.carried = (self.waiting.streams, Vec::new());
                    }
                    let repeated_on_stream = self.carried.1.contains(&frame.group);
                    match self.received.iter().find(|seen| seen.group == frame.group) {
                        Some(_seen) if repeated_on_stream => {
                            self.ended = Some(self.violated(ProtocolViolation::BranchRepeated {
                                group: frame.group,
                            }));
                        }
                        Some(seen) if *seen != frame => {
                            self.ended =
                                Some(self.violated(ProtocolViolation::BranchChanged {
                                    group: frame.group,
                                }));
                        }
                        Some(_same) => self.carried.1.push(frame.group),
                        None => match BranchResult::of(&frame) {
                            Ok(result) => {
                                self.carried.1.push(frame.group.clone());
                                self.received.push(frame);
                                return Some(result);
                            }
                            Err(violation) => self.ended = Some(self.violated(violation)),
                        },
                    }
                }
                Ok(Followed::Decided(outcome, listed)) => {
                    match decided(&self.received, outcome, &listed) {
                        Ok(collected) => {
                            self.unyielded = listed
                                .into_iter()
                                .filter(|entry| {
                                    !self.received.iter().any(|seen| seen.group == entry.group)
                                })
                                .collect();
                            self.ended = Some(collected);
                        }
                        Err(violation) => self.ended = Some(self.violated(violation)),
                    }
                }
                Err(outcome) => self.ended = Some(self.ended_as(outcome)),
            }
        }
    }

    /// The branches as a stream, handing the reports of the call to `progress` while it waits. The stream ends
    /// once the call is decided or cannot be followed, and [`BranchStream::collect`] then answers how it ended.
    pub fn into_stream(self, progress: ProgressObserver) -> BranchStream {
        BranchStream {
            call: self.call_id(),
            state: Reading::Idle(Box::new(Reader {
                handle: self,
                progress,
            })),
        }
    }

    /// The call ended by a violation, which leaves the caller the branches received: nothing it was sent is lost.
    fn violated(&self, violation: ProtocolViolation) -> Collected {
        self.ended_as(failed(Interruption::Protocol(violation)))
    }

    /// The call ended as `outcome` without a decision of Ostrel, with the branches received so far.
    fn ended_as(&self, outcome: Completion) -> Collected {
        Collected {
            outcome,
            branches: self
                .received
                .iter()
                .filter_map(|frame| BranchResult::of(frame).ok())
                .collect(),
        }
    }

    /// How the call ended, with every branch of it, from the final frame.
    pub async fn collect(self) -> Collected {
        self.collect_reporting(|_report| {}).await
    }

    /// [`BroadcastHandle::collect`], handing `observe` every report the call makes while it waits.
    pub async fn collect_reporting(mut self, mut observe: impl FnMut(ProgressReport)) -> Collected {
        loop {
            if let Some(collected) = self.ended.take() {
                return collected;
            }
            drop(self.next_branch_reporting(&mut observe).await);
        }
    }
}

/// The branches of a Broadcast as a stream. A branch a re-attached stream repeats is yielded once, and the
/// stream ends when the call is decided or cannot be followed.
pub struct BranchStream {
    call: CallId,
    state: Reading,
}

struct Reader {
    handle: BroadcastHandle,
    progress: ProgressObserver,
}

type PendingRead = Pin<Box<dyn Future<Output = (Box<Reader>, Option<BranchResult>)> + Send>>;

enum Reading {
    Idle(Box<Reader>),
    Waiting(PendingRead),
}

impl Reading {
    /// What a stream holds while it moves its state out to act on it: a read that never completes, which a
    /// panic in between can leave behind.
    fn parked() -> Self {
        Self::Waiting(Box::pin(std::future::pending()))
    }
}

impl fmt::Debug for BranchStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BranchStream")
            .field("call", &self.call)
            .finish_non_exhaustive()
    }
}

impl BranchStream {
    /// The call a re-attach names and a cancel selects.
    pub fn call_id(&self) -> CallId {
        self.call
    }

    /// How the call ended, with every branch received or listed, waiting for the decision if the stream was
    /// not read to its end.
    pub async fn collect(mut self) -> Collected {
        let reader = match std::mem::replace(&mut self.state, Reading::parked()) {
            Reading::Idle(reader) => reader,
            Reading::Waiting(reading) => reading.await.0,
        };
        let Reader {
            handle,
            mut progress,
        } = *reader;
        handle.collect_reporting(progress.observer()).await
    }
}

impl Stream for BranchStream {
    type Item = BranchResult;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match std::mem::replace(&mut self.state, Reading::parked()) {
                Reading::Idle(reader) => {
                    self.state = Reading::Waiting(Box::pin(read_one(reader)));
                }
                Reading::Waiting(mut reading) => match reading.as_mut().poll(cx) {
                    Poll::Pending => {
                        self.state = Reading::Waiting(reading);
                        return Poll::Pending;
                    }
                    Poll::Ready((reader, branch)) => {
                        self.state = Reading::Idle(reader);
                        return Poll::Ready(branch);
                    }
                },
            }
        }
    }
}

async fn read_one(mut reader: Box<Reader>) -> (Box<Reader>, Option<BranchResult>) {
    let branch = reader
        .handle
        .next_branch_reporting(reader.progress.observer())
        .await;
    (reader, branch)
}

/// The call decided as `outcome` with the branches `listed`, if the frames of its stream were among them. A
/// final frame that lists no branch decides the call alone, and the branches received are all it has.
pub(crate) fn decided(
    received: &[WireBranch],
    outcome: Completion,
    listed: &[WireBranch],
) -> Result<Collected, ProtocolViolation> {
    let carried = if listed.is_empty() { received } else { listed };
    for frame in received.iter().filter(|_| !listed.is_empty()) {
        match listed.iter().find(|entry| entry.group == frame.group) {
            None => {
                return Err(ProtocolViolation::BranchNotInFinal {
                    group: frame.group.clone(),
                });
            }
            Some(entry) if entry != frame => {
                return Err(ProtocolViolation::BranchDiffersFromFinal {
                    group: frame.group.clone(),
                });
            }
            Some(_same) => {}
        }
    }
    let branches = carried
        .iter()
        .map(BranchResult::of)
        .collect::<Result<_, _>>()?;
    Ok(Collected { outcome, branches })
}

/// Opens a new stream on the call after `failures` of them have broken, having waited the window the backoff
/// drew. Nothing is ever submitted again: a re-attach names the call Ostrel accepted.
async fn re_attach(
    gateway: &Gateway,
    call: &AcceptedCall,
    failures: u32,
    (following, trace): (Following, Option<&TraceContext>),
) -> Result<Attachment, Retry> {
    let left = left_of(gateway, call)?;
    let drawn = NonZeroU32::new(failures)
        .map_or(Duration::ZERO, |failures| gateway.backoff().after(failures))
        .min(left);
    let time = gateway.time();
    time.sleep(waits::REATTACH_BACKOFF, drawn).await;
    let left = left_of(gateway, call)?;
    let header = AttachHeader {
        call_id: call.call_id().to_string(),
        timeout: prost_types::Duration::try_from(left).ok(),
        trace: trace.cloned(),
        on_behalf_of: String::new(),
        expected_op: String::new(),
    };
    let attempt = async {
        match gateway.hold_token().await {
            Err(failed) => Ok(Err(failed)),
            Ok(()) => {
                gateway
                    .timed(
                        waits::REATTACH_ATTEMPT,
                        gateway.bounds().attempt,
                        gateway.attach(header, following),
                    )
                    .await
            }
        }
    };
    match time.timeout(waits::REATTACH_DEADLINE, left, attempt).await {
        Err(_elapsed) => Err(Retry::Never(Interruption::DeadlinePassed)),
        Ok(Err(_unanswered)) => {
            tracing::debug!(
                call_id = %call.call_id(),
                "a re-attach nobody answered is given up and tried again on a new connection"
            );
            Err(Retry::Again)
        }
        Ok(Ok(Ok(stream))) => Ok(Attachment {
            stream,
            accepted: false,
        }),
        Ok(Ok(Err(failed))) => Err(retry_of(failed)),
    }
}

/// What is left of the call's deadline, in whole microseconds: the unit of every time on the wire, so a node
/// refuses a finer attach timeout as `INVALID_ARGUMENT`.
fn left_of(gateway: &Gateway, call: &AcceptedCall) -> Result<Duration, Retry> {
    remaining(call.deadline(), &gateway.now())
        .and_then(whole_microseconds)
        .ok_or(Retry::Never(Interruption::DeadlinePassed))
}

/// `left` without its sub-microsecond digits, or nothing if less than a microsecond is left.
pub(crate) fn whole_microseconds(left: Duration) -> Option<Duration> {
    u64::try_from(left.as_micros())
        .ok()
        .filter(|micros| *micros > 0)
        .map(Duration::from_micros)
}

/// Whether a re-attach that did not open a stream is worth another one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    Again,
    Never(Interruption),
}

/// Whether a re-attach the gateway did not answer is worth another one: only a status a later attempt may
/// pass is, and every other refusal reaches the caller as the interruption it is.
pub(crate) fn retry_of(failed: RpcFailed) -> Retry {
    match failed {
        RpcFailed::NoNodeAnswered => {
            tracing::debug!(
                "a re-attach no node answered within the bound of an attempt is tried again"
            );
            Retry::Again
        }
        RpcFailed::Unwritten { message } => {
            tracing::debug!("a re-attach no node received is tried again: {message}");
            Retry::Again
        }
        RpcFailed::Refused { code, message } if code.is_transient() => {
            tracing::debug!("a re-attach the gateway refused {code:?} is tried again: {message}");
            Retry::Again
        }
        RpcFailed::Refused { code, message } => Retry::Never(Interruption::Reattach {
            cause: StreamBroken::Rpc { code, message },
        }),
        RpcFailed::NoToken(cause) => Retry::Never(Interruption::AttachUnauthenticated { cause }),
        RpcFailed::Violated(violation) => Retry::Never(Interruption::Protocol(violation)),
    }
}

/// Reads one stream of the call to its end. An `Attach` stream carries an `Accepted` of its own first; a
/// second one on the same stream is the gateway accepting one call twice, and one of another call is a
/// result this caller must never read.
async fn follow(
    attachment: &mut Attachment,
    call: CallId,
    deliver: &mut impl FnMut(ProgressReport),
) -> Result<Followed, Ended> {
    loop {
        match attachment.stream.read().await? {
            Read::Progress(report) => deliver(report),
            Read::Accepted(_) if attachment.accepted => {
                return Err(Ended::Violated(ProtocolViolation::AcceptedTwice));
            }
            Read::Accepted(accepted) if accepted.call_id() != call => {
                return Err(Ended::Violated(ProtocolViolation::AttachedAnotherCall {
                    call_id: accepted.call_id().to_string(),
                }));
            }
            Read::Accepted(_first) => attachment.accepted = true,
            Read::Branch(branch) => return Ok(Followed::Branch(branch)),
            Read::Completed(completion) => return Ok(Followed::Decided(completion, Vec::new())),
            Read::Decided(completion, branches) => {
                return Ok(Followed::Decided(completion, branches));
            }
        }
    }
}

fn failed(interruption: Interruption) -> Completion {
    Completion::Failed(Failure::interrupted(interruption))
}

#[cfg(test)]
#[path = "handle_test.rs"]
mod handle_test;
