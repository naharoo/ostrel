//! Runs the Backend conformance suite against the Redis Backend, on Redis and on Valkey, and on Redis over TLS.

mod support;

use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION};
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_redis::RedisBackend;
use ostrel_proto::identifiers::CallId;
use support::{Pki, RunningServer, Server, certificate_for};
use tokio::sync::Mutex;

/// Gives every conformance test a Backend on a server of its own, under a key prefix of its own.
///
/// nextest runs each test in its own process, so each test starts its own server, which lives as long as the
/// factory the suite holds for the whole test. The unique prefix keeps tests apart wherever tests share a
/// server (`cargo test` runs a file's tests in one process), and keeps the adapter honest about prefixing.
struct RedisFactory {
    server: Server,
    transport: Transport,
    running: Mutex<Option<RunningServer>>,
}

enum Transport {
    Plaintext,
    Tls,
}

impl RedisFactory {
    fn new(server: Server) -> Self {
        Self::over(server, Transport::Plaintext)
    }

    fn with_tls(server: Server) -> Self {
        Self::over(server, Transport::Tls)
    }

    fn over(server: Server, transport: Transport) -> Self {
        Self {
            server,
            transport,
            running: Mutex::new(None),
        }
    }

    async fn start(&self) -> Result<RunningServer, BoxError> {
        match self.transport {
            Transport::Plaintext => self.server.start().await,
            Transport::Tls => {
                let pki = Pki::new()?;
                self.server
                    .start_tls(&pki, |names| pki.issue(&certificate_for(names)?), None)
                    .await
            }
        }
    }
}

impl BackendFactory for RedisFactory {
    type Backend = RedisBackend;

    async fn create(&self, clock: Arc<ManualClock>) -> Result<RedisBackend, BoxError> {
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(self.start().await?);
        }
        let server = running.as_ref().ok_or("the server did not start")?;
        let key_prefix = format!("conformance-{}:", uuid::Uuid::now_v7());
        let backend = RedisBackend::connect_with_clock(
            server
                .settings(&key_prefix)?
                .with_retention(CONFORMANCE_RETENTION),
            clock,
        )
        .await?;
        Ok(backend)
    }

    async fn lose_call(&self, backend: &RedisBackend, call_id: &CallId) -> Result<(), BoxError> {
        Ok(backend.lose_call(call_id).await?)
    }
}

mod on_redis {
    ostrel_backend::run_conformance!(super::RedisFactory::new(super::Server::Redis));
}

mod on_valkey {
    ostrel_backend::run_conformance!(super::RedisFactory::new(super::Server::Valkey));
}

mod on_redis_over_tls {
    ostrel_backend::run_conformance!(super::RedisFactory::with_tls(super::Server::Redis));
}
