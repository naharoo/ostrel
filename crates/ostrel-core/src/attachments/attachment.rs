//! A party waiting on a call, with a deadline of its own.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ostrel_backend::types::{TtlError, expires_at};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

use crate::admission::AdmittedCall;
use crate::dispatch::DispatchPlan;

/// What an attachment knows of the call it waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Unicast,
    Broadcast,
    /// A caller that joined the call by its idempotency key: nothing it was told says what the call is until a
    /// read of the call does. The answer is shared by every copy of the attachment, so the copies that
    /// the party's later polls are made with do not read it again.
    Unread(Arc<OnceLock<bool>>),
}

/// One party waiting on a call, with its own deadline. An attachment is node-local and the Backend holds no
/// record of it, so letting one go — a Detach, a closed stream, a node that died — leaves the call untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    call_id: CallId,
    deadline: Ts,
    kind: Kind,
    /// How many reads of the call in a row found nothing while the notifications of the call reached the party.
    idle_reads: u32,
}

impl Attachment {
    /// The attachment to a call that is not a Broadcast.
    pub fn new(call_id: CallId, deadline: Ts) -> Self {
        Self {
            call_id,
            deadline,
            kind: Kind::Unicast,
            idle_reads: 0,
        }
    }

    /// The attachment to a call that is a Broadcast, whose branches its party may be sent as they end.
    pub fn of_broadcast(call_id: CallId, deadline: Ts) -> Self {
        Self {
            call_id,
            deadline,
            kind: Kind::Broadcast,
            idle_reads: 0,
        }
    }

    /// The attachment of a caller that joined a call by its idempotency key, with the deadline of its own. The
    /// call was admitted under the policy of its own revision, so the attachment learns whether it is a
    /// Broadcast from the first read of the call that needs to know.
    pub fn joined(call_id: CallId, deadline: Ts) -> Self {
        Self {
            call_id,
            deadline,
            kind: Kind::Unread(Arc::default()),
            idle_reads: 0,
        }
    }

    /// The attachment of the caller the call was admitted for, which waits exactly as long as the call; of a
    /// caller that joined a call, the one of [`Self::joined`].
    pub fn of_caller(admitted: &AdmittedCall) -> Self {
        if admitted.attached {
            return Self::joined(admitted.call_id, admitted.deadline);
        }
        match admitted.plan {
            DispatchPlan::Unicast => Self::new(admitted.call_id, admitted.deadline),
            DispatchPlan::Branch(_) | DispatchPlan::Broadcast(_) => {
                Self::of_broadcast(admitted.call_id, admitted.deadline)
            }
        }
    }

    /// Whether the call is a Broadcast where the party's admission or attach already read it, or an earlier poll
    /// of a caller that joined the call; `None` for a caller that joined it and has not read it yet.
    pub fn broadcast_known(&self) -> Option<bool> {
        match &self.kind {
            Kind::Unicast => Some(false),
            Kind::Broadcast => Some(true),
            Kind::Unread(learned) => learned.get().copied(),
        }
    }

    /// Keeps what a read of the call said of its kind, for a caller that joined it; the first read stays.
    pub fn learn_broadcast(&self, broadcast: bool) {
        if let Kind::Unread(learned) = &self.kind {
            learned.get_or_init(|| broadcast);
        }
    }

    /// This attachment for a party whose last `reads` reads in a row found nothing while the notifications of the
    /// call reached it, which is what stretches the poll between its reads.
    #[must_use]
    pub fn after_idle_reads(mut self, reads: u32) -> Self {
        self.idle_reads = reads;
        self
    }

    pub fn idle_reads(&self) -> u32 {
        self.idle_reads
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
/// and its handler may still be running, so whether it executed is beyond this party's knowledge. It reports the
/// `attempts` the call has made.
pub fn gave_up(call_id: CallId, attempts: u32) -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::Unknown.into(),
        call_id: call_id.to_string(),
        attempts,
        ..Outcome::default()
    }
}

#[cfg(test)]
#[path = "attachment_test.rs"]
mod attachment_test;
