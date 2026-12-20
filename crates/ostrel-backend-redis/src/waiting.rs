use ostrel_backend::types::Transition;
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;
use redis::Value;

use crate::moved::moved;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::is_within_time_range;

/// Why a wait is refused, whatever the state of its call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WaitError {
    #[error("the re-check {recheck_at} of call {call_id} is after the end of its wait {until}")]
    RecheckAfterEnd {
        call_id: CallId,
        until: Ts,
        recheck_at: Ts,
    },
    #[error("the end {until} of the wait of call {call_id} is beyond the backend time range")]
    UntilBeyondRange { call_id: CallId, until: Ts },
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

/// A call waiting for a responder until the end of its wait, with its `Wait` entry due at a re-check or at that
/// end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    call_id: CallId,
    until: Ts,
    due: Ts,
}

impl Waiting {
    /// Checked before the call is looked up: a wait the Backend cannot keep is refused whatever its call's state.
    pub(crate) fn new(
        call_id: CallId,
        until: Ts,
        recheck_at: Option<Ts>,
    ) -> Result<Self, WaitError> {
        if !is_within_time_range(until) {
            return Err(WaitError::UntilBeyondRange { call_id, until });
        }
        let due = recheck_at.unwrap_or(until);
        if due > until {
            return Err(WaitError::RecheckAfterEnd {
                call_id,
                until,
                recheck_at: due,
            });
        }
        Ok(Self {
            call_id,
            until,
            due,
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.call_id)
            .text(self.until)
            .text(self.due)
    }

    pub(crate) fn transition(&self, reply: Value) -> Result<Transition> {
        let mut reply = Fields::new(ScriptName::Wait, reply)?;
        let tag = reply.text()?;
        let transition = match tag.as_str() {
            "applied" => Transition::Applied(moved(&mut reply, self.call_id)?),
            "stale" => Transition::Stale,
            "beyond_deadline" => {
                return Err(WaitError::BeyondDeadline {
                    call_id: self.call_id,
                    until: self.until,
                    deadline: reply.ts()?,
                }
                .into());
            }
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(transition)
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
