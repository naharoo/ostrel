use std::num::NonZeroU32;
use std::time::Duration;

use tokio::time::Instant;

use deadpool_postgres::{
    Client, Manager, ManagerConfig, Pool, PoolError, RecyclingMethod, Runtime, TimeoutType,
    Transaction,
};
use ostrel_backend::BackendError;
use postgres_types::Type;
use tokio_postgres::{IsolationLevel, NoTls};

use crate::error::{
    ConnectError, command_failed, connect_error, connection_unavailable, failed_before_any_write,
    unanswered_after_send,
};
use crate::settings::Target;

/// The oldest server major version the adapter supports.
const MINIMUM_MAJOR: u32 = 15;

/// The node's command connections: up to `pool_size`, opened as they are needed and checked out one command
/// at a time. A connection the server ended is dropped and replaced on the next checkout.
#[derive(Clone)]
pub(crate) struct CommandPool {
    pool: Pool,
    timeout: Duration,
}

impl CommandPool {
    /// Opens a first connection, so that a node that cannot reach Postgres, is refused by it or finds it too old
    /// fails at startup.
    pub(crate) async fn open(
        target: &Target,
        size: NonZeroU32,
        timeout: Duration,
    ) -> Result<Self, ConnectError> {
        let manager_config = ManagerConfig {
            recycling_method: RecyclingMethod::Fast,
        };
        let manager = match &target.tls {
            Some(tls) => {
                Manager::from_config(target.config.clone(), tls.connector(), manager_config)
            }
            None => Manager::from_config(target.config.clone(), NoTls, manager_config),
        };
        let pool = Self::build(manager, size, timeout);
        let connection = pool.get().await.map_err(start_error)?;
        let version = answered(
            timeout,
            |source| ConnectError::Command(command_failed(source)),
            connection.query_typed(
                "SELECT current_setting('server_version'), current_setting('server_version_num')",
                &[],
            ),
        )
        .await?;
        let [row] = version.as_slice() else {
            return Err(ConnectError::VersionUnreadable {
                reported: String::new(),
            });
        };
        check_version(&row.get::<_, String>(0), &row.get::<_, String>(1))?;
        drop(connection);
        Ok(Self { pool, timeout })
    }

    #[expect(
        clippy::expect_used,
        reason = "building a pool fails only for timeouts without a runtime, and one is given"
    )]
    fn build(manager: Manager, size: NonZeroU32, timeout: Duration) -> Pool {
        Pool::builder(manager)
            .max_size(usize::try_from(size.get()).unwrap_or(usize::MAX))
            .wait_timeout(Some(timeout))
            .create_timeout(Some(timeout))
            .recycle_timeout(Some(timeout))
            .runtime(Runtime::Tokio1)
            .build()
            .expect("a pool with a runtime builds")
    }

    /// How long a command may take on the client before it is called unanswered: twice the command timeout, so
    /// that a server that is alive cancels the statement itself first and its own error is the one reported.
    fn silence_bound(&self) -> Duration {
        self.timeout.saturating_mul(2)
    }

    /// Runs `command` in a transaction on a connection of the pool. A server that went silent never applies its own
    /// statement timeout, and a host that still acknowledges packets is invisible to TCP keepalive, so a command that
    /// has not finished within the silence bound fails as `unanswered` says and its connection is dropped from the
    /// pool instead of lent again.
    pub(crate) async fn transact<T>(
        &self,
        unanswered: fn(Duration) -> BackendError,
        command: impl AsyncFnOnce(Transaction<'_>) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let mut connection = self.connection().await?;
        let bound = self.silence_bound();
        let finished = tokio::time::timeout(bound, async {
            let transaction = self.bounded_transaction(&mut connection).await?;
            command(transaction).await
        })
        .await;
        match finished {
            Ok(result) => result,
            Err(_elapsed) => {
                drop(Client::take(connection));
                Err(unanswered(bound))
            }
        }
    }

    /// Runs `command` in a transaction that is opened by one message and committed by another, with the
    /// statements of `opening` sent in the same message as the `BEGIN`: the same framing as
    /// [`CommandPool::bounded_transaction`] with two messages fewer than a transaction that sends each statement
    /// by itself. The silence bound and the classification are those of [`CommandPool::transact`]. A connection
    /// whose transaction is still open when the command fails is rolled back, or dropped from the pool when that
    /// cannot be done; one whose command is cancelled is dropped without a rollback.
    pub(crate) async fn framed<T>(
        &self,
        opening: &str,
        unanswered: fn(Duration) -> BackendError,
        classify: fn(tokio_postgres::Error) -> BackendError,
        command: impl AsyncFnOnce(&Client) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        self.framed_within(self.silence_bound(), opening, unanswered, classify, command)
            .await
    }

    /// [`CommandPool::framed`] for a command of `statements` statements, which the server bounds one by one: its
    /// silence bound is [`batch_silence_bound`]'s for that many.
    pub(crate) async fn framed_batch<T>(
        &self,
        statements: usize,
        opening: &str,
        unanswered: fn(Duration) -> BackendError,
        classify: fn(tokio_postgres::Error) -> BackendError,
        command: impl AsyncFnOnce(&Client) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        self.framed_within(
            silence_bound_of(self.timeout, statements),
            opening,
            unanswered,
            classify,
            command,
        )
        .await
    }

    /// Runs the whole call, a failure's rollback included, inside the one `bound`.
    async fn framed_within<T>(
        &self,
        bound: Duration,
        opening: &str,
        unanswered: fn(Duration) -> BackendError,
        classify: fn(tokio_postgres::Error) -> BackendError,
        command: impl AsyncFnOnce(&Client) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let connection = self.connection().await?;
        let begin = format!(
            "BEGIN ISOLATION LEVEL READ COMMITTED; SET LOCAL statement_timeout = {}{opening}",
            self.timeout.as_millis().max(1)
        );
        let mut open = Open(Some(connection));
        let deadline = Instant::now() + bound;
        let client = open.client();
        let outcome = tokio::time::timeout_at(deadline, async {
            client
                .batch_execute(&begin)
                .await
                .map_err(failed_before_any_write)?;
            let answer = command(client).await?;
            client.batch_execute("COMMIT").await.map_err(classify)?;
            Ok(answer)
        })
        .await;
        match outcome {
            Ok(Ok(answer)) => {
                open.release();
                Ok(answer)
            }
            Ok(Err(error)) => {
                // A rollback the server never answers ends with the bound and costs the connection; the
                // failure it follows is what the call reports, since it says what the call did.
                drop(tokio::time::timeout_at(deadline, open.roll_back()).await);
                Err(error)
            }
            Err(_elapsed) => Err(unanswered(bound)),
        }
    }

    /// Runs `command` on a connection of the pool that it holds from step to step, as a migration does, with each
    /// step bounded by [`CommandPool::step`] or [`CommandPool::step_through_batch`]: a step that stops because
    /// the server answered nothing fails as `unanswered` says, naming the step's own bound, and the connection is
    /// dropped from the pool.
    pub(crate) async fn stepwise<T>(
        &self,
        unanswered: fn(Duration) -> BackendError,
        command: impl AsyncFnOnce(&mut Client) -> Result<T, Stopped>,
    ) -> Result<T, BackendError> {
        let mut connection = self.connection().await?;
        match command(&mut connection).await {
            Ok(done) => Ok(done),
            Err(Stopped::Failed(error)) => Err(error),
            Err(Stopped::Silent { within }) => {
                drop(Client::take(connection));
                Err(unanswered(within))
            }
        }
    }

    /// Runs one step that sends a single statement, for no longer than the silence bound: a live server cancels
    /// one statement over the command timeout itself, so only a step it never answers ends as
    /// [`Stopped::Silent`]. A step that sends a whole batch part takes [`CommandPool::step_through_batch`],
    /// since the server bounds each statement of a batch separately.
    pub(crate) async fn step<T>(
        &self,
        step: impl Future<Output = Result<T, BackendError>>,
    ) -> Result<T, Stopped> {
        let within = self.silence_bound();
        match tokio::time::timeout(within, step).await {
            Ok(done) => done.map_err(Stopped::Failed),
            Err(_elapsed) => Err(Stopped::Silent { within }),
        }
    }

    /// Runs one step that sends `sql` as a whole batch, bounded by [`batch_silence_bound`]: a live server bounds
    /// each statement of the batch separately and may legitimately use almost a statement count of command
    /// timeouts, so only a batch the server never finishes answering ends as [`Stopped::Silent`].
    pub(crate) async fn step_through_batch<T>(
        &self,
        sql: &str,
        step: impl Future<Output = Result<T, BackendError>>,
    ) -> Result<T, Stopped> {
        let within = batch_silence_bound(self.timeout, sql);
        match tokio::time::timeout(within, step).await {
            Ok(done) => done.map_err(Stopped::Failed),
            Err(_elapsed) => Err(Stopped::Silent { within }),
        }
    }

    /// A transaction on `connection` whose statements the server cancels after the command timeout: `SET LOCAL`,
    /// so that no session state outlives it and a pooler may hand the connection on. The isolation is READ
    /// COMMITTED whatever the database or role defaults to: the lock order of the functions reads again after a
    /// wait, which a stricter level turns into a serialization failure. The server alone bounds each statement
    /// here; [`CommandPool::transact`] and [`CommandPool::step`] add the bound of the client.
    pub(crate) async fn bounded_transaction<'a>(
        &self,
        connection: &'a mut Client,
    ) -> Result<Transaction<'a>, BackendError> {
        let transaction = connection
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await
            .map_err(failed_before_any_write)?;
        transaction
            .batch_execute(&format!(
                "SET LOCAL statement_timeout = {}",
                self.timeout.as_millis().max(1)
            ))
            .await
            .map_err(failed_before_any_write)?;
        Ok(transaction)
    }

    /// Sends `payload` as a notice on the Postgres channel `channel`, which is committed when this returns.
    pub(crate) async fn notify(&self, channel: &str, payload: &str) -> Result<(), BackendError> {
        self.transact(unanswered_after_send, async |transaction| {
            transaction
                .query_typed(
                    "SELECT pg_notify($1, $2)",
                    &[(&channel, Type::TEXT), (&payload, Type::TEXT)],
                )
                .await
                .map_err(command_failed)?;
            transaction.commit().await.map_err(command_failed)
        })
        .await
    }

    /// A connection, waited for no longer than the command timeout, so a caller never waits longer for a
    /// connection than for the answer of a command.
    pub(crate) async fn connection(&self) -> Result<Client, BackendError> {
        self.pool.get().await.map_err(connection_unavailable)
    }
}

/// A connection of the pool with a transaction open on it: dropped from the pool unless it is released or rolled
/// back, so that a command that is cancelled never lends a connection on in the middle of a transaction.
struct Open(Option<Client>);

impl Open {
    #[expect(
        clippy::expect_used,
        reason = "the connection is taken only by release and roll_back, which consume the guard's use"
    )]
    fn client(&self) -> &Client {
        self.0
            .as_ref()
            .expect("the connection is held until released")
    }

    fn release(&mut self) {
        self.0 = None;
    }

    async fn roll_back(&mut self) {
        let Some(connection) = self.0.as_ref() else {
            return;
        };
        if connection.batch_execute("ROLLBACK").await.is_ok() {
            self.0 = None;
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(connection) = self.0.take() {
            drop(Client::take(connection));
        }
    }
}

/// Why a step of a command that holds its connection stopped.
pub(crate) enum Stopped {
    Failed(BackendError),
    /// The server answered nothing within the step's own bound.
    Silent {
        within: Duration,
    },
}

/// How long a client waits for `sql` sent as one batch before calling the server silent: the command timeout
/// for each statement the batch may hold, and one more. The server applies its statement timeout to every
/// statement of the batch separately, so a live server may legitimately take almost that long. The statement
/// count is one more than the batch's `;` characters: an upper bound, since the semicolons inside a function
/// body only over-count, and over-counting only loosens a bound whose job is telling a silent server from a
/// working one.
pub(crate) fn batch_silence_bound(timeout: Duration, sql: &str) -> Duration {
    silence_bound_of(timeout, sql.matches(';').count().saturating_add(1))
}

/// The bound of [`batch_silence_bound`] for a batch of `statements` statements.
fn silence_bound_of(timeout: Duration, statements: usize) -> Duration {
    let bounds = u32::try_from(statements.saturating_add(1)).unwrap_or(u32::MAX);
    timeout.saturating_mul(bounds)
}

impl From<BackendError> for Stopped {
    fn from(error: BackendError) -> Self {
        Self::Failed(error)
    }
}

/// Runs `step`, which fails with `failed` of what went wrong, for no longer than `limit`: a server that accepts a
/// connection and then answers nothing never fails a command by itself, and while its host still acknowledges
/// packets TCP keepalive sees nothing wrong.
pub(crate) async fn answered<T, E>(
    limit: Duration,
    failed: impl FnOnce(E) -> ConnectError,
    step: impl Future<Output = Result<T, E>>,
) -> Result<T, ConnectError> {
    match tokio::time::timeout(limit, step).await {
        Ok(done) => done.map_err(failed),
        Err(_elapsed) => Err(ConnectError::CommandUnanswered { within: limit }),
    }
}

/// Why the first connection of a pool could not be had.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "deadpool adds variants; each but the driver's own is a failure of the pool, not of Postgres"
)]
fn start_error(error: PoolError) -> ConnectError {
    match error {
        PoolError::Backend(source) => connect_error(source),
        // The pool's create timeout fires before the driver's own, so the driver reports nothing; its timeout
        // error is the one that says the same.
        PoolError::Timeout(TimeoutType::Create) => ConnectError::Unreachable {
            source: tokio_postgres::Error::__private_api_timeout(),
        },
        other => ConnectError::Pool { source: other },
    }
}

/// Whether a server that reports `reported` and `number` (`server_version` and `server_version_num`) is
/// supported.
pub(crate) fn check_version(reported: &str, number: &str) -> Result<(), ConnectError> {
    let Ok(number) = number.parse::<u32>() else {
        return Err(ConnectError::VersionUnreadable {
            reported: number.to_owned(),
        });
    };
    if number < MINIMUM_MAJOR * 10_000 {
        return Err(ConnectError::ServerTooOld {
            found: reported.to_owned(),
            required: MINIMUM_MAJOR,
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "connection_test.rs"]
mod connection_test;
