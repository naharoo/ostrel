//! What each way of reaching the server (the six variants of the conformance runs) is, besides the catalogue:
//! the privileges of the least-privilege role, what a pooler is told, and that the database's clock is read
//! through every variant.

use std::sync::Arc;

use ostrel_backend::conformance::BackendFactory;
use ostrel_backend::{Backend, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_values::Ts;

use crate::PostgresFactory;
use crate::support::{self, NEWEST, Running, SERVING_ROLE, Variant};

async fn privilege_of_the_serving_role(admin_url: &str, privilege: &str) -> String {
    support::ask(
        admin_url,
        &format!(
            "SELECT has_database_privilege('{SERVING_ROLE}', 'postgres', '{privilege}')::text"
        ),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_least_privilege_role_may_connect_to_the_database_and_hold_nothing_else_on_it() {
    let running = support::start(Variant::LeastPrivilege, NEWEST)
        .await
        .unwrap();

    let held = [
        privilege_of_the_serving_role(running.admin_url(), "CONNECT").await,
        privilege_of_the_serving_role(running.admin_url(), "CREATE").await,
        privilege_of_the_serving_role(running.admin_url(), "TEMPORARY").await,
    ];

    assert_eq!(
        held,
        ["true", "false", "false"],
        "CONNECT, CREATE, TEMPORARY"
    );
}

async fn the_database_clock_is_read_over(variant: Variant) {
    let running = support::start(variant, NEWEST).await.unwrap();
    let schema = format!("clock_{}", uuid::Uuid::now_v7().simple());
    running.prepare_schema(&schema).await.unwrap();
    let backend = PostgresBackend::connect(running.settings(&schema).unwrap())
        .await
        .unwrap();
    let database_clock = || {
        support::ask(
            running.admin_url(),
            "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint::text",
        )
    };

    let before: i64 = database_clock().await.unwrap().parse().unwrap();
    let read = backend.now().await.unwrap();
    let after: i64 = database_clock().await.unwrap().parse().unwrap();

    assert!(
        (before..=after).contains(&read.unix_micros()),
        "the Backend time {} lies between the database clock's {before} and {after}",
        read.unix_micros()
    );
}

macro_rules! database_clock_tests {
    ($($name:ident: $variant:ident,)*) => {$(
        #[tokio::test]
        async fn $name() {
            the_database_clock_is_read_over(Variant::$variant).await;
        }
    )*};
}

database_clock_tests! {
    the_database_clock_is_read_on_a_plain_server: Plain,
    the_database_clock_is_read_over_tls: Tls,
    the_database_clock_is_read_as_the_least_privilege_role: LeastPrivilege,
    the_database_clock_is_read_through_pgbouncer: PgBouncer,
    the_database_clock_is_read_through_pgbouncer_with_a_direct_listen_url: PgBouncerWithDirectListenUrl,
}

async fn capabilities_of_the_factory_built_backend(variant: Variant) -> bool {
    let start = Ts::try_from(1_i64).unwrap();
    let backend = PostgresFactory::new(variant, NEWEST)
        .create(Arc::new(ManualClock::new(start)))
        .await
        .unwrap();
    backend.capabilities().notifications
}

#[tokio::test]
async fn through_pgbouncer_in_transaction_mode_the_backend_publishes_no_notifications() {
    assert!(!capabilities_of_the_factory_built_backend(Variant::PgBouncer).await);
}

#[tokio::test]
async fn through_pgbouncer_with_a_direct_listen_url_the_backend_publishes_notifications() {
    assert!(
        capabilities_of_the_factory_built_backend(Variant::PgBouncerWithDirectListenUrl).await
    );
}

/// What the one server session of `PgBouncer` (a pool of one) says about itself after the backend used it.
async fn the_server_session_after_the_backend_used_it(running: &Running) -> [String; 3] {
    let schema = format!("session_{}", uuid::Uuid::now_v7().simple());
    let backend = PostgresBackend::connect(running.settings(&schema).unwrap())
        .await
        .unwrap();
    backend.migrate(LAYOUT_VERSION).await.unwrap();
    backend.layout_version().await.unwrap();
    backend.now().await.unwrap();
    let ask = |sql: &'static str| support::ask(running.node_url(), sql);
    [
        ask("SELECT current_setting('statement_timeout')").await.unwrap(),
        ask("SELECT current_setting('search_path')").await.unwrap(),
        ask("SELECT count(*)::text FROM pg_locks WHERE pid = pg_backend_pid() AND locktype = 'advisory'")
            .await
            .unwrap(),
    ]
}

macro_rules! pooler_session_tests {
    ($($name:ident: $variant:ident,)*) => {$(
        #[tokio::test]
        async fn $name() {
            let running = support::start(Variant::$variant, NEWEST).await.unwrap();

            let session = the_server_session_after_the_backend_used_it(&running).await;

            assert_eq!(
                session,
                ["0", "\"$user\", public", "0"],
                "statement_timeout, search_path, advisory locks"
            );
        }
    )*};
}

pooler_session_tests! {
    the_one_server_session_of_pgbouncer_keeps_nothing_the_backend_set: PgBouncer,
    the_one_server_session_of_pgbouncer_with_a_direct_listen_url_keeps_nothing_the_backend_set: PgBouncerWithDirectListenUrl,
}
