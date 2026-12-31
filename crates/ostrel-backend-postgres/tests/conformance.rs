//! Runs the Backend conformance suite against the Postgres Backend in six ways: on the oldest supported major
//! version and on the newest, the newest over TLS, the newest as a role that owns its schema and nothing else,
//! and the newest behind `PgBouncer` in transaction pooling with notifications off and with a direct listen URL.
//!
//! Every variant runs the whole catalogue.

mod admission;
mod audit;
mod backend_time;
mod call_ends;
mod claim_paths;
mod claim_rounds;
mod completion_races;
mod completions;
mod contention;
mod costs;
mod expiries;
mod lapses;
mod leases;
mod listing;
mod lock_families;
mod migrate;
mod notifications;
mod plans;
mod queues;
mod readmission;
mod records;
mod streams;
mod support;
mod sweeps;
mod variants;
mod windows;

use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, ManualClock};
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
        let backend = self.create_unmigrated(clock).await?;
        backend.migrate(LAYOUT_VERSION).await?;
        Ok(backend)
    }

    fn publishes_notifications(&self) -> bool {
        self.variant != Variant::PgBouncer
    }

    fn dedup_sweep_margin(&self) -> Duration {
        support::COMMAND_TIMEOUT.saturating_mul(2)
    }

    async fn create_unmigrated(
        &self,
        clock: Arc<ManualClock>,
    ) -> Result<PostgresBackend, BoxError> {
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
        let publishes = backend.capabilities().notifications;
        if publishes != self.publishes_notifications() {
            return Err(format!(
                "the factory says its Backends publish notifications: {}, and the Backend built says: {publishes}",
                self.publishes_notifications()
            )
            .into());
        }
        Ok(backend)
    }

    async fn lose_call(&self, backend: &PostgresBackend, call_id: &CallId) -> Result<(), BoxError> {
        Ok(backend.lose_call(call_id).await?)
    }

    fn forget_status_facts(
        &self,
        _backend: &PostgresBackend,
        _call_id: &CallId,
        _facts: &[StatusFact],
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(Ok(()))
    }
}

mod on_postgres_15 {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::Plain,
        super::OLDEST
    ));
}

mod on_postgres_newest {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::Plain,
        super::NEWEST
    ));
}

mod on_postgres_newest_over_tls {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::Tls,
        super::NEWEST
    ));
}

/// The role the operations guide gives the nodes: the owner of its schema, with no privilege on the database.
mod on_postgres_newest_least_privilege {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::LeastPrivilege,
        super::NEWEST
    ));
}

mod on_pgbouncer_transaction_mode {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::PgBouncer,
        super::NEWEST
    ));
}

mod on_pgbouncer_with_direct_listen_url {
    ostrel_backend::run_conformance!(super::PostgresFactory::new(
        super::Variant::PgBouncerWithDirectListenUrl,
        super::NEWEST
    ));
}
