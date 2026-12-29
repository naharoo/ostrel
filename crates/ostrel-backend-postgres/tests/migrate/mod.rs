//! `migrate` and the layout against real servers: what an unmigrated, a migrated and a newer schema look like,
//! what two nodes migrating at once leave, and what a refused TLS handshake does to the start.

use std::sync::Arc;
use std::time::Duration;

use crate::support::{self, NEWEST, OLDEST, Pki, Running, Variant};
use ostrel_backend::{
    Backend, BackendError, BoxError, LAYOUT_VERSION, LayoutCheckError, check_layout,
};
use ostrel_backend_postgres::{
    CertificateProblem, ConnectError, PostgresBackend, PostgresBackendError,
};
use tokio_postgres::{Client, NoTls};

/// How long a condition of the server is waited for before the test is called hung.
const CONDITION_WITHIN: Duration = Duration::from_secs(60);

fn fresh_schema() -> String {
    format!("migrate_{}", uuid::Uuid::now_v7().simple())
}

async fn connect(running: &Running, schema: &str) -> Result<PostgresBackend, BoxError> {
    Ok(PostgresBackend::connect(running.settings(schema)?).await?)
}

struct Admin {
    client: Client,
    _driver: tokio::task::JoinHandle<()>,
}

async fn admin(running: &Running) -> Result<Admin, BoxError> {
    let (client, connection) = tokio_postgres::connect(running.admin_url(), NoTls).await?;
    let driver = tokio::spawn(async move {
        drop(connection.await);
    });
    Ok(Admin {
        client,
        _driver: driver,
    })
}

impl Admin {
    async fn count(&self, sql: &str) -> Result<i64, BoxError> {
        let rows = self.client.query_typed(sql, &[]).await?;
        Ok(rows
            .first()
            .ok_or("the query returned no row")?
            .get::<_, i64>(0))
    }

    async fn text(&self, sql: &str) -> Result<String, BoxError> {
        let rows = self.client.query_typed(sql, &[]).await?;
        Ok(rows
            .first()
            .ok_or("the query returned no row")?
            .get::<_, String>(0))
    }
}

#[tokio::test]
async fn an_unmigrated_schema_has_no_layout_and_a_node_would_refuse_to_start_on_it() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let backend = connect(&running, &fresh_schema()).await.unwrap();

    let found = backend.layout_version().await.unwrap();

    assert_eq!(found, None);
    assert_eq!(check_layout(found), Err(LayoutCheckError::NotMigrated));
}

#[tokio::test]
async fn migrate_records_the_layout_in_a_meta_table_of_the_schema_and_creates_nothing_outside_it() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    let admin = admin(&running).await.unwrap();
    assert_eq!(
        admin
            .text(&format!(
                "SELECT value FROM {schema}.meta WHERE key = 'layout'"
            ))
            .await
            .unwrap(),
        "4"
    );
    assert_eq!(
        admin
            .count(&format!(
                "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast', '{schema}')"
            ))
            .await
            .unwrap(),
        0,
        "no object lies outside the deployment's schema"
    );
    assert_eq!(
        check_layout(backend.layout_version().await.unwrap()),
        Ok(())
    );
}

#[tokio::test]
async fn a_migration_on_the_database_clock_installs_no_function_that_tests_use_to_break_a_call() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    let admin = admin(&running).await.unwrap();
    assert_eq!(
        admin
            .count(&format!(
                "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = '{schema}' AND p.proname = 'lose_call'"
            ))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        admin
            .count(&format!(
                "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = '{schema}' AND p.proname = 'dispatch_call'"
            ))
            .await
            .unwrap(),
        1,
        "the migration did install the functions of the Backend"
    );
}

#[tokio::test]
async fn the_status_facts_of_a_call_are_columns_that_hold_a_value_for_every_call() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    let admin = admin(&running).await.unwrap();
    for column in ["timeout_ms", "encrypt_payloads"] {
        assert_eq!(
            admin
                .text(&format!(
                    "SELECT is_nullable FROM information_schema.columns \
                     WHERE table_schema = '{schema}' AND table_name = 'calls' AND column_name = '{column}'"
                ))
                .await
                .unwrap(),
            "NO",
            "{column}"
        );
    }
}

#[tokio::test]
async fn migrating_twice_leaves_one_layout() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();

    backend.migrate(LAYOUT_VERSION).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();

    let admin = admin(&running).await.unwrap();
    assert_eq!(
        admin
            .count(&format!("SELECT count(*) FROM {schema}.meta"))
            .await
            .unwrap(),
        1
    );
}

/// The schema of a populated layout 3 deployment: the layout-4 schema with the column and the function that
/// layout 3 did not have undone, the function of the time at an insert layout 3 did not have, and an answer stored
/// the way layout 3 stored it.
async fn made_layout_three(admin: &Admin, schema: &str) -> Result<(), BoxError> {
    let arguments = admin
        .text(&format!(
            "SELECT pg_get_function_identity_arguments(p.oid) FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = '{schema}' AND p.proname = 'admit'"
        ))
        .await?;
    let old_arguments = arguments.replace("p_timeout bigint", "p_deadline bigint");
    for statement in [
        format!("DROP FUNCTION {schema}.admit({arguments})"),
        format!(
            "CREATE FUNCTION {schema}.admit({old_arguments}) RETURNS integer LANGUAGE sql AS 'SELECT 1'"
        ),
        format!("DROP FUNCTION {schema}.backend_instant()"),
        format!("ALTER TABLE {schema}.admit_answers DROP COLUMN admitted_at"),
        format!(
            "INSERT INTO {schema}.admit_answers (call_id, kind, original_call_id, state, cached, init, deadline, \
             dispatch_grace, request_hash, expires_at) \
             VALUES ('c_old', 'attached', 'c_first', 'IN_FLIGHT', false, '\\x'::bytea, 1, 1, 'h', 1)"
        ),
        format!("UPDATE {schema}.meta SET value = '3' WHERE key = 'layout'"),
    ] {
        admin.client.batch_execute(&statement).await?;
    }
    Ok(())
}

async fn instant_functions(admin: &Admin, schema: &str) -> Result<i64, BoxError> {
    admin
        .count(&format!(
            "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = '{schema}' AND p.proname = 'backend_instant'"
        ))
        .await
}

#[tokio::test]
async fn a_populated_layout_three_schema_advances_to_four_and_then_admits_and_attaches() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    let admin = admin(&running).await.unwrap();
    made_layout_three(&admin, &schema).await.unwrap();
    assert_eq!(backend.layout_version().await.unwrap(), Some(3));
    assert_eq!(instant_functions(&admin, &schema).await.unwrap(), 0);

    backend.migrate(LAYOUT_VERSION).await.unwrap();

    assert_eq!(
        instant_functions(&admin, &schema).await.unwrap(),
        1,
        "the function of the time at an insert arrives with the step"
    );
    assert_eq!(
        backend.layout_version().await.unwrap(),
        Some(LAYOUT_VERSION)
    );
    assert_eq!(
        admin
            .count(&format!(
                "SELECT admitted_at FROM {schema}.admit_answers WHERE call_id = 'c_old'"
            ))
            .await
            .unwrap(),
        0,
        "an answer stored before has no time it was admitted at"
    );
    let original = crate::admission::keyed(7).unwrap();
    let attaching = crate::admission::keyed(7).unwrap();
    assert!(matches!(
        backend.admit(original.clone()).await.unwrap(),
        ostrel_backend::types::Admission::Admitted { .. }
    ));
    assert!(matches!(
        backend.admit(attaching).await.unwrap(),
        ostrel_backend::types::Admission::Attached { call_id, .. } if call_id == original.call_id
    ));
}

#[tokio::test]
async fn a_migration_to_a_layout_this_node_does_not_write_is_invalid() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let backend = connect(&running, &fresh_schema()).await.unwrap();

    let error = backend.migrate(LAYOUT_VERSION + 1).await.unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail }
            if detail == "cannot migrate to layout 5: this node supports layout 4 only"),
        "{error:?}"
    );
    assert_eq!(
        backend.layout_version().await.unwrap(),
        None,
        "nothing was installed"
    );
}

#[tokio::test]
async fn a_newer_layout_is_refused_by_the_check_and_never_downgraded() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    let admin = admin(&running).await.unwrap();
    admin
        .client
        .batch_execute(&format!(
            "UPDATE {schema}.meta SET value = '5' WHERE key = 'layout'"
        ))
        .await
        .unwrap();

    let found = backend.layout_version().await.unwrap();
    let migrated = backend.migrate(LAYOUT_VERSION).await.unwrap_err();

    assert_eq!(found, Some(5));
    assert_eq!(
        check_layout(found),
        Err(LayoutCheckError::Newer {
            found: 5,
            supported: 4
        })
    );
    assert!(
        matches!(&migrated, BackendError::Conflict { detail }
            if detail == "the backend layout 5 is newer than layout 4; a migration never downgrades"),
        "{migrated:?}"
    );
    assert_eq!(
        admin
            .text(&format!(
                "SELECT value FROM {schema}.meta WHERE key = 'layout'"
            ))
            .await
            .unwrap(),
        "5",
        "the refused migration changed nothing"
    );
}

#[tokio::test]
async fn a_layout_that_is_not_a_number_is_unreadable() {
    let running = support::start(Variant::Plain, OLDEST).await.unwrap();
    let schema = fresh_schema();
    let backend = connect(&running, &schema).await.unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    admin(&running)
        .await
        .unwrap()
        .client
        .batch_execute(&format!(
            "UPDATE {schema}.meta SET value = 'two' WHERE key = 'layout'"
        ))
        .await
        .unwrap();

    let error = backend.layout_version().await.unwrap_err();

    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source.downcast_ref::<PostgresBackendError>(),
        Some(&PostgresBackendError::LayoutUnreadable {
            stored: "two".to_owned()
        })
    );
}

/// A connection that never opens a transaction, for what must be read from outside the one a test holds open: the
/// server snapshots the activity view once for each transaction, so a watcher inside one would read the sessions
/// it saw first for ever.
async fn watching_connection(running: &Running) -> Result<Admin, BoxError> {
    admin(running).await
}

/// How many sessions wait for an advisory lock right now.
async fn waiting_for_an_advisory_lock(admin: &Admin) -> Result<i64, BoxError> {
    admin
        .count(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE wait_event_type = 'Lock' AND wait_event = 'advisory'",
        )
        .await
}

async fn until_sessions_wait_for_an_advisory_lock(
    admin: &Admin,
    sessions: i64,
) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        while waiting_for_an_advisory_lock(admin).await? < sessions {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<(), BoxError>(())
    })
    .await
    .map_err(|_elapsed| "the sessions did not wait for the lock")?
}

#[tokio::test]
async fn a_migration_that_waits_for_a_lock_nobody_releases_gives_up_after_the_command_timeout_having_run_nothing()
 {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = fresh_schema();
    let node = Arc::new(
        PostgresBackend::connect(
            running
                .settings_within(&schema, Duration::from_secs(1))
                .unwrap(),
        )
        .await
        .unwrap(),
    );
    let admin = admin(&running).await.unwrap();
    let watcher = watching_connection(&running).await.unwrap();
    admin.client.batch_execute("BEGIN").await.unwrap();
    admin
        .client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('ostrel.migrate:{schema}', 0))"
        ))
        .await
        .unwrap();
    let migrating = {
        let node = Arc::clone(&node);
        tokio::spawn(async move { node.migrate(LAYOUT_VERSION).await })
    };
    until_sessions_wait_for_an_advisory_lock(&watcher, 1)
        .await
        .unwrap();

    let error = tokio::time::timeout(CONDITION_WITHIN, migrating)
        .await
        .expect("a migration whose lock is never released fails instead of waiting for it")
        .unwrap()
        .unwrap_err();

    let BackendError::NotExecuted { source } = error else {
        panic!("{error:?}");
    };
    assert_eq!(
        source
            .downcast_ref::<tokio_postgres::Error>()
            .and_then(tokio_postgres::Error::code),
        Some(&tokio_postgres::error::SqlState::QUERY_CANCELED)
    );
    assert_eq!(
        watcher
            .count(&format!(
                "SELECT count(*) FROM pg_namespace WHERE nspname = '{schema}'"
            ))
            .await
            .unwrap(),
        0,
        "a migration that gave up installed nothing"
    );
    admin.client.batch_execute("ROLLBACK").await.unwrap();
}

#[tokio::test]
async fn nodes_that_migrate_at_once_wait_for_one_transaction_scoped_lock_and_leave_one_layout() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let schema = fresh_schema();
    let nodes = [
        Arc::new(connect(&running, &schema).await.unwrap()),
        Arc::new(connect(&running, &schema).await.unwrap()),
    ];
    let admin = admin(&running).await.unwrap();
    let watcher = watching_connection(&running).await.unwrap();
    admin.client.batch_execute("BEGIN").await.unwrap();
    admin
        .client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('ostrel.migrate:{schema}', 0))"
        ))
        .await
        .unwrap();
    let migrating: Vec<_> = nodes
        .iter()
        .map(|node| {
            let node = Arc::clone(node);
            tokio::spawn(async move { node.migrate(LAYOUT_VERSION).await })
        })
        .collect();

    until_sessions_wait_for_an_advisory_lock(&watcher, 2)
        .await
        .unwrap();
    let before = watcher
        .count(&format!(
            "SELECT count(*) FROM pg_namespace WHERE nspname = '{schema}'"
        ))
        .await
        .unwrap();
    admin.client.batch_execute("COMMIT").await.unwrap();
    for node in migrating {
        tokio::time::timeout(CONDITION_WITHIN, node)
            .await
            .expect("a node that waited for the lock migrates once it is released")
            .unwrap()
            .unwrap();
    }

    assert_eq!(
        before, 0,
        "a node that waits for the lock has installed nothing"
    );
    assert_eq!(
        admin
            .count(&format!("SELECT count(*) FROM {schema}.meta"))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        nodes[0].layout_version().await.unwrap(),
        Some(LAYOUT_VERSION)
    );
}

#[tokio::test]
async fn a_server_whose_certificate_no_trusted_authority_signed_refuses_the_start() {
    let running = support::start(Variant::Tls, NEWEST).await.unwrap();
    let another_authority = support::trusting(&Pki::new().unwrap()).unwrap();
    let settings = running
        .settings_trusting(&fresh_schema(), Some(&another_authority))
        .unwrap();

    let error = PostgresBackend::connect(settings)
        .await
        .map(|_backend| ())
        .unwrap_err();

    assert!(
        matches!(
            &error,
            ConnectError::ServerCertificateRejected {
                problem: CertificateProblem::UnknownIssuer,
                ..
            }
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn tls_asked_of_a_server_that_does_not_speak_it_refuses_the_start() {
    let running = support::start(Variant::Plain, NEWEST).await.unwrap();
    let tls = support::trusting(&Pki::new().unwrap()).unwrap();
    let settings = running
        .settings_trusting(&fresh_schema(), Some(&tls))
        .unwrap();

    let error = PostgresBackend::connect(settings)
        .await
        .map(|_backend| ())
        .unwrap_err();

    assert!(
        matches!(error, ConnectError::Unreachable { .. }),
        "{error:?}"
    );
    let mut chain = vec![error.to_string()];
    let mut cause = <ConnectError as std::error::Error>::source(&error);
    while let Some(next) = cause {
        chain.push(next.to_string());
        cause = next.source();
    }
    assert!(
        chain
            .iter()
            .any(|link| link.contains("server does not support TLS")),
        "{chain:?}"
    );
}
