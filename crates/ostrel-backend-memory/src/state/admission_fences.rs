use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

/// The calls whose admission was refused for good because a reservation made for it was taken back while no
/// record of the call existed, each until the time its mark ends on the clock of this shard.
#[derive(Debug, Default)]
pub(crate) struct AdmissionFencesState {
    until: BTreeMap<CallId, Ts>,
}

impl AdmissionFencesState {
    /// Marks the call as one that may not be admitted until `until`, and forgets the marks that have ended.
    pub(crate) fn fence(&mut self, call_id: CallId, until: Ts, now: Ts) {
        self.until.retain(|_, ends| *ends > now);
        self.until.insert(call_id, until);
    }

    pub(crate) fn is_fenced(&self, call_id: &CallId, now: Ts) -> bool {
        self.until.get(call_id).is_some_and(|ends| *ends > now)
    }
}
