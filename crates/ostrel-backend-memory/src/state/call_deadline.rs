use ostrel_backend::types::Transition;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::State;
use super::call_effects::CallEffects;
use super::calls::DeadlineCompletion;
use super::stored::{Seen, Stored};

impl State {
    /// Once Backend time has reached the call's deadline, completes a call none of whose attempts was claimed
    /// `DEADLINE_EXCEEDED`, or stops a running one with `DEADLINE_EXCEEDED` pending.
    pub(crate) fn resolve_deadline(&mut self, call_id: CallId, now: Ts) -> Transition {
        let before = self.calls.observe(&call_id);
        let effects = match self.calls.complete_at_deadline(&call_id, now) {
            DeadlineCompletion::Stale => None,
            DeadlineCompletion::AttemptRunning => {
                self.calls
                    .get_mut(&call_id, now)
                    .and_then(|stored| match stored {
                        Stored::Unicast(stored) => stored.stop_at_deadline(now),
                        Stored::Broadcast(stored) => stored.at_deadline(now),
                    })
            }
            DeadlineCompletion::Completed { effects } => Some(*effects),
        };
        self.apply_transition(call_id, before.as_ref(), effects)
    }

    /// Applies the effects of a transition, if it applied, and reports what it moved since `before`.
    pub(crate) fn apply_transition(
        &mut self,
        call_id: CallId,
        before: Option<&Seen>,
        effects: Option<CallEffects>,
    ) -> Transition {
        let Some(effects) = effects else {
            return Transition::Stale;
        };
        self.apply_call_effects(call_id, effects);
        self.calls
            .moved_since(&call_id, before)
            .map_or(Transition::Stale, Transition::Applied)
    }
}

#[cfg(test)]
#[path = "call_deadline_test.rs"]
mod call_deadline_test;
