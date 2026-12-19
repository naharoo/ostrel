use ostrel_backend::types::{
    CallSelector, CancelMark, CancelReason, CancelReasonError, CancelRequest, CancelResult,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::State;
use super::dedup::RecordKey;

impl State {
    /// Cancels the selected call, which completes it if no attempt of it was claimed and stops its attempts
    /// otherwise. A call selected by idempotency key is the one its live Dedup Record names; no record names no
    /// call.
    pub(crate) fn cancel(
        &mut self,
        selector: &CallSelector,
        request: CancelRequest,
        now: Ts,
    ) -> Result<CancelResult, CancelReasonError> {
        let reason = CancelReason::try_from(request.reason)?;
        let Some(call_id) = self.selected(selector, now) else {
            return Ok(CancelResult::NotFound);
        };
        let Some(stored) = self.calls.get_mut(&call_id, now) else {
            return Ok(CancelResult::NotFound);
        };
        let mark = CancelMark {
            requested_at: now,
            reason: reason.into_string(),
            by: request.by,
        };
        let (result, effects) = stored.cancel(mark, now);
        self.apply_call_effects(call_id, effects);
        Ok(result)
    }

    fn selected(&self, selector: &CallSelector, now: Ts) -> Option<CallId> {
        match selector {
            CallSelector::CallId(call_id) => Some(*call_id),
            CallSelector::IdempotencyKey { op, scope, key } => self
                .dedup
                .record(&RecordKey::named(op, scope, key), now, |held| {
                    self.calls.live(held, now).is_some()
                })
                .map(|record| record.call_id),
        }
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
