use std::num::NonZeroU32;
use std::time::Duration;

use deadpool_postgres::{Client, TimeoutType};
use ostrel_backend::BackendError;
use tokio_postgres::error::SqlState;

use super::*;
use crate::error::ConnectError;
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::test_server::TestServer;

const OLDEST: &str = "15-alpine";
const OLDER_THAN_SUPPORTED: &str = "14-alpine";

fn settings(url: &str, pool_size: u32, command_timeout: Duration) -> PostgresSettings {
    PostgresSettings::new(
        url,
        None,
        SchemaName::new("ostrel").unwrap(),
        NonZeroU32::new(pool_size).unwrap(),
        command_timeout,
    )
    .unwrap()
}

async fn pool_on(server: &TestServer, size: u32, timeout: Duration) -> CommandPool {
    let settings = settings(&server.url, size, timeout);
    CommandPool::open(&settings.target, settings.pool_size, timeout)
        .await
        .expect("the pool opens")
}

#[test]
fn a_server_from_the_minimum_version_up_is_accepted() {
    for (reported, number) in [("15.0", "150000"), ("15.14", "150014"), ("18.1", "180001")] {
        assert!(check_version(reported, number).is_ok(), "{reported}");
    }
}

#[test]
fn a_server_below_the_minimum_version_is_refused_naming_both_versions() {
    for (reported, number) in [
        ("14.9", "140009"),
        ("15beta1", "149999"),
        ("9.6.24", "90624"),
    ] {
        let error = check_version(reported, number).unwrap_err();

        assert!(
            matches!(&error, ConnectError::ServerTooOld { found, required: 15 } if found == reported),
            "{reported}: {error:?}"
        );
    }
}

#[test]
fn a_version_that_is_not_a_number_is_refused() {
    let error = check_version("15.1", "fifteen").unwrap_err();

    assert!(
        matches!(&error, ConnectError::VersionUnreadable { reported } if reported == "fifteen"),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_server_older_than_the_minimum_is_refused_at_start() {
    let server = TestServer::start(OLDER_THAN_SUPPORTED).await.unwrap();
    let settings = settings(&server.url, 2, Duration::from_secs(5));

    let error = CommandPool::open(
        &settings.target,
        settings.pool_size,
        settings.command_timeout,
    )
    .await
    .map(|_pool| ())
    .unwrap_err();

    assert!(
        matches!(&error, ConnectError::ServerTooOld { found, required: 15 } if found.starts_with("14.")),
        "{error:?}"
    );
}

#[tokio::test]
async fn the_oldest_supported_server_is_accepted_and_hands_out_a_working_connection() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let pool = pool_on(&server, 2, Duration::from_secs(5)).await;

    let connection = pool.connection().await.unwrap();
    let rows = connection.query_typed("SELECT 41 + 1", &[]).await.unwrap();

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, i32>(0), 42);
}

#[test]
fn a_connection_the_pool_gave_up_creating_is_unreachable_so_that_waiting_can_cure_it() {
    let error = start_error(PoolError::Timeout(TimeoutType::Create));

    assert!(
        matches!(error, ConnectError::Unreachable { .. }),
        "{error:?}"
    );
}

#[test]
fn a_pool_failure_that_is_not_a_connection_that_could_not_be_made_stays_a_pool_failure() {
    for failure in [
        PoolError::Timeout(TimeoutType::Wait),
        PoolError::Timeout(TimeoutType::Recycle),
        PoolError::Closed,
    ] {
        let error = start_error(failure);

        assert!(matches!(error, ConnectError::Pool { .. }), "{error:?}");
    }
}

#[tokio::test]
async fn a_server_nothing_listens_at_is_unreachable_at_start() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let settings = settings(
        &format!("postgres://postgres:x@127.0.0.1:{port}/postgres"),
        1,
        Duration::from_secs(5),
    );

    let error = CommandPool::open(
        &settings.target,
        settings.pool_size,
        settings.command_timeout,
    )
    .await
    .map(|_pool| ())
    .unwrap_err();

    assert!(
        matches!(error, ConnectError::Unreachable { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_wrong_password_refuses_the_start_with_the_servers_reason() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let url = format!(
        "postgres://postgres:wrong@{}:{}/postgres",
        server.host, server.port
    );
    let settings = settings(&url, 1, Duration::from_secs(5));

    let error = CommandPool::open(
        &settings.target,
        settings.pool_size,
        settings.command_timeout,
    )
    .await
    .map(|_pool| ())
    .unwrap_err();

    let ConnectError::Unreachable { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(source.code(), Some(&SqlState::INVALID_PASSWORD));
}

#[tokio::test]
async fn a_connection_that_cannot_be_had_within_the_command_timeout_is_not_executed() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let pool = pool_on(&server, 1, Duration::from_secs(1)).await;
    let held = pool.connection().await.unwrap();

    let error = pool.connection().await.map(|_connection| ()).unwrap_err();

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
    );
    drop(held);
    assert!(
        pool.connection().await.is_ok(),
        "the released connection is lent again"
    );
}

#[tokio::test]
async fn a_connection_the_server_ended_is_replaced_on_its_next_use() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let pool = pool_on(&server, 1, Duration::from_secs(5)).await;
    let doomed = pool.connection().await.unwrap();
    let ended = doomed
        .query_typed("SELECT pg_terminate_backend(pg_backend_pid())", &[])
        .await;
    assert!(ended.is_err(), "the server ended the connection");
    until_closed(&doomed).await;
    drop(doomed);

    let replacement = pool.connection().await.unwrap();

    let rows = replacement.query_typed("SELECT 1", &[]).await.unwrap();
    assert_eq!(rows[0].get::<_, i32>(0), 1);
}

async fn until_closed(connection: &Client) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !connection.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the client notices the end");
}

#[tokio::test]
async fn a_connection_the_server_ended_before_a_transaction_began_is_not_executed() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let pool = pool_on(&server, 1, Duration::from_secs(5)).await;
    let mut doomed = pool.connection().await.unwrap();
    let ended = doomed
        .query_typed("SELECT pg_terminate_backend(pg_backend_pid())", &[])
        .await;
    assert!(ended.is_err(), "the server ended the connection");
    until_closed(&doomed).await;

    let error = pool
        .bounded_transaction(&mut doomed)
        .await
        .map(|_transaction| ())
        .unwrap_err();

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "nothing was sent on a connection that was gone: {error:?}"
    );
}

#[test]
fn the_silence_bound_of_a_batch_grows_by_a_command_timeout_per_statement() {
    let timeout = Duration::from_secs(1);

    assert_eq!(
        batch_silence_bound(timeout, "SELECT 1"),
        Duration::from_secs(2),
        "a batch of one statement keeps the bound of a single command"
    );
    assert_eq!(
        batch_silence_bound(
            timeout,
            "CREATE TABLE a (); CREATE TABLE b (); CREATE TABLE c ();"
        ),
        Duration::from_secs(5)
    );
}

#[test]
fn the_silence_bound_of_a_batch_of_reads_is_a_command_timeout_for_each_read_and_one_more() {
    let timeout = Duration::from_secs(2);

    assert_eq!(silence_bound_of(timeout, 1), Duration::from_secs(4));
    assert_eq!(silence_bound_of(timeout, 32), Duration::from_secs(66));
}

#[tokio::test]
async fn a_batch_that_outlives_the_bound_of_a_single_command_is_not_cut_short() {
    let server = TestServer::start(OLDEST).await.unwrap();
    let timeout = Duration::from_secs(1);
    let pool = pool_on(&server, 1, timeout).await;
    let mut connection = pool.connection().await.unwrap();
    // Twenty-five statements of 0.1 s each: every one finishes at a tenth of the server's statement_timeout
    // of one second, and together they pass the two-second bound of a single command while staying far under
    // the batch's own bound of twenty-six seconds.
    let part = vec!["SELECT pg_sleep(0.1)"; 25].join("; ");

    let transaction = pool.bounded_transaction(&mut connection).await.unwrap();
    let finished = pool
        .step_through_batch(&part, async {
            transaction
                .batch_execute(&part)
                .await
                .map_err(command_failed)
        })
        .await;

    match finished {
        Ok(()) => {}
        Err(Stopped::Silent { within }) => {
            panic!("a live server was cut short at {within:?}")
        }
        Err(Stopped::Failed(error)) => panic!("{error:?}"),
    }
}

async fn failure_of(server: &TestServer, sql: &str) -> BackendError {
    let pool = pool_on(server, 1, Duration::from_secs(5)).await;
    let connection = pool.connection().await.unwrap();
    let error = connection.batch_execute(sql).await.unwrap_err();
    command_failed(error)
}

#[tokio::test]
async fn the_failures_the_backend_contract_names_are_classified_by_the_real_driver() {
    let server = TestServer::start(OLDEST).await.unwrap();
    for code in ["40001", "40P01"] {
        let error = failure_of(
            &server,
            &format!("DO $$ BEGIN RAISE EXCEPTION 'forced' USING ERRCODE = '{code}'; END $$"),
        )
        .await;
        assert!(
            matches!(error, BackendError::NotExecuted { .. }),
            "{code}: {error:?}"
        );
    }
    let timed_out = failure_of(
        &server,
        "BEGIN; SET LOCAL statement_timeout = '50ms'; SELECT pg_sleep(30); COMMIT",
    )
    .await;
    assert!(
        matches!(timed_out, BackendError::NotExecuted { .. }),
        "{timed_out:?}"
    );
    let ended = failure_of(&server, "SELECT pg_terminate_backend(pg_backend_pid())").await;
    assert!(matches!(ended, BackendError::Ambiguous { .. }), "{ended:?}");
    let ran_and_failed = failure_of(
        &server,
        "CREATE TEMP TABLE once (id int PRIMARY KEY); INSERT INTO once VALUES (1), (1)",
    )
    .await;
    assert!(
        matches!(ran_and_failed, BackendError::Internal { .. }),
        "{ran_and_failed:?}"
    );
}
