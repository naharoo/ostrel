//! A party waiting on a call, with a deadline of its own.

use std::time::Duration;

use ostrel_backend::types::{TtlError, expires_at};
use ostrel_proto::identifiers::{CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use crate::admission::AdmittedCall;
use crate::dispatch::DispatchPlan;

/// One party waiting on a call, with its own deadline. An attachment is node-local and the Backend holds no
/// record of it, so letting one go — a Detach, a closed stream, a node that died — leaves the call untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    call_id: CallId,
    deadline: Ts,
    broadcast: bool,
}

impl Attachment {
    /// The attachment to a call that is not a Broadcast.
    pub fn new(call_id: CallId, deadline: Ts) -> Self {
        Self {
            call_id,
            deadline,
            broadcast: false,
        }
    }

    /// The attachment to a call that is a Broadcast, whose branches its party may be sent as they end.
    pub fn of_broadcast(call_id: CallId, deadline: Ts) -> Self {
        Self {
            call_id,
            deadline,
            broadcast: true,
        }
    }

    /// The attachment of the caller the call was admitted for, which waits exactly as long as the call.
    pub fn of_caller(admitted: &AdmittedCall) -> Self {
        match admitted.plan {
            DispatchPlan::Unicast => Self::new(admitted.call_id, admitted.deadline),
            DispatchPlan::Branch(_) | DispatchPlan::Broadcast(_) => {
                Self::of_broadcast(admitted.call_id, admitted.deadline)
            }
        }
    }

    /// Whether the call is a Broadcast, known from what the party's admission or attach already read.
    pub fn is_broadcast(&self) -> bool {
        self.broadcast
    }

    pub fn call_id(&self) -> CallId {
        self.call_id
    }

    pub fn deadline(&self) -> Ts {
        self.deadline
    }

    /// How long the attachment still has at `now`; `None` from its deadline on.
    pub fn remaining(&self, now: Ts) -> Option<Duration> {
        let left = self.deadline.unix_micros().checked_sub(now.unix_micros())?;
        u64::try_from(left)
            .ok()
            .filter(|micros| *micros > 0)
            .map(Duration::from_micros)
    }
}

/// The deadline of an attachment starting at `now` that asks to wait `timeout`, which the call's own timeout
/// tightens: no party waits longer than the op allows. `None` asks for the call's own timeout.
pub fn attachment_deadline(
    now: Ts,
    timeout: Option<Duration>,
    call_timeout: Duration,
) -> Result<Ts, TtlError> {
    let tightened = timeout.map_or(call_timeout, |asked| asked.min(call_timeout));
    expires_at(now, tightened)
}

/// The outcome of an attachment that ran out of its own time while its call ran on. The call is not affected,
/// and its handler may still be running, so whether it executed is beyond this party's knowledge.
pub fn gave_up(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::Unknown.into(),
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[cfg(test)]
#[path = "attachment_test.rs"]
mod attachment_test;
