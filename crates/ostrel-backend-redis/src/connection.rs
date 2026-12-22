use std::future::Future;
use std::io;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ostrel_backend::BackendError;
use redis::aio::{AsyncPushSender, MultiplexedConnection};
use redis::{AsyncConnectionConfig, Client, Cmd, FromRedisValue, RedisError, RedisResult};
use tokio::sync::Mutex;

use crate::error::{ConnectError, connection_unavailable};
use crate::settings::RedisTarget;
use crate::tls::connect_error;

/// The node's command connections: `pool_size` multiplexed connections, used in turn. A connection Redis
/// dropped, or on which a command gave up waiting for its reply, is replaced on its next use; behind Sentinel the
/// replacement goes to the primary Sentinel names then, which follows a failover.
pub(crate) struct CommandPool {
    connector: Arc<Connector>,
    timeout: Duration,
    slots: Box<[Mutex<Slot>]>,
    next: AtomicUsize,
}

/// A pool slot: the connection and which one of the slot's connections it is, so the late failure of a command that
/// ran on a connection already replaced does not discard its successor.
#[derive(Default)]
struct Slot {
    generation: u64,
    connection: Option<MultiplexedConnection>,
}

impl Slot {
    fn holding(connection: MultiplexedConnection) -> Self {
        Self {
            generation: 1,
            connection: Some(connection),
        }
    }
}

/// redis-rs builds its TLS client configuration from rustls's process default provider and offers no way to pass
/// one, and the process default is undecidable once another crate in the build brings `aws-lc-rs` beside `ring`.
/// Naming `ring` keeps a default another part of the process installed first.
pub fn name_ring_as_process_default_provider() {
    drop(rustls::crypto::ring::default_provider().install_default());
}

enum Connector {
    Standalone {
        client: Client,
        config: AsyncConnectionConfig,
    },
    Sentinel {
        client: Mutex<redis::sentinel::SentinelClient>,
        config: AsyncConnectionConfig,
    },
}

impl Connector {
    fn new(target: RedisTarget, timeout: Duration) -> RedisResult<Self> {
        name_ring_as_process_default_provider();
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(timeout))
            .set_response_timeout(Some(timeout));
        Ok(match target {
            RedisTarget::Standalone(info) => Self::Standalone {
                client: Client::open(info)?,
                config,
            },
            RedisTarget::Sentinel { client, .. } => Self::Sentinel {
                client: Mutex::new(client),
                config,
            },
        })
    }

    async fn connect(&self) -> RedisResult<MultiplexedConnection> {
        self.connect_with(self.config()).await
    }

    fn config(&self) -> &AsyncConnectionConfig {
        match self {
            Self::Standalone { config, .. } | Self::Sentinel { config, .. } => config,
        }
    }

    async fn connect_with(
        &self,
        config: &AsyncConnectionConfig,
    ) -> RedisResult<MultiplexedConnection> {
        match self {
            Self::Standalone { client, .. } => {
                client
                    .get_multiplexed_async_connection_with_config(config)
                    .await
            }
            Self::Sentinel { client, .. } => {
                client
                    .lock()
                    .await
                    .get_async_connection_with_config(config)
                    .await
            }
        }
    }
}

impl CommandPool {
    /// Opens every connection up front, so a node that cannot reach Redis fails at startup.
    pub(crate) async fn open(
        target: RedisTarget,
        size: NonZeroU32,
        timeout: Duration,
    ) -> Result<Self, ConnectError> {
        Self::connect_every_slot(target, size, timeout)
            .await
            .map_err(connect_error)
    }

    async fn connect_every_slot(
        target: RedisTarget,
        size: NonZeroU32,
        timeout: Duration,
    ) -> RedisResult<Self> {
        let connector = Connector::new(target, timeout)?;
        let mut slots = Vec::new();
        for _ in 0..size.get() {
            slots.push(Mutex::new(Slot::holding(connector.connect().await?)));
        }
        Ok(Self {
            connector: Arc::new(connector),
            timeout,
            slots: slots.into_boxed_slice(),
            next: AtomicUsize::new(0),
        })
    }

    /// Opens connections outside the pool that hand every message Redis pushes to them to a sender, for pub/sub.
    pub(crate) fn push_connector(&self) -> PushConnector {
        PushConnector {
            connector: Arc::clone(&self.connector),
            timeout: self.timeout,
        }
    }

    /// The next connection in turn, re-established first if Redis dropped it. The whole of it, waiting for the slot
    /// and a connect that resolves the primary through the Sentinels included, is bounded by the command timeout,
    /// so a caller never waits longer for a connection than for the reply of a command.
    pub(crate) async fn connection(&self) -> Result<PooledConnection<'_>, BackendError> {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % self.slots.len();
        within(self.timeout, self.in_slot(slot))
            .await
            .map_err(connection_unavailable)
    }

    async fn in_slot(&self, slot: usize) -> RedisResult<PooledConnection<'_>> {
        let mut held = self.slot(slot).lock().await;
        let connection = if let Some(connection) = held.connection.as_ref() {
            connection.clone()
        } else {
            let connection = self.connector.connect().await?;
            held.generation += 1;
            held.connection.insert(connection).clone()
        };
        Ok(PooledConnection {
            pool: self,
            slot,
            generation: held.generation,
            connection,
        })
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "slot numbers are taken modulo the number of slots"
    )]
    fn slot(&self, slot: usize) -> &Mutex<Slot> {
        &self.slots[slot]
    }

    /// Drops the connection of `generation` in `slot`, unless the slot holds a later one already.
    async fn discard(&self, slot: usize, generation: u64) {
        let mut held = self.slot(slot).lock().await;
        if held.generation == generation {
            held.connection.take();
        }
    }
}

/// Opens pub/sub connections to the server the pool's connections go to; behind Sentinel, to the current primary.
#[derive(Clone)]
pub(crate) struct PushConnector {
    connector: Arc<Connector>,
    timeout: Duration,
}

impl PushConnector {
    pub(crate) async fn open(
        &self,
        sender: impl AsyncPushSender,
    ) -> RedisResult<MultiplexedConnection> {
        let config = self.connector.config().clone().set_push_sender(sender);
        within(self.timeout, self.connector.connect_with(&config)).await
    }

    /// How long a command on a connection this opens waits for its reply.
    pub(crate) fn command_timeout(&self) -> Duration {
        self.timeout
    }
}

/// `connecting`, given up as a timeout once `timeout` has passed. A connect that is given up is dropped, so it
/// holds neither the lock of the Sentinel client nor a slot any longer.
async fn within<T>(
    timeout: Duration,
    connecting: impl Future<Output = RedisResult<T>>,
) -> RedisResult<T> {
    tokio::time::timeout(timeout, connecting)
        .await
        .unwrap_or_else(|_elapsed| {
            Err(RedisError::from(io::Error::new(
                io::ErrorKind::TimedOut,
                "no connection was made within the command timeout",
            )))
        })
}

/// One of the pool's connections, lent for a few commands.
pub(crate) struct PooledConnection<'pool> {
    pool: &'pool CommandPool,
    slot: usize,
    generation: u64,
    connection: MultiplexedConnection,
}

impl PooledConnection<'_> {
    /// Makes the commands this lent connection runs give up after `timeout`, while the pool's own connect and
    /// response timeouts stay what it was opened with: a test that waits on a paused server opens and connects
    /// without a deadline that load could hit, and bounds only the command it is about.
    #[cfg(test)]
    pub(crate) fn answer_within(&mut self, timeout: Duration) {
        self.connection.set_response_timeout(timeout);
    }

    /// Runs `command`; a failure that leaves the connection unusable makes the pool replace it. A command that
    /// gave up waiting leaves the connection's state unknown, and a peer that went silent without closing it
    /// (a lost host, a partition) would answer nothing on it ever after, so the pool replaces it too. Nothing is
    /// repeated: the command's outcome stays unknown to its caller.
    pub(crate) async fn query<T: FromRedisValue>(&mut self, command: &Cmd) -> RedisResult<T> {
        let result = command.query_async(&mut self.connection).await;
        if let Err(error) = &result
            && (error.is_unrecoverable_error() || error.is_timeout())
        {
            self.pool.discard(self.slot, self.generation).await;
        }
        result
    }
}

#[cfg(test)]
#[path = "connection_test.rs"]
mod connection_test;
