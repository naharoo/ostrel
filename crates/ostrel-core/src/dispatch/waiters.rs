//! The in-memory waiters of the node that admitted a waiting call: a waiter dispatches its call as soon as a
//! membership change makes a group usable, and keeps the call's `Wait` entry a liveness lease that only a
//! lapsed node lets expire.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ostrel_backend::types::{Channel, Event, EventStream, Transition};
use ostrel_proto::identifiers::{CallId, OpId, Ts};

use super::{Dispatched, Dispatcher};
use crate::node_clock::instant_after;

/// How many waiters one node holds before a call that starts waiting is left to the `Wait` reaper alone.
pub const WAITER_CAP: usize = 10_000;

/// What a waiter holds of its call.
#[derive(Debug, Clone)]
pub(super) struct Held {
    pub(super) op: OpId,
    pub(super) until: Ts,
    /// Whether the node renews the `Wait` entry as a liveness lease. A call whose wait is backend-driven keeps
    /// the entry the reaper reschedules, and its waiter only dispatches early.
    pub(super) leased: bool,
}

/// The waiters one node holds, up to a cap: a call beyond it waits for the `Wait` reaper alone.
pub struct Waiters {
    cap: usize,
    held: Mutex<BTreeMap<CallId, Held>>,
}

impl Waiters {
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            held: Mutex::new(BTreeMap::new()),
        }
    }

    #[must_use]
    pub fn cap(&self) -> usize {
        self.cap
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.held().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.held().is_empty()
    }

    #[must_use]
    pub fn holds(&self, call_id: &CallId) -> bool {
        self.held().contains_key(call_id)
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<CallId, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has_room(&self) -> bool {
        self.held().len() < self.cap
    }

    fn hold(&self, call_id: CallId, held: Held) -> bool {
        let mut waiters = self.held();
        if !waiters.contains_key(&call_id) && waiters.len() >= self.cap {
            return false;
        }
        waiters.insert(call_id, held);
        true
    }

    fn release(&self, call_id: &CallId) {
        self.held().remove(call_id);
    }

    fn held_for(&self, op: Option<&OpId>) -> Vec<(CallId, Held)> {
        self.held()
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

    /// Whether a call that starts waiting now gets a waiter.
    pub(super) fn has_room_for_a_waiter(&self) -> bool {
        self.waiters.is_some_and(Waiters::has_room)
    }

    /// Holds the call that was just made to wait.
    pub(super) fn hold_waiting(&self, call: &super::DispatchableCall, until: Ts, leased: bool) {
        if let Some(waiters) = self.waiters {
            waiters.hold(
                call.call_id(),
                Held {
                    op: call.op().clone(),
                    until,
                    leased,
                },
            );
        }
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
        let members = match self.backend.members(call.op()).await {
            Ok(members) => members,
            Err(error) => {
                tracing::warn!(call_id = %call.call_id(), %error, "a waiter did not read the membership; the next wake or the reaper does");
                return Ok(dispatched);
            }
        };
        if !self.has_usable_group(call, &members) {
            return Ok(dispatched);
        }
        let rechecked = self.dispatch_on(call, &members).await?;
        if !matches!(rechecked, Dispatched::Waiting { .. }) {
            waiters.release(&call.call_id());
        }
        Ok(rechecked)
    }

    /// The membership of `op` changed: dispatches the calls this node's waiters of the op hold.
    pub async fn membership_changed(&self, op: &OpId) {
        let Some(waiters) = self.waiters else {
            return;
        };
        for (call_id, _) in waiters.held_for(Some(op)) {
            self.serve_waiter(waiters, call_id).await;
        }
    }

    /// The periodic pass over the waiters, the backstop of a lost notification and the liveness lease: dispatches
    /// a call whose group came unannounced and moves the `Wait` entry of every leased waiter two recheck
    /// intervals ahead. A waiter whose wait is over is let go: the reaper of its entry ends the wait.
    pub async fn renew_waiters(&self) {
        let Some(waiters) = self.waiters else {
            return;
        };
        for (call_id, held) in waiters.held_for(None) {
            let now = match self.backend.now().await {
                Ok(now) => now,
                Err(error) => {
                    tracing::warn!(%error, "the waiters were not renewed; the next pass or the reaper does");
                    return;
                }
            };
            if now >= held.until {
                waiters.release(&call_id);
                continue;
            }
            if !self.serve_waiter(waiters, call_id).await {
                continue;
            }
            if held.leased {
                self.renew_lease(waiters, call_id, held.until, now).await;
            }
        }
    }

    /// Serves the waiters for as long as the future runs: dispatches the calls of an op whose membership changed
    /// as the notification arrives, and every recheck interval runs the pass that backs up a lost notification
    /// and renews the leases. A subscription that ends or is refused is made again at the next pass.
    pub async fn serve(&self, notified: bool) {
        let mut pass = tokio::time::interval(self.recheck_interval);
        pass.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut events: Option<EventStream> = None;
        loop {
            if notified && events.is_none() {
                events = self.subscribe_to_membership().await;
            }
            tokio::select! {
                event = next_event(&mut events) => match event {
                    Some(Event::MembershipChanged { op }) => self.membership_changed(&op).await,
                    Some(_) => {}
                    None => events = None,
                },
                _ = pass.tick() => self.renew_waiters().await,
            }
        }
    }

    async fn subscribe_to_membership(&self) -> Option<EventStream> {
        match self.backend.subscribe(&[Channel::Membership]).await {
            Ok(events) => Some(events),
            Err(error) => {
                tracing::warn!(%error, "the waiters could not subscribe to membership changes; their pass polls");
                None
            }
        }
    }

    /// Dispatches the call of one waiter; answers whether the call still waits.
    async fn serve_waiter(&self, waiters: &Waiters, call_id: CallId) -> bool {
        match self.wake(call_id).await {
            Ok(Some(Dispatched::Waiting { .. })) => true,
            Ok(_) => {
                waiters.release(&call_id);
                false
            }
            Err(error) => {
                tracing::warn!(%call_id, %error, "a waiter did not dispatch its call; the next wake or the reaper does");
                true
            }
        }
    }

    async fn renew_lease(&self, waiters: &Waiters, call_id: CallId, until: Ts, now: Ts) {
        let lease = instant_after(now, self.recheck_interval.saturating_mul(2))
            .map_or(until, |at| at.min(until));
        match self.backend.wait(&call_id, until, Some(lease)).await {
            Ok(Transition::Applied(_)) => {}
            Ok(Transition::Stale) => waiters.release(&call_id),
            Err(error) => {
                tracing::warn!(%call_id, %error, "a waiter did not renew its lease; the next pass does");
            }
        }
    }
}

/// The next event, or `None` once the subscription ended; never ready while there is no subscription.
async fn next_event(events: &mut Option<EventStream>) -> Option<Event> {
    match events {
        Some(stream) => std::future::poll_fn(|context| stream.as_mut().poll_next(context)).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "waiters_test.rs"]
mod waiters_test;
