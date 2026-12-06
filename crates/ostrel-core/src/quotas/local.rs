//! The limiter a node keeps for the quotas it enforces itself: each node holds its share of a quota, with no
//! round trip to the Backend.
//!
//! A quota's share is its rate and burst divided by the nodes the Backend lists, the burst and the concurrency
//! limit rounded up so that no node's share is nothing. The cluster as a whole is therefore held to at most
//! the sum of the nodes' shares, which is the quota where it divides evenly, a little more where it does not,
//! and more still while a node count that was read up to ten seconds ago is stale.

use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroU32;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{Admission, NewCall, RateDecision, RateTerms, quota_key_hash};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{CallId, Ts};

use crate::node_clock::NodeClock;
use crate::quotas::applied::{AppliedQuota, local_quotas};
use crate::quotas::definition::QuotaTerms;

/// How long a node keeps the count of live nodes it read.
pub const NODE_COUNT_REFRESH: Duration = Duration::from_secs(10);

/// What one node of `nodes` may admit of a quota.
pub fn share(terms: &QuotaTerms, nodes: NonZeroU32) -> QuotaTerms {
    match *terms {
        QuotaTerms::Rate {
            rate_per_second,
            burst,
        } => QuotaTerms::Rate {
            rate_per_second: rate_per_second / f64::from(nodes.get()),
            burst: burst.div_ceil(nodes.get()).max(1),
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

/// What a call took, to give back what the Backend did not keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalReservation {
    rates: Vec<RateTaken>,
    slots: Vec<([u8; 32], CallId)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RateTaken {
    key_hash: [u8; 32],
    before: Option<i64>,
    after: i64,
}

/// The arrival times of the rates and the holders of the slots of one node.
#[derive(Debug, Default)]
pub struct LocalLedger {
    rates: HashMap<[u8; 32], i64>,
    slots: HashMap<[u8; 32], BTreeSet<CallId>>,
}

impl LocalLedger {
    /// Takes what the call needs of every quota or, if one has nothing left, takes nothing and names the first
    /// that refuses. A call that already holds a slot of a quota takes no second one.
    pub fn reserve(
        &mut self,
        demand: &[LocalDemand],
        call_id: CallId,
        now: Ts,
    ) -> Result<LocalReservation, Refusal> {
        let mut rates = Vec::new();
        let mut slots = Vec::new();
        for wanted in demand {
            match wanted.share {
                Share::Rate(terms) => {
                    let before = self.rates.get(&wanted.key_hash).copied();
                    match terms.decide(before, now) {
                        RateDecision::Allowed { tat_micros } => rates.push(RateTaken {
                            key_hash: wanted.key_hash,
                            before,
                            after: tat_micros,
                        }),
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
                    let held = holders.is_some_and(|holders| holders.contains(&call_id));
                    let taken = holders.map_or(0, BTreeSet::len);
                    if !held && taken >= usize::try_from(limit.get()).unwrap_or(usize::MAX) {
                        return Err(Refusal {
                            quota: wanted.name.clone(),
                            retry_after: Duration::ZERO,
                        });
                    }
                    if !held {
                        slots.push((wanted.key_hash, call_id));
                    }
                }
            }
        }
        for taken in &rates {
            self.rates.insert(taken.key_hash, taken.after);
        }
        for (key_hash, call_id) in &slots {
            self.slots.entry(*key_hash).or_default().insert(*call_id);
        }
        Ok(LocalReservation { rates, slots })
    }

    /// Gives back what the reservation took: the slots, and the arrival time of a rate that no other call has
    /// moved since.
    pub fn release(&mut self, reservation: &LocalReservation) {
        for taken in &reservation.rates {
            if self.rates.get(&taken.key_hash) == Some(&taken.after) {
                match taken.before {
                    Some(before) => self.rates.insert(taken.key_hash, before),
                    None => self.rates.remove(&taken.key_hash),
                };
            }
        }
        self.release_slots(reservation);
    }

    /// Gives back the slots of the reservation and keeps the rates it took.
    pub fn release_slots(&mut self, reservation: &LocalReservation) {
        for (key_hash, call_id) in &reservation.slots {
            self.drop_slots(*key_hash, &[*call_id]);
        }
    }

    /// The calls holding a slot of the key, in order.
    pub fn holders(&self, key_hash: [u8; 32]) -> Vec<CallId> {
        self.slots
            .get(&key_hash)
            .map_or_else(Vec::new, |holders| holders.iter().copied().collect())
    }

    pub fn drop_slots(&mut self, key_hash: [u8; 32], calls: &[CallId]) {
        if let Some(holders) = self.slots.get_mut(&key_hash) {
            for call in calls {
                holders.remove(call);
            }
            if holders.is_empty() {
                self.slots.remove(&key_hash);
            }
        }
    }
}

#[derive(Debug, Default)]
struct LocalState {
    ledger: LocalLedger,
    nodes: Option<NodeCount>,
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
    /// is answered as the Backend answers a throttled one and never reaches it. What the node took is given
    /// back where the Backend did not keep the call: all of it for a call that was throttled or provably not
    /// admitted, the slots only for a call that attached to another or conflicted, since it still spent its
    /// rate. A call whose admission may have run keeps what it took, and the slot of a call that never
    /// existed is pruned when its quota is next at its limit.
    pub async fn admit(
        &self,
        backend: &dyn Backend,
        clock: &NodeClock,
        quotas: &[AppliedQuota],
        call: NewCall,
    ) -> Result<Admission, BackendError> {
        let local: Vec<&AppliedQuota> = local_quotas(quotas).collect();
        if local.is_empty() {
            return backend.admit(call).await;
        }
        let nodes = self.live_nodes(backend, clock).await;
        let demand: Vec<LocalDemand> = local
            .iter()
            .map(|quota| demand_of(quota, nodes))
            .collect::<Result<_, _>>()
            .map_err(|source| BackendError::NotExecuted {
                source: Box::new(source),
            })?;
        self.prune_slots_at_their_limit(backend, &demand).await;
        let now = clock
            .backend_now()
            .map_err(|source| BackendError::NotExecuted {
                source: Box::new(source),
            })?;
        let reservation = match self.state().ledger.reserve(&demand, call.call_id, now) {
            Ok(reservation) => reservation,
            Err(Refusal { quota, retry_after }) => {
                return Ok(Admission::Throttled { quota, retry_after });
            }
        };
        let answer = backend.admit(call).await;
        let mut state = self.state();
        match &answer {
            Ok(Admission::Admitted { .. }) => {}
            Ok(Admission::Attached { .. } | Admission::Conflict { .. }) => {
                state.ledger.release_slots(&reservation);
            }
            Ok(Admission::Throttled { .. }) => state.ledger.release(&reservation),
            Err(error) if error.proves_not_executed() => state.ledger.release(&reservation),
            Err(_may_have_run) => {}
        }
        drop(state);
        answer
    }

    /// The number of live nodes as this node last read it, read again once ten seconds have passed. A node
    /// that cannot read it keeps the last count, and counts itself alone until it has read one.
    async fn live_nodes(&self, backend: &dyn Backend, clock: &NodeClock) -> NonZeroU32 {
        let now = clock.local_now();
        let known = self.state().nodes;
        if let Some(known) = known
            && now.unix_micros() - known.read_at.unix_micros()
                < i64::try_from(NODE_COUNT_REFRESH.as_micros()).unwrap_or(i64::MAX)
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
    /// all taken. A call whose record cannot be read keeps its slot.
    async fn prune_slots_at_their_limit(&self, backend: &dyn Backend, demand: &[LocalDemand]) {
        for wanted in demand {
            let Share::Slots(limit) = wanted.share else {
                continue;
            };
            let holders = self.state().ledger.holders(wanted.key_hash);
            if holders.len() < usize::try_from(limit.get()).unwrap_or(usize::MAX) {
                continue;
            }
            let mut ended = Vec::new();
            for holder in holders {
                match backend.call(&holder).await {
                    Ok(Some(record)) if !record.state.is_terminal() => {}
                    Ok(Some(_) | None) => ended.push(holder),
                    Err(_unreadable) => {}
                }
            }
            self.state().ledger.drop_slots(wanted.key_hash, &ended);
        }
    }

    fn state(&self) -> MutexGuard<'_, LocalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the share of quota `{quota}` cannot be enforced: {error}")]
struct ShareUnenforceable {
    quota: String,
    error: ostrel_backend::types::QuotaTermsError,
}

fn demand_of(quota: &AppliedQuota, nodes: NonZeroU32) -> Result<LocalDemand, ShareUnenforceable> {
    let key_hash = quota_key_hash(&quota.name, &quota.key);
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
