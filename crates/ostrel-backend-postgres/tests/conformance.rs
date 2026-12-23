//! Runs the Backend conformance suite against the Postgres Backend in six ways: on the oldest supported major
//! version and on the newest, the newest over TLS, the newest as a role that owns its schema and nothing else,
//! and the newest behind `PgBouncer` in transaction pooling with notifications off and with a direct listen URL.
//!
//! The list of tests grows with the methods the adapter implements; what is listed here is what the foundation
//! implements.

mod migrate;
mod support;
mod variants;

use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_postgres::PostgresBackend;
use ostrel_gateway_proto::identifiers::CallId;
use support::{NEWEST, OLDEST, Running, Variant};
use tokio::sync::Mutex;

/// Gives every conformance test a Backend on a server of its own, in a schema of its own.
///
/// nextest runs each test in its own process, so each test starts its own server, which lives as long as the
/// factory the suite holds for the whole test. The unique schema keeps tests apart wherever tests share a
/// server (`cargo test` runs a file's tests in one process).
struct PostgresFactory {
    variant: Variant,
    tag: &'static str,
    running: Mutex<Option<Running>>,
}

impl PostgresFactory {
    fn new(variant: Variant, tag: &'static str) -> Self {
        Self {
            variant,
            tag,
            running: Mutex::new(None),
        }
    }
}

impl BackendFactory for PostgresFactory {
    type Backend = PostgresBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<PostgresBackend, BoxError> {
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(support::start(self.variant, self.tag).await?);
        }
        let server = running.as_ref().ok_or("the server did not start")?;
        let schema = format!("conformance_{}", uuid::Uuid::now_v7().simple());
        server.prepare_schema(&schema).await?;
        let backend = PostgresBackend::connect_with_clock(
            server
                .settings(&schema)?
                .with_retention(CONFORMANCE_RETENTION),
            clock,
        )
        .await?;
        Ok(backend)
    }

    async fn lose_call(&self, backend: &PostgresBackend, call_id: &CallId) -> Result<(), BoxError> {
        Ok(backend.lose_call(call_id).await?)
    }

    async fn forget_status_facts(
        &self,
        backend: &PostgresBackend,
        call_id: &CallId,
        facts: &[StatusFact],
    ) -> Result<(), BoxError> {
        let fields: Vec<&str> = facts
            .iter()
            .map(|fact| match fact {
                StatusFact::TimeoutMs => "timeout_ms",
                StatusFact::Encrypt => "encrypt",
            })
            .collect();
        backend.forget_status_facts(call_id, &fields).await?;
        Ok(())
    }
}

mod on_postgres_15 {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Plain, super::OLDEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

mod on_postgres_newest {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Plain, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

mod on_postgres_newest_over_tls {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::Tls, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

/// The role the operations guide gives the nodes: the owner of its schema, with no privilege on the database.
mod on_postgres_newest_least_privilege {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::LeastPrivilege, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

mod on_pgbouncer_transaction_mode {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::PgBouncer, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

mod on_pgbouncer_with_direct_listen_url {
    ostrel_backend::run_conformance!(
        super::PostgresFactory::new(super::Variant::PgBouncerWithDirectListenUrl, super::NEWEST);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}
