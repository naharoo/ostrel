use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_backend::types::{
    Admission, DedupRecord, DedupRecordState, DedupSpec, Made, NewCall, RecordEffect, dedup_hash,
};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_values::Ts;

use super::calls::AdmitCallError;
use super::sweep::{batch_size, count};

/// What names a Dedup Record: the op and the hashes of the scope and the key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RecordKey {
    op: OpId,
    scope_hash: [u8; 32],
    key_hash: [u8; 32],
}

impl RecordKey {
    pub(crate) fn of(op: &OpId, spec: &DedupSpec) -> Self {
        Self {
            op: op.clone(),
            scope_hash: spec.scope_hash,
            key_hash: spec.key_hash,
        }
    }

    pub(crate) fn named(op: &OpId, scope: &str, key: &str) -> Self {
        Self {
            op: op.clone(),
            scope_hash: dedup_hash(scope),
            key_hash: dedup_hash(key),
        }
    }
}

/// What a completed call does to the record it owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settlement {
    pub(crate) key: RecordKey,
    pub(crate) call_id: CallId,
    pub(crate) effect: RecordEffect,
    /// When the record expires if the effect completes it.
    pub(crate) expires_at: Ts,
}

#[derive(Debug)]
struct StoredRecord {
    call_id: CallId,
    request_hash: [u8; 32],
    state: DedupRecordState,
    admitted_at: Ts,
    expires_at: Option<Ts>,
}

impl StoredRecord {
    fn is_live(&self, now: Ts) -> bool {
        self.expires_at.is_none_or(|expires_at| expires_at > now)
    }

    /// Whether the record is `IN_FLIGHT` for a call whose record is gone, as after a failover that lost it.
    fn is_orphaned(&self, call_lives: &impl Fn(&CallId) -> bool) -> bool {
        self.state == DedupRecordState::InFlight && !call_lives(&self.call_id)
    }
}

/// The answer an `admit` that attached or conflicted gave, kept to replay it for the same call id.
#[derive(Debug)]
struct StoredAnswer {
    call: NewCall,
    admission: Admission,
    expires_at: Ts,
}

/// Dedup Records and the answers of the admissions that attached to one or conflicted with one.
#[derive(Debug, Default)]
pub(crate) struct DedupState {
    records: BTreeMap<RecordKey, StoredRecord>,
    answers: BTreeMap<CallId, StoredAnswer>,
}

impl DedupState {
    /// The record under `key`, unless it has expired by `now` or is `IN_FLIGHT` for a call that `call_lives` does
    /// not know.
    pub(crate) fn record(
        &self,
        key: &RecordKey,
        now: Ts,
        call_lives: impl Fn(&CallId) -> bool,
    ) -> Option<DedupRecord> {
        self.records
            .get(key)
            .filter(|record| record.is_live(now) && !record.is_orphaned(&call_lives))
            .map(|record| DedupRecord {
                call_id: record.call_id,
                request_hash: record.request_hash,
                state: record.state,
                admitted_at: record.admitted_at,
                expires_at: record.expires_at,
            })
    }

    /// Makes `call_id` the owner of `key` with an `IN_FLIGHT` record, replacing an expired one.
    pub(crate) fn claim(
        &mut self,
        key: RecordKey,
        call_id: CallId,
        request_hash: [u8; 32],
        now: Ts,
    ) {
        self.records.insert(
            key,
            StoredRecord {
                call_id,
                request_hash,
                state: DedupRecordState::InFlight,
                admitted_at: now,
                expires_at: None,
            },
        );
    }

    /// Applies the effect of a completed call to its own `IN_FLIGHT` record; a record the call does not own, or
    /// that it has settled already, stays as it is.
    pub(crate) fn settle(&mut self, settlement: &Settlement) {
        let Some(record) = self.records.get_mut(&settlement.key) else {
            return;
        };
        if record.call_id != settlement.call_id || record.state != DedupRecordState::InFlight {
            return;
        }
        match settlement.effect {
            RecordEffect::Release => {
                self.records.remove(&settlement.key);
            }
            RecordEffect::Complete { cached } => {
                record.state = DedupRecordState::Completed { cached };
                record.expires_at = Some(settlement.expires_at);
            }
        }
    }

    /// The answer `call` got when it was admitted before, as a replay; none if it got none or the answer has
    /// expired, and an error if the call id was answered for another call.
    pub(crate) fn answer(
        &self,
        call: &NewCall,
        now: Ts,
    ) -> Result<Option<Admission>, AdmitCallError> {
        let Some(stored) = self
            .answers
            .get(&call.call_id)
            .filter(|stored| stored.expires_at > now)
        else {
            return Ok(None);
        };
        if !stored.call.is_the_same_call_as(call) {
            return Err(AdmitCallError::Reused {
                call_id: call.call_id,
            });
        }
        Ok(Some(replayed(&stored.admission)))
    }

    /// Keeps the answer given to `call` until its deadline, after which no sender of it can still be waiting.
    /// The call is kept without its forwarded token: no call exists for it, so nothing would ever delete it.
    pub(crate) fn remember(&mut self, call: &NewCall, admission: &Admission, expires_at: Ts) {
        self.answers.insert(
            call.call_id,
            StoredAnswer {
                call: NewCall {
                    forwarded_token: None,
                    ..call.clone()
                },
                admission: admission.clone(),
                expires_at,
            },
        );
    }

    /// Deletes up to `batch` expired completed records, `IN_FLIGHT` records of calls that `call_lives` does not
    /// know, and answers; how many it deleted.
    pub(crate) fn sweep(
        &mut self,
        now: Ts,
        batch: NonZeroU32,
        call_lives: impl Fn(&CallId) -> bool,
    ) -> u64 {
        let limit = batch_size(batch);
        let records: Vec<RecordKey> = self
            .records
            .iter()
            .filter(|(_, record)| !record.is_live(now) || record.is_orphaned(&call_lives))
            .map(|(key, _)| key.clone())
            .take(limit)
            .collect();
        for key in &records {
            self.records.remove(key);
        }
        let answers: Vec<CallId> = self
            .answers
            .iter()
            .filter(|(_, stored)| stored.expires_at <= now)
            .map(|(call_id, _)| *call_id)
            .take(limit.saturating_sub(records.len()))
            .collect();
        for call_id in &answers {
            self.answers.remove(call_id);
        }
        count(records.len() + answers.len())
    }
}

fn replayed(admission: &Admission) -> Admission {
    match admission {
        Admission::Attached {
            call_id,
            record_state,
            ..
        } => Admission::Attached {
            call_id: *call_id,
            record_state: *record_state,
            made: Made::Replay,
        },
        Admission::Conflict { call_id, .. } => Admission::Conflict {
            call_id: *call_id,
            made: Made::Replay,
        },
        Admission::Admitted {
            call_id,
            admitted_at,
            deadline,
            ..
        } => Admission::Admitted {
            call_id: *call_id,
            made: Made::Replay,
            admitted_at: *admitted_at,
            deadline: *deadline,
        },
        Admission::Throttled { quota, retry_after } => Admission::Throttled {
            quota: quota.clone(),
            retry_after: *retry_after,
        },
    }
}

#[cfg(test)]
#[path = "dedup_test.rs"]
mod dedup_test;
