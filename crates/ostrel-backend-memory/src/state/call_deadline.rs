use ostrel_backend::types::{CallState, Transition};
use ostrel_proto::identifiers::{CallId, Ts};

use super::State;
use super::call_effects::CallEffects;
use super::calls::DeadlineCompletion;

impl State {
    /// Once Backend time has reached the call's deadline, completes a call none of whose attempts was claimed
    /// `DEADLINE_EXCEEDED`, or stops a running one with `DEADLINE_EXCEEDED` pending.
    pub(crate) fn resolve_deadline(&mut self, call_id: CallId, now: Ts) -> Transition {
        let effects = match self.calls.complete_at_deadline(&call_id, now) {
            DeadlineCompletion::Stale => None,
            DeadlineCompletion::AttemptRunning => self
                .calls
                .get_mut(&call_id, now)
                .and_then(|stored| stored.stop_at_deadline(now)),
            DeadlineCompletion::Completed { queued } => Some(CallEffects {
                dequeued: queued,
                changed: Some(CallState::Completed),
                ..CallEffects::default()
            }),
        };
        self.apply_transition(call_id, effects)
    }

    /// Applies the effects of a transition, if it applied.
    pub(crate) fn apply_transition(
        &mut self,
        call_id: CallId,
        effects: Option<CallEffects>,
    ) -> Transition {
        match effects {
            Some(effects) => {
                self.apply_call_effects(call_id, effects);
                Transition::Applied
            }
            None => Transition::Stale,
        }
    }
}

#[cfg(test)]
#[path = "call_deadline_test.rs"]
mod call_deadline_test;
