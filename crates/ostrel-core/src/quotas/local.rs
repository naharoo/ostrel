//! The limiter a node keeps for the quotas it enforces itself: each node holds its share of a quota, with no
//! round trip to the Backend.
//!
//! A quota's share is its rate divided by the nodes the Backend lists, its burst divided by them and rounded
//! down, and its concurrency limit divided by them and rounded up. No share is nothing: a burst smaller than
//! the node count gives each node one. The cluster as a whole is therefore held to at most the quota's burst,
//! except where the burst is smaller than the node count and every node admits one, and to at most the
//! concurrency limit plus what rounding up adds, with more of either while a node count that was read up to ten
//! seconds ago is stale.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{Admission, NewCall, RateDecision, RateTerms};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use crate::node_clock::NodeClock;
use crate::quotas::applied::{AppliedQuota, local_quotas};
use crate::quotas::definition::QuotaTerms;

/// How long a node keeps the count of live nodes it read.
pub const NODE_COUNT_REFRESH: Duration = Duration::from_secs(10);

/// How far behind the latest arrival a reading of Backend time may be and still be a late reading of a task that
/// was descheduled between reading the clock and reserving: it is decided as arriving with the latest one. A
/// reading further behind is Backend time coming back after a jump ahead.
pub const LATE_READING: Duration = Duration::from_secs(10);

/// What one node of `nodes` may admit of a quota.
pub fn share(terms: &QuotaTerms, nodes: NonZeroU32) -> QuotaTerms {
    match *terms {
        QuotaTerms::Rate {
            rate_per_second,
            burst,
        } => QuotaTerms::Rate {
            rate_per_second: rate_per_second / f64::from(nodes.get()),
            burst: (burst / nodes).max(1),
        },
        QuotaTerms::Concurrency { max_in_flight } => QuotaTerms::Concurrency {
            max_in_flight: max_in_flight.div_ceil(nodes.get()).max(1),
        },
    }
}

/// What a call takes of one local quota.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalDemand {
    pub name: String,
    pub key_hash: [u8; 32],
    pub share: Share,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Share {
    Rate(RateTerms),
    Slots(NonZeroU32),
}

/// A quota that has nothing left for a call, and how long until it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub quota: String,
    pub retry_after: Duration,
}

/// One call's arrival at a rate key, still awaiting the answer that settles or gives it back.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RateArrival {
    call_id: CallId,
    at_micros: i64,
    interval_micros: i64,
}

/// What a run of settled arrivals does to a key's arrival time `t`: `max(t + carry, floor)`. Arrivals fold in
/// order, and the fold of two such runs is again such a run, so settled arrivals take one entry between the
/// unsettled ones, wherever they sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SettledRun {
    carry: i64,
    floor: i64,
}

impl SettledRun {
    fn of(arrival: &RateArrival) -> Self {
        Self {
            carry: arrival.interval_micros,
            floor: arrival.at_micros.saturating_add(arrival.interval_micros),
        }
    }

    fn then(self, next: Self) -> Self {
        Self {
            carry: self.carry.saturating_add(next.carry),
            floor: self.floor.saturating_add(next.carry).max(next.floor),
        }
    }

    fn apply(self, tat: Option<i64>) -> i64 {
        tat.map_or(self.floor, |tat| {
            tat.saturating_add(self.carry).max(self.floor)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RateEntry {
    Settled(SettledRun),
    Unsettled(RateArrival),
}

/// The arrivals of a rate key in time order, the settled ones folded into runs: the key holds one entry per
/// unsettled arrival and at most one more between each, however long an arrival stays unsettled.
#[derive(Debug, Default)]
struct RateKey {
    entries: Vec<RateEntry>,
}

impl RateKey {
    fn tat(&self) -> Option<i64> {
        self.entries.iter().fold(None, |tat, entry| {
            Some(match entry {
                RateEntry::Settled(run) => run.apply(tat),
                RateEntry::Unsettled(arrival) => SettledRun::of(arrival).apply(tat),
            })
        })
    }

    fn holds(&self, call_id: CallId) -> bool {
        self.entries.iter().any(
            |entry| matches!(entry, RateEntry::Unsettled(arrival) if arrival.call_id == call_id),
        )
    }

    fn position(&self, call_id: CallId) -> Option<usize> {
        self.entries.iter().position(
            |entry| matches!(entry, RateEntry::Unsettled(arrival) if arrival.call_id == call_id),
        )
    }

    fn settle(&mut self, call_id: CallId) {
        let Some(entry) = self.entries.iter_mut().find(
            |entry| matches!(entry, RateEntry::Unsettled(arrival) if arrival.call_id == call_id),
        ) else {
            return;
        };
        let RateEntry::Unsettled(arrival) = &*entry else {
            return;
        };
        *entry = RateEntry::Settled(SettledRun::of(arrival));
        self.merge_runs();
    }

    fn give_back(&mut self, call_id: CallId) {
        if let Some(index) = self.position(call_id) {
            self.entries.remove(index);
            self.merge_runs();
        }
    }

    fn merge_runs(&mut self) {
        let mut merged: Vec<RateEntry> = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            match (merged.last_mut(), entry) {
                (Some(RateEntry::Settled(before)), RateEntry::Settled(run)) => {
                    *before = before.then(run);
                }
                (_, entry) => merged.push(entry),
            }
        }
        self.entries = merged;
    }

    #[cfg(test)]
    fn entries(&self) -> usize {
        self.entries.len()
    }

    fn is_passed(&self, now: i64) -> bool {
        match self.entries.as_slice() {
            [] => true,
            [RateEntry::Settled(run)] => run.floor <= now,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    settled: bool,
}

/// What a call whose admission is not over holds, and until when the node waits for its answer.
#[derive(Debug)]
struct Pending {
    /// How many admissions of the call are awaiting the Backend's answer: what it holds is never settled by its
    /// deadline passing while any is, so the answer, when it comes, finds what to give back.
    in_flight: u32,
    until: Ts,
    rates: Vec<[u8; 32]>,
    slots: Vec<[u8; 32]>,
}

/// The arrival times of the rates and the holders of the slots of one node. What a call took stays the call's
/// until its admission is answered or its deadline has passed, so it can be given back exactly, a resend of the
/// call takes nothing a second time, and no slot is pruned while its call may be about to exist.
#[derive(Debug, Default)]
pub struct LocalLedger {
    rates: HashMap<[u8; 32], RateKey>,
    slots: HashMap<[u8; 32], BTreeMap<CallId, Slot>>,
    pending: HashMap<CallId, Pending>,
    /// The last holder a prune of each key read, where the next prune of the key goes on. A cursor lives as
    /// long as its key has holders.
    prune_cursors: HashMap<[u8; 32], CallId>,
    /// The latest arrival the ledger has seen. A call that arrives earlier is decided as arriving then, so
    /// arrivals are in time order whatever order the node's tasks reach the ledger in, and a key whose arrival
    /// time has passed can be forgotten.
    latest: Option<Ts>,
    /// Whether the readings since the last one that was not behind the latest include one more than
    /// [`LATE_READING`] behind it, which has been warned of.
    behind_the_latest: bool,
}

impl LocalLedger {
    /// Takes what the call needs of every quota or, if one has nothing left, takes nothing and names the first
    /// that refuses. What the call already took, by an earlier try of the same call id, is not taken again.
    pub fn reserve(
        &mut self,
        demand: &[LocalDemand],
        call_id: CallId,
        now: Ts,
        until: Ts,
    ) -> Result<(), Refusal> {
        let now = self.decision_time(now);
        self.latest = Some(now);
        self.settle_waited_out(now);
        self.forget_rates_passed(now);
        let mut arrivals = Vec::new();
        let mut slots = Vec::new();
        for wanted in demand {
            match wanted.share {
                Share::Rate(terms) => {
                    let key = self.rates.get(&wanted.key_hash);
                    if key.is_some_and(|key| key.holds(call_id)) {
                        continue;
                    }
                    match terms.decide(key.and_then(RateKey::tat), now) {
                        RateDecision::Allowed { .. } => arrivals.push((
                            wanted.key_hash,
                            RateArrival {
                                call_id,
                                at_micros: now.unix_micros(),
                                interval_micros: terms.interval_micros(),
                            },
                        )),
                        RateDecision::Denied { retry_after } => {
                            return Err(Refusal {
                                quota: wanted.name.clone(),
                                retry_after,
                            });
                        }
                    }
                }
                Share::Slots(limit) => {
                    let holders = self.slots.get(&wanted.key_hash);
                    let held = holders.is_some_and(|holders| holders.contains_key(&call_id));
                    let taken = holders.map_or(0, BTreeMap::len);
                    if !held && taken >= usize::try_from(limit.get()).unwrap_or(usize::MAX) {
                        return Err(Refusal {
                            quota: wanted.name.clone(),
                            retry_after: Duration::ZERO,
                        });
                    }
                    if !held {
                        slots.push(wanted.key_hash);
                    }
                }
            }
        }
        let entry = self.pending.entry(call_id).or_insert_with(|| Pending {
            in_flight: 0,
            until,
            rates: Vec::new(),
            slots: Vec::new(),
        });
        entry.until = until;
        entry.in_flight += 1;
        for (key_hash, arrival) in arrivals {
            entry.rates.push(key_hash);
            self.rates
                .entry(key_hash)
                .or_default()
                .entries
                .push(RateEntry::Unsettled(arrival));
        }
        for key_hash in slots {
            entry.slots.push(key_hash);
            self.slots
                .entry(key_hash)
                .or_default()
                .insert(call_id, Slot { settled: false });
        }
        Ok(())
    }

    /// The time a call arriving at `now` is decided at: the latest arrival the ledger has seen when `now` is
    /// behind it, and `now` otherwise. Time handed back would refill rates the node already spent, so a reading
    /// that came back after a jump ahead refills nothing until readings pass the latest: the node admits less,
    /// by at most the size of the jump times the rate, and never more. A reading more than [`LATE_READING`]
    /// behind is warned of once, until a reading is no longer behind.
    fn decision_time(&mut self, now: Ts) -> Ts {
        let Some(latest) = self.latest.filter(|latest| *latest > now) else {
            self.behind_the_latest = false;
            return now;
        };
        let lag = latest.unix_micros().saturating_sub(now.unix_micros());
        let late = lag > i64::try_from(LATE_READING.as_micros()).unwrap_or(i64::MAX);
        if late && !self.behind_the_latest {
            tracing::warn!(
                behind_by_micros = lag,
                "Backend time read behind the latest this node has read: the clock of the Backend jumped and came back, and the local rates refill nothing until the readings pass the latest"
            );
        }
        self.behind_the_latest |= late;
        latest
    }

    /// One admission of the call is no longer awaiting an answer, which may still come as it ran: what the call
    /// took is kept for its resend until its deadline has passed and no other admission of it is in flight.
    pub fn end_flight(&mut self, call_id: CallId) {
        if let Some(pending) = self.pending.get_mut(&call_id) {
            pending.in_flight = pending.in_flight.saturating_sub(1);
        }
    }

    /// Keeps what the call took: its admission was answered with a call.
    pub fn settle(&mut self, call_id: CallId) {
        if let Some(pending) = self.pending.remove(&call_id) {
            self.settle_taken(call_id, &pending);
        }
    }

    /// Takes the slots of the call that it does not hold yet, though a share is full: the call was let through
    /// on its record's word and the Backend may have admitted it, so it counts like any call whose admission is
    /// under way, settled or given back with the rest of what the call took.
    pub fn hold_slots_beyond_the_share(&mut self, demand: &[LocalDemand], call_id: CallId) {
        for wanted in demand {
            if !matches!(wanted.share, Share::Slots(_)) {
                continue;
            }
            let holders = self.slots.entry(wanted.key_hash).or_default();
            if let Entry::Vacant(vacant) = holders.entry(call_id) {
                vacant.insert(Slot { settled: false });
                if let Some(pending) = self.pending.get_mut(&call_id) {
                    pending.slots.push(wanted.key_hash);
                }
            }
        }
    }

    /// Gives back everything the call took, whatever other calls took since.
    pub fn release(&mut self, call_id: CallId) {
        if let Some(pending) = self.pending.remove(&call_id) {
            for key_hash in &pending.rates {
                if let Some(key) = self.rates.get_mut(key_hash) {
                    key.give_back(call_id);
                }
            }
            self.drop_taken_slots(call_id, &pending);
        }
    }

    /// Gives back the slots of the call and keeps the rate it took: it spent the rate and holds no call.
    pub fn release_slots(&mut self, call_id: CallId) {
        if let Some(pending) = self.pending.remove(&call_id) {
            self.settle_rates(call_id, &pending);
            self.drop_taken_slots(call_id, &pending);
        }
    }

    /// How many entries a rate key holds.
    #[cfg(test)]
    pub(crate) fn rate_entries(&self, key_hash: [u8; 32]) -> usize {
        self.rates.get(&key_hash).map_or(0, RateKey::entries)
    }

    /// Where the next prune of the key goes on, if a prune of it stopped short.
    pub fn prune_cursor(&self, key_hash: [u8; 32]) -> Option<CallId> {
        self.prune_cursors.get(&key_hash).copied()
    }

    /// Records the last holder a prune of the key read, unless the key has no holders.
    pub fn set_prune_cursor(&mut self, key_hash: [u8; 32], last: CallId) {
        if self.slots.contains_key(&key_hash) {
            self.prune_cursors.insert(key_hash, last);
        }
    }

    pub fn clear_prune_cursor(&mut self, key_hash: [u8; 32]) {
        self.prune_cursors.remove(&key_hash);
    }

    #[cfg(test)]
    pub(crate) fn prune_cursor_count(&self) -> usize {
        self.prune_cursors.len()
    }

    /// The theoretical arrival time of a rate key, none for a key nobody took.
    #[cfg(test)]
    pub(crate) fn rate_tat(&self, key_hash: [u8; 32]) -> Option<i64> {
        self.rates.get(&key_hash).and_then(RateKey::tat)
    }

    /// The calls holding a slot of the key, in order.
    pub fn holders(&self, key_hash: [u8; 32]) -> Vec<CallId> {
        self.slots
            .get(&key_hash)
            .map_or_else(Vec::new, |holders| holders.keys().copied().collect())
    }

    /// Up to `reads` of the holders whose slot may be pruned, in order from the one after `after` and wrapping
    /// to the start, when every slot of the key is taken: the calls whose admission is over. A holder whose
    /// admission is still in flight is not among them.
    pub fn prunable_holders(
        &self,
        key_hash: [u8; 32],
        limit: NonZeroU32,
        after: Option<CallId>,
        reads: usize,
    ) -> Vec<CallId> {
        let Some(holders) = self.slots.get(&key_hash) else {
            return Vec::new();
        };
        if holders.len() < usize::try_from(limit.get()).unwrap_or(usize::MAX) {
            return Vec::new();
        }
        let settled: Vec<CallId> = holders
            .iter()
            .filter(|(_, slot)| slot.settled)
            .map(|(call_id, _)| *call_id)
            .collect();
        from_after(settled, after.as_ref(), reads)
    }

    /// Drops the slots of the calls, which must have been settled.
    pub fn drop_slots(&mut self, key_hash: [u8; 32], calls: &[CallId]) {
        if let Some(holders) = self.slots.get_mut(&key_hash) {
            for call in calls {
                if holders.get(call).is_some_and(|slot| slot.settled) {
                    holders.remove(call);
                }
            }
            if holders.is_empty() {
                self.slots.remove(&key_hash);
                self.prune_cursors.remove(&key_hash);
            }
        }
    }

    fn settle_waited_out(&mut self, now: Ts) {
        let waited_out: Vec<CallId> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.in_flight == 0 && pending.until <= now)
            .map(|(call_id, _)| *call_id)
            .collect();
        for call_id in waited_out {
            self.settle(call_id);
        }
    }

    /// Forgets the rate keys nobody holds an unsettled arrival at and whose arrival time is not after `now`: a
    /// key with no state decides as one whose time has passed.
    fn forget_rates_passed(&mut self, now: Ts) {
        let now = now.unix_micros();
        self.rates.retain(|_, key| !key.is_passed(now));
    }

    /// Up to `reads` of the slots whose call's admission is over, which a sweep may find ended, in order from
    /// the one after `after` and wrapping to the start, each at most once.
    pub fn settled_holders(&self, after: Option<&Holder>, reads: usize) -> Vec<Holder> {
        let settled: Vec<Holder> = self
            .slots
            .iter()
            .flat_map(|(key_hash, holders)| {
                holders
                    .iter()
                    .filter(|(_, slot)| slot.settled)
                    .map(|(call_id, _)| (*key_hash, *call_id))
            })
            .collect();
        from_after(settled, after, reads)
    }

    fn settle_taken(&mut self, call_id: CallId, pending: &Pending) {
        self.settle_rates(call_id, pending);
        for key_hash in &pending.slots {
            if let Some(slot) = self
                .slots
                .get_mut(key_hash)
                .and_then(|holders| holders.get_mut(&call_id))
            {
                slot.settled = true;
            }
        }
    }

    fn settle_rates(&mut self, call_id: CallId, pending: &Pending) {
        for key_hash in &pending.rates {
            if let Some(key) = self.rates.get_mut(key_hash) {
                key.settle(call_id);
            }
        }
    }

    fn drop_taken_slots(&mut self, call_id: CallId, pending: &Pending) {
        for key_hash in &pending.slots {
            if let Some(holders) = self.slots.get_mut(key_hash) {
                holders.remove(&call_id);
                if holders.is_empty() {
                    self.slots.remove(key_hash);
                    self.prune_cursors.remove(key_hash);
                }
            }
        }
    }
}

/// A slot's quota key and the call that holds it.
type Holder = ([u8; 32], CallId);

/// Up to `reads` of `items`, sorted, starting after `after` (or at the start) and wrapping around once.
fn from_after<T: Ord + Clone>(mut items: Vec<T>, after: Option<&T>, reads: usize) -> Vec<T> {
    items.sort_unstable();
    let start = after.map_or(0, |after| items.partition_point(|item| item <= after));
    let start = start.min(items.len());
    items.rotate_left(start);
    items.truncate(reads);
    items
}

#[derive(Debug, Default)]
struct LocalState {
    ledger: LocalLedger,
    nodes: Option<NodeCount>,
    /// When the node's last sweep of the slots of ended calls finished its batch, by its local clock.
    swept_at: Option<Ts>,
    /// How many reads the sweep under way has left of its batch; none when no sweep is under way.
    sweep_reads_left: usize,
    /// The last slot a sweep read, where the next sweep goes on.
    sweep_cursor: Option<Holder>,
}

/// How long a node keeps the slot of an ended call that no admission at its limit has pruned.
pub const SLOT_SWEEP_INTERVAL: Duration = NODE_COUNT_REFRESH;

/// The most records one sweep of ended slots reads.
const SLOT_SWEEP_READS: usize = 1_024;

/// The most records an admission at a limit reads of one quota's holders before it decides: the next admission
/// goes on after them, so a slot of an ended call behind running ones is found within a bounded number of
/// admissions and a call throttled before then is a call the quota had room for, never one it should refuse.
const PRUNE_READS: usize = 16;

fn refuses_a_share_of_slots(demand: &[LocalDemand], refusal: &Refusal) -> bool {
    demand
        .iter()
        .any(|wanted| wanted.name == refusal.quota && matches!(wanted.share, Share::Slots(_)))
}

/// Whether a Dedup Record exists for the key of `call`, so that the Backend answers it as a duplicate, which
/// takes no slot. A record that cannot be read is no record: the call stays refused.
async fn names_a_dedup_record(backend: &dyn Backend, call: &NewCall) -> bool {
    call.dedup.is_some()
        && backend
            .dedup_record(&call.op, &call.record.scope, &call.record.idempotency_key)
            .await
            .is_ok_and(|record| record.is_some())
}

/// While an admission awaits the Backend: if the admission is dropped before it is answered, what the call took
/// stays for its resend until the deadline has passed.
struct InFlight<'a> {
    quotas: &'a LocalQuotas,
    call_id: CallId,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.quotas.state().ledger.end_flight(self.call_id);
    }
}

#[derive(Debug, Clone, Copy)]
struct NodeCount {
    live: NonZeroU32,
    read_at: Ts,
}

/// The local quotas of a node, and the admission of the calls they hold.
#[derive(Debug, Default)]
pub struct LocalQuotas {
    state: Mutex<LocalState>,
}

impl LocalQuotas {
    /// Admits `call` in the Backend once the node's own quotas have room for it. A call a local quota refuses
    /// is answered as the Backend answers a throttled one and never reaches it, except a call that a full share
    /// of slots refuses while a Dedup Record names its key: it reaches the Backend with its rates reserved and
    /// no slot, because a duplicate is never throttled by concurrency, and takes its slots if the Backend then
    /// admits it or may have, though a share is full; a share the node cannot enforce is its own error. What the node took is given back where the Backend did not keep the call: all of
    /// it for a call that was throttled or provably not admitted, the slots only for a call that attached to
    /// another or conflicted, since it still spent its rate. A call whose admission may have run keeps what it
    /// took, for its resend to find, until its deadline has passed.
    pub async fn admit(
        &self,
        backend: &dyn Backend,
        clock: &NodeClock,
        quotas: &[AppliedQuota],
        call: NewCall,
    ) -> Result<Admission, LocalAdmitError> {
        let local: Vec<&AppliedQuota> = local_quotas(quotas).collect();
        if local.is_empty() {
            return Ok(backend.admit(call).await?);
        }
        let nodes = self.live_nodes(backend, clock).await;
        let demand: Vec<LocalDemand> = local
            .iter()
            .map(|quota| demand_of(quota, nodes))
            .collect::<Result<_, _>>()?;
        let now = clock.backend_now().map_err(|source| {
            LocalAdmitError::Backend(BackendError::NotExecuted {
                source: Box::new(source),
            })
        })?;
        self.state().ledger.settle_waited_out(now);
        self.prune_slots_at_their_limit(backend, &demand).await;
        let call_id = call.call_id;
        let mut reserved =
            self.state()
                .ledger
                .reserve(&demand, call_id, now, local_deadline(now, call.timeout));
        let mut let_through = false;
        if let Err(refusal) = &reserved
            && refuses_a_share_of_slots(&demand, refusal)
            && names_a_dedup_record(backend, &call).await
        {
            let_through = true;
            let rates: Vec<LocalDemand> = demand
                .iter()
                .filter(|wanted| matches!(wanted.share, Share::Rate(_)))
                .cloned()
                .collect();
            reserved = self.state().ledger.reserve(
                &rates,
                call_id,
                now,
                local_deadline(now, call.timeout),
            );
        }
        if let Err(Refusal { quota, retry_after }) = reserved {
            return Ok(Admission::Throttled { quota, retry_after });
        }
        let flight = InFlight {
            quotas: self,
            call_id,
        };
        let answer = self.admit_beside_the_sweep(backend, clock, call).await;
        let mut state = self.state();
        match &answer {
            Ok(Admission::Admitted { .. }) => {
                if let_through {
                    state.ledger.hold_slots_beyond_the_share(&demand, call_id);
                }
                state.ledger.settle(call_id);
            }
            Ok(Admission::Attached { .. } | Admission::Conflict { .. }) => {
                state.ledger.release_slots(call_id);
            }
            Ok(Admission::Throttled { .. }) => state.ledger.release(call_id),
            Err(error) if error.proves_not_executed() => state.ledger.release(call_id),
            Err(_may_have_run) => {
                if let_through {
                    state.ledger.hold_slots_beyond_the_share(&demand, call_id);
                }
            }
        }
        drop(state);
        drop(flight);
        Ok(answer?)
    }

    /// The Backend's answer to the admission, while the sweep of ended slots reads beside it: the sweep never
    /// delays the answer, and what it read before the answer came is kept.
    async fn admit_beside_the_sweep(
        &self,
        backend: &dyn Backend,
        clock: &NodeClock,
        call: NewCall,
    ) -> Result<Admission, BackendError> {
        let mut admission = std::pin::pin!(backend.admit(call));
        let mut sweep = std::pin::pin!(self.sweep_ended_slots(backend, clock));
        let mut sweeping = true;
        loop {
            tokio::select! {
                biased;
                () = &mut sweep, if sweeping => sweeping = false,
                answer = &mut admission => return answer,
            }
        }
    }

    /// The number of live nodes as this node last read it, read again once ten seconds have passed or when the
    /// local clock went back before the reading. A node that cannot read it keeps the last count, and counts
    /// itself alone until it has read one.
    async fn live_nodes(&self, backend: &dyn Backend, clock: &NodeClock) -> NonZeroU32 {
        let now = clock.local_now();
        let known = self.state().nodes;
        let refresh = i64::try_from(NODE_COUNT_REFRESH.as_micros()).unwrap_or(i64::MAX);
        if let Some(known) = known
            && (0..refresh).contains(&(now.unix_micros() - known.read_at.unix_micros()))
        {
            return known.live;
        }
        match backend.nodes().await {
            Ok(listed) => {
                let live = u32::try_from(listed.len())
                    .ok()
                    .and_then(NonZeroU32::new)
                    .unwrap_or(NonZeroU32::MIN);
                self.state().nodes = Some(NodeCount { live, read_at: now });
                live
            }
            Err(error) => {
                tracing::warn!(%error, "the live nodes could not be counted; keeping the last count");
                known.map_or(NonZeroU32::MIN, |known| known.live)
            }
        }
    }

    /// Drops the slots of calls that ended or that the Backend no longer holds, for the quotas whose slots are
    /// all taken. A call whose admission is in flight, or whose record cannot be read, keeps its slot.
    async fn prune_slots_at_their_limit(&self, backend: &dyn Backend, demand: &[LocalDemand]) {
        for wanted in demand {
            let Share::Slots(limit) = wanted.share else {
                continue;
            };
            let holders = {
                let state = self.state();
                state.ledger.prunable_holders(
                    wanted.key_hash,
                    limit,
                    state.ledger.prune_cursor(wanted.key_hash),
                    PRUNE_READS,
                )
            };
            let mut ended = Vec::new();
            for holder in &holders {
                match backend.call(holder).await {
                    Ok(Some(record)) if !record.state.is_terminal() => {}
                    Ok(Some(_) | None) => ended.push(*holder),
                    Err(_unreadable) => {}
                }
            }
            let mut state = self.state();
            match holders.last() {
                Some(last) => state.ledger.set_prune_cursor(wanted.key_hash, *last),
                None => state.ledger.clear_prune_cursor(wanted.key_hash),
            }
            state.ledger.drop_slots(wanted.key_hash, &ended);
        }
    }

    /// Forgets the slots of the calls that ended, whatever their key's limit: the keys come from the calls, so a
    /// key under its limit would keep the slots of ended calls for good. A sweep is a batch of at most
    /// [`SLOT_SWEEP_READS`] reads that goes on after the last slot read, and the next batch is due one
    /// [`SLOT_SWEEP_INTERVAL`] after the last one finished. A sweep that an admission's answer cuts short goes on
    /// with the next admission and does not wait for the interval, so a batch ends within the admissions it
    /// takes whatever time each read took; a slot is dropped as soon as its call is found ended. A record that
    /// cannot be read leaves its slot for a later sweep.
    async fn sweep_ended_slots(&self, backend: &dyn Backend, clock: &NodeClock) {
        let (holders, ends_with_the_ledger) = {
            let mut state = self.state();
            if state.sweep_reads_left == 0 {
                let now = clock.local_now();
                let interval = i64::try_from(SLOT_SWEEP_INTERVAL.as_micros()).unwrap_or(i64::MAX);
                if let Some(swept) = state.swept_at
                    && (0..interval).contains(&(now.unix_micros() - swept.unix_micros()))
                {
                    return;
                }
                state.sweep_reads_left = SLOT_SWEEP_READS;
            }
            let wanted = state.sweep_reads_left;
            let holders = state
                .ledger
                .settled_holders(state.sweep_cursor.as_ref(), wanted);
            let ends_with_the_ledger = holders.len() < wanted;
            (holders, ends_with_the_ledger)
        };
        for (key_hash, holder) in holders {
            let read = backend.call(&holder).await;
            let mut state = self.state();
            state.sweep_cursor = Some((key_hash, holder));
            state.sweep_reads_left = state.sweep_reads_left.saturating_sub(1);
            match read {
                Ok(Some(record)) if !record.state.is_terminal() => {}
                Ok(Some(_) | None) => state.ledger.drop_slots(key_hash, &[holder]),
                Err(_unreadable) => {}
            }
        }
        let mut state = self.state();
        if ends_with_the_ledger || state.sweep_reads_left == 0 {
            state.sweep_reads_left = 0;
            state.swept_at = Some(clock.local_now());
        }
    }

    fn state(&self) -> MutexGuard<'_, LocalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why a node did not admit a call: its own share of a quota cannot be enforced, which is the quota's
/// definition and not the Backend's doing, or the Backend failed.
#[derive(Debug, thiserror::Error)]
pub enum LocalAdmitError {
    #[error(transparent)]
    ShareUnenforceable(#[from] ShareUnenforceable),
    #[error(transparent)]
    Backend(#[from] BackendError),
}

#[derive(Debug, thiserror::Error)]
#[error("the share of quota `{quota}` cannot be enforced: {error}")]
pub struct ShareUnenforceable {
    quota: String,
    error: ostrel_backend::types::QuotaTermsError,
}

#[cfg(test)]
impl ShareUnenforceable {
    pub(crate) fn of_a_quota_burst_beyond_a_year() -> Self {
        Self {
            quota: "per-tenant".to_owned(),
            error: ostrel_backend::types::QuotaTermsError::RateOutOfRange,
        }
    }
}

fn demand_of(quota: &AppliedQuota, nodes: NonZeroU32) -> Result<LocalDemand, ShareUnenforceable> {
    let key_hash = quota.key_hash();
    let share = match share(&quota.terms, nodes) {
        QuotaTerms::Rate {
            rate_per_second,
            burst,
        } => Share::Rate(RateTerms::new(rate_per_second, burst).map_err(|error| {
            ShareUnenforceable {
                quota: quota.name.clone(),
                error,
            }
        })?),
        QuotaTerms::Concurrency { max_in_flight } => {
            Share::Slots(NonZeroU32::new(max_in_flight).unwrap_or(NonZeroU32::MIN))
        }
    };
    Ok(LocalDemand {
        name: quota.name.clone(),
        key_hash,
        share,
    })
}

#[cfg(test)]
#[path = "local_test.rs"]
mod local_test;

/// When a call admitted at `now` is over, as far as the quotas this node holds for it are concerned.
fn local_deadline(now: Ts, timeout: Duration) -> Ts {
    ostrel_backend::instant_after(now, timeout).unwrap_or(now)
}
