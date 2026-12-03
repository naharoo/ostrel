//! Redis and Valkey servers for the integration tests, started in Docker with testcontainers.

use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BoxError;
use ostrel_backend_redis::{KeyPrefix, RedisSettings, RedisTarget};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage};

const PORT: u16 = 6379;

/// The servers the adapter supports, each at the oldest supported version.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Server {
    Redis,
    Valkey,
}

impl Server {
    fn image(self) -> GenericImage {
        let (name, tag) = match self {
            Self::Redis => ("redis", "7.0-alpine"),
            Self::Valkey => ("valkey/valkey", "7.2-alpine"),
        };
        GenericImage::new(name, tag)
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
    }

    /// Starts the server in a container that is removed when the returned value is dropped.
    pub(crate) async fn start(self) -> Result<RunningServer, BoxError> {
        let container = self.image().start().await.map_err(|error| {
            format!(
                "Redis tests need Docker: start the Docker daemon or mount its socket ({error})"
            )
        })?;
        let host = container.get_host().await?;
        let port = container.get_host_port_ipv4(PORT).await?;
        Ok(RunningServer {
            url: format!("redis://{host}:{port}"),
            _container: container,
        })
    }
}

pub(crate) struct RunningServer {
    pub(crate) url: String,
    _container: ContainerAsync<GenericImage>,
}

impl RunningServer {
    pub(crate) fn settings(&self, key_prefix: &str) -> Result<RedisSettings, BoxError> {
        let pool_size = NonZeroU32::new(4).ok_or("a pool needs a connection")?;
        Ok(RedisSettings::new(
            RedisTarget::standalone(&self.url)?,
            KeyPrefix::new(key_prefix)?,
            pool_size,
            Duration::from_secs(2),
        )?)
    }
}
