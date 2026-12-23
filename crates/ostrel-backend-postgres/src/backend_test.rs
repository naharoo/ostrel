use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::BackendError;
use ostrel_backend::types::{Capabilities, SweepKind};
use ostrel_values::NodeId;

use super::*;
use crate::error::PostgresBackendError;
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::test_server::TestServer;

const HALF_A_GIBIBYTE: u64 = 512 * 1024 * 1024;

#[test]
fn with_notifications_on_the_backend_publishes_them() {
    assert_eq!(
        capabilities(true),
        Capabilities {
            native_expiry: false,
            notifications: true,
            durable: true,
            multi_node: true,
            max_value_bytes: HALF_A_GIBIBYTE,
        }
    );
}

#[test]
fn with_notifications_off_the_backend_reports_that_it_publishes_nothing_and_changes_nothing_else() {
    assert_eq!(
        capabilities(false),
        Capabilities {
            native_expiry: false,
            notifications: false,
            durable: true,
            multi_node: true,
            max_value_bytes: HALF_A_GIBIBYTE,
        }
    );
}

fn settings(server: &TestServer) -> PostgresSettings {
    PostgresSettings::new(
        &server.url,
        None,
        SchemaName::new("ostrel").unwrap(),
        NonZeroU32::new(2).unwrap(),
        Duration::from_secs(5),
    )
    .unwrap()
}

fn unbuilt(error: &BackendError) -> Option<&'static str> {
    let BackendError::Internal { source } = error else {
        return None;
    };
    match source.downcast_ref::<PostgresBackendError>() {
        Some(PostgresBackendError::NotImplemented { method }) => Some(method),
        _ => None,
    }
}

#[tokio::test]
async fn the_capabilities_of_a_connected_backend_follow_its_notification_setting() {
    let server = TestServer::start("15-alpine").await.unwrap();

    let on = PostgresBackend::connect(settings(&server)).await.unwrap();
    let off = PostgresBackend::connect(settings(&server).without_notifications())
        .await
        .unwrap();

    assert_eq!(on.capabilities(), &capabilities(true));
    assert_eq!(off.capabilities(), &capabilities(false));
}

#[tokio::test]
async fn a_method_no_stage_has_built_says_which_one_it_is() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    let node = NodeId::generate();

    assert_eq!(unbuilt(&backend.nodes().await.unwrap_err()), Some("nodes"));
    assert_eq!(
        unbuilt(&backend.node_leave(&node).await.unwrap_err()),
        Some("node_leave")
    );
    assert_eq!(
        unbuilt(&backend.cluster_counts().await.unwrap_err()),
        Some("cluster_counts")
    );
    assert_eq!(
        unbuilt(&backend.sweep(SweepKind::Audit, 1).await.unwrap_err()),
        Some("sweep")
    );
}

#[tokio::test]
async fn nothing_the_backend_does_leaves_state_in_the_session_that_a_pooler_would_hand_on() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();

    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    backend.layout_version().await.unwrap();
    backend.now().await.unwrap();

    let session = backend.pool.connection().await.unwrap();
    let rows = session
        .query_typed(
            "SELECT current_setting('search_path'), current_setting('statement_timeout'), \
             (SELECT count(*) FROM pg_prepared_statements), \
             (SELECT count(*) FROM pg_locks WHERE pid = pg_backend_pid() AND locktype = 'advisory')",
            &[],
        )
        .await
        .unwrap();
    let row = rows.first().unwrap();
    assert_eq!(row.get::<_, String>(0), "\"$user\", public", "search_path");
    assert_eq!(
        row.get::<_, String>(1),
        "0",
        "the command timeout of 5s is the value a session-level SET would have left behind"
    );
    assert_eq!(
        row.get::<_, i64>(2),
        0,
        "prepared statements of the session"
    );
    assert_eq!(row.get::<_, i64>(3), 0, "advisory locks of the session");
}

#[tokio::test]
async fn a_statement_runs_under_the_command_timeout_of_its_own_transaction_only() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = PostgresBackend::connect(settings(&server)).await.unwrap();
    let mut connection = backend.pool.connection().await.unwrap();

    let transaction = backend
        .pool
        .bounded_transaction(&mut connection)
        .await
        .unwrap();
    let inside = transaction
        .query_typed("SELECT current_setting('statement_timeout')", &[])
        .await
        .unwrap()
        .first()
        .unwrap()
        .get::<_, String>(0);
    transaction.commit().await.unwrap();
    let after = connection
        .query_typed("SELECT current_setting('statement_timeout')", &[])
        .await
        .unwrap()
        .first()
        .unwrap()
        .get::<_, String>(0);

    assert_eq!(inside, "5s");
    assert_eq!(after, "0");
}
