use std::pin::Pin;
use std::str::FromStr;
use std::task::Poll;
use std::time::Duration;

use ostrel_backend::{BackendError, Result};
use postgres_types::{FromSql, ToSql, Type};
use tokio_postgres::Row;

use crate::backend::PostgresBackend;
use crate::connection::CommandPool;
use crate::error::{
    PostgresBackendError, command_failed, failed_before_any_write, unanswered_after_send,
    unanswered_before_any_write,
};
use crate::schema::SchemaName;
use crate::time::TimeSource;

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
            .framed(&self.time.opening(), unanswered, classify, async |client| {
                let types: Vec<Type> = params.iter().map(|(_value, kind)| kind.clone()).collect();
                let prepared = client
                    .prepare_typed_cached(&statement, &types)
                    .await
                    .map_err(classify)?;
                let values: Vec<&(dyn ToSql + Sync)> =
                    params.iter().map(|(value, _kind)| *value).collect();
                client.query(&prepared, &values).await.map_err(classify)
            })
            .await
    }
}

/// Calls the reading function `name` once for each of `keys`, all in one transaction and one message to the
/// server, and answers the rows of each call in the order of the keys. A failure of one fails the batch, and the batch is bound by
/// the silence bound of that many statements.
pub(crate) async fn read_each(
    pool: &CommandPool,
    schema: &SchemaName,
    time: &TimeSource,
    name: &str,
    keys: &[String],
) -> Result<Vec<Vec<Row>>> {
    let statement = format!("SELECT * FROM {}.{name}($1)", schema.quoted());
    pool.framed_batch(
        keys.len(),
        &time.opening(),
        unanswered_before_any_write,
        failed_before_any_write,
        async |client| {
            let prepared = client
                .prepare_typed_cached(&statement, &[Type::TEXT])
                .await
                .map_err(failed_before_any_write)?;
            let params: Vec<[&(dyn ToSql + Sync); 1]> = keys.iter().map(|key| [key as _]).collect();
            let reads = params
                .iter()
                .map(|param| -> Pipelined<'_> { Box::pin(client.query(&prepared, param)) })
                .collect();
            all(reads)
                .await
                .into_iter()
                .map(|rows| rows.map_err(failed_before_any_write))
                .collect()
        },
    )
    .await
}

type Pipelined<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<Row>, tokio_postgres::Error>> + Send + 'a>>;

/// The answers of `reads`, which are all polled together so that the driver sends them without waiting for one
/// another's answers.
async fn all(mut reads: Vec<Pipelined<'_>>) -> Vec<Result<Vec<Row>, tokio_postgres::Error>> {
    let mut answers: Vec<Option<Result<Vec<Row>, tokio_postgres::Error>>> =
        reads.iter().map(|_read| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (read, answer) in reads.iter_mut().zip(answers.iter_mut()) {
            if answer.is_none() {
                match read.as_mut().poll(context) {
                    Poll::Ready(done) => *answer = Some(done),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    answers.into_iter().flatten().collect()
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
