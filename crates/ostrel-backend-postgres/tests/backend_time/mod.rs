//! What one reading of Backend time is: one instant for a whole transaction, so that every comparison of a
//! function, a row at a time too, is against the same time.

use std::time::Duration;

use crate::contention::{Rig, rig};
use crate::support::{self, NEWEST, Variant};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION};
use ostrel_backend_postgres::PostgresBackend;
use tokio_postgres::NoTls;

/// Waits on the database's own clock, a condition and not a duration, until it has moved on from where it stood.
const UNTIL_THE_DATABASE_CLOCK_MOVED: &str = "DO $moved$ DECLARE began timestamptz := clock_timestamp(); \
     BEGIN WHILE clock_timestamp() <= began + interval '2 milliseconds' LOOP NULL; END LOOP; END $moved$";

async fn reading(client: &tokio_postgres::Client, schema: &str) -> Result<i64, BoxError> {
    let rows = client
        .query_typed(&format!("SELECT \"{schema}\".backend_now()"), &[])
        .await?;
    Ok(rows.first().ok_or("no row")?.get::<_, i64>(0))
}

#[tokio::test]
async fn the_database_time_of_a_transaction_is_one_instant_though_the_database_clock_moves_between_two_readings()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = format!("time_{}", uuid::Uuid::now_v7().simple());
    let backend = PostgresBackend::connect(
        running
            .settings_within(&schema, Duration::from_secs(30))
            .unwrap(),
    )
    .await
    .unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    let (client, connection) = tokio_postgres::connect(running.admin_url(), NoTls)
        .await
        .unwrap();
    let driver = tokio::spawn(connection);
    client
        .batch_execute("BEGIN; SET LOCAL statement_timeout = '30s'")
        .await
        .unwrap();

    let first = reading(&client, &schema).await.unwrap();
    client
        .batch_execute(UNTIL_THE_DATABASE_CLOCK_MOVED)
        .await
        .unwrap();
    let second = reading(&client, &schema).await.unwrap();
    client.batch_execute("COMMIT").await.unwrap();

    drop(client);
    drop(driver.await);
    assert_eq!(
        second, first,
        "the database clock moved between the two readings of one transaction, and Backend time with it"
    );
}

async fn volatility_of_backend_now(rig: &Rig) -> Result<String, BoxError> {
    support::ask(
        rig.running.admin_url(),
        &format!(
            "SELECT provolatile::text FROM pg_proc WHERE oid = '\"{}\".backend_now'::regproc",
            rig.schema
        ),
    )
    .await
}

#[tokio::test]
async fn the_time_of_a_test_clock_is_stable_within_a_statement_as_the_database_time_is() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();

    assert_eq!(volatility_of_backend_now(&rig).await.unwrap(), "s");
}
