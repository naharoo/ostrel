//! The Backend steps a Session has in flight, and the work that waits for a step to end.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use ostrel_core::attachments::{CallWatch, Woken};
use ostrel_core::call_log::CallLogContext;
use ostrel_core::call_use_cases::WatchCall;
use ostrel_core::responders::{
    AskedHeartbeat, AttemptHeartbeat, AttemptState, BackendError, BegunClaim, BegunHeartbeat,
    Claimed, Invocation, InvocationStream, InvocationTypes, LeaseState, NotDelivered,
    RegistrationError, ReportedResult, ResultRefused, StreamUnreadable, place_of,
};
use ostrel_core::stream_items::ItemJudge;
use ostrel_core::stream_reader::{ChannelReader, CreditForwarder, STREAM_POLL_INTERVAL};
use ostrel_core::stream_seal::ChannelPlace;
use ostrel_core::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, TraceContext};
use tokio::task::{JoinError, JoinSet};
use tracing::Instrument as _;

use crate::gateway::GatewayService;
use crate::gateway::session::use_cases::{
    Answer, DeclareInvocationStream, DeclareInvocationTypes, OpenInvocation, Session,
};
use crate::gateway::status::ProtocolViolation;
use ostrel_core::stream_forward::{Cause, Passed, StreamForward};
use ostrel_core::waits::{Sleeping, Wait, Waits};

/// The most steps one Session has in flight at once, with the reports and heartbeats that wait for one to end. At
/// the bound the conversation reads no frame, so a Responder that sends faster than the Backend answers waits on
/// the transport's flow control.
pub(crate) const STEPS_IN_FLIGHT: usize = 16;

/// The most steps of stream frames one Session has in flight at once, beside [`STEPS_IN_FLIGHT`]: a slow stream
/// holds at most these, and never a slot a result, a claim or a heartbeat needs.
pub(crate) const STREAM_STEPS_IN_FLIGHT: usize = 4;

/// The most frames of one attempt's stream that wait at the Session for a step ahead of them to end. At the bound
/// the Session reads no further frame.
pub(crate) const STREAM_FRAMES_PARKED: usize = 32;

/// The most bytes of the items of its Responder a Session holds parked, for a step ahead of them to end, before it
/// reads no further frame. Once an item is judged it is no larger than the op's `max_item_bytes`, and this is
/// 32 frames of a quarter of a MiB; chosen, not measured.
pub(crate) const PARKED_BYTES_PER_SESSION: usize = 8 * 1024 * 1024;

/// The most attempts whose trace a Session keeps for its log lines at once: past it the oldest is dropped, and
/// its later lines carry no trace.
pub(crate) const SENT_TRACES_KEPT: usize = 1024;

/// Which claims the Session may begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claims {
    /// Every claim that is wanted.
    Any,
    /// None: the Session is ending, and writes what is in flight.
    None,
    /// None, but the streams the Session holds are forwarded: the node drains and gives them their grace.
    Draining,
}

/// What a step that ended hands back to the conversation, which books it in the Session and writes its frames.
pub(crate) enum Done {
    Claim(BegunClaim, Result<Claimed, BackendError>),
    Report(AttemptRef, Result<(), ResultRefused>),
    Heartbeat(BegunHeartbeat, AskedHeartbeat),
    /// A claimed invocation the node opened beside the Session's loop, or could not: the registration it was
    /// claimed through and the attempt, which are the Session's to book whatever came of it.
    Delivery(RegId, AttemptRef, Delivery),
    /// An item or an end marker a stream frame appended, or the entry the channel refused.
    StreamAppend(AttemptRef, Counted, Result<(), WriteRefused>),
    /// A credit grant of a stream, with the grants it kept the total of.
    StreamGrant(AttemptRef, ChannelGrants, Result<(), WriteRefused>),
    /// A pass over the channels of a stream: what the caller wrote and granted, and the forward the pass was
    /// begun with, which goes back to the stream the Session still holds.
    StreamPass(AttemptRef, Option<StreamForward>, Passed),
}

/// What the node made of a claimed invocation it was to deliver.
pub(crate) enum Delivery {
    /// Opened, with the types and the streams it declares, and ready to be written.
    Ready(Box<Ready>),
    /// Its payloads cannot be opened, or its attempt is not the Backend's any more.
    Unopened(NotDelivered),
    /// Its streams cannot be read.
    Unread(StreamUnreadable),
}

/// A claimed invocation ready to be written to its Responder.
pub(crate) struct Ready {
    pub(crate) claimed: Invocation,
    pub(crate) types: InvocationTypes,
    pub(crate) stream: Option<InvocationStream>,
    pub(crate) start: Option<StreamStart>,
}

/// Opens a claimed invocation and reads what the Responder is told with it, as the first of a step that waits for
/// what the node must wait for (a key its provider cannot give yet) and holds nothing of the Session while it does.
async fn prepare(
    open: OpenInvocation,
    types: DeclareInvocationTypes,
    streams: DeclareInvocationStream,
    watch: WatchCall,
    waits: Waits,
    claimed: Invocation,
) -> Delivery {
    let opened = match open(claimed).await {
        Ok(opened) => opened,
        Err(undeliverable) => return Delivery::Unopened(undeliverable),
    };
    let declared = types(opened.op.clone(), opened.revision).await;
    let stream = match streams(opened.clone()).await {
        Ok(stream) => stream,
        Err(unreadable) => return Delivery::Unread(unreadable),
    };
    let start = match &stream {
        Some(stream) => Some(stream_start(&watch, &waits, &opened, stream).await),
        None => None,
    };
    Delivery::Ready(Box::new(Ready {
        claimed: opened,
        types: declared,
        stream,
        start,
    }))
}

/// What forwarding the channels of a stream needs, with the watch of its call open before the invocation is sent so
/// that no activity after it is missed.
async fn stream_start(
    watch: &WatchCall,
    waits: &Waits,
    claimed: &Invocation,
    stream: &InvocationStream,
) -> StreamStart {
    let call_id = claimed.attempt_ref.call_id;
    let instance = format!("{call_id}/responder");
    let watch = watch(call_id).await;
    let watch = match &waits.call_watch {
        Some(call_watch) => watch.marked_while_subscribed(|| call_watch.for_instance(&instance)),
        None => watch,
    };
    StreamStart {
        op: claimed.op.clone(),
        place: place_of(claimed),
        judge: stream.down_judge.clone(),
        up_from: if stream.first_item.is_some() { 2 } else { 1 },
        down_told: (
            u64::from(stream.initial_credits),
            stream.initial_credit_bytes,
        ),
        max_item_bytes: stream.max_item_bytes,
        watch,
        wait: waits.stream_poll.for_instance(&instance),
    }
}

/// The op of the stream an appended item belongs to, which is counted once the item is taken; an end marker is
/// no item.
pub(crate) type Counted = Option<OpId>;

/// What woke the loop of a Session in flight: a step ended, or the channels of a stream need a pass.
pub(crate) enum Event {
    Ended(Ended),
    StreamWoke(AttemptRef, Cause),
}

/// What a step that ended came to: it is handed back, or the task that ran it failed.
pub(crate) type Ended = Result<Done, JoinError>;

/// A frame of the responder read and not yet begun as a step.
enum Parked {
    Report(AttemptRef, ReportedResult),
    Heartbeat(Vec<AttemptHeartbeat>),
    StreamItem {
        attempt: AttemptRef,
        op: OpId,
        channel: ChannelWriter,
        seq: u64,
        payload: Vec<u8>,
    },
    StreamHalfClose {
        attempt: AttemptRef,
        place: ChannelPlace,
        seq: u64,
    },
    StreamGrant {
        attempt: AttemptRef,
        items: u32,
        bytes: u64,
    },
}

impl Parked {
    /// The attempt of a frame of a stream, none for a report or a heartbeat.
    fn stream_attempt(&self) -> Option<&AttemptRef> {
        match self {
            Self::StreamItem { attempt, .. }
            | Self::StreamHalfClose { attempt, .. }
            | Self::StreamGrant { attempt, .. } => Some(attempt),
            Self::Report(..) | Self::Heartbeat(_) => None,
        }
    }
}

/// The directions of a stream a Session holds for an attempt, and the grants it keeps of the channel it grants.
struct StreamOfAttempt {
    writes_down: bool,
    reads_up: bool,
    /// The grants of the `up` channel, none while a grant step holds them.
    up: Option<ChannelGrants>,
    /// The last grant of credits the Backend did not take: the Responder may wait for credit it was never given,
    /// so the next poll of the stream grants the total again.
    grant: GrantState,
    op: OpId,
    /// What the items of both channels are sealed and opened under.
    place: ChannelPlace,
    /// Writes the items the Responder sends; it stays, so that an item sent again is appended as it was sealed.
    items_down: ChannelWriter,
    /// Judges the items the Responder sends; none where the node was not told how to.
    judge: Option<ItemJudge>,
    /// The call was ended for what an item did: the frames the Responder still sends for it are dropped.
    violated: bool,
    forwarding: Forwarding,
    /// Set once the attempt was told to stop: the stream takes and forwards nothing more.
    ended: Option<StreamEnding>,
    /// The Backend did not take the interruption of the call for a gap in a channel: it is asked again at each
    /// claim tick until it does, whatever else the stream has ended for.
    gap_interrupt: GapInterrupt,
}

/// Whether the Backend took the last credits of a stream's `up` channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrantState {
    Settled,
    /// Refused: the total is granted again at the next poll.
    Refused,
}

/// Whether the Backend took the request to end the call for a gap in a channel of its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GapInterrupt {
    /// Asked and taken, or no gap was found.
    Settled,
    /// Asked and not taken: it is asked again.
    Owed,
}

/// How far the end of a stream has come.
enum StreamEnding {
    /// It ended for this reason and its `StreamEnd` waits for the steps of the stream that are in flight.
    Waiting(String),
    /// Its `StreamEnd` was handed to the loop.
    Told,
}

/// What the Session needs to forward the channels of a stream to its Responder between its passes.
struct Forwarding {
    /// None while a pass holds it.
    forward: Option<StreamForward>,
    watch: CallWatch,
    wait: Wait,
    /// The sleep that makes the next pass due, armed while the stream polls.
    poll: Option<Sleeping>,
    /// A pass is wanted, for the cause that woke it.
    due: Option<Cause>,
}

impl Forwarding {
    fn is_due(&self) -> bool {
        self.due.is_some() && self.forward.is_some()
    }

    fn note(&mut self, cause: Cause) {
        self.due = Some(self.due.map_or(cause, |due| due.merged(cause)));
    }

    /// The forward comes back from a pass, and the poll is armed again while the stream polls.
    fn restore(&mut self, forward: Option<StreamForward>) {
        self.poll = forward
            .as_ref()
            .filter(|forward| forward.polls())
            .map(|_forward| self.wait.sleep(STREAM_POLL_INTERVAL));
        self.forward = forward;
    }

    /// Whether the watch announced stream activity or the poll came due, which is taken by saying it.
    fn poll_wake(&mut self, context: &mut std::task::Context<'_>) -> std::task::Poll<Cause> {
        use std::future::Future as _;
        use std::task::Poll;
        if let Some(poll) = self.poll.as_mut()
            && poll.as_mut().poll(context).is_ready()
        {
            self.poll = None;
            return Poll::Ready(Cause::Due);
        }
        loop {
            let mut woken = std::pin::pin!(self.watch.woken());
            match woken.as_mut().poll(context) {
                Poll::Ready(Woken::Stream) => return Poll::Ready(Cause::Woken),
                Poll::Ready(Woken::Call) => {}
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// What a Session needs to forward the channels of the stream of an attempt it delivered.
pub(crate) struct StreamStart {
    /// The seq the reader of `up` starts at: 2 where the invocation carried item 1.
    pub(crate) op: OpId,
    /// What the items of both channels are sealed and opened under.
    pub(crate) place: ChannelPlace,
    pub(crate) judge: Option<ItemJudge>,
    pub(crate) up_from: u64,
    /// What the Responder was told of the grant of `down` to begin with, in items and in bytes.
    pub(crate) down_told: (u64, u64),
    /// The largest item the Responder may send, which the node reads its grant for while fewer bytes are left.
    pub(crate) max_item_bytes: u64,
    pub(crate) watch: CallWatch,
    pub(crate) wait: Wait,
}

/// The steps of one Session and the work that waits for them: a claim per registration, a recording per attempt
/// and one heartbeat at a time are in flight. A heartbeat step the Backend has not answered when the next
/// heartbeat is due is given up, so one lost answer never stops the renewals of the Session. A report or a heartbeat that must wait for a step ahead of it
/// (an earlier report or heartbeat that names one of its attempts) is kept in the order it was read, so the
/// frames of one attempt are handled in the order they were sent.
#[derive(Default)]
pub(crate) struct Flight {
    steps: JoinSet<Done>,
    claiming: BTreeSet<RegId>,
    wanted: BTreeSet<RegId>,
    recording: Vec<AttemptRef>,
    heartbeating: Option<Vec<AttemptRef>>,
    /// The attempts whose invocations the node is opening for delivery, one entry for each: they wait for what
    /// the node waits for and never for a slot of the Session, which they would otherwise take for as long as a
    /// key is awaited. A responder's credits bound them.
    opening: Vec<(RegId, AttemptRef)>,
    /// Stops that arrived for an attempt while its invocation was being opened, each told once the invocation
    /// is written, so that the Responder never hears of the stop of an invocation it has not been sent.
    stops_while_opening: HashSet<AttemptRef>,
    parked: VecDeque<Parked>,
    /// The streams of the attempts the Session claimed and has read no result of.
    streams: HashMap<AttemptRef, StreamOfAttempt>,
    /// The attempts whose stream steps are in flight, one entry for each.
    streaming: Vec<AttemptRef>,
    /// The attempts with a pass over their channels in flight, one entry for each.
    passing: Vec<AttemptRef>,
    /// Stops of attempts the Session did not hold, each with the registrations whose claims were in flight when it
    /// arrived: the attempt can only come from one of those.
    kept_stops: Vec<(AttemptRef, BTreeSet<RegId>)>,
    /// The `traceparent` each invocation the Session sent carried, with the order it was kept in, until the
    /// Session learns the attempt is over: the lines about the attempt are logged under it. At most
    /// [`SENT_TRACES_KEPT`].
    sent: HashMap<AttemptRef, (u64, String)>,
    /// The attempts of `sent` by the order they were kept in, oldest first.
    sent_order: BTreeMap<u64, AttemptRef>,
    kept_so_far: u64,
}

impl Flight {
    /// Keeps the trace context of the invocation sent for `attempt`.
    pub(crate) fn keep_sent(&mut self, attempt: AttemptRef, trace: TraceContext) {
        self.forget_sent(&attempt);
        while self.sent.len() >= SENT_TRACES_KEPT {
            let Some((_oldest, dropped)) = self.sent_order.pop_first() else {
                break;
            };
            self.sent.remove(&dropped);
        }
        self.kept_so_far += 1;
        self.sent_order.insert(self.kept_so_far, attempt.clone());
        self.sent
            .insert(attempt, (self.kept_so_far, trace.traceparent));
    }

    /// Forgets the trace of `attempt`, which the Session learned is over.
    pub(crate) fn forget_sent(&mut self, attempt: &AttemptRef) {
        if let Some((order, _traceparent)) = self.sent.remove(attempt) {
            self.sent_order.remove(&order);
        }
    }

    /// What the lines about `attempt` carry: its call and number, and the trace and span of the invocation sent for
    /// it where the Session sent one.
    pub(crate) fn log_context(&self, attempt: &AttemptRef) -> CallLogContext {
        let context = CallLogContext::of(attempt.call_id).attempt(attempt.attempt);
        match self.sent.get(attempt) {
            Some((_order, traceparent)) => context.attempt_trace(&TraceContext {
                traceparent: traceparent.clone(),
                ..TraceContext::default()
            }),
            None => context,
        }
    }

    /// Whether the Session may read another frame: the steps of results, claims and heartbeats that are in flight
    /// and wait are below their bound, and no stream has as many frames waiting as it may.
    pub(crate) fn has_room(&self) -> bool {
        let waiting = self
            .parked
            .iter()
            .filter(|parked| parked.stream_attempt().is_none())
            .count();
        self.plain_steps() + waiting < STEPS_IN_FLIGHT
            && !self.a_stream_is_full()
            && self.parked_bytes() < PARKED_BYTES_PER_SESSION
    }

    /// The steps in flight that are not steps of a stream, which are what `STEPS_IN_FLIGHT` bounds.
    fn plain_steps(&self) -> usize {
        self.steps.len() - self.streaming.len() - self.passing.len() - self.opening.len()
    }

    /// The bytes of the items that wait at the Session for a step ahead of them to end.
    fn parked_bytes(&self) -> usize {
        self.parked
            .iter()
            .map(|parked| match parked {
                Parked::StreamItem { payload, .. } => payload.len(),
                Parked::Report(..)
                | Parked::Heartbeat(_)
                | Parked::StreamHalfClose { .. }
                | Parked::StreamGrant { .. } => 0,
            })
            .sum()
    }

    /// Whether the frames of some stream that wait for a step ahead of them are as many as may wait.
    fn a_stream_is_full(&self) -> bool {
        let mut waiting: HashMap<&AttemptRef, usize> = HashMap::new();
        for attempt in self.parked.iter().filter_map(Parked::stream_attempt) {
            let count = waiting.entry(attempt).or_default();
            *count += 1;
            if *count >= STREAM_FRAMES_PARKED {
                return true;
            }
        }
        false
    }

    /// Whether another step that is not a step of a stream may begin now.
    fn has_room_for_a_step(&self) -> bool {
        self.plain_steps() < STEPS_IN_FLIGHT
    }

    /// Whether another step of a stream may begin now.
    fn has_room_for_a_stream_step(&self) -> bool {
        self.streaming.len() + self.passing.len() < STREAM_STEPS_IN_FLIGHT
    }

    /// Whether nothing is in flight and nothing waits for a step: what a drain waits for.
    pub(crate) fn is_idle(&self) -> bool {
        self.steps.is_empty() && self.parked.is_empty()
    }

    pub(crate) fn is_claiming(&self, reg_id: &RegId) -> bool {
        self.claiming.contains(reg_id)
    }

    /// Whether the answer of some claim is yet to be booked.
    pub(crate) fn has_a_claim_in_flight(&self) -> bool {
        !self.claiming.is_empty()
    }

    /// Whether the registration is to claim as soon as it can: a claim of it is owed.
    pub(crate) fn is_wanted(&self, reg_id: &RegId) -> bool {
        self.wanted.contains(reg_id)
    }

    /// The registration is to claim as soon as it has no claim in flight and the Session has room for one. A
    /// registration wanted again while its claim is in flight is claimed for once more, not once for each time.
    pub(crate) fn want(&mut self, reg_id: RegId) {
        self.wanted.insert(reg_id);
    }

    /// Like [`want`](Self::want), when `wanted`.
    pub(crate) fn want_if(&mut self, wanted: bool, reg_id: RegId) {
        if wanted {
            self.want(reg_id);
        }
    }

    pub(crate) fn want_all(&mut self, reg_ids: impl IntoIterator<Item = RegId>) {
        self.wanted.extend(reg_ids);
    }

    /// The registration is not wanted any more: it is given up.
    pub(crate) fn forget(&mut self, reg_id: &RegId) {
        self.wanted.remove(reg_id);
    }

    /// The attempt has a stream whose frames the Session takes: from its claim until the Session reads its result.
    pub(crate) fn open_stream(
        &mut self,
        attempt: AttemptRef,
        pattern: ExchangePattern,
        start: StreamStart,
    ) {
        let (reads_up, writes_down) = match pattern {
            ExchangePattern::RequestStream => (false, true),
            ExchangePattern::StreamRequest => (true, false),
            ExchangePattern::Channel => (true, true),
            ExchangePattern::Unspecified | ExchangePattern::RequestResponse => return,
        };
        let up = reads_up.then(|| ChannelGrants::up(attempt.call_id));
        let StreamStart {
            op,
            place,
            judge,
            up_from,
            down_told: (items, bytes),
            max_item_bytes,
            watch,
            wait,
        } = start;
        let forward = StreamForward::new(
            reads_up.then(|| ChannelReader::up(place.clone(), up_from)),
            writes_down.then(|| {
                CreditForwarder::down(attempt.call_id, items, bytes).with_item_bound(max_item_bytes)
            }),
        );
        self.streams.insert(
            attempt,
            StreamOfAttempt {
                writes_down,
                reads_up,
                up,
                grant: GrantState::Settled,
                op,
                items_down: ChannelWriter::down(place.clone()),
                place,
                judge,
                violated: false,
                forwarding: Forwarding {
                    forward: Some(forward),
                    watch,
                    wait,
                    poll: None,
                    due: Some(Cause::Woken),
                },
                ended: None,
                gap_interrupt: GapInterrupt::Settled,
            },
        );
    }

    /// An item the responder sends the caller of the attempt, which waits for its turn behind what was read
    /// before it and names the same attempt.
    pub(crate) fn park_stream_item(
        &mut self,
        attempt: AttemptRef,
        seq: u64,
        payload: Vec<u8>,
    ) -> Result<Option<Outcome>, ProtocolViolation> {
        self.served(&attempt, |stream| stream.writes_down)?;
        if self.is_ended(&attempt) {
            return Ok(None);
        }
        let Some(stream) = self.streams.get_mut(&attempt) else {
            return Err(ProtocolViolation::NotAStreamOfTheSession);
        };
        if let Some(judge) = &mut stream.judge
            && let Err(violation) = judge.judge(&payload)
        {
            stream.violated = true;
            return Ok(Some(judge.outcome(&violation)));
        }
        let op = stream.op.clone();
        let channel = stream.items_down.clone();
        self.parked.push_back(Parked::StreamItem {
            attempt,
            op,
            channel,
            seq,
            payload,
        });
        Ok(None)
    }

    pub(crate) fn park_stream_half_close(
        &mut self,
        attempt: AttemptRef,
        seq: u64,
    ) -> Result<(), ProtocolViolation> {
        self.served(&attempt, |stream| stream.writes_down)?;
        if self.is_ended(&attempt) {
            return Ok(());
        }
        let Some(stream) = self.streams.get(&attempt) else {
            return Err(ProtocolViolation::NotAStreamOfTheSession);
        };
        let place = stream.place.clone();
        self.parked.push_back(Parked::StreamHalfClose {
            attempt,
            place,
            seq,
        });
        Ok(())
    }

    pub(crate) fn park_stream_credits(
        &mut self,
        attempt: AttemptRef,
        items: u32,
        bytes: u64,
    ) -> Result<(), ProtocolViolation> {
        self.served(&attempt, |stream| stream.reads_up)?;
        if self.is_ended(&attempt) {
            return Ok(());
        }
        self.parked.push_back(Parked::StreamGrant {
            attempt,
            items,
            bytes,
        });
        Ok(())
    }

    /// Whether the attempt's stream ended: what its Responder still sends is of no use and is dropped, as no
    /// channel takes an entry once its call has ended.
    fn is_ended(&self, attempt: &AttemptRef) -> bool {
        self.streams
            .get(attempt)
            .is_some_and(|stream| stream.ended.is_some() || stream.violated)
    }

    /// Whether the Session holds a stream of the attempt and the direction a frame is for is one of it.
    fn served(
        &self,
        attempt: &AttemptRef,
        has_direction: impl Fn(&StreamOfAttempt) -> bool,
    ) -> Result<(), ProtocolViolation> {
        let stream = self
            .streams
            .get(attempt)
            .ok_or(ProtocolViolation::NotAStreamOfTheSession)?;
        if has_direction(stream) {
            Ok(())
        } else {
            Err(ProtocolViolation::StreamFrameNotServed)
        }
    }

    /// A report that waits for its turn behind what was read before it and names the same attempt. The attempt
    /// has no stream for a frame read after it.
    pub(crate) fn park_report(&mut self, attempt: AttemptRef, result: ReportedResult) {
        self.streams.remove(&attempt);
        self.parked.push_back(Parked::Report(attempt, result));
    }

    pub(crate) fn park_heartbeat(&mut self, attempts: Vec<AttemptHeartbeat>) {
        self.parked.push_back(Parked::Heartbeat(attempts));
    }

    /// Begins opening a claimed invocation beside the loop of the Session, for delivery to the Responder of
    /// `reg_id`.
    pub(crate) fn begin_opening(
        &mut self,
        service: &GatewayService,
        reg_id: RegId,
        claimed: Invocation,
    ) {
        let attempt = claimed.attempt_ref.clone();
        let open = Arc::clone(&service.responders.open);
        let types = Arc::clone(&service.responders.types);
        let streams = Arc::clone(&service.responders.streams);
        let watch = Arc::clone(&service.calls.watch);
        let waits = service.waits.clone();
        self.opening.push((reg_id, attempt.clone()));
        self.steps.spawn(async move {
            let delivery = prepare(open, types, streams, watch, waits, claimed).await;
            Done::Delivery(reg_id, attempt, delivery)
        });
    }

    /// Whether the node is opening the invocation of `attempt`, which the Responder has not been sent.
    pub(crate) fn is_opening(&self, attempt: &AttemptRef) -> bool {
        self.opening
            .iter()
            .any(|(_reg_id, opening)| opening == attempt)
    }

    /// Whether the node is opening an invocation that the claim of `reg_id` took, which the Responder has not
    /// been sent: the registration is not given up before it is.
    pub(crate) fn is_opening_for(&self, reg_id: &RegId) -> bool {
        self.opening
            .iter()
            .any(|(opening_for, _attempt)| opening_for == reg_id)
    }

    /// Keeps a stop of `attempt`, whose invocation is being opened, to be told once the invocation is written.
    pub(crate) fn keep_stop_while_opening(&mut self, attempt: AttemptRef) {
        self.stops_while_opening.insert(attempt);
    }

    /// Whether a stop of `attempt` was kept while its invocation was being opened and the invocation was written:
    /// it is told now, and only once.
    pub(crate) fn take_stop_after_opening(&mut self, attempt: &AttemptRef) -> bool {
        self.stops_while_opening.remove(attempt) && self.sent.contains_key(attempt)
    }

    /// A stop of an attempt the Session did not hold while claims were in flight, one of which may take it: it is
    /// told once those claims are booked.
    pub(crate) fn keep_stop(&mut self, attempt: AttemptRef) {
        if !self.kept_stops.iter().any(|(kept, _)| *kept == attempt) {
            self.kept_stops.push((attempt, self.claiming.clone()));
        }
    }

    /// The claim of `reg_id` was booked: the kept stops that waited for no other claim are due, and are dropped from
    /// the list as they are handed out.
    pub(crate) fn stops_due_after(&mut self, reg_id: &RegId) -> Vec<AttemptRef> {
        let mut due = Vec::new();
        self.kept_stops.retain_mut(|(attempt, waiting)| {
            waiting.remove(reg_id);
            if waiting.is_empty() {
                due.push(attempt.clone());
            }
            !waiting.is_empty()
        });
        due
    }

    /// The next step that ended. Nothing while no step is in flight.
    pub(crate) async fn next_ended(&mut self) -> Option<Ended> {
        let mut ended = self.steps.join_next().await?;
        if let Ok(done) = &mut ended {
            self.release(done);
        }
        Some(ended)
    }

    /// The next step that ended, or the next stream that was woken, whichever comes first. Nothing while neither
    /// can happen.
    pub(crate) async fn next_event(&mut self) -> Option<Event> {
        std::future::poll_fn(|context| {
            use std::task::Poll;
            if let Poll::Ready(Some(mut ended)) = self.steps.poll_join_next(context) {
                if let Ok(done) = &mut ended {
                    self.release(done);
                }
                return Poll::Ready(Some(Event::Ended(ended)));
            }
            for (attempt, stream) in &mut self.streams {
                if stream.ended.is_some() {
                    continue;
                }
                if let Poll::Ready(cause) = stream.forwarding.poll_wake(context) {
                    return Poll::Ready(Some(Event::StreamWoke(attempt.clone(), cause)));
                }
            }
            Poll::Pending
        })
        .await
    }

    /// The stream of the attempt, if the Session holds one, ends for `reason`: it begins no further pass or
    /// write, and its parked frames are dropped.
    pub(crate) fn end_stream(&mut self, attempt: &AttemptRef, reason: &str) {
        let Some(stream) = self.streams.get_mut(attempt) else {
            return;
        };
        if stream.ended.is_some() {
            return;
        }
        stream.ended = Some(StreamEnding::Waiting(reason.to_owned()));
        stream.forwarding.due = None;
        self.parked
            .retain(|parked| parked.stream_attempt() != Some(attempt));
    }

    /// [`Flight::end_stream`], and whether this ended the stream: false for one the Session does not hold and one that
    /// ended already.
    pub(crate) fn end_stream_once(&mut self, attempt: &AttemptRef, reason: &str) -> bool {
        if self
            .streams
            .get(attempt)
            .is_none_or(|stream| stream.ended.is_some())
        {
            return false;
        }
        self.end_stream(attempt, reason);
        true
    }

    /// The Backend did not take the interruption of the attempt's call for a gap, or did, as `owed` says.
    pub(crate) fn set_gap_interrupt_owed(&mut self, attempt: &AttemptRef, owed: bool) {
        if let Some(stream) = self.streams.get_mut(attempt) {
            stream.gap_interrupt = if owed {
                GapInterrupt::Owed
            } else {
                GapInterrupt::Settled
            };
        }
    }

    /// The attempts whose calls the Backend still has to be asked to interrupt for a gap.
    pub(crate) fn gap_interrupts_owed(&self) -> Vec<AttemptRef> {
        self.streams
            .iter()
            .filter(|(_attempt, stream)| stream.gap_interrupt == GapInterrupt::Owed)
            .map(|(attempt, _stream)| attempt.clone())
            .collect()
    }

    /// Whether the Session holds a stream whose attempt has not ended, or is opening an invocation that may
    /// declare one: it is not over while it does.
    pub(crate) fn holds_a_stream(&self) -> bool {
        !self.streams.is_empty() || !self.opening.is_empty()
    }

    /// The calls whose streams the Session still holds and was not told to stop: their Responder is gone with
    /// the Session.
    pub(crate) fn streams_left(&self) -> Vec<CallId> {
        self.streams
            .iter()
            .filter(|(_attempt, stream)| stream.ended.is_none())
            .map(|(attempt, _stream)| attempt.call_id)
            .collect()
    }

    /// The streams that ended and have no step in flight, each with the reason it ended for, once.
    pub(crate) fn take_ended_streams(&mut self) -> Vec<(AttemptRef, String)> {
        let mut ended = Vec::new();
        for (attempt, stream) in &mut self.streams {
            let in_flight = self.streaming.contains(attempt) || self.passing.contains(attempt);
            if in_flight {
                continue;
            }
            if let Some(StreamEnding::Waiting(reason)) = &stream.ended {
                ended.push((attempt.clone(), reason.clone()));
                stream.ended = Some(StreamEnding::Told);
            }
        }
        ended
    }

    /// A pass over the channels of the attempt's stream is wanted, as the cause says.
    pub(crate) fn note_wake(&mut self, attempt: &AttemptRef, cause: Cause) {
        if let Some(stream) = self.streams.get_mut(attempt) {
            stream.forwarding.note(cause);
        }
    }

    fn release(&mut self, done: &mut Done) {
        match done {
            Done::Claim(begun, _answered) => {
                self.claiming.remove(&begun.reg_id);
            }
            Done::Report(attempt, _recorded) => {
                if let Some(index) = self.recording.iter().position(|running| running == attempt) {
                    self.recording.remove(index);
                }
            }
            Done::Heartbeat(..) => self.heartbeating = None,
            Done::Delivery(_reg_id, attempt, _delivery) => {
                if let Some(index) = self
                    .opening
                    .iter()
                    .position(|(_reg_id, running)| running == attempt)
                {
                    self.opening.remove(index);
                }
            }
            Done::StreamAppend(attempt, _counted, _written) => self.release_stream_step(attempt),
            Done::StreamGrant(attempt, grants, granted) => {
                self.release_stream_step(attempt);
                if let Some(stream) = self.streams.get_mut(attempt) {
                    stream.up = Some(grants.clone());
                    stream.grant = if granted.is_err() {
                        GrantState::Refused
                    } else {
                        GrantState::Settled
                    };
                }
            }
            Done::StreamPass(attempt, forward, _passed) => {
                if let Some(index) = self.passing.iter().position(|running| running == attempt) {
                    self.passing.remove(index);
                }
                if let Some(stream) = self.streams.get_mut(attempt) {
                    stream.forwarding.restore(forward.take());
                }
            }
        }
    }

    fn release_stream_step(&mut self, attempt: &AttemptRef) {
        if let Some(index) = self.streaming.iter().position(|running| running == attempt) {
            self.streaming.remove(index);
        }
    }

    /// Begins every step that is due and has room: the reports and the heartbeat that waited, then the claims
    /// `claims` allows of the registrations that are wanted.
    pub(crate) fn start_due(
        &mut self,
        service: &GatewayService,
        session: &mut Session,
        claims: Claims,
    ) {
        self.grant_again_what_was_refused(claims);
        self.start_parked(service, session);
        self.start_passes(service, claims);
        self.start_claims(service, session, claims);
    }

    /// Parks a grant of nothing for each stream whose last grant the Backend refused and whose poll is due: the
    /// total is granted again, so that a Responder that waits for credit it was never given is not left to its
    /// idle timeout.
    fn grant_again_what_was_refused(&mut self, claims: Claims) {
        if claims == Claims::None {
            return;
        }
        let again: Vec<AttemptRef> = self
            .streams
            .iter()
            .filter(|(attempt, stream)| {
                stream.ended.is_none()
                    && stream.grant == GrantState::Refused
                    && stream.forwarding.is_due()
                    && !self.parked.iter().any(|parked| {
                        matches!(parked, Parked::StreamGrant { attempt: parked_for, .. } if parked_for == *attempt)
                    })
                    && !self.streaming.contains(attempt)
            })
            .map(|(attempt, _stream)| attempt.clone())
            .collect();
        for attempt in again {
            self.parked.push_back(Parked::StreamGrant {
                attempt,
                items: 0,
                bytes: 0,
            });
        }
    }

    /// Begins a pass over the channels of every stream that wants one and has none in flight, while the streams
    /// have room. A Session that is ending begins none.
    fn start_passes(&mut self, service: &GatewayService, claims: Claims) {
        if claims == Claims::None {
            return;
        }
        let due: Vec<AttemptRef> = self
            .streams
            .iter()
            .filter(|(_attempt, stream)| stream.ended.is_none() && stream.forwarding.is_due())
            .map(|(attempt, _stream)| attempt.clone())
            .collect();
        for attempt in due {
            if !self.has_room_for_a_stream_step() {
                return;
            }
            let Some(stream) = self.streams.get_mut(&attempt) else {
                continue;
            };
            let (Some(forward), Some(cause)) = (
                stream.forwarding.forward.take(),
                stream.forwarding.due.take(),
            ) else {
                continue;
            };
            let read = Arc::clone(&service.calls.read_stream);
            let tell = Arc::clone(&service.calls.tell_credits);
            self.passing.push(attempt.clone());
            self.steps.spawn(async move {
                let (forward, passed) = forward.pass(read, tell, cause).await;
                Done::StreamPass(attempt, Some(forward), passed)
            });
        }
    }

    /// Begins, in the order read, every parked report and heartbeat whose attempts no step ahead of it holds: a step
    /// in flight, or an earlier frame that is parked and names one of them. Heartbeats go one at a time.
    fn start_parked(&mut self, service: &GatewayService, session: &mut Session) {
        let mut held: Vec<AttemptRef> = self.recording.clone();
        held.extend(self.streaming.iter().cloned());
        let mut heartbeat_ahead = self.heartbeating.is_some();
        if let Some(attempts) = &self.heartbeating {
            held.extend(attempts.iter().cloned());
        }
        let mut waiting = VecDeque::new();
        for parked in std::mem::take(&mut self.parked) {
            match parked {
                Parked::Report(attempt, result) => {
                    if self.has_room_for_a_step() && !held.contains(&attempt) {
                        self.record(service, session, attempt.clone(), result);
                    } else {
                        waiting.push_back(Parked::Report(attempt.clone(), result));
                    }
                    held.push(attempt);
                }
                Parked::StreamItem {
                    attempt,
                    op,
                    channel,
                    seq,
                    payload,
                } => {
                    if self.has_room_for_a_stream_step() && !held.contains(&attempt) {
                        self.append_item(service, attempt.clone(), op, channel, seq, payload);
                    } else {
                        waiting.push_back(Parked::StreamItem {
                            attempt: attempt.clone(),
                            op,
                            channel,
                            seq,
                            payload,
                        });
                    }
                    held.push(attempt);
                }
                Parked::StreamHalfClose {
                    attempt,
                    place,
                    seq,
                } => {
                    if self.has_room_for_a_stream_step() && !held.contains(&attempt) {
                        self.append_end(service, attempt.clone(), place, seq);
                    } else {
                        waiting.push_back(Parked::StreamHalfClose {
                            attempt: attempt.clone(),
                            place,
                            seq,
                        });
                    }
                    held.push(attempt);
                }
                Parked::StreamGrant {
                    attempt,
                    items,
                    bytes,
                } => {
                    if self.has_room_for_a_stream_step() && !held.contains(&attempt) {
                        self.grant_credits(service, attempt.clone(), items, bytes);
                    } else {
                        waiting.push_back(Parked::StreamGrant {
                            attempt: attempt.clone(),
                            items,
                            bytes,
                        });
                    }
                    held.push(attempt);
                }
                Parked::Heartbeat(attempts) => {
                    let named: Vec<AttemptRef> =
                        attempts.iter().map(|entry| entry.attempt.clone()).collect();
                    let free = self.has_room_for_a_step()
                        && !heartbeat_ahead
                        && !named.iter().any(|attempt| held.contains(attempt));
                    held.extend(named.iter().cloned());
                    heartbeat_ahead = true;
                    if free {
                        self.begin_heartbeat(service, session, attempts, named);
                    } else {
                        waiting.push_back(Parked::Heartbeat(attempts));
                    }
                }
            }
        }
        self.parked = waiting;
    }

    fn append_item(
        &mut self,
        service: &GatewayService,
        attempt: AttemptRef,
        op: OpId,
        channel: ChannelWriter,
        seq: u64,
        payload: Vec<u8>,
    ) {
        let append = Arc::clone(&service.calls.append_item);
        self.streaming.push(attempt.clone());
        self.steps.spawn(async move {
            let written = append(channel, seq, payload).await;
            Done::StreamAppend(attempt, Some(op), written)
        });
    }

    fn append_end(
        &mut self,
        service: &GatewayService,
        attempt: AttemptRef,
        place: ChannelPlace,
        seq: u64,
    ) {
        let append = Arc::clone(&service.calls.append_end);
        let channel = ChannelWriter::down(place);
        self.streaming.push(attempt.clone());
        self.steps.spawn(async move {
            let written = append(channel, seq).await;
            Done::StreamAppend(attempt, None, written)
        });
    }

    /// The grants of the attempt's `up` channel are read once from the Backend, so a stream whose entry was
    /// dropped with its result starts from the Backend's total again.
    fn grant_credits(
        &mut self,
        service: &GatewayService,
        attempt: AttemptRef,
        items: u32,
        bytes: u64,
    ) {
        let grant = Arc::clone(&service.calls.grant_credits);
        let grants = self
            .streams
            .get_mut(&attempt)
            .and_then(|stream| stream.up.take())
            .unwrap_or_else(|| ChannelGrants::up(attempt.call_id));
        self.streaming.push(attempt.clone());
        self.steps.spawn(async move {
            let (grants, granted) = grant(grants, items, bytes).await;
            Done::StreamGrant(attempt, grants, granted)
        });
    }

    fn record(
        &mut self,
        service: &GatewayService,
        session: &Session,
        attempt: AttemptRef,
        result: ReportedResult,
    ) {
        let record = Arc::clone(&service.responders.record_result);
        let session_id = session.instance.session_id.clone();
        let span = self.log_context(&attempt).span();
        self.recording.push(attempt.clone());
        self.steps.spawn(
            async move {
                let recorded = record(session_id, attempt.clone(), result).await;
                Done::Report(attempt, recorded)
            }
            .instrument(span),
        );
    }

    fn begin_heartbeat(
        &mut self,
        service: &GatewayService,
        session: &mut Session,
        attempts: Vec<AttemptHeartbeat>,
        named: Vec<AttemptRef>,
    ) {
        let begun = (service.responders.begin_heartbeat)(session, attempts);
        let ask_to_renew = Arc::clone(&service.responders.ask_to_renew);
        let ask_progress = Arc::clone(&service.responders.ask_progress);
        let deadline = service
            .waits
            .heartbeat_deadline
            .for_instance(&session.instance.session_id)
            .sleep(service.responders.terms.heartbeat_interval);
        self.heartbeating = Some(named);
        self.steps.spawn(async move {
            let asked = ask_before_the_deadline(
                ask_to_renew(begun.clone()),
                ask_progress(begun.clone()),
                deadline,
            )
            .await;
            Done::Heartbeat(begun, asked)
        });
    }

    fn start_claims(&mut self, service: &GatewayService, session: &mut Session, claims: Claims) {
        if claims != Claims::Any {
            self.wanted.clear();
            return;
        }
        for reg_id in std::mem::take(&mut self.wanted) {
            if self.claiming.contains(&reg_id) || !self.has_room_for_a_step() {
                self.wanted.insert(reg_id);
                continue;
            }
            match (service.responders.begin_claim)(session, reg_id) {
                Ok(Some(begun)) => {
                    let ask = Arc::clone(&service.responders.ask_claim);
                    self.claiming.insert(reg_id);
                    self.steps.spawn(async move {
                        let (begun, answered) = ask(begun).await;
                        Done::Claim(begun, answered)
                    });
                }
                Ok(None) => {}
                Err(
                    error @ (RegistrationError::UnknownRegistration(_)
                    | RegistrationError::ClaimInFlight { .. }),
                ) => {
                    tracing::debug!(reason = %error, "a claim was not begun");
                }
                Err(error @ RegistrationError::Backend(_)) => {
                    tracing::warn!(reason = %error, %reg_id, "a claim of a session could not be made");
                }
            }
        }
    }
}

/// Asks the Backend to renew the leases and to take the pass at once, each given the whole of the step's
/// deadline: a slow renewal never keeps the pass, which renews the leases of the attempts, from the Backend, and
/// the other way round. What the Backend answered in time is kept; the part it did not is a lost answer, with
/// which the reports of the pass are kept to go again.
async fn ask_before_the_deadline(
    mut renewing: Answer<Result<Vec<(RegId, LeaseState)>, BackendError>>,
    mut passing: Answer<Result<Vec<(AttemptRef, AttemptState)>, BackendError>>,
    mut deadline: Sleeping,
) -> AskedHeartbeat {
    let mut leases = None;
    let mut states = None;
    while leases.is_none() || states.is_none() {
        tokio::select! {
            biased;
            answer = &mut renewing, if leases.is_none() => leases = Some(answer),
            answer = &mut passing, if states.is_none() => states = Some(answer),
            () = &mut deadline => break,
        }
    }
    let unanswered = AskedHeartbeat::unanswered();
    AskedHeartbeat {
        leases: leases.unwrap_or(unanswered.leases),
        states: states.unwrap_or(unanswered.states),
    }
}

#[cfg(test)]
#[path = "flight_test.rs"]
mod flight_test;
