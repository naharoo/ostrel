use std::collections::{BTreeMap, HashMap, HashSet};

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, GroupName, OpId};
use ostrel_values::Ts;

/// The attempts of each op that run in each group, which `group_max_in_flight` counts. An attempt enters when it
/// is claimed and leaves when it ends; what the set holds is checked against the call every time it is counted, so
/// an attempt whose call is gone, whose lease has passed or that has ended is never counted whatever the set says.
#[derive(Debug, Default)]
pub(crate) struct GroupPlacesState {
    held: BTreeMap<Home, HashSet<AttemptRef>>,
    homes: HashMap<AttemptRef, Home>,
    /// The leases of attempts whose call was lost, which a member count reads where it cannot read the call.
    orphaned: HashMap<AttemptRef, Ts>,
}

type Home = (OpId, GroupName);

impl GroupPlacesState {
    pub(crate) fn enter(&mut self, op: OpId, group: GroupName, attempt: AttemptRef) {
        let home = (op, group);
        self.held
            .entry(home.clone())
            .or_default()
            .insert(attempt.clone());
        self.homes.insert(attempt, home);
    }

    pub(crate) fn leave(&mut self, attempt: &AttemptRef) {
        self.orphaned.remove(attempt);
        let Some(home) = self.homes.remove(attempt) else {
            return;
        };
        if let Some(attempts) = self.held.get_mut(&home) {
            attempts.remove(attempt);
            if attempts.is_empty() {
                self.held.remove(&home);
            }
        }
    }

    /// How many attempts of `op` run in `group`: those of the set that `holds` says still hold their place.
    pub(crate) fn running(
        &self,
        op: &OpId,
        group: &GroupName,
        holds: impl Fn(&AttemptRef) -> bool,
    ) -> usize {
        self.held
            .get(&(op.clone(), group.clone()))
            .map_or(0, |attempts| {
                attempts.iter().filter(|attempt| holds(attempt)).count()
            })
    }

    /// The attempts of the call that are in the set.
    pub(crate) fn attempts_of(&self, call_id: &CallId) -> Vec<AttemptRef> {
        self.homes
            .keys()
            .filter(|attempt| attempt.call_id == *call_id)
            .cloned()
            .collect()
    }

    /// Notes that the call of `attempt` is gone while its lease holds until `lease_expires_at`.
    pub(crate) fn orphan(&mut self, attempt: AttemptRef, lease_expires_at: Ts) {
        if self.homes.contains_key(&attempt) {
            self.orphaned.insert(attempt, lease_expires_at);
        }
    }

    /// Forgets the orphaned attempts whose lease has passed at `now`, which no count reads any more.
    pub(crate) fn forget_lapsed_orphans(&mut self, now: Ts) {
        let lapsed: Vec<AttemptRef> = self
            .orphaned
            .iter()
            .filter(|(_, lease)| **lease <= now)
            .map(|(attempt, _)| attempt.clone())
            .collect();
        for attempt in &lapsed {
            self.leave(attempt);
        }
    }

    /// How many attempts of `op` hold a lease in `group` at `now`: those whose call says so, and those whose
    /// call is gone and whose lease, as it stood then, has not passed.
    pub(crate) fn leased(
        &self,
        op: &OpId,
        group: &GroupName,
        now: Ts,
        call_holds: impl Fn(&AttemptRef) -> bool,
    ) -> usize {
        self.held
            .get(&(op.clone(), group.clone()))
            .map_or(0, |attempts| {
                attempts
                    .iter()
                    .filter(|attempt| {
                        call_holds(attempt)
                            || self
                                .orphaned
                                .get(*attempt)
                                .is_some_and(|lease| *lease > now)
                    })
                    .count()
            })
    }

    /// Forgets the attempts of `op` in `group` that no longer hold their place.
    pub(crate) fn prune(
        &mut self,
        op: &OpId,
        group: &GroupName,
        holds: impl Fn(&AttemptRef) -> bool,
    ) {
        let Some(attempts) = self.held.get(&(op.clone(), group.clone())) else {
            return;
        };
        let gone: Vec<AttemptRef> = attempts
            .iter()
            .filter(|attempt| !holds(attempt))
            .cloned()
            .collect();
        for attempt in &gone {
            self.leave(attempt);
        }
    }
}

#[cfg(test)]
#[path = "group_places_test.rs"]
mod group_places_test;
