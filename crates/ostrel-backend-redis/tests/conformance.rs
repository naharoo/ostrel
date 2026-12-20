//! Runs the Backend conformance suite against the Redis Backend, on Redis and on Valkey, and on Redis over TLS.

mod support;

use std::sync::Arc;

use ostrel_backend::conformance::{BackendFactory, CONFORMANCE_RETENTION, StatusFact};
use ostrel_backend::{BoxError, ManualClock};
use ostrel_backend_redis::RedisBackend;
use ostrel_gateway_proto::identifiers::CallId;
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
    /// A server whose node user holds exactly the rule the operations guide gives, and no other.
    GuidesAcl,
}

/// The rule of the operations guide, for the key prefix of every conformance Backend (`conformance-`).
const GUIDES_ACL_RULE: [&str; 11] = [
    "~conformance-*",
    "&conformance-*",
    "+@read",
    "+@write",
    "+@scripting",
    "+@pubsub",
    "+@connection",
    "-@dangerous",
    "+info",
    "+time",
    "+config|get",
];
const GUIDES_ACL_USER: &str = "ostrel";
const GUIDES_ACL_PASSWORD: &str = "guide-password";

impl RedisFactory {
    fn new(server: Server) -> Self {
        Self::over(server, Transport::Plaintext)
    }

    fn with_tls(server: Server) -> Self {
        Self::over(server, Transport::Tls)
    }

    fn under_the_guides_acl(server: Server) -> Self {
        Self::over(server, Transport::GuidesAcl)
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
            Transport::GuidesAcl => {
                let mut running = self.server.start().await?;
                let mut command = redis::cmd("ACL");
                command
                    .arg("SETUSER")
                    .arg(GUIDES_ACL_USER)
                    .arg("on")
                    .arg(format!(">{GUIDES_ACL_PASSWORD}"))
                    .arg(&GUIDES_ACL_RULE[..]);
                let mut admin = redis::Client::open(running.url.as_str())?
                    .get_multiplexed_async_connection()
                    .await?;
                command.query_async::<()>(&mut admin).await?;
                running.url = running.url.replacen(
                    "redis://",
                    &format!("redis://{GUIDES_ACL_USER}:{GUIDES_ACL_PASSWORD}@"),
                    1,
                );
                Ok(running)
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

    async fn forget_status_facts(
        &self,
        backend: &RedisBackend,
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
        let removed = backend.forget_status_facts(call_id, &fields).await?;
        if usize::try_from(removed) != Ok(fields.len()) {
            return Err(format!(
                "{} of the {} fields {fields:?} were removed from the call",
                removed,
                fields.len()
            )
            .into());
        }
        Ok(())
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

/// The rule the guide recommends, which no other suite here runs: the whole suite as a user that may do nothing
/// else.
mod on_redis_under_the_guides_acl {
    ostrel_backend::run_conformance!(super::RedisFactory::under_the_guides_acl(
        super::Server::Redis
    ));
}
