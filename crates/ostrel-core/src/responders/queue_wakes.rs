//! The one wake of a queue: a node receives each notification of a queue once and wakes a single registration
//! of each group that may claim from it, instead of every registration of the group.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use futures_core::Stream;
use ostrel_backend::types::{Channel, Event, EventStream, QueueGroup};
use ostrel_backend::{Backend, Clock, ManualClock, Sleep};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};
use ostrel_values::Ts;

use super::queue_watch::{QueueWatch, Reopened};
use crate::armed_waits::{QUEUE_WAKE_HOLD_LABEL, announced};
use crate::node_clock::{instant_after, wait_on};

/// What a claim of a registration came to, as far as waking the others goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// It took invocations of these ops, each listed once: the queues of those ops may hold more, so the next
    /// registration of each is woken.
    Took(Vec<OpId>),
    /// It took nothing yet but stopped at the bound of a turn with entries left to read, which it goes on from
    /// at its next turn: the queue is not empty, so the next registration is woken as for `Took`.
    Unfinished,
    /// As `Unfinished`, and the Backend also said the claim passed over an invocation another registration of
    /// the group may take: that invocation must reach one of them.
    UnfinishedPassedOver,
    /// It was made, took nothing, and the Backend said it passed over an invocation another registration of the
    /// group may take (one that avoids this registration's Session): the wake it answered goes on to the next.
    PassedOver,
    /// It was made and the Backend had nothing for anyone: the queue is empty for this group.
    TookNothing,
    /// The registration had no credit, no claim to repeat, or is draining: no claim was made.
    NotMade,
    /// The Backend failed it, so it is not known what it took: the registration repeats it at its next tick.
    Failed,
}

/// The node's wake of the registrations that wait for calls queued in their group's queue or in the
/// unassigned queue of an op. One per node, shared by every Session.
///
/// On a notification it wakes one registration per op and group that has credits and an open feed, in turn.
/// A claim that took something wakes the next registration of its group; a claim that took nothing and passed
/// over nothing wakes no one, and one that passed over an invocation another registration may take passes its
/// wake on. A wake that cannot end in a claim, because the registration has no credit left, drains, lost its
/// Session, or its claim failed, is passed to the next registration, each tried once. What is left to the poll
/// is listed in the decision that introduced this type.
pub struct QueueWakes {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    /// Signalled when a subscription was asked for and finished, whether it opened or not.
    opened: tokio::sync::Notify,
    /// Signalled when the Backend ended a subscription the hub opens again.
    ended: tokio::sync::Notify,
}

struct State {
    clock: Arc<dyn Clock>,
    slots: BTreeMap<RegId, Slot>,
    /// The last number given to an enrollment or a feed, which are never given twice.
    issued: u64,
    /// The registration woken last for an op in a group, after which the next pick for it starts.
    last_woken: HashMap<(OpId, GroupName), RegId>,
    batches: Vec<Batch>,
    /// The channels some task is asking the Backend to subscribe to, which no other asks for.
    opening: Vec<Channel>,
    /// The channels of the subscriptions the Backend ended, which the hub opens again.
    ended: Vec<Vec<Channel>>,
    pump: Option<Waker>,
}

/// The Backend's subscription to some channels, read by the node's pump.
struct Batch {
    channels: Vec<Channel>,
    events: EventStream,
}

struct Slot {
    /// The enrollment the slot belongs to: no other changes it or takes it away.
    owner: u64,
    group: GroupName,
    ops: Vec<OpId>,
    credited: bool,
    /// Whether the registration reads a feed now: a registration that does not cannot be woken promptly.
    feed_state: FeedState,
    /// Which feed the registration reads: a feed that is not the latest reads nothing and detaches nothing.
    feed: u64,
    phase: Phase,
    /// Whether the wake of `Phase::Woken` was not read from the feed yet.
    unread: bool,
    /// When the wake of `Phase::Woken` goes on to the next registration if no claim began by then.
    held_until: Option<Ts>,
    /// Whether the wake of `Phase::Woken` was already passed on by the hold: the registration claims anyway when
    /// it gets to it, and has nothing more to pass on.
    released: bool,
    /// The chain of claims the registration is in, which decides whom a claim that stops at the bound wakes.
    chain: Chain,
    /// The wake the chain was begun by, which a claim of the chain that passed over an invocation another
    /// registration may take hands on, once, as a claim that answers a wake does.
    chain_wake: Option<Wake>,
    waker: Option<Waker>,
}

/// The run of claims a registration makes, each stopped at the bound and gone on from by the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chain {
    /// No chain goes on: the last claim did not stop at the bound, so a claim with no wake begins a plain one.
    Over,
    /// A chain a plain wake began: a claim of it that stops at the bound wakes the next registration.
    Plain,
    /// A chain a wake that a claim stopping at the bound made began: its claims that stop at the bound wake no
    /// one.
    Unfinished,
}

/// Whether a registration reads a feed: a registration that does not cannot be woken promptly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedState {
    Closed,
    Open,
    /// The Backend subscription the feed came from has ended.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Wake {
    op: OpId,
    /// How many registrations of the chain already had this wake and passed it on.
    tried: usize,
    /// Whether a claim that stopped at the bound made this wake, which a chain of such claims cannot do again.
    fed_by_unfinished: bool,
}

impl Wake {
    /// A wake a notification or a claim that took something makes.
    fn plain(op: OpId) -> Self {
        Self {
            op,
            tried: 0,
            fed_by_unfinished: false,
        }
    }

    /// A wake a claim that stopped at the bound makes.
    fn from_unfinished(op: OpId) -> Self {
        Self {
            op,
            tried: 0,
            fed_by_unfinished: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    /// Woken: its claim is owed.
    Woken(Wake),
    /// A claim is in flight. `wake` is the wake it answers; `again` is one that arrived meanwhile, which the
    /// claim in flight may not have seen, so another claim follows it.
    Claiming {
        wake: Option<Wake>,
        again: Option<Wake>,
    },
}

impl QueueWakes {
    /// How long a registration holds a wake before it goes on to the next registration, if the registration has
    /// not begun its claim by then: a Session whose loop is busy must not keep a call waiting for the poll.
    pub const WAKE_HOLD: Duration = Duration::from_millis(100);

    /// The wake of a node whose waits are made on `clock`.
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            state: Mutex::new(State::new(Arc::clone(&clock))),
            clock,
            opened: tokio::sync::Notify::new(),
            ended: tokio::sync::Notify::new(),
        }
    }

    /// The most notifications one read of a subscription takes before the rest of the node's work gets a turn.
    const READ_PER_POLL: usize = 64;

    /// Puts a registration among those a notification may wake. It has no credit and no feed yet. An
    /// enrollment of the same `reg_id` that is still held is replaced: the wake it held goes to the next
    /// registration, and from now on it changes nothing.
    #[must_use]
    pub fn enroll(self: &Arc<Self>, reg_id: RegId, group: &GroupName, ops: &[OpId]) -> Enrollment {
        let mut state = self.state();
        let owner = state.issue();
        let replaced = state.slots.insert(
            reg_id,
            Slot {
                owner,
                group: group.clone(),
                ops: ops.to_vec(),
                credited: false,
                feed_state: FeedState::Closed,
                feed: 0,
                phase: Phase::Idle,
                unread: false,
                held_until: None,
                released: false,
                chain: Chain::Over,
                chain_wake: None,
                waker: None,
            },
        );
        if let Some(replaced) = replaced {
            state.hand_on(&reg_id, &replaced);
        }
        Enrollment {
            wakes: Arc::clone(self),
            reg_id,
            owner,
        }
    }

    /// Subscribes to what `channels` the node holds no subscription to yet, for at most
    /// [`QueueWatch::OPEN_BOUND`] in all, and gives the registration its feed. A channel another registration is
    /// already subscribing to is waited for and not asked for twice, and no registration waits for a subscription
    /// to channels it does not need. A registration the node no longer holds gets no feed.
    pub async fn open_feed(
        self: &Arc<Self>,
        backend: &dyn Backend,
        ticket: FeedTicket,
        channels: &[Channel],
    ) -> Reopened {
        self.open_channels(backend, channels).await?;
        self.give_feed(ticket)
    }

    /// The feed of the registration the ticket names, if its enrollment is still the one that holds it.
    fn give_feed(self: &Arc<Self>, ticket: FeedTicket) -> Reopened {
        let reg_id = ticket.reg_id;
        let mut state = self.state();
        let generation = state.issue();
        let Some(slot) = state
            .slots
            .get_mut(&reg_id)
            .filter(|slot| slot.owner == ticket.owner)
        else {
            return Err("the Session no longer holds the registration".to_owned());
        };
        slot.feed_state = FeedState::Open;
        slot.feed = generation;
        Ok(Box::pin(Feed {
            wakes: Arc::clone(self),
            reg_id,
            generation,
        }))
    }

    /// Has the Backend subscribe the node to the `channels` it holds no subscription to, within
    /// [`QueueWatch::OPEN_BOUND`] in all.
    async fn open_channels(
        &self,
        backend: &dyn Backend,
        channels: &[Channel],
    ) -> Result<(), String> {
        let opening = async {
            loop {
                let finished = self.opened.notified();
                tokio::pin!(finished);
                finished.as_mut().enable();
                let (own, awaited) = self.state().claim_to_open(channels);
                if !own.is_empty() {
                    let attempt = Opening {
                        wakes: self,
                        channels: &own,
                    };
                    let events = backend
                        .subscribe(&own)
                        .await
                        .map_err(|error| error.to_string())?;
                    self.state().opened(&own, events);
                    drop(attempt);
                    continue;
                }
                if awaited.is_empty() {
                    return Ok(());
                }
                finished.await;
            }
        };
        tokio::select! {
            result = opening => result,
            () = wait_on(self.clock.as_ref(), QueueWatch::OPEN_BOUND) => {
                Err("the Backend did not subscribe it in time".to_owned())
            }
        }
    }

    /// Reads what the node's subscriptions have ready and wakes the registrations it names, and subscribes again
    /// to what the Backend ended. Never completes: the node runs it beside its Sessions.
    pub async fn serve(&self, backend: &dyn Backend) {
        tokio::join!(self.pump(), self.reopen_ended(backend));
    }

    async fn pump(&self) {
        let mut timer: Option<(Ts, Sleep<'_>)> = None;
        std::future::poll_fn(|context| {
            let mut due = self.dispatch_ready(context);
            while let Some(at) = due {
                let (armed, sleep) = timer.get_or_insert_with(|| (at, self.hold_sleep(at)));
                if *armed != at {
                    (*armed, *sleep) = (at, self.hold_sleep(at));
                }
                if sleep.as_mut().poll(context).is_pending() {
                    return Poll::<()>::Pending;
                }
                timer = None;
                due = self.dispatch_ready(context);
            }
            timer = None;
            Poll::Pending
        })
        .await;
    }

    /// The wait for the instant a held wake is due, announced while it sleeps.
    fn hold_sleep(&self, at: Ts) -> Sleep<'_> {
        Box::pin(announced(
            &QUEUE_WAKE_HOLD_LABEL,
            self.clock.sleep_until(at),
        ))
    }

    /// Opens again each subscription the Backend ended, and then wakes one registration per group of its
    /// channels, since calls may have been queued meanwhile. Where the Backend does not subscribe again, the
    /// feeds of its registrations end and the registrations ask for the subscription at their next tick.
    async fn reopen_ended(&self, backend: &dyn Backend) {
        loop {
            self.ended.notified().await;
            let ended = std::mem::take(&mut self.state().ended);
            futures_util::future::join_all(ended.iter().map(|channels| async move {
                let opened = self.open_channels(backend, channels).await;
                let mut state = self.state();
                if opened.is_ok() {
                    state.reopened(channels);
                } else {
                    state.end_feeds_of(channels);
                }
            }))
            .await;
        }
    }

    /// Reads the notifications the node's subscriptions have ready and wakes the registrations they name.
    ///
    /// Passes on the wakes held for [`Self::WAKE_HOLD`] without a claim, and returns when the next one is due.
    pub fn dispatch_ready(&self, context: &mut Context<'_>) -> Option<Ts> {
        let mut state = self.state();
        state.dispatch(context);
        if !state.ended.is_empty() {
            self.ended.notify_one();
        }
        state.release_due()
    }

    /// Wakes the registrations a notification for a queue names.
    pub fn enqueued(&self, event: &Event) {
        self.state().wake_queue(event);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The wakes of a node that has no Backend behind them: a test says which queue had a call queued, and the
/// registrations it enrolled are woken as a node would wake them. Public only so that the tests of the edge crate
/// can build one.
#[doc(hidden)]
pub struct HandFedWakes {
    wakes: Arc<QueueWakes>,
}

impl Default for HandFedWakes {
    fn default() -> Self {
        Self::new()
    }
}

impl HandFedWakes {
    /// Wakes on a clock that stands still.
    #[must_use]
    pub fn new() -> Self {
        Self {
            wakes: Arc::new(QueueWakes::new(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)))),
        }
    }

    /// The wakes themselves, which a registration enrolls in once the Backend holds it.
    #[must_use]
    pub fn wakes(&self) -> &Arc<QueueWakes> {
        &self.wakes
    }

    /// The watch of the queue of `ops` for `group`, whose subscription is closed until the registration asks
    /// for its feed.
    #[must_use]
    pub fn watch(&self, reg_id: RegId, group: &GroupName, ops: &[OpId]) -> QueueWatch {
        let channels = ops
            .iter()
            .map(|op| Channel::Queue {
                op: op.clone(),
                group: QueueGroup::Group(group.clone()),
            })
            .collect();
        QueueWatch::new(reg_id, group.clone(), ops.to_vec(), channels)
    }

    /// The feed the ticket asks for, without a subscription to the Backend behind it.
    pub fn feed(&self, ticket: FeedTicket) -> Reopened {
        self.wakes.give_feed(ticket)
    }

    /// A call was queued for `op` in the queue of `group`.
    pub fn enqueue(&self, op: &OpId, group: &GroupName) {
        self.wakes.enqueued(&Event::Enqueued {
            op: op.clone(),
            group: QueueGroup::Group(group.clone()),
        });
    }
}

/// A registration's place among the wakes of its node. Dropping it takes the registration out, and passes on a
/// wake it held.
pub struct Enrollment {
    wakes: Arc<QueueWakes>,
    reg_id: RegId,
    owner: u64,
}

impl Enrollment {
    /// The right to ask for the feed of this enrollment, which no other enrollment of the `RegId` has.
    #[must_use]
    pub fn feed_ticket(&self) -> FeedTicket {
        FeedTicket {
            reg_id: self.reg_id,
            owner: self.owner,
        }
    }

    /// Whether the registration has a credit to claim with, which only a registration that has one is woken.
    pub fn credited(&self, credited: bool) {
        self.wakes
            .state()
            .set_credited(&self.reg_id, self.owner, credited);
    }

    /// The registration is about to claim: the wake it holds is its claim.
    pub fn claim_began(&self) {
        self.wakes.state().begin(&self.reg_id, self.owner, false);
    }

    /// The registration is about to repeat a claim whose answer was lost: the Backend replays the answer it
    /// recorded and reads no queue, so the wake the registration holds is not used by it.
    pub fn claim_repeated(&self) {
        self.wakes.state().begin(&self.reg_id, self.owner, true);
    }

    /// The claim ended with `outcome`.
    pub fn claim_ended(&self, outcome: ClaimOutcome) {
        self.wakes.state().end(&self.reg_id, self.owner, outcome);
    }
}

impl Drop for Enrollment {
    fn drop(&mut self) {
        self.wakes.state().leave(&self.reg_id, self.owner);
    }
}

/// A subscription a task is asking the Backend for: a task that stops waiting for it, for any reason, leaves the
/// channels free for the next one to ask.
struct Opening<'a> {
    wakes: &'a QueueWakes,
    channels: &'a [Channel],
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.wakes
            .state()
            .opening
            .retain(|channel| !self.channels.contains(channel));
        self.wakes.opened.notify_waiters();
    }
}

/// Names the enrollment that asks for a feed, so that a Session that was replaced cannot take the feed of the
/// Session that replaced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedTicket {
    reg_id: RegId,
    owner: u64,
}

impl FeedTicket {
    /// The ticket of a watch that has no enrollment. Public only so that the tests of the edge crate can build
    /// one.
    #[doc(hidden)]
    #[must_use]
    pub fn unowned(reg_id: RegId) -> Self {
        Self { reg_id, owner: 0 }
    }

    /// The registration the feed is for.
    #[must_use]
    pub fn reg_id(&self) -> RegId {
        self.reg_id
    }
}

/// The wakes of one registration, as the stream a watch reads.
struct Feed {
    wakes: Arc<QueueWakes>,
    reg_id: RegId,
    generation: u64,
}

impl Stream for Feed {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Event>> {
        self.wakes
            .state()
            .poll_feed(&self.reg_id, self.generation, context)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.wakes.state().detach(&self.reg_id, self.generation);
    }
}

impl State {
    fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            slots: BTreeMap::new(),
            issued: 0,
            last_woken: HashMap::new(),
            batches: Vec::new(),
            opening: Vec::new(),
            ended: Vec::new(),
            pump: None,
        }
    }

    fn issue(&mut self) -> u64 {
        self.issued += 1;
        self.issued
    }

    /// Gives the wakes a replaced slot held to the registrations that can still take them.
    fn hand_on(&mut self, reg_id: &RegId, replaced: &Slot) {
        for wake in replaced.owed() {
            self.pass(reg_id, &replaced.group, &wake);
        }
    }

    /// Marks the channels of `channels` nobody holds a subscription to or is asking for as being asked for, and
    /// returns them, with the ones another task is asking for.
    fn claim_to_open(&mut self, channels: &[Channel]) -> (Vec<Channel>, Vec<Channel>) {
        let mut own = Vec::new();
        let mut awaited = Vec::new();
        for channel in channels {
            if self.is_open(channel) || own.contains(channel) {
                continue;
            }
            if self.opening.contains(channel) {
                awaited.push(channel.clone());
            } else {
                own.push(channel.clone());
            }
        }
        self.opening.extend(own.iter().cloned());
        (own, awaited)
    }

    /// The subscription to `channels` the Backend gave is read by the node's pump from now on.
    fn opened(&mut self, channels: &[Channel], events: EventStream) {
        self.opening.retain(|channel| !channels.contains(channel));
        self.batches.push(Batch {
            channels: channels.to_vec(),
            events,
        });
        if let Some(pump) = self.pump.take() {
            pump.wake();
        }
    }

    /// A subscription the hub opened again: the calls queued while there was none are looked for by waking one
    /// registration per group of each channel.
    fn reopened(&mut self, channels: &[Channel]) {
        let mut woken: Vec<(OpId, GroupName)> = Vec::new();
        for channel in channels {
            let Channel::Queue { op, group } = channel else {
                continue;
            };
            for group in self.groups_of(op, group) {
                if !woken.contains(&(op.clone(), group.clone())) {
                    woken.push((op.clone(), group.clone()));
                    self.pick(&group, Wake::plain(op.clone()));
                }
            }
        }
    }

    /// The groups a call queued in `queue` for `op` may be claimed by: its own, or those of the registrations
    /// that serve `op` where the queue is the unassigned one.
    fn groups_of(&self, op: &OpId, queue: &QueueGroup) -> BTreeSet<GroupName> {
        match queue {
            QueueGroup::Group(name) => BTreeSet::from([name.clone()]),
            QueueGroup::Unassigned => self
                .slots
                .values()
                .filter(|slot| slot.ops.contains(op))
                .map(|slot| slot.group.clone())
                .collect(),
        }
    }

    fn is_open(&self, channel: &Channel) -> bool {
        self.batches
            .iter()
            .any(|batch| batch.channels.contains(channel))
    }

    fn wanted(&self, channel: &Channel) -> bool {
        let Channel::Queue { op, group } = channel else {
            return false;
        };
        self.slots.values().any(|slot| {
            slot.ops.contains(op)
                && match group {
                    QueueGroup::Group(name) => *name == slot.group,
                    QueueGroup::Unassigned => true,
                }
        })
    }

    fn dispatch(&mut self, context: &mut Context<'_>) {
        self.pump = Some(context.waker().clone());
        let mut events = Vec::new();
        let mut ended = Vec::new();
        for (index, batch) in self.batches.iter_mut().enumerate() {
            let mut read = 0;
            loop {
                if read == QueueWakes::READ_PER_POLL {
                    context.waker().wake_by_ref();
                    break;
                }
                match batch.events.as_mut().poll_next(context) {
                    Poll::Ready(Some(event)) => {
                        events.push(event);
                        read += 1;
                    }
                    Poll::Ready(None) => {
                        ended.push(index);
                        break;
                    }
                    Poll::Pending => break,
                }
            }
        }
        for event in &events {
            self.wake_queue(event);
        }
        for index in ended.into_iter().rev() {
            let batch = self.batches.remove(index);
            if batch.channels.iter().any(|channel| self.wanted(channel)) {
                self.ended.push(batch.channels);
            }
        }
    }

    /// The feeds that came from a subscription the Backend ended end too, so that their registrations ask for
    /// the subscription again at their next tick.
    fn end_feeds_of(&mut self, channels: &[Channel]) {
        for slot in self.slots.values_mut() {
            let affected = channels.iter().any(|channel| match channel {
                Channel::Queue { op, group } => {
                    slot.ops.contains(op)
                        && match group {
                            QueueGroup::Group(name) => *name == slot.group,
                            QueueGroup::Unassigned => true,
                        }
                }
                Channel::Contracts | Channel::Membership | Channel::Call(_) | Channel::Node(_) => {
                    false
                }
            });
            if affected {
                slot.feed_state = FeedState::Ended;
                slot.wake();
            }
        }
    }

    fn wake_queue(&mut self, event: &Event) {
        let Event::Enqueued { op, group } = event else {
            return;
        };
        for group in self.groups_of(op, group) {
            self.pick(&group, Wake::plain(op.clone()));
        }
    }

    /// Wakes one registration of `group` for `wake.op` among those that did not have the wake yet, which are
    /// the first of the turn after the one woken last: the first that is idle. When each of those is busy
    /// claiming, the first of them claims again once its claim ends, and when each already has a wake coming
    /// nothing is added.
    fn pick(&mut self, group: &GroupName, wake: Wake) {
        let candidates = self.candidates(group, &wake.op);
        let Some(untried) = candidates.get(..candidates.len().saturating_sub(wake.tried)) else {
            return;
        };
        if untried.is_empty() {
            return;
        }
        let idle = untried.iter().find(|reg_id| {
            self.slots
                .get(reg_id)
                .is_some_and(|slot| slot.phase == Phase::Idle)
        });
        let chosen = idle.or_else(|| {
            untried.iter().find(|reg_id| {
                self.slots
                    .get(reg_id)
                    .is_some_and(|slot| matches!(slot.phase, Phase::Claiming { again: None, .. }))
            })
        });
        let Some(&chosen) = chosen else {
            return;
        };
        let held_until = instant_after(self.clock.now(), QueueWakes::WAKE_HOLD);
        self.last_woken
            .insert((wake.op.clone(), group.clone()), chosen);
        if let Some(slot) = self.slots.get_mut(&chosen) {
            match &mut slot.phase {
                Phase::Claiming { again, .. } => *again = Some(wake),
                phase @ (Phase::Idle | Phase::Woken(_)) => {
                    *phase = Phase::Woken(wake);
                    slot.hold(held_until);
                    slot.wake();
                }
            }
        }
        if let Some(pump) = self.pump.take() {
            pump.wake();
        }
    }

    /// The registrations of `group` that serve `op`, have credits and read a feed, in the order a pick goes
    /// through them: after the one woken last, and round again.
    fn candidates(&self, group: &GroupName, op: &OpId) -> Vec<RegId> {
        let eligible = |(reg_id, slot): (&RegId, &Slot)| {
            (slot.group == *group && slot.ops.contains(op) && slot.can_be_woken())
                .then_some(*reg_id)
        };
        let after = self
            .last_woken
            .get(&(op.clone(), group.clone()))
            .map_or(Bound::Unbounded, |last| Bound::Excluded(*last));
        let last = self.last_woken.get(&(op.clone(), group.clone()));
        let tail = self
            .slots
            .range((after, Bound::Unbounded))
            .filter_map(eligible);
        let head = last
            .into_iter()
            .flat_map(|last| self.slots.range(..=*last))
            .filter_map(eligible);
        tail.chain(head).collect()
    }

    /// Passes on the wakes whose registrations did not begin their claim within the hold, each once, and
    /// returns when the next held wake is due.
    fn release_due(&mut self) -> Option<Ts> {
        let now = self.clock.now();
        let due: Vec<(RegId, GroupName, Wake)> = self
            .slots
            .iter_mut()
            .filter(|(_, slot)| slot.held_until.is_some_and(|until| until <= now))
            .filter_map(|(reg_id, slot)| {
                let Phase::Woken(wake) = &slot.phase else {
                    return None;
                };
                slot.held_until = None;
                slot.released = true;
                Some((*reg_id, slot.group.clone(), wake.clone()))
            })
            .collect();
        for (reg_id, group, wake) in due {
            self.pass(&reg_id, &group, &wake);
        }
        self.slots.values().filter_map(|slot| slot.held_until).min()
    }

    fn set_credited(&mut self, reg_id: &RegId, owner: u64, credited: bool) {
        let Some(slot) = self
            .slots
            .get_mut(reg_id)
            .filter(|slot| slot.owner == owner)
        else {
            return;
        };
        slot.credited = credited;
        if credited {
            return;
        }
        if let Some(wake) = slot.unwake() {
            let group = slot.group.clone();
            self.pass(reg_id, &group, &wake);
        }
    }

    fn begin(&mut self, reg_id: &RegId, owner: u64, repeating: bool) {
        let Some(slot) = self
            .slots
            .get_mut(reg_id)
            .filter(|slot| slot.owner == owner)
        else {
            return;
        };
        slot.unread = false;
        slot.held_until = None;
        let released = std::mem::take(&mut slot.released);
        let group = slot.group.clone();
        let wake = match std::mem::replace(&mut slot.phase, Phase::Idle) {
            Phase::Woken(wake) => Some(wake),
            Phase::Idle => None,
            Phase::Claiming { wake, again } => {
                slot.phase = Phase::Claiming { wake, again };
                return;
            }
        };
        slot.chain = match (&wake, slot.chain) {
            (Some(wake), Chain::Over) if wake.fed_by_unfinished => Chain::Unfinished,
            (Some(wake), chain) if wake.fed_by_unfinished => chain,
            (Some(_), _) | (None, Chain::Over) => Chain::Plain,
            (None, chain @ (Chain::Plain | Chain::Unfinished)) => chain,
        };
        if let Some(wake) = &wake
            && (!wake.fed_by_unfinished || slot.chain_wake.is_none())
        {
            slot.chain_wake = Some(wake.clone());
        }
        let owed = if repeating || released {
            None
        } else {
            wake.clone()
        };
        slot.phase = Phase::Claiming {
            wake: owed,
            again: None,
        };
        if let Some(wake) = wake.filter(|_| repeating && !released) {
            self.pass(reg_id, &group, &wake);
        }
    }

    fn end(&mut self, reg_id: &RegId, owner: u64, outcome: ClaimOutcome) {
        let Some(slot) = self
            .slots
            .get_mut(reg_id)
            .filter(|slot| slot.owner == owner)
        else {
            return;
        };
        let Phase::Claiming { wake, again } = std::mem::replace(&mut slot.phase, Phase::Idle)
        else {
            return;
        };
        let group = slot.group.clone();
        let ops = slot.ops.clone();
        let unfinished_chain = slot.chain == Chain::Unfinished;
        let goes_on = matches!(
            outcome,
            ClaimOutcome::Unfinished | ClaimOutcome::UnfinishedPassedOver
        );
        if !goes_on {
            slot.chain = Chain::Over;
        }
        let chain_wake = if goes_on && !matches!(outcome, ClaimOutcome::UnfinishedPassedOver) {
            None
        } else {
            slot.chain_wake.take()
        };
        if let Some(again) = again {
            slot.phase = Phase::Woken(again);
            slot.hold(instant_after(self.clock.now(), QueueWakes::WAKE_HOLD));
            slot.wake();
        }
        match outcome {
            ClaimOutcome::Took(taken) => self.wake_next_for(reg_id, &group, taken, Wake::plain),
            ClaimOutcome::Unfinished => {
                if !unfinished_chain {
                    self.wake_next_for(reg_id, &group, ops, Wake::from_unfinished);
                }
            }
            ClaimOutcome::UnfinishedPassedOver => {
                if unfinished_chain {
                    if let Some(wake) = chain_wake {
                        self.pass(reg_id, &group, &wake);
                    }
                } else {
                    self.wake_next_for(reg_id, &group, ops, Wake::from_unfinished);
                }
            }
            ClaimOutcome::PassedOver => {
                if let Some(wake) = wake.or(chain_wake) {
                    self.pass(reg_id, &group, &wake);
                }
            }
            ClaimOutcome::NotMade | ClaimOutcome::Failed => {
                if let Some(wake) = wake {
                    self.pass(reg_id, &group, &wake);
                }
            }
            ClaimOutcome::TookNothing => {}
        }
    }

    /// Wakes the registration after `waker` for each op, which it has just claimed from.
    fn wake_next_for(
        &mut self,
        waker: &RegId,
        group: &GroupName,
        ops: Vec<OpId>,
        wake_of: fn(OpId) -> Wake,
    ) {
        for op in ops {
            self.last_woken.insert((op.clone(), group.clone()), *waker);
            self.pick(group, wake_of(op));
        }
    }

    /// Gives a wake `passer` could not use to the next registration, which has not had it yet. A passer that
    /// can still be woken has had it, so it counts among the ones that tried; one that cannot is no longer
    /// among the ones the wake goes round.
    fn pass(&mut self, passer: &RegId, group: &GroupName, wake: &Wake) {
        let tried =
            wake.tried + usize::from(self.slots.get(passer).is_some_and(Slot::can_be_woken));
        self.pick(
            group,
            Wake {
                op: wake.op.clone(),
                tried,
                fed_by_unfinished: wake.fed_by_unfinished,
            },
        );
    }

    fn leave(&mut self, reg_id: &RegId, owner: u64) {
        if self
            .slots
            .get(reg_id)
            .is_none_or(|slot| slot.owner != owner)
        {
            return;
        }
        let Some(slot) = self.slots.remove(reg_id) else {
            return;
        };
        self.last_woken.retain(|_, last| last != reg_id);
        self.hand_on(reg_id, &slot);
        let unwanted: Vec<usize> = self
            .batches
            .iter()
            .enumerate()
            .filter(|(_, batch)| !batch.channels.iter().any(|channel| self.wanted(channel)))
            .map(|(index, _)| index)
            .collect();
        for index in unwanted.into_iter().rev() {
            drop(self.batches.remove(index));
        }
    }

    fn detach(&mut self, reg_id: &RegId, generation: u64) {
        let Some(slot) = self
            .slots
            .get_mut(reg_id)
            .filter(|slot| slot.feed == generation)
        else {
            return;
        };
        slot.feed_state = FeedState::Closed;
        if let Some(wake) = slot.unwake() {
            let group = slot.group.clone();
            self.pass(reg_id, &group, &wake);
        }
    }

    fn poll_feed(
        &mut self,
        reg_id: &RegId,
        generation: u64,
        context: &mut Context<'_>,
    ) -> Poll<Option<Event>> {
        let Some(slot) = self.slots.get_mut(reg_id) else {
            return Poll::Ready(None);
        };
        if slot.feed_state == FeedState::Ended || slot.feed != generation {
            return Poll::Ready(None);
        }
        if slot.unread
            && let Phase::Woken(wake) = &slot.phase
        {
            slot.unread = false;
            return Poll::Ready(Some(Event::Enqueued {
                op: wake.op.clone(),
                group: QueueGroup::Group(slot.group.clone()),
            }));
        }
        slot.waker = Some(context.waker().clone());
        Poll::Pending
    }
}

impl Phase {
    /// The wakes a registration in this phase still owes a claim for.
    fn owed(&self) -> Vec<Wake> {
        match self {
            Self::Idle => Vec::new(),
            Self::Woken(wake) => vec![wake.clone()],
            Self::Claiming { wake, again } => wake.iter().chain(again).cloned().collect(),
        }
    }
}

impl Slot {
    /// The registration is woken: its claim is owed, and the wake goes on to the next at `until` if no claim
    /// began by then.
    fn hold(&mut self, until: Option<Ts>) {
        self.unread = true;
        self.held_until = until;
        self.released = false;
    }

    /// Takes the wake of `Phase::Woken` back, leaving the registration idle: the wake it still has to pass on,
    /// which is none once the hold passed it on.
    fn unwake(&mut self) -> Option<Wake> {
        let Phase::Woken(wake) = self.phase.clone() else {
            return None;
        };
        self.phase = Phase::Idle;
        self.unread = false;
        self.held_until = None;
        (!std::mem::take(&mut self.released)).then_some(wake)
    }

    /// The wakes the registration still owes a claim for and has not passed on.
    fn owed(&self) -> Vec<Wake> {
        match &self.phase {
            Phase::Woken(_) if self.released => Vec::new(),
            Phase::Idle | Phase::Woken(_) | Phase::Claiming { .. } => self.phase.owed(),
        }
    }

    /// Whether a wake would reach the registration in time to claim: it has a credit and reads a feed.
    fn can_be_woken(&self) -> bool {
        self.credited && self.feed_state == FeedState::Open
    }

    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

#[cfg(test)]
#[path = "queue_wakes_test.rs"]
mod queue_wakes_test;
