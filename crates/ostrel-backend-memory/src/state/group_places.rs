use std::collections::{BTreeMap, HashMap, HashSet};

use ostrel_gateway_proto::identifiers::{AttemptRef, GroupName, OpId};

/// The attempts of each op that run in each group, which `group_max_in_flight` counts. An attempt enters when it
/// is claimed and leaves when it ends; what the set holds is checked against the call every time it is counted, so
/// an attempt whose call is gone, whose lease has passed or that has ended is never counted whatever the set says.
#[derive(Debug, Default)]
pub(crate) struct GroupPlacesState {
    held: BTreeMap<Home, HashSet<AttemptRef>>,
    homes: HashMap<AttemptRef, Home>,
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
