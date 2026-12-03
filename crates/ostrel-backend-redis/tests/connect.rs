//! A node's use of the Redis Backend through the public API: settings from config, connect, migrate, layout check.

mod support;

use std::ffi::OsString;
use std::io;
use std::path::Path;

use ostrel_backend::{Backend, BoxError};
use ostrel_backend_redis::{
    LAYOUT_VERSION, LayoutCheckError, RedisBackend, RedisSettings, check_layout,
};
use ostrel_config::{
    ConfigDuration, RedisConfig, RedisMode, RedisTlsConfig, SecretRef, SecretSource,
};
use support::Server;

fn config() -> RedisConfig {
    RedisConfig {
        url: SecretRef::Env("OSTREL_REDIS_URL".to_owned()),
        mode: RedisMode::Standalone,
        sentinel: None,
        tls: RedisTlsConfig::default(),
        key_prefix: "ostrel:".to_owned(),
        pool_size: 4,
        pubsub_connections: 1,
        command_timeout: ConfigDuration::from_secs(2),
    }
}

async fn a_node_connects_migrates_and_passes_the_layout_check(
    server: Server,
) -> Result<(), BoxError> {
    let running = server.start().await?;
    let env_var = |name: &str| (name == "OSTREL_REDIS_URL").then(|| OsString::from(&running.url));
    let read_file = |_: &Path| Err(io::Error::from(io::ErrorKind::NotFound));
    let settings = RedisSettings::from_config(
        &config(),
        &SecretSource {
            env_var: &env_var,
            read_file: &read_file,
        },
    )?;

    let backend = RedisBackend::connect(settings).await?;
    let before_migrate = check_layout(backend.layout_version().await?);
    backend.migrate(LAYOUT_VERSION).await?;
    let after_migrate = check_layout(backend.layout_version().await?);

    assert_eq!(before_migrate, Err(LayoutCheckError::NotMigrated));
    assert_eq!(after_migrate, Ok(()));
    Ok(())
}

async fn backend_time_does_not_go_back(server: Server) -> Result<(), BoxError> {
    let running = server.start().await?;
    let backend = RedisBackend::connect(running.settings("ostrel:")?).await?;

    let first = backend.now().await?;
    let second = backend.now().await?;

    assert!(first <= second, "{first} <= {second}");
    Ok(())
}

#[tokio::test]
async fn a_node_connects_migrates_and_passes_the_layout_check_on_redis() {
    a_node_connects_migrates_and_passes_the_layout_check(Server::Redis)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_node_connects_migrates_and_passes_the_layout_check_on_valkey() {
    a_node_connects_migrates_and_passes_the_layout_check(Server::Valkey)
        .await
        .unwrap();
}

#[tokio::test]
async fn backend_time_does_not_go_back_on_redis() {
    backend_time_does_not_go_back(Server::Redis).await.unwrap();
}

#[tokio::test]
async fn backend_time_does_not_go_back_on_valkey() {
    backend_time_does_not_go_back(Server::Valkey).await.unwrap();
}
