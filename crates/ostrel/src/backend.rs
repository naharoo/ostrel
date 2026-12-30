//! The Backend a node opens from its config, and the data layout it requires of it.

use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::Retention;
use ostrel_backend::{
    Backend, BackendError, Clock, LAYOUT_VERSION, LockRetry, ShardCount, ShardedBackend,
    ShardedBackendError, SlotMap, SlotMapError, SystemClock,
};
use ostrel_backend_memory::MemoryBackend;
use ostrel_backend_postgres::{PostgresBackend, PostgresSettings};
use ostrel_backend_redis::{ConnectError, RedisBackend, RedisSettings, SettingsError};
use ostrel_config::{BackendConfig, BackendKind, PostgresConfig, RedisConfig, SecretSource};
use ostrel_core::metrics::Metrics;

use crate::node::shard_metered::ShardMetered;
use crate::node::shard_view::{ShardReport, ShardView, ShardViewError};

/// Why a node cannot work with the Backend its config names.
#[derive(Debug, thiserror::Error)]
pub enum BackendOpenError {
    #[error("the backend settings are unusable: {0}")]
    Settings(#[from] SettingsError),
    #[error("the backend settings are unusable: {0}")]
    PostgresSettings(#[from] ostrel_backend_postgres::SettingsError),
    #[error("the backend cannot be reached: {0}")]
    Unreachable(#[from] ConnectError),
    #[error("the backend cannot be reached: {0}")]
    PostgresUnreachable(#[from] ostrel_backend_postgres::ConnectError),
    #[error("shard {shard} of the backend cannot be reached: {source}")]
    ShardUnreachable {
        shard: u16,
        #[source]
        source: ConnectError,
    },
    #[error("the shards cannot be told apart in the slot map: {0}")]
    SlotMap(#[from] SlotMapError),
    #[error("the shards cannot be joined into one backend: {0}")]
    Sharding(#[from] ShardedBackendError),
    #[error("the shards cannot be listed: {0}")]
    ShardListing(#[from] ShardViewError),
    #[error("`backend.kind` is {kind} but the `backend.{kind}` section is missing")]
    SectionMissing { kind: BackendKind },
    #[error("the backend's data layout cannot be written: {0}")]
    Unmigratable(#[from] BackendError),
}

/// The Backend of one node, with which adapter answered: the in-memory one serves a single node, which the
/// node says so about and which decides whether it warns about it for as long as it runs.
pub struct OpenedBackend {
    pub backend: Box<dyn Backend>,
    pub kind: BackendKind,
    /// The shards `backend` is made of, when it is made of several.
    pub shards: Option<Arc<dyn ShardReport>>,
}

/// How many shards the `backend.redis` section names endpoints for.
pub fn shard_count_of(config: &RedisConfig) -> usize {
    config.endpoints.len()
}

/// Connects each endpoint's shard in order and joins them into one Backend, with a view of them for the probe and
/// the control plane.
async fn sharded_redis(
    config: &RedisConfig,
    secrets: &SecretSource<'_>,
    retention: Retention,
    metrics: Option<&Arc<Metrics>>,
) -> Result<(Box<dyn Backend>, Arc<dyn ShardReport>), BackendOpenError> {
    let settings = RedisSettings::shards_from_config(config, secrets)?;
    for (shard, settings) in settings.iter().enumerate() {
        if let Some(warning) = settings.transport().warning() {
            tracing::warn!(shard, "{warning}");
        }
    }
    let endpoints: Vec<String> = settings.iter().map(RedisSettings::endpoint).collect();
    let mut shards = Vec::with_capacity(settings.len());
    for (shard, settings) in (0_u16..).zip(settings) {
        let connected = RedisBackend::connect(settings.with_retention(retention))
            .await
            .map_err(|source| BackendOpenError::ShardUnreachable { shard, source })?;
        shards.push(ShardMetered::new(connected, shard, metrics.map(Arc::clone)));
    }
    let map = SlotMap::new(ShardCount::new(
        u16::try_from(shards.len()).unwrap_or(u16::MAX),
    )?);
    let router = ShardedBackend::new(map, shards)?
        .with_lock_retry(LockRetry::on(Arc::new(SystemClock)))
        .with_command_timeout(config.command_timeout.into());
    let view: Arc<dyn ShardReport> = Arc::new(ShardView::new(router.clone(), endpoints)?);
    Ok((Box::new(router), view))
}

/// The Redis settings of the `backend.redis` section, with the warning a node logs about how its
/// connections to Redis travel, if that is worth a warning.
fn redis_settings(
    config: &RedisConfig,
    secrets: &SecretSource<'_>,
) -> Result<(RedisSettings, Option<&'static str>), BackendOpenError> {
    let settings = RedisSettings::from_config(config, secrets)?;
    let warning = settings.transport().warning();
    Ok((settings, warning))
}

/// The Postgres settings of the `backend.postgres` section, with the warning a node logs about how its
/// connections to Postgres travel, if that is worth a warning.
fn postgres_settings(
    config: &PostgresConfig,
    secrets: &SecretSource<'_>,
) -> Result<(PostgresSettings, Option<&'static str>), BackendOpenError> {
    let settings = PostgresSettings::from_section(config, secrets)?;
    let warning = settings.warning();
    Ok((settings, warning))
}

/// The Postgres settings of the section keeping what `retention` says, with the warning a node logs about how its
/// connections to Postgres travel, if that is worth a warning.
fn postgres_settings_keeping(
    config: &PostgresConfig,
    secrets: &SecretSource<'_>,
    retention: Retention,
) -> Result<(PostgresSettings, Option<&'static str>), BackendOpenError> {
    let (settings, warning) = postgres_settings(config, secrets)?;
    Ok((settings.with_retention(retention), warning))
}

/// As [`postgres_settings_keeping`], for the connections `purpose` opens: a migration opens no listen connection,
/// so it is warned of none ([`PostgresBackend::connect_for_migration`] itself opens none).
fn postgres_settings_for(
    purpose: Purpose,
    config: &PostgresConfig,
    secrets: &SecretSource<'_>,
    retention: Retention,
) -> Result<(PostgresSettings, Option<&'static str>), BackendOpenError> {
    let (settings, warning) = postgres_settings_keeping(config, secrets, retention)?;
    Ok(match purpose {
        Purpose::Serve => (settings, warning),
        Purpose::Migrate => {
            let warning = settings.migration_warning();
            (settings, warning)
        }
    })
}

/// What a node opens the Backend for: serving calls, or only writing the data layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Serve,
    Migrate,
}

/// Opens the Backend the config names.
///
/// The in-memory Backend's layout lives in this process and no Job could have written it, so opening it
/// migrates it; every other Backend is migrated by `ostrel migrate` before a node runs.
pub async fn open(
    config: &BackendConfig,
    secrets: &SecretSource<'_>,
) -> Result<OpenedBackend, BackendOpenError> {
    open_on(
        config,
        secrets,
        Arc::new(SystemClock),
        Retention::default(),
        None,
    )
    .await
}

/// Opens the Backend the config names, with `clock` as the time the in-memory Backend reads, keeping what
/// `retention` says. Redis and Postgres keep the time of their own server, so they ignore the clock.
pub async fn open_on(
    config: &BackendConfig,
    secrets: &SecretSource<'_>,
    clock: Arc<dyn Clock>,
    retention: Retention,
    metrics: Option<&Arc<Metrics>>,
) -> Result<OpenedBackend, BackendOpenError> {
    open_for(Purpose::Serve, config, secrets, clock, retention, metrics).await
}

async fn open_for(
    purpose: Purpose,
    config: &BackendConfig,
    secrets: &SecretSource<'_>,
    clock: Arc<dyn Clock>,
    retention: Retention,
    metrics: Option<&Arc<Metrics>>,
) -> Result<OpenedBackend, BackendOpenError> {
    let mut shards = None;
    let backend: Box<dyn Backend> = match config.kind {
        BackendKind::Memory => {
            let backend = MemoryBackend::new(clock).with_retention(retention);
            backend.migrate(LAYOUT_VERSION).await?;
            Box::new(backend)
        }
        BackendKind::Redis => {
            let redis = config
                .redis
                .as_ref()
                .ok_or(BackendOpenError::SectionMissing {
                    kind: BackendKind::Redis,
                })?;
            if shard_count_of(redis) > 1 {
                let (router, view) = sharded_redis(redis, secrets, retention, metrics).await?;
                shards = Some(view);
                router
            } else {
                let (settings, warning) = redis_settings(redis, secrets)?;
                let settings = settings.with_retention(retention);
                if let Some(warning) = warning {
                    tracing::warn!("{warning}");
                }
                Box::new(RedisBackend::connect(settings).await?)
            }
        }
        BackendKind::Postgres => {
            let postgres = config
                .postgres
                .as_ref()
                .ok_or(BackendOpenError::SectionMissing {
                    kind: BackendKind::Postgres,
                })?;
            let (settings, warning) = postgres_settings_for(purpose, postgres, secrets, retention)?;
            if let Some(warning) = warning {
                tracing::warn!("{warning}");
            }
            match purpose {
                Purpose::Serve => Box::new(PostgresBackend::connect(settings).await?),
                Purpose::Migrate => {
                    Box::new(PostgresBackend::connect_for_migration(settings).await?)
                }
            }
        }
    };
    Ok(OpenedBackend {
        backend,
        kind: config.kind,
        shards,
    })
}

/// How often and how patiently a first connection to the Backend is attempted.
#[derive(Debug, Clone, Copy)]
pub struct ConnectRetry {
    pub attempts: NonZeroU32,
    pub first_wait: Duration,
}

impl ConnectRetry {
    /// What `ostrel migrate` allows its first connection: five attempts over thirty seconds, because a
    /// brand-new process's first connection is where a transient failure is likeliest.
    pub const FIRST_CONNECTION: Self = Self {
        attempts: NonZeroU32::new(5).expect("five is not zero"),
        first_wait: Duration::from_secs(2),
    };
}

/// Runs `connect` until it connects or the attempts are spent, waiting twice as long after each failure as
/// after the one before. Only a Backend that could not be reached is attempted again; every other refusal
/// is the same on the next attempt. Each failed attempt is logged with its cause.
///
/// What runs after the connection stands is never inside `connect`, so no step of a migration is entered
/// twice.
pub async fn retrying<T, F, Fut>(retry: ConnectRetry, mut connect: F) -> Result<T, BackendOpenError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, BackendOpenError>>,
{
    let mut wait = retry.first_wait;
    let mut attempt = 1_u32;
    loop {
        match connect().await {
            Err(
                error @ (BackendOpenError::Unreachable(ConnectError::Unreachable { .. })
                | BackendOpenError::ShardUnreachable {
                    source: ConnectError::Unreachable { .. },
                    ..
                }
                | BackendOpenError::PostgresUnreachable(
                    ostrel_backend_postgres::ConnectError::Unreachable { .. },
                )),
            ) if attempt < retry.attempts.get() => {
                tracing::warn!(
                    attempt,
                    attempts = retry.attempts.get(),
                    retry_in = ?wait,
                    "{error}"
                );
                tokio::time::sleep(wait).await;
                wait = wait.saturating_mul(2);
                attempt += 1;
            }
            outcome => return outcome,
        }
    }
}

/// Opens the Backend the config names for `ostrel migrate`, attempting its first connection again within
/// `retry`. A Postgres opened this way holds no listen connection: nothing is served that a notice could reach.
pub async fn open_for_migration(
    config: &BackendConfig,
    secrets: &SecretSource<'_>,
    retry: ConnectRetry,
) -> Result<OpenedBackend, BackendOpenError> {
    retrying(retry, || {
        open_for(
            Purpose::Migrate,
            config,
            secrets,
            Arc::new(SystemClock),
            Retention::default(),
            None,
        )
    })
    .await
}

/// Writes the data layout this node requires, and answers the layout the Backend is at. Migrating a Backend
/// that is already at the layout changes nothing.
pub async fn migrate(backend: &dyn Backend) -> Result<u32, BackendError> {
    backend.migrate(LAYOUT_VERSION).await?;
    backend
        .layout_version()
        .await
        .map(Option::unwrap_or_default)
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
