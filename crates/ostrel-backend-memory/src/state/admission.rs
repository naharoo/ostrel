use ostrel_backend::BackendError;
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AdmissionPeek, DedupSpec, ExpiryKind, Fence, Made, NewCall, OpClosureRefusal,
    PlacedAdmission, Placement, check_time_range,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::State;
use super::call_snapshot::CallSnapshot;
use super::calls::AdmitCallError;
use super::dedup::RecordKey;
use super::expiry::call_entry;
use super::op_closures::OpClosureState;
use super::time::{TtlError, expires_at};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmitError {
    #[error(transparent)]
    Call(#[from] AdmitCallError),
    #[error("the timeout of the call is unusable: {0}")]
    Timeout(TtlError),
    #[error("the dispatch grace is unusable: {0}")]
    DispatchGrace(#[from] TtlError),
    #[error("the dedup window is unusable: {0}")]
    DedupWindow(TtlError),
    #[error("the admission of call {call_id} was fenced: the place reserved for it was taken back")]
    Fenced { call_id: CallId },
    #[error(transparent)]
    OpClosed(OpClosureRefusal),
}

impl From<AdmitError> for BackendError {
    fn from(error: AdmitError) -> Self {
        match error {
            AdmitError::Call(call) => call.into(),
            AdmitError::Fenced { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmitError::OpClosed(refusal) => refusal.into_error(),
            AdmitError::Timeout(_) | AdmitError::DispatchGrace(_) | AdmitError::DedupWindow(_) => {
                Self::Invalid {
                    detail: error.to_string(),
                }
            }
        }
    }
}

impl State {
    /// Stores a new call `ADMITTED` with its `Dispatch` watchdog and `CallDeadline` entries and, if it claims a
    /// key nobody holds, the Dedup Record that names it. A call that claims a key somebody holds is stored
    /// nowhere: it attaches to the call that holds it, or conflicts with it, and its answer is kept for a replay.
    /// A replay of an admission returns the same admission and changes nothing.
    ///
    /// The call passes its rate quotas before the Dedup Record is looked up, so an attach and a conflict consume
    /// rate, and its concurrency quotas after, so only a new call takes a slot. A call that is throttled, or
    /// refused by any quota, consumes none of them and is stored nowhere.
    pub(crate) fn admit(&mut self, call: NewCall, now: Ts) -> Result<Admission, AdmitError> {
        let call_id = call.call_id;
        let deadline = expires_at(now, call.timeout).map_err(AdmitError::Timeout)?;
        check_time_range(deadline).map_err(|_beyond| {
            AdmitError::Timeout(TtlError::EndsBeyondRange {
                from: now,
                ttl: call.timeout,
            })
        })?;
        let dispatch_due = expires_at(now, call.dispatch_grace)?;
        if let Some((admitted_at, deadline)) = self.calls.replayed_times(&call, now)? {
            return Ok(Admission::Admitted {
                call_id,
                made: Made::Replay,
                admitted_at,
                deadline,
            });
        }
        if let Some(answer) = self.dedup.answer(&call, now)? {
            return Ok(answer);
        }
        match self.op_closures.state_of(&call.op, now) {
            OpClosureState::Open => {}
            OpClosureState::Closed => {
                return Err(AdmitError::OpClosed(OpClosureRefusal::Closed {
                    op: call.op,
                }));
            }
            OpClosureState::Lapsed => {
                return Err(AdmitError::OpClosed(OpClosureRefusal::Lapsed {
                    op: call.op,
                }));
            }
        }
        let snapshot = CallSnapshot::parse(&call).map_err(AdmitCallError::Snapshot)?;
        let rates = match self.quotas.check_rates(&snapshot.quotas, now) {
            Ok(rates) => rates,
            Err(throttle) => return Ok(throttle.into()),
        };
        let claim = match self.claim_of(&call, &snapshot, now)? {
            Claim::Answered(admission) => {
                self.quotas.consume_rates(rates);
                self.dedup.remember(&call, &admission, deadline);
                return Ok(admission);
            }
            claim @ (Claim::Holds(_) | Claim::None) => claim,
        };
        let calls = &self.calls;
        if let Err(throttle) = self
            .quotas
            .check_slots(&snapshot.quotas, |held| calls.holds_slot(held, now))
        {
            return Ok(throttle.into());
        }
        let op = call.op.clone();
        self.calls.admit(call, deadline, now)?;
        self.quotas.consume_rates(rates);
        self.quotas.take_slots(&snapshot.quotas, call_id);
        self.expiry
            .schedule(call_entry(ExpiryKind::Dispatch, call_id), dispatch_due);
        self.expiry
            .schedule(call_entry(ExpiryKind::CallDeadline, call_id), deadline);
        if let Claim::Holds(spec) = claim {
            self.dedup
                .claim(RecordKey::of(&op, &spec), call_id, spec.request_hash, now);
        }
        Ok(Admission::Admitted {
            call_id,
            made: Made::New,
            admitted_at: now,
            deadline,
        })
    }

    /// Admits a call whose quotas were reserved on other shards: refused if its admission was fenced, and, when it
    /// was to attach to the call that holds its key, not admitted if nobody holds the key any more.
    pub(crate) fn admit_placed(
        &mut self,
        call: NewCall,
        placement: Placement,
        now: Ts,
    ) -> Result<PlacedAdmission, AdmitError> {
        if self.fences.is_fenced(&call.call_id, now) {
            return Err(AdmitError::Fenced {
                call_id: call.call_id,
            });
        }
        if placement == Placement::Attaching
            && self.peek_admission(&call, now)? == AdmissionPeek::Open
        {
            return Ok(PlacedAdmission::KeyFree);
        }
        Ok(PlacedAdmission::Admitted(self.admit(call, now)?))
    }

    /// Whether a record of the call exists; if not, refuses its admission until `retention` has passed.
    pub(crate) fn fence_admission(
        &mut self,
        call_id: &CallId,
        retention: Duration,
        now: Ts,
    ) -> Result<Fence, TtlError> {
        if self.calls.live(call_id, now).is_some() {
            return Ok(Fence::Exists);
        }
        self.fences
            .fence(*call_id, expires_at(now, retention)?, now);
        Ok(Fence::Fenced)
    }

    /// What admitting `call` would come to as far as quotas are concerned, without changing anything.
    pub(crate) fn peek_admission(
        &self,
        call: &NewCall,
        now: Ts,
    ) -> Result<AdmissionPeek, AdmitError> {
        let call_id = call.call_id;
        if let Some((admitted_at, deadline)) = self.calls.replayed_times(call, now)? {
            return Ok(AdmissionPeek::Answered(Admission::Admitted {
                call_id,
                made: Made::Replay,
                admitted_at,
                deadline,
            }));
        }
        if let Some(answer) = self.dedup.answer(call, now)? {
            return Ok(AdmissionPeek::Answered(answer));
        }
        let Some(spec) = call.dedup else {
            return Ok(AdmissionPeek::Open);
        };
        let calls = &self.calls;
        Ok(self
            .dedup
            .record(&RecordKey::of(&call.op, &spec), now, |held| {
                calls.live(held, now).is_some()
            })
            .map_or(AdmissionPeek::Open, |held| {
                AdmissionPeek::KeyHeld(held.call_id)
            }))
    }

    /// What the key `call` claims, if any, means for it: nobody holds it, or the call that holds it gives the
    /// answer.
    fn claim_of(
        &self,
        call: &NewCall,
        snapshot: &CallSnapshot,
        now: Ts,
    ) -> Result<Claim, AdmitError> {
        let Some(spec) = call.dedup else {
            return Ok(Claim::None);
        };
        if let Some(terms) = snapshot.dedup {
            terms.expiry(now, now).map_err(AdmitError::DedupWindow)?;
        }
        let calls = &self.calls;
        let Some(held) = self
            .dedup
            .record(&RecordKey::of(&call.op, &spec), now, |held| {
                calls.live(held, now).is_some()
            })
        else {
            return Ok(Claim::Holds(spec));
        };
        let call_id = held.call_id;
        Ok(Claim::Answered(if held.request_hash == spec.request_hash {
            Admission::Attached {
                call_id,
                record_state: held.state,
                made: Made::New,
            }
        } else {
            Admission::Conflict {
                call_id,
                made: Made::New,
            }
        }))
    }
}

/// What a call's claim on a Dedup Record comes to.
enum Claim {
    /// The call claims no key.
    None,
    /// The call claims a key nobody holds.
    Holds(DedupSpec),
    /// Somebody holds the key; this is the answer.
    Answered(Admission),
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
