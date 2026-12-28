use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

use ostrel_backend::types::{
    Confirmation, HoldState, QuotaReservation, QuotaTerms, ReservationRequestId, Reserved,
    SlotHold, SlotHoldCursor,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::quotas::QuotasState;
use super::time::{TtlError, expires_at};

type KeyHash = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Slot,
    /// A rate key's consumption, which is given back only while the key stands where the holder left it.
    Rate {
        before: Option<i64>,
        after: i64,
    },
}

/// What a holder has taken under one quota key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hold {
    kind: Kind,
    /// The requests that asked for the place and have not given it up: the place is freed when the last gives it
    /// up, if nobody confirmed it.
    claims: BTreeSet<ReservationRequestId>,
    confirmed: bool,
    /// Where the lease of an unconfirmed place, and of a rate place however confirmed, ends.
    lapses_at: Ts,
}

impl Hold {
    fn lapsed(&self, now: Ts) -> bool {
        !self.confirmed && self.lapses_at <= now
    }
}

/// The places the calls of other shards hold under the quota keys this shard enforces.
#[derive(Debug, Default)]
pub(crate) struct ReservationsState {
    holds: BTreeMap<KeyHash, BTreeMap<CallId, Hold>>,
}

impl ReservationsState {
    /// Takes the holder a place under the quota, as [`ostrel_backend::ShardableBackend::reserve_quota`] says.
    pub(crate) fn reserve(
        &mut self,
        quotas: &mut QuotasState,
        request: &QuotaReservation,
        now: Ts,
    ) -> Result<Reserved, TtlError> {
        let lapses_at = expires_at(now, request.lease)?;
        let key = request.terms.key_hash();
        self.forget_lapsed_rates(&key, now);
        if let Some(hold) = self
            .holds
            .get_mut(&key)
            .and_then(|holds| holds.get_mut(&request.holder))
        {
            hold.claims.insert(request.request.clone());
            hold.lapses_at = hold.lapses_at.max(lapses_at);
            return Ok(Reserved::Taken);
        }
        match &request.terms {
            QuotaTerms::Concurrency { max_in_flight, .. } => {
                let held = self.holds.get(&key).map_or(0, BTreeMap::len);
                if held >= usize::try_from(max_in_flight.get()).unwrap_or(usize::MAX) {
                    return Ok(Reserved::Refused {
                        retry_after: std::time::Duration::ZERO,
                        confirmed_holders: self.holders_where(&key, |hold| hold.confirmed),
                        lapsed_holders: self.holders_where(&key, |hold| hold.lapsed(now)),
                    });
                }
                self.insert(
                    key,
                    request.holder,
                    request.request.clone(),
                    Kind::Slot,
                    lapses_at,
                );
            }
            QuotaTerms::Rate { .. } => {
                let before = quotas.arrival_of(&key);
                let taken = match quotas.check_rates(std::slice::from_ref(&request.terms), now) {
                    Ok(taken) => taken,
                    Err(throttle) => {
                        return Ok(Reserved::Refused {
                            retry_after: throttle.retry_after,
                            confirmed_holders: Vec::new(),
                            lapsed_holders: Vec::new(),
                        });
                    }
                };
                quotas.consume_rates(taken);
                let after = quotas.arrival_of(&key).unwrap_or_default();
                self.insert(
                    key,
                    request.holder,
                    request.request.clone(),
                    Kind::Rate { before, after },
                    lapses_at,
                );
            }
        }
        Ok(Reserved::Taken)
    }

    /// Makes the holder's place last until its call ends; a rate place stays until its lease ends.
    pub(crate) fn confirm(&mut self, key: &KeyHash, holder: &CallId) -> Confirmation {
        match self
            .holds
            .get_mut(key)
            .and_then(|holds| holds.get_mut(holder))
        {
            Some(hold) => {
                hold.confirmed = true;
                Confirmation::Confirmed
            }
            None => Confirmation::Missing,
        }
    }

    /// Gives up one claim on the holder's place; whether the place is gone.
    pub(crate) fn release(
        &mut self,
        quotas: &mut QuotasState,
        key: &KeyHash,
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> bool {
        let Some(hold) = self
            .holds
            .get_mut(key)
            .and_then(|holds| holds.get_mut(holder))
        else {
            return false;
        };
        if hold.confirmed {
            return false;
        }
        hold.claims.remove(request);
        if !hold.claims.is_empty() {
            return false;
        }
        let Some(Hold { kind, .. }) = self.remove(key, holder) else {
            return false;
        };
        if let Kind::Rate { before, after } = kind {
            quotas.restore_arrival(key, after, before);
        }
        true
    }

    /// Frees the holder's place whatever claims and confirmation it has; whether it held one.
    pub(crate) fn free(
        &mut self,
        quotas: &mut QuotasState,
        key: &KeyHash,
        holder: &CallId,
    ) -> bool {
        let Some(Hold { kind, .. }) = self.remove(key, holder) else {
            return false;
        };
        if let Kind::Rate { before, after } = kind {
            quotas.restore_arrival(key, after, before);
        }
        true
    }

    /// Up to `batch` of the slot holds after `after`, in key order.
    pub(crate) fn slot_holds(
        &self,
        after: Option<SlotHoldCursor>,
        batch: usize,
        now: Ts,
    ) -> Vec<SlotHold> {
        let start = after.map_or(Bound::Unbounded, |cursor| Bound::Included(cursor.key_hash));
        self.holds
            .range((start, Bound::Unbounded))
            .flat_map(|(key, holds)| {
                holds
                    .iter()
                    .filter_map(move |(holder, hold)| match hold.kind {
                        Kind::Slot => Some(SlotHold {
                            key_hash: *key,
                            holder: *holder,
                            state: if hold.confirmed {
                                HoldState::Confirmed
                            } else {
                                HoldState::Reserved {
                                    lapsed: hold.lapsed(now),
                                }
                            },
                        }),
                        Kind::Rate { .. } => None,
                    })
            })
            .filter(|hold| {
                after.is_none_or(|cursor| {
                    (hold.key_hash, hold.holder) > (cursor.key_hash, cursor.holder)
                })
            })
            .take(batch)
            .collect()
    }

    fn insert(
        &mut self,
        key: KeyHash,
        holder: CallId,
        request: ReservationRequestId,
        kind: Kind,
        lapses_at: Ts,
    ) {
        self.holds.entry(key).or_default().insert(
            holder,
            Hold {
                kind,
                claims: BTreeSet::from([request]),
                confirmed: false,
                lapses_at,
            },
        );
    }

    fn remove(&mut self, key: &KeyHash, holder: &CallId) -> Option<Hold> {
        let holds = self.holds.get_mut(key)?;
        let removed = holds.remove(holder);
        if holds.is_empty() {
            self.holds.remove(key);
        }
        removed
    }

    fn holders_where(&self, key: &KeyHash, wanted: impl Fn(&Hold) -> bool) -> Vec<CallId> {
        self.holds.get(key).map_or_else(Vec::new, |holds| {
            holds
                .iter()
                .filter(|(_, hold)| matches!(hold.kind, Kind::Slot) && wanted(hold))
                .map(|(holder, _)| *holder)
                .collect()
        })
    }

    /// Forgets the rate holds of the key whose lease has ended: nothing is given back for them any more.
    fn forget_lapsed_rates(&mut self, key: &KeyHash, now: Ts) {
        let Some(holds) = self.holds.get_mut(key) else {
            return;
        };
        holds.retain(|_, hold| !(matches!(hold.kind, Kind::Rate { .. }) && hold.lapses_at <= now));
        if holds.is_empty() {
            self.holds.remove(key);
        }
    }
}

#[cfg(test)]
#[path = "reservations_test.rs"]
mod reservations_test;
