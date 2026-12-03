//! Runs the Backend conformance suite against the Redis Backend, on Redis and on Valkey.

mod support;

use std::sync::Arc;

use ostrel_backend::conformance::BackendFactory;
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_redis::RedisBackend;
use support::{RunningServer, Server};
use tokio::sync::Mutex;

/// Gives every conformance test a Backend on a server of its own, under a key prefix of its own.
///
/// nextest runs each test in its own process, so each test starts its own server, which lives as long as the
/// factory the suite holds for the whole test. The unique prefix keeps tests apart wherever tests share a
/// server (`cargo test` runs a file's tests in one process), and keeps the adapter honest about prefixing.
struct RedisFactory {
    server: Server,
    running: Mutex<Option<RunningServer>>,
}

impl RedisFactory {
    fn new(server: Server) -> Self {
        Self {
            server,
            running: Mutex::new(None),
        }
    }
}

impl BackendFactory for RedisFactory {
    type Backend = RedisBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<RedisBackend, BoxError> {
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(self.server.start().await?);
        }
        let server = running.as_ref().ok_or("the server did not start")?;
        let key_prefix = format!("conformance-{}:", uuid::Uuid::now_v7());
        let backend =
            RedisBackend::connect_with_clock(server.settings(&key_prefix)?, clock).await?;
        Ok(backend)
    }
}

mod on_redis {
    ostrel_backend::run_conformance!(
        super::RedisFactory::new(super::Server::Redis);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}

mod on_valkey {
    ostrel_backend::run_conformance!(
        super::RedisFactory::new(super::Server::Valkey);
        f1_now_is_monotonic_non_decreasing,
        f114_migrate_sets_the_layout_version_idempotently,
    );
}
