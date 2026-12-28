use std::collections::BTreeMap;

use ostrel_backend::types::{QuotaReservation, QuotaTerms, Reserved, SlotHold};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::quotas::QuotasState;
use super::time::{TtlError, expires_at};

type KeyHash = [u8; 32];

/// What a holder has taken under one quota key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Hold {
    /// A slot of a concurrency key: until `lapses_at` while nobody confirms it, for as long as the call lives once
    /// confirmed.
    Slot { lapses_at: Option<Ts> },
    /// A rate key's consumption, which is given back only while the key stands where the holder left it.
    Rate {
        lapses_at: Ts,
        before: Option<i64>,
        after: i64,
    },
}

/// The places the calls of other shards hold under the quota keys this shard enforces.
#[derive(Debug, Default)]
pub(crate) struct ReservationsState {
    holds: BTreeMap<KeyHash, BTreeMap<CallId, Hold>>,
}

impl ReservationsState {
    /// Takes the holder a place under the quota, as [`ostrel_backend::Backend::reserve_quota`] says.
    pub(crate) fn reserve(
        &mut self,
        quotas: &mut QuotasState,
        request: &QuotaReservation,
        now: Ts,
    ) -> Result<Reserved, TtlError> {
        let lapses_at = expires_at(now, request.lease)?;
        let key = request.terms.key_hash();
        self.forget_lapsed_rates(&key, now);
        if self
            .holds
            .get(&key)
            .is_some_and(|holds| holds.contains_key(&request.holder))
        {
            return Ok(Reserved::Taken);
        }
        match &request.terms {
            QuotaTerms::Concurrency { max_in_flight, .. } => {
                let held = self.holds.get(&key).map_or(0, BTreeMap::len);
                if held >= usize::try_from(max_in_flight.get()).unwrap_or(usize::MAX) {
                    return Ok(Reserved::Refused {
                        retry_after: std::time::Duration::ZERO,
                        confirmed_holders: self.holders_where(&key, |hold| {
                            matches!(hold, Hold::Slot { lapses_at: None })
                        }),
                        lapsed_holders: self.holders_where(&key, |hold| {
                            matches!(hold, Hold::Slot { lapses_at: Some(at) } if *at <= now)
                        }),
                    });
                }
                self.holds.entry(key).or_default().insert(
                    request.holder,
                    Hold::Slot {
                        lapses_at: Some(lapses_at),
                    },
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
                self.holds.entry(key).or_default().insert(
                    request.holder,
                    Hold::Rate {
                        lapses_at,
                        before,
                        after,
                    },
                );
            }
        }
        Ok(Reserved::Taken)
    }

    /// Makes the holder's slot last until its call ends, or forgets that a rate consumption can be given back.
    pub(crate) fn confirm(&mut self, key: &KeyHash, holder: &CallId) {
        let Some(holds) = self.holds.get_mut(key) else {
            return;
        };
        match holds.get_mut(holder) {
            Some(Hold::Slot { lapses_at }) => *lapses_at = None,
            Some(Hold::Rate { .. }) => {
                holds.remove(holder);
            }
            None => {}
        }
        if holds.is_empty() {
            self.holds.remove(key);
        }
    }

    /// Gives back what the holder took under the key; whether it held anything.
    pub(crate) fn release(
        &mut self,
        quotas: &mut QuotasState,
        key: &KeyHash,
        holder: &CallId,
    ) -> bool {
        let Some(holds) = self.holds.get_mut(key) else {
            return false;
        };
        let removed = holds.remove(holder);
        if holds.is_empty() {
            self.holds.remove(key);
        }
        match removed {
            Some(Hold::Rate { before, after, .. }) => {
                quotas.restore_arrival(key, after, before);
                true
            }
            Some(Hold::Slot { .. }) => true,
            None => false,
        }
    }

    /// Up to `batch` of the slot holds, in key order.
    pub(crate) fn slot_holds(&self, batch: usize) -> Vec<SlotHold> {
        self.holds
            .iter()
            .flat_map(|(key, holds)| {
                holds.iter().filter_map(|(holder, hold)| match hold {
                    Hold::Slot { lapses_at } => Some(SlotHold {
                        key_hash: *key,
                        holder: *holder,
                        confirmed: lapses_at.is_none(),
                    }),
                    Hold::Rate { .. } => None,
                })
            })
            .take(batch)
            .collect()
    }

    fn holders_where(&self, key: &KeyHash, wanted: impl Fn(&Hold) -> bool) -> Vec<CallId> {
        self.holds.get(key).map_or_else(Vec::new, |holds| {
            holds
                .iter()
                .filter(|(_, hold)| wanted(hold))
                .map(|(holder, _)| *holder)
                .collect()
        })
    }

    /// Forgets the rate holds of the key whose lease has lapsed: nothing is given back for them any more.
    fn forget_lapsed_rates(&mut self, key: &KeyHash, now: Ts) {
        let Some(holds) = self.holds.get_mut(key) else {
            return;
        };
        holds.retain(|_, hold| !matches!(hold, Hold::Rate { lapses_at, .. } if *lapses_at <= now));
        if holds.is_empty() {
            self.holds.remove(key);
        }
    }
}

#[cfg(test)]
#[path = "reservations_test.rs"]
mod reservations_test;
