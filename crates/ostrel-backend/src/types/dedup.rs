use std::time::Duration;

use ostrel_gateway_proto::identifiers::Slot;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_values::Ts;
use sha2::{Digest as _, Sha256};

use super::admission::{TtlError, expires_at};
use super::calls::DedupSpec;

/// The hash a Dedup Record is keyed by for a scope or a key: `sha256` of its UTF-8 bytes.
pub fn dedup_hash(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

impl DedupSpec {
    /// The claim of a call under `key` in `scope` that asks for the request `request_hash`.
    pub fn of(scope: &str, key: &str, request_hash: [u8; 32]) -> Self {
        Self {
            scope_hash: dedup_hash(scope),
            key_hash: dedup_hash(key),
            request_hash,
        }
    }

    /// The slot of the key, which the call that claims it is made in so that the call and its Dedup Record
    /// share a shard.
    pub fn slot(&self) -> Slot {
        Slot::of_key_hash(&self.key_hash)
    }
}

/// What an op's policy says about the Dedup Record of its calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupTerms {
    pub window: Duration,
    pub max_cached_result_bytes: u64,
}

impl DedupTerms {
    /// When the record of a call admitted at `admitted_at` and completed at `completed_at` expires: the end of
    /// its window, or its completion if that is later.
    pub fn expiry(&self, admitted_at: Ts, completed_at: Ts) -> Result<Ts, TtlError> {
        Ok(expires_at(admitted_at, self.window)?.max(completed_at))
    }
}

/// What the final outcome of a call does to its Dedup Record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordEffect {
    /// The record becomes `COMPLETED`, with the result retained when it is within the size limit.
    Complete { cached: bool },
    /// The record is deleted, so a later request with the same key executes.
    Release,
}

impl RecordEffect {
    /// The effect of `outcome`, the final outcome of a call whose result is `result_size` bytes.
    pub fn of(outcome: &Outcome, result_size: u64, terms: &DedupTerms) -> Self {
        let complete = Self::Complete {
            cached: result_size <= terms.max_cached_result_bytes,
        };
        match outcome.code() {
            OutcomeCode::Ok | OutcomeCode::Incomplete => complete,
            OutcomeCode::AppError => {
                if outcome
                    .app_error
                    .as_ref()
                    .is_some_and(|error| !error.retryable)
                {
                    complete
                } else {
                    Self::Release
                }
            }
            OutcomeCode::Unspecified
            | OutcomeCode::Rejected
            | OutcomeCode::Throttled
            | OutcomeCode::Overloaded
            | OutcomeCode::NoResponders
            | OutcomeCode::Unavailable
            | OutcomeCode::ResponderLost
            | OutcomeCode::ResponderFailed
            | OutcomeCode::DeadlineExceeded
            | OutcomeCode::Cancelled
            | OutcomeCode::StreamInterrupted
            | OutcomeCode::IdempotencyConflict
            | OutcomeCode::ResultExpired
            | OutcomeCode::Internal => Self::Release,
        }
    }
}

#[cfg(test)]
#[path = "dedup_test.rs"]
mod dedup_test;
