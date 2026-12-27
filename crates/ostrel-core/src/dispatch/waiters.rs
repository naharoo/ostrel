//! The in-memory waiters of the node that admitted a waiting call: a waiter dispatches its call as soon as a
//! membership change makes a group usable, and keeps the call's `Wait` entry a liveness lease that only a
//! lapsed node lets expire.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::stream::{self, Peekable};
use futures_util::{FutureExt, StreamExt};
use ostrel_backend::Clock;
use ostrel_backend::types::{
    Channel, Event, EventStream, GroupInfo, WAIT_BATCH_BOUND, WaitAnswer, WaitEntry,
};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::Ts;

use super::{Dispatched, Dispatcher};
use crate::call_log::CallLogContext;
use crate::node_clock::instant_after;

/// How many waiters one node holds before a call that starts waiting is left to the `Wait` reaper alone.
pub const WAITER_CAP: usize = 10_000;

/// How many Backend calls each lane of a pass has in flight: the lane that serves waiters and the lane that renews
/// leases each run this many at once, so a pass has at most twice this in flight, and a wake one lane's worth. It
/// bounds what a pass floods the Backend with, and is high enough that a pass over a full node takes a few hundred
/// round trips of time instead of twenty thousand, well inside the lease it renews.
const SERVING_CONCURRENCY: usize = 32;

/// What a waiter holds of its call.
#[derive(Debug, Clone)]
pub(super) struct Held {
    pub(super) op: OpId,
    pub(super) until: Ts,
    /// Whether the node renews the `Wait` entry as a liveness lease. A call whose wait is backend-driven keeps
    /// the entry the reaper reschedules, and its waiter only dispatches early.
    pub(super) leased: bool,
    /// What the lines about the call carry, taken from the call when the waiter took its place.
    pub(super) log_context: CallLogContext,
}

/// The places of a node: the waiters it holds and the places promised to a call that is still being made to wait.
#[derive(Default)]
struct Places {
    held: BTreeMap<CallId, Held>,
    reserved: usize,
}

/// The waiters one node holds, up to a cap: a call beyond it waits for the `Wait` reaper alone.
pub struct Waiters {
    cap: usize,
    places: Mutex<Places>,
}

/// A place promised to a call before its `Wait` entry is written, so that the entry matches the place: two
/// calls cannot both be promised the one place left. A place not used is given back when this is dropped.
pub(super) struct Reservation<'w> {
    waiters: &'w Waiters,
    counted: bool,
}

impl Reservation<'_> {
    /// The call now waits: the waiter takes the place.
    pub(super) fn hold(mut self, call: &super::DispatchableCall, until: Ts, leased: bool) {
        let mut places = self.waiters.places();
        places.held.insert(
            call.call_id(),
            Held {
                op: call.op().clone(),
                until,
                leased,
                log_context: call.log_context(),
            },
        );
        if self.counted {
            places.reserved -= 1;
            self.counted = false;
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.counted {
            self.waiters.places().reserved -= 1;
        }
    }
}

impl Waiters {
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            places: Mutex::new(Places::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.places().held.len()
    }

    pub(super) fn holds(&self, call_id: &CallId) -> bool {
        self.places().held.contains_key(call_id)
    }

    fn places(&self) -> MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Promises a place to the call, or none where the node holds as many waiters as its cap, counting the
    /// places already promised. A call this node already holds keeps its place.
    fn reserve(&self, call_id: &CallId) -> Option<Reservation<'_>> {
        let mut places = self.places();
        if places.held.contains_key(call_id) {
            return Some(Reservation {
                waiters: self,
                counted: false,
            });
        }
        if places.held.len() + places.reserved >= self.cap {
            return None;
        }
        places.reserved += 1;
        Some(Reservation {
            waiters: self,
            counted: true,
        })
    }

    fn release(&self, call_id: &CallId) {
        self.places().held.remove(call_id);
    }

    fn held_for(&self, op: Option<&OpId>) -> Vec<(CallId, Held)> {
        self.places()
            .held
            .iter()
            .filter(|(_, held)| op.is_none_or(|op| held.op == *op))
            .map(|(call_id, held)| (*call_id, held.clone()))
            .collect()
    }
}

impl<'a> Dispatcher<'a> {
    /// The dispatcher of an admitting node: a call it makes wait gets a waiter in `waiters`.
    #[must_use]
    pub fn holding(mut self, waiters: &'a Waiters) -> Self {
        self.waiters = Some(waiters);
        self
    }

    /// A place for the call that is about to be made to wait, where this node holds waiters and has one left.
    pub(super) fn reserve_waiter(&self, call: &super::DispatchableCall) -> Option<Reservation<'a>> {
        self.waiters
            .and_then(|waiters| waiters.reserve(&call.call_id()))
    }

    /// A group may have appeared between the read of the membership that found none and the hold of the call,
    /// whose notification no waiter heard: a call this node holds is dispatched once more on the membership as
    /// it is now.
    pub(super) async fn recheck_held(
        &self,
        call: &super::DispatchableCall,
        dispatched: Dispatched,
    ) -> Result<Dispatched, super::DispatchError> {
        let Some(waiters) = self.waiters else {
            return Ok(dispatched);
        };
        if !matches!(dispatched, Dispatched::Waiting { .. }) || !waiters.holds(&call.call_id()) {
            return Ok(dispatched);
        }
        let members = match self.backend.members(call.op(), &self.node).await {
            Ok(members) => members,
            Err(error) => {
                call.log_context().span().in_scope(|| {
                    tracing::warn!(%error, "a waiter did not read the membership; the next wake or the reaper does");
                });
                return Ok(dispatched);
            }
        };
        if !self.has_usable_group(call, &members) {
            return Ok(dispatched);
        }
        let rechecked = self.dispatch_on(call, &members, self.locality).await?;
        if !matches!(rechecked, Dispatched::Waiting { .. }) {
            waiters.release(&call.call_id());
        }
        Ok(rechecked)
    }

    /// The membership of `op` changed: reads it once and dispatches the calls this node's waiters of the op
    /// hold on it, a bounded number at a time.
    pub async fn membership_changed(&self, op: &OpId) {
        let Some(waiters) = self.waiters else {
            return;
        };
        let held = waiters.held_for(Some(op));
        if held.is_empty() {
            return;
        }
        let Some(members) = self.members_of(op).await else {
            return;
        };
        stream::iter(held)
            .for_each_concurrent(SERVING_CONCURRENCY, |(call_id, held)| {
                let members = &members;
                async move {
                    self.serve_waiter(waiters, call_id, &held, members).await;
                }
            })
            .await;
    }

    /// The periodic pass over the waiters, the backstop of a lost notification and the liveness lease: dispatches
    /// a call whose group came unannounced and moves the `Wait` entry of every leased waiter two recheck
    /// intervals ahead. A waiter whose wait is over is let go: the reaper of its entry ends the wait.
    ///
    /// The pass reads the Backend's time once and the membership of each op once, however many waiters the op
    /// has, and serves its waiters a bounded number at a time, so that it is over well before the lease it
    /// renews runs out.
    pub async fn renew_waiters(&self) {
        let Some(waiters) = self.waiters else {
            return;
        };
        let now = match self.backend.now().await {
            Ok(now) => now,
            Err(error) => {
                tracing::warn!(%error, "the waiters were not renewed; the next pass or the reaper does");
                return;
            }
        };
        let mut live: BTreeMap<OpId, Vec<(CallId, Held)>> = BTreeMap::new();
        for (call_id, held) in waiters.held_for(None) {
            if now >= held.until {
                waiters.release(&call_id);
            } else {
                live.entry(held.op.clone())
                    .or_default()
                    .push((call_id, held));
            }
        }
        let memberships: BTreeMap<OpId, Option<Vec<GroupInfo>>> =
            stream::iter(live.keys().cloned())
                .map(|op| async move {
                    let members = self.members_of(&op).await;
                    (op, members)
                })
                .buffer_unordered(SERVING_CONCURRENCY)
                .collect()
                .await;
        let leased: Vec<(CallId, Held)> = live
            .values()
            .flatten()
            .filter(|(_, held)| held.leased)
            .cloned()
            .collect();
        let serving = stream::iter(live.into_values().flatten())
            .map(|(call_id, held)| {
                let members = memberships.get(&held.op).and_then(Option::as_deref);
                async move {
                    if let Some(members) = members {
                        self.serve_waiter(waiters, call_id, &held, members).await;
                    }
                }
            })
            .buffer_unordered(SERVING_CONCURRENCY)
            .collect::<()>();
        let renewing = stream::iter(leased.chunks(WAIT_BATCH_BOUND).map(<[_]>::to_vec))
            .map(|batch| self.renew_leases(waiters, batch, now))
            .buffer_unordered(SERVING_CONCURRENCY)
            .collect::<()>();
        futures_util::future::join(serving, renewing).await;
    }

    /// Serves the waiters for as long as the future runs: dispatches the calls of an op whose membership changed
    /// as the notification arrives, and every recheck interval runs the pass that backs up a lost notification
    /// and renews the leases, the interval waited on the node's local clock. A subscription that ends or is
    /// refused is made again at the next pass.
    ///
    /// A pass runs beside the notifications instead of before them, so a notification is served while the pass
    /// is still reading. Both may reach the same call; only the first dispatches it, because the Backend's
    /// `dispatch` needs the call to be waiting and answers the second `Stale`, which releases the waiter.
    pub async fn serve(&self, notified: bool) {
        let local = self.clock.local();
        let mut next_pass = Some(local.now());
        let mut events = if notified {
            self.subscribe_to_membership().await
        } else {
            None
        };
        let mut pass: Option<Pin<Box<dyn Future<Output = ()> + Send + '_>>> = None;
        loop {
            // A fixed order, so the outcome never depends on the runtime's pick when arms are ready together;
            // the stream comes last so that a flood of notifications cannot hold back the pass and the leases
            // it renews.
            tokio::select! {
                biased;
                () = pass_due(local, next_pass), if pass.is_none() => {
                    next_pass = instant_after(local.now(), self.recheck_interval);
                    if next_pass.is_none() {
                        tracing::error!(
                            recheck_interval = ?self.recheck_interval,
                            "the waiters stopped their passes: the next one would fall past the largest time there is; notifications are still served, but a lost one and the renewal of the waiters' leases are left to the reapers"
                        );
                    }
                    if notified && events.as_mut().is_none_or(has_ended) {
                        events = self.subscribe_to_membership().await;
                    }
                    pass = Some(Box::pin(self.renew_waiters()));
                }
                () = running(&mut pass) => pass = None,
                event = next_event(&mut events) => match event {
                    Some(Event::MembershipChanged { op }) => {
                        self.membership_changed(&op).await;
                        crate::armed_waits::tally(&crate::armed_waits::labelled(
                            crate::armed_waits::MEMBERSHIP_HANDLED_KIND,
                            &op,
                        ));
                    }
                    Some(_) => {}
                    None => events = None,
                },
            }
        }
    }

    async fn subscribe_to_membership(&self) -> Option<Peekable<EventStream>> {
        match self.backend.subscribe(&[Channel::Membership]).await {
            Ok(events) => Some(events.peekable()),
            Err(error) => {
                tracing::warn!(%error, "the waiters could not subscribe to membership changes; their pass polls");
                None
            }
        }
    }

    /// The groups of `op` as the Backend has them now, or none, which the next wake or pass makes up for.
    async fn members_of(&self, op: &OpId) -> Option<Vec<GroupInfo>> {
        match self.backend.members(op, &self.node).await {
            Ok(members) => Some(members),
            Err(error) => {
                tracing::warn!(%op, %error, "the waiters of an op did not read its membership; the next wake or the reaper does");
                None
            }
        }
    }

    /// Dispatches the call of one waiter on the membership read; answers whether the call still waits.
    async fn serve_waiter(
        &self,
        waiters: &Waiters,
        call_id: CallId,
        held: &Held,
        members: &[GroupInfo],
    ) -> bool {
        match self.wake_on(call_id, members).await {
            Ok(Some(Dispatched::Waiting { .. })) => true,
            Ok(_) => {
                waiters.release(&call_id);
                false
            }
            Err(error) => {
                held.log_context.span().in_scope(|| {
                    tracing::warn!(%error, "a waiter did not dispatch its call; the next wake or the reaper does");
                });
                true
            }
        }
    }

    /// Moves the `Wait` entries of `batch`, at most one batch of the bound, two recheck intervals ahead in one
    /// request. The renewal does not wait for the serving of the waiters: a call served meanwhile answers `Stale`,
    /// which only releases a waiter already released. A waiter whose call the Backend answers as moved on, or whose wait it cannot keep, is released.
    async fn renew_leases(&self, waiters: &Waiters, batch: Vec<(CallId, Held)>, now: Ts) {
        let entries: Vec<WaitEntry> = batch
            .iter()
            .map(|(call_id, held)| WaitEntry {
                call: *call_id,
                until: held.until,
                recheck_at: Some(
                    instant_after(now, self.recheck_interval.saturating_mul(2))
                        .map_or(held.until, |at| at.min(held.until)),
                ),
            })
            .collect();
        match self.backend.wait(&entries).await {
            Ok(answers) => {
                for ((call_id, _), answer) in batch.iter().zip(answers) {
                    match answer {
                        WaitAnswer::Applied(_) => {}
                        WaitAnswer::Stale { .. } | WaitAnswer::BeyondDeadline { .. } => {
                            waiters.release(call_id);
                        }
                    }
                }
            }
            Err(error) => {
                for (_, held) in &batch {
                    held.log_context.span().in_scope(|| {
                        tracing::warn!(%error, "a waiter did not renew its lease; the next pass does");
                    });
                }
            }
        }
    }
}

/// The time of the next pass on `clock`; never ready once the interval ran past the largest time there is.
async fn pass_due(clock: &dyn Clock, next_pass: Option<Ts>) {
    match next_pass {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The pass that is running, which finishes; never ready while none runs.
async fn running(pass: &mut Option<Pin<Box<dyn Future<Output = ()> + Send + '_>>>) {
    match pass {
        Some(pass) => pass.as_mut().await,
        None => std::future::pending().await,
    }
}

/// Whether the subscription ended, which a pass finds out itself because the end may come together with the
/// tick that starts the pass; an event waiting is left for the stream's own arm.
fn has_ended(events: &mut Peekable<EventStream>) -> bool {
    matches!(Pin::new(events).peek().now_or_never(), Some(None))
}

/// The next event, or `None` once the subscription ended; never ready while there is no subscription.
async fn next_event(events: &mut Option<Peekable<EventStream>>) -> Option<Event> {
    match events {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "waiters_test.rs"]
mod waiters_test;
