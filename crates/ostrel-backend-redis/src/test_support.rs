//! Redis servers for the crate's unit tests, started in Docker with testcontainers.

use std::io;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use redis::aio::MultiplexedConnection;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

use crate::keys::KeyPrefix;
use crate::settings::{RedisSettings, RedisTarget};

const REDIS_PORT: u16 = 6379;

/// A Redis server in a container, removed when dropped.
pub(crate) struct TestRedis {
    pub(crate) container: ContainerAsync<GenericImage>,
    pub(crate) url: String,
}

impl TestRedis {
    /// The oldest Redis the adapter supports, with its default configuration (`noeviction`).
    pub(crate) async fn start() -> Self {
        Self::start_with(&[]).await
    }

    /// Redis started with extra `redis-server` arguments, such as `--maxmemory-policy allkeys-lru`.
    pub(crate) async fn start_with(server_args: &[&str]) -> Self {
        let command = std::iter::once("redis-server").chain(server_args.iter().copied());
        let container = GenericImage::new("redis", "7.0-alpine")
            .with_exposed_port(REDIS_PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
            .with_cmd(command)
            .start()
            .await
            .expect("Redis tests need Docker: start the Docker daemon or mount its socket");
        let host = container.get_host().await.unwrap();
        let port = container.get_host_port_ipv4(REDIS_PORT).await.unwrap();
        Self {
            container,
            url: format!("redis://{host}:{port}"),
        }
    }

    /// A connection outside the adapter, for arranging and inspecting server state.
    pub(crate) async fn admin(&self) -> MultiplexedConnection {
        redis::Client::open(self.url.as_str())
            .unwrap()
            .get_multiplexed_async_connection()
            .await
            .unwrap()
    }

    /// The URL of this server for `user`, who must exist (see [`TestRedis::add_user`]).
    pub(crate) fn url_for(&self, user: &str, password: &str) -> String {
        self.url
            .replacen("redis://", &format!("redis://{user}:{password}@"), 1)
    }

    /// Adds an ACL user with the given rules, e.g. `["~*", "&*", "+@all", "-config"]`.
    pub(crate) async fn add_user(&self, user: &str, password: &str, rules: &[&str]) {
        let mut command = redis::cmd("ACL");
        command
            .arg("SETUSER")
            .arg(user)
            .arg("on")
            .arg(format!(">{password}"));
        for rule in rules {
            command.arg(*rule);
        }
        command
            .query_async::<()>(&mut self.admin().await)
            .await
            .unwrap();
    }

    pub(crate) fn settings(&self, key_prefix: &str) -> RedisSettings {
        settings_for(&self.url, key_prefix)
    }
}

pub(crate) fn settings_for(url: &str, key_prefix: &str) -> RedisSettings {
    RedisSettings::new(
        RedisTarget::standalone(url).unwrap(),
        KeyPrefix::new(key_prefix).unwrap(),
        NonZeroU32::new(2).unwrap(),
        Duration::from_secs(2),
    )
    .unwrap()
}

/// Collects formatted log output, standing in for the node's log.
#[derive(Clone, Default)]
pub(crate) struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl CapturedLog {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_poisoned| io::Error::other("the captured log is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
