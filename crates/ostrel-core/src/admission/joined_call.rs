//! What a caller that joined a call by its idempotency key is told of that call: the values it was admitted
//! under, as its record stores them.

use std::time::Duration;

use ostrel_backend::types::CallRecord;
use ostrel_gateway_proto::identifiers::Ts;

/// The revision and the effective policy of a call as stored with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct JoinedValues {
    pub revision: u32,
    pub effective_timeout: Duration,
    pub effective_wait_for_responder: Duration,
    pub effective_max_attempts: u32,
    pub effective_attempt_timeout: Option<Duration>,
    pub call_deadline: Ts,
}

impl JoinedValues {
    /// `None` for a record that holds no policy or no retry rule, which a call admitted by a node never lacks.
    pub(super) fn of_record(record: &CallRecord) -> Option<Self> {
        let policy = record.init.policy.as_ref()?;
        Some(Self {
            revision: record.init.revision,
            effective_timeout: Duration::from_millis(policy.timeout_ms),
            effective_wait_for_responder: Duration::from_millis(policy.wait_for_responder_ms),
            effective_max_attempts: policy.retry.as_ref()?.max_attempts,
            effective_attempt_timeout: policy.attempt_timeout_ms.map(Duration::from_millis),
            call_deadline: record.deadline,
        })
    }

    /// The deadline of a caller that joined the call: its own, and never later than the call's.
    pub(super) fn deadline_of_joiner(&self, own: Ts) -> Ts {
        own.min(self.call_deadline)
    }
}

#[cfg(test)]
#[path = "joined_call_test.rs"]
mod joined_call_test;
