use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Admission, QuotaTerms, RateDecision};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::sweep::{batch_size, count};

type KeyHash = [u8; 32];

/// Why a call may not pass a quota: the quota that refused it and how long until it may try again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Throttle {
    pub(crate) quota: String,
    pub(crate) retry_after: Duration,
}

impl From<Throttle> for Admission {
    fn from(throttle: Throttle) -> Self {
        Self::Throttled {
            quota: throttle.quota,
            retry_after: throttle.retry_after,
        }
    }
}

/// The theoretical arrival times a call would leave its rate keys at, kept apart until the call is admitted.
#[derive(Debug)]
pub(crate) struct TakenRates(Vec<(KeyHash, i64)>);

/// The state of EXACT-mode quotas: the theoretical arrival time of each rate key and the calls holding a slot of
/// each concurrency key.
#[derive(Debug, Default)]
pub(crate) struct QuotasState {
    arrivals: BTreeMap<KeyHash, i64>,
    holders: BTreeMap<KeyHash, BTreeSet<CallId>>,
}

impl QuotasState {
    /// Whether the call may pass every rate quota at `now`, and what it would leave them at; nothing is consumed
    /// until [`consume_rates`](Self::consume_rates).
    pub(crate) fn check_rates(
        &self,
        quotas: &[QuotaTerms],
        now: Ts,
    ) -> Result<TakenRates, Throttle> {
        let mut taken = Vec::new();
        for quota in quotas {
            if let QuotaTerms::Rate {
                name,
                key_hash,
                terms,
            } = quota
            {
                match terms.decide(self.arrivals.get(key_hash).copied(), now) {
                    RateDecision::Allowed { tat_micros } => taken.push((*key_hash, tat_micros)),
                    RateDecision::Denied { retry_after } => {
                        return Err(Throttle {
                            quota: name.clone(),
                            retry_after,
                        });
                    }
                }
            }
        }
        Ok(TakenRates(taken))
    }

    pub(crate) fn consume_rates(&mut self, taken: TakenRates) {
        self.arrivals.extend(taken.0);
    }

    /// Where the rate key stands: the theoretical arrival time it was left at, if it holds one.
    pub(crate) fn arrival_of(&self, key: &KeyHash) -> Option<i64> {
        self.arrivals.get(key).copied()
    }

    /// Puts the rate key back where it stood before `after` was left on it, unless something consumed it since.
    pub(crate) fn restore_arrival(&mut self, key: &KeyHash, after: i64, before: Option<i64>) {
        if self.arrivals.get(key) != Some(&after) {
            return;
        }
        match before {
            Some(before) => {
                self.arrivals.insert(*key, before);
            }
            None => {
                self.arrivals.remove(key);
            }
        }
    }

    /// Whether every concurrency key of the call has a slot to spare, once the slots of calls that `live` does
    /// not name are pruned. A key's slots are never released by time.
    pub(crate) fn check_slots(
        &mut self,
        quotas: &[QuotaTerms],
        live: impl Fn(&CallId) -> bool,
    ) -> Result<(), Throttle> {
        for quota in quotas {
            if let QuotaTerms::Concurrency {
                name,
                key_hash,
                max_in_flight,
            } = quota
            {
                let held = self.prune(key_hash, &live);
                if held >= usize::try_from(max_in_flight.get()).unwrap_or(usize::MAX) {
                    return Err(Throttle {
                        quota: name.clone(),
                        retry_after: Duration::ZERO,
                    });
                }
            }
        }
        Ok(())
    }

    /// Gives `call_id` a slot of every concurrency key it is checked against.
    pub(crate) fn take_slots(&mut self, quotas: &[QuotaTerms], call_id: CallId) {
        for quota in quotas {
            if let QuotaTerms::Concurrency { key_hash, .. } = quota {
                self.holders.entry(*key_hash).or_default().insert(call_id);
            }
        }
    }

    /// Deletes up to `batch` rate keys that could not throttle any more and prunes the slots of calls `live` does
    /// not name; how many it deleted and pruned.
    pub(crate) fn sweep(
        &mut self,
        now: Ts,
        batch: NonZeroU32,
        live: impl Fn(&CallId) -> bool,
    ) -> u64 {
        let limit = batch_size(batch);
        let spent: Vec<KeyHash> = self
            .arrivals
            .iter()
            .filter(|(_, tat)| **tat <= now.unix_micros())
            .map(|(key, _)| *key)
            .take(limit)
            .collect();
        for key in &spent {
            self.arrivals.remove(key);
        }
        let mut swept = spent.len();
        let keys: Vec<KeyHash> = self.holders.keys().copied().collect();
        for key in keys {
            if swept >= limit {
                break;
            }
            let before = self.holders.get(&key).map_or(0, BTreeSet::len);
            swept += before - self.prune(&key, &live);
        }
        count(swept)
    }

    /// Removes the holders of `key` that are not live, and the key itself when none is left; how many remain.
    fn prune(&mut self, key: &KeyHash, live: &impl Fn(&CallId) -> bool) -> usize {
        let Some(holders) = self.holders.get_mut(key) else {
            return 0;
        };
        holders.retain(|call_id| live(call_id));
        let remaining = holders.len();
        if remaining == 0 {
            self.holders.remove(key);
        }
        remaining
    }
}

#[cfg(test)]
#[path = "quotas_test.rs"]
mod quotas_test;
