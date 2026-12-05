//! The Redis server of a test cluster, in a container that goes when the value does.

use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage};

const PORT: u16 = 6379;
const READY: &str = "Ready to accept connections";

/// Why Redis did not start.
#[derive(Debug, thiserror::Error)]
pub enum RedisUnavailable {
    #[error("the end-to-end tests need Docker: start the daemon or mount its socket ({0})")]
    Docker(#[from] testcontainers::TestcontainersError),
}

/// A running Redis the nodes of one cluster share.
pub struct Redis {
    url: String,
    container: ContainerAsync<GenericImage>,
}

impl Redis {
    /// The oldest Redis the Backend supports, started in Docker.
    pub async fn start() -> Result<Self, RedisUnavailable> {
        let container = GenericImage::new("redis", "7.0-alpine")
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout(READY))
            .start()
            .await?;
        let host = container.get_host().await?;
        let port = container.get_host_port_ipv4(PORT).await?;
        Ok(Self {
            url: format!("redis://{host}:{port}"),
            container,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The keys that hold a call record or its result, which only an admitted call writes.
    pub async fn call_record_keys(&self) -> Result<Vec<String>, RedisUnavailable> {
        let mut scanned = self
            .container
            .exec(ExecCommand::new([
                "redis-cli",
                "--scan",
                "--pattern",
                "*call:*",
            ]))
            .await?;
        let stdout = scanned.stdout_to_vec().await?;
        let mut keys: Vec<String> = String::from_utf8_lossy(&stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        keys.sort();
        Ok(keys)
    }

    /// Makes every command hang, as a server that is alive but unreachable behind a partition does.
    pub async fn pause(&self) -> Result<(), RedisUnavailable> {
        self.container.pause().await?;
        Ok(())
    }

    pub async fn unpause(&self) -> Result<(), RedisUnavailable> {
        self.container.unpause().await?;
        Ok(())
    }
}
