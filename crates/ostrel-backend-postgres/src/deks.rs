use ostrel_backend::types::WrappedDek;
use ostrel_backend::{BackendError, Result};
use ostrel_values::DekId;
use postgres_types::Type;
use prost::Message as _;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, unexpected, within};

/// Why a DEK is refused, before it is kept.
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

impl PostgresBackend {
    pub(crate) async fn keep_dek(&self, dek: WrappedDek) -> Result<()> {
        let function = "put_dek";
        if dek.dek_id.parse::<DekId>().is_err() {
            return Err(DekError::NotAnId { dek_id: dek.dek_id }.into());
        }
        let rows = self
            .mutate(
                function,
                &[
                    (&dek.dek_id, Type::TEXT),
                    (&dek.expires_at_unix_us, Type::INT8),
                    (&dek.encode_to_vec(), Type::BYTEA),
                ],
            )
            .await?;
        match column::<String>(only_row(&rows, function)?, 0)?.as_str() {
            "ok" => Ok(()),
            "not_in_the_future" => Err(DekError::NotInTheFuture {
                dek_id: dek.dek_id,
                expires_at_unix_us: dek.expires_at_unix_us,
            }
            .into()),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }

    pub(crate) async fn stored_dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        let function = "get_dek";
        let rows = self
            .read(function, &[(&id.to_string(), Type::TEXT)])
            .await?;
        rows.first()
            .map(|row| {
                WrappedDek::decode(column::<Vec<u8>>(row, 0)?.as_slice())
                    .map_err(|_undecodable| unexpected(function, "an encoded wrapped DEK"))
            })
            .transpose()
    }

    pub(crate) async fn sweep_deks(&self, batch: u32) -> Result<u64> {
        let function = "sweep_deks";
        let rows = self
            .mutate(function, &[(&i64::from(batch), Type::INT8)])
            .await?;
        within(column(only_row(&rows, function)?, 0)?, function)
    }
}

#[cfg(test)]
#[path = "deks_test.rs"]
mod deks_test;
