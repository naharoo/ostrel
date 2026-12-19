use std::collections::HashMap;

use ostrel_backend::BackendError;
use ostrel_backend::types::{DekId, WrappedDek};
use ostrel_gateway_proto::identifiers::Ts;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DekError {
    #[error("{dek_id:?} is not a DEK id")]
    NotAnId { dek_id: String },
    #[error(
        "DEK {dek_id} expires at {expires_at_unix_us} µs, which is not after the Backend's time"
    )]
    NotInTheFuture {
        dek_id: String,
        expires_at_unix_us: i64,
    },
}

impl From<DekError> for BackendError {
    fn from(error: DekError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// The wrapped DEKs, each kept until its own expiry.
#[derive(Debug, Default)]
pub(crate) struct DeksState {
    deks: HashMap<String, WrappedDek>,
}

impl DeksState {
    /// Keeps `dek` unless one of its id is already kept, in which case the kept one stays. Every DEK past its
    /// expiry is dropped on the way, so the map does not grow without bound.
    pub(crate) fn put(&mut self, dek: WrappedDek, now: Ts) -> Result<(), DekError> {
        if dek.dek_id.parse::<DekId>().is_err() {
            return Err(DekError::NotAnId { dek_id: dek.dek_id });
        }
        if dek.expires_at_unix_us <= now.unix_micros() {
            return Err(DekError::NotInTheFuture {
                dek_id: dek.dek_id,
                expires_at_unix_us: dek.expires_at_unix_us,
            });
        }
        self.deks
            .retain(|_id, kept| kept.expires_at_unix_us > now.unix_micros());
        self.deks.entry(dek.dek_id.clone()).or_insert(dek);
        Ok(())
    }

    pub(crate) fn get(&self, id: &DekId, now: Ts) -> Option<WrappedDek> {
        self.deks
            .get(&id.to_string())
            .filter(|kept| kept.expires_at_unix_us > now.unix_micros())
            .cloned()
    }
}

#[cfg(test)]
#[path = "deks_test.rs"]
mod deks_test;
