use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallState, ExpiryKind, Transition, WaitAnswer, WaitEntry, check_time_range,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::State;
use super::expiry::call_entry;
use super::stored_call::Waited;

/// Why the Backend refuses a wait whatever the state of its call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WaitError {
    #[error("the end {until} of the wait of call {call_id} is beyond the backend time range")]
    UntilBeyondRange { call_id: CallId, until: Ts },
    #[error("the re-check {recheck_at} of call {call_id} is after the end of its wait {until}")]
    RecheckAfterEnd {
        call_id: CallId,
        until: Ts,
        recheck_at: Ts,
    },
    #[error("the wait of call {call_id} ends at {until}, after its deadline {deadline}")]
    BeyondDeadline {
        call_id: CallId,
        until: Ts,
        deadline: Ts,
    },
}

impl From<WaitError> for BackendError {
    fn from(error: WaitError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl State {
    /// Has an `ADMITTED` call wait for a responder until `until`, or re-schedules a call that waits already. The
    /// call's `Wait` entry is due at `recheck_at`, or at the end of the wait if there is none; it replaces the
    /// `Dispatch` watchdog. A call in any other state is stale.
    pub(crate) fn wait(
        &mut self,
        call_id: &CallId,
        until: Ts,
        recheck_at: Option<Ts>,
        now: Ts,
    ) -> Result<Transition, WaitError> {
        check_time_range(until).map_err(|beyond| WaitError::UntilBeyondRange {
            call_id: *call_id,
            until: beyond.at,
        })?;
        let due = recheck_at.unwrap_or(until);
        if due > until {
            return Err(WaitError::RecheckAfterEnd {
                call_id: *call_id,
                until,
                recheck_at: due,
            });
        }
        let before = self.calls.observe(call_id);
        let Some(stored) = self
            .calls
            .get_mut(call_id, now)
            .filter(|stored| matches!(stored.state(), CallState::Admitted | CallState::Waiting))
        else {
            return Ok(Transition::Stale);
        };
        let deadline = stored.admitted().deadline;
        if until > deadline {
            return Err(WaitError::BeyondDeadline {
                call_id: *call_id,
                until,
                deadline,
            });
        }
        let step = stored.wait(until, due);
        if step == Waited::Replayed {
            return Ok(Transition::Applied(stored.replayed_move()));
        }
        self.expiry
            .remove(&call_entry(ExpiryKind::Dispatch, *call_id));
        self.expiry
            .schedule(call_entry(ExpiryKind::Wait, *call_id), due);
        if step == Waited::Entered {
            self.publish_call_changed(*call_id, CallState::Waiting);
        }
        Ok(self
            .calls
            .moved_since(call_id, before.as_ref())
            .map_or(Transition::Stale, Transition::Applied))
    }
}

impl State {
    /// One entry of a batched wait, answered with the call's state after the step.
    pub(crate) fn wait_entry(
        &mut self,
        entry: &WaitEntry,
        now: Ts,
    ) -> Result<WaitAnswer, WaitError> {
        match self.wait(&entry.call, entry.until, entry.recheck_at, now) {
            Ok(Transition::Applied(moved)) => Ok(WaitAnswer::Applied(moved)),
            Ok(Transition::Stale) => Ok(WaitAnswer::Stale {
                state: self
                    .calls
                    .live(&entry.call, now)
                    .map(|stored| stored.state()),
            }),
            Err(WaitError::BeyondDeadline { deadline, .. }) => {
                Ok(WaitAnswer::BeyondDeadline { deadline })
            }
            Err(refused) => Err(refused),
        }
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
