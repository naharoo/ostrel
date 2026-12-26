//! Postgres servers for the crate's unit tests, started in Docker with testcontainers.

use std::time::Duration;

use ostrel_backend::BoxError;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

pub(crate) const PASSWORD: &str = "ostrel-test";
const PORT: u16 = 5432;
/// How long a container that said it is ready is given to accept a connection through its published port.
const READY_WITHIN: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(crate) struct TestServer {
    /// A URL of the superuser, for a plain connection.
    pub(crate) url: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    _container: ContainerAsync<GenericImage>,
}

impl TestServer {
    /// A server of the image `postgres:{tag}` that has answered a connection.
    pub(crate) async fn start(tag: &str) -> Result<Self, BoxError> {
        let container = GenericImage::new("postgres", tag)
            .with_exposed_port(PORT.tcp())
            .with_wait_for(WaitFor::message_on_stderr(
                "database system is ready to accept connections",
            ))
            .with_env_var("POSTGRES_PASSWORD", PASSWORD)
            .with_container_name(format!(
                "ostrel-postgres-tests-{}",
                uuid::Uuid::now_v7().simple()
            ))
            .start()
            .await?;
        let host = container.get_host().await?.to_string();
        let port = container.get_host_port_ipv4(PORT).await?;
        let url = format!("postgres://postgres:{PASSWORD}@{host}:{port}/postgres");
        let server = Self {
            url,
            host,
            port,
            _container: container,
        };
        server.until_it_accepts().await?;
        Ok(server)
    }

    /// The init server of the image logs the same ready line before the real one starts, so the line proves
    /// nothing; a connection that is answered does.
    async fn until_it_accepts(&self) -> Result<(), BoxError> {
        let mut last = String::from("no attempt finished");
        let looking = async {
            loop {
                match tokio_postgres::connect(&self.url, tokio_postgres::NoTls).await {
                    Ok((client, connection)) => {
                        let driver = tokio::spawn(connection);
                        let answered = client.simple_query("SELECT 1").await;
                        drop(client);
                        drop(driver.await);
                        match answered {
                            Ok(_rows) => return,
                            Err(error) => last = error.to_string(),
                        }
                    }
                    Err(error) => last = error.to_string(),
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        };
        tokio::time::timeout(READY_WITHIN, looking)
            .await
            .map_err(|_elapsed| {
                format!("Postgres did not accept a connection within {READY_WITHIN:?}: {last}")
                    .into()
            })
    }
}
