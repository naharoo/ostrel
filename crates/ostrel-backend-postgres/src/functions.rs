use std::str::FromStr;
use std::time::Duration;

use ostrel_backend::{BackendError, Result};
use postgres_types::{FromSql, ToSql, Type};
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::error::{
    PostgresBackendError, command_failed, failed_before_any_write, unanswered_after_send,
    unanswered_before_any_write,
};

/// A parameter of a function call with the type it is sent as.
pub(crate) type Param<'a> = (&'a (dyn ToSql + Sync), Type);

impl PostgresBackend {
    /// Calls the function `name` of the deployment's schema, which changes state, in one transaction: a failure
    /// after the call was sent leaves it unknown whether the function ran.
    pub(crate) async fn mutate(&self, name: &str, params: &[Param<'_>]) -> Result<Vec<Row>> {
        self.run(name, params, command_failed, unanswered_after_send)
            .await
    }

    /// Calls the function `name` of the deployment's schema, which only reads: a failure of any kind proves
    /// nothing was written.
    pub(crate) async fn read(&self, name: &str, params: &[Param<'_>]) -> Result<Vec<Row>> {
        self.run(
            name,
            params,
            failed_before_any_write,
            unanswered_before_any_write,
        )
        .await
    }

    async fn run(
        &self,
        name: &str,
        params: &[Param<'_>],
        classify: fn(tokio_postgres::Error) -> BackendError,
        unanswered: fn(Duration) -> BackendError,
    ) -> Result<Vec<Row>> {
        let placeholders = (1..=params.len())
            .map(|position| format!("${position}"))
            .collect::<Vec<_>>()
            .join(", ");
        let statement = format!(
            "SELECT * FROM {}.{name}({placeholders})",
            self.schema.quoted()
        );
        self.pool
            .transact(unanswered, async |transaction| {
                #[cfg(feature = "test-clock")]
                if let Some(now) = self.time.injected() {
                    transaction
                        .batch_execute(&format!(
                            "SELECT set_config('ostrel.test_now', '{}', true)",
                            now.unix_micros()
                        ))
                        .await
                        .map_err(failed_before_any_write)?;
                }
                let rows = transaction
                    .query_typed(&statement, params)
                    .await
                    .map_err(classify)?;
                transaction.commit().await.map_err(classify)?;
                Ok(rows)
            })
            .await
    }
}

/// Column `index` of `row`.
pub(crate) fn column<'a, T: FromSql<'a>>(row: &'a Row, index: usize) -> Result<T> {
    row.try_get(index).map_err(|source| BackendError::Internal {
        source: Box::new(source),
    })
}

/// The column `name` of `row`.
pub(crate) fn field<'a, T: FromSql<'a>>(row: &'a Row, name: &str) -> Result<T> {
    row.try_get(name).map_err(|source| BackendError::Internal {
        source: Box::new(source),
    })
}

/// The one row a function that answers a single row answered.
pub(crate) fn only_row<'a>(rows: &'a [Row], function: &'static str) -> Result<&'a Row> {
    match rows {
        [row] => Ok(row),
        _ => Err(unexpected(function, "one row")),
    }
}

/// Reads stored text as the type that wrote it.
pub(crate) fn parse_stored<T: FromStr>(text: &str, function: &'static str) -> Result<T> {
    text.parse()
        .map_err(|_unparsable| unexpected(function, "text of the type that was stored"))
}

/// A number a function answered that does not fit the type it is read as.
pub(crate) fn within<T: TryFrom<i64>>(value: i64, function: &'static str) -> Result<T> {
    T::try_from(value).map_err(|_out_of_range| unexpected(function, "a number in range"))
}

pub(crate) fn unexpected(function: &'static str, expected: &'static str) -> BackendError {
    PostgresBackendError::UnexpectedReply {
        statement: function,
        expected,
    }
    .into()
}

#[cfg(test)]
#[path = "functions_test.rs"]
mod functions_test;
