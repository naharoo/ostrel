use ostrel_backend::types::{Expired, ExpiryKind};
use ostrel_backend::{BackendError, Result};

use crate::error::PostgresBackendError;

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the claim of expired entries reads its answer through it"
    )
)]
pub(crate) fn expired(_kind: ExpiryKind, _id: &str) -> Result<Expired, PostgresBackendError> {
    Err(PostgresBackendError::NotImplemented { method: "expired" })
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the claim of expired entries and the sweeps check their batch through it"
    )
)]
pub(crate) fn positive_batch(_batch: u32, _what: &'static str) -> Result<i64> {
    Err(BackendError::Invalid {
        detail: String::new(),
    })
}

#[cfg(test)]
#[path = "expiring_test.rs"]
mod expiring_test;
