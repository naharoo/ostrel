use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::{Channel, EventStream};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_postgres::{AsyncMessage, Client, Connection, NoTls, Socket};

use crate::connection::{CommandPool, answered};
use crate::error::{ConnectError, connect_error};
use crate::hub::Hub;
use crate::notices::{listen_indexes, notice_channel};
use crate::settings::Target;

/// What `pg_stat_activity` calls the connections that listen, so that an operator finds them.
pub(crate) const LISTEN_APPLICATION_NAME: &str = "ostrel-listen";

/// How long a dropped listen connection waits before its second attempt to reopen, doubling after each failed one
/// up to [`LAST_REOPEN_DELAY`]. The first attempt is immediate.
const FIRST_REOPEN_DELAY: Duration = Duration::from_millis(100);
const LAST_REOPEN_DELAY: Duration = Duration::from_secs(5);

/// What the listen connections need to open and to test themselves.
pub(crate) struct ListenSettings {
    /// Where the listen connections go.
    pub(crate) target: Target,
    /// The start of the names of the Postgres channels of the deployment.
    pub(crate) prefix: String,
    pub(crate) connections: NonZeroU32,
    /// The command timeout: how long a notice is waited for, and how often an idle connection is asked if it
    /// lives.
    pub(crate) timeout: Duration,
}

/// The node's listen connections and the subscriptions they feed.
///
/// Each connection listens on its share of the Postgres channels the deployment's notices are sent on, all of
/// them from the moment it is open, so that a subscription is a matter of the node alone and no `LISTEN` is
/// ever sent on its behalf. A connection that drops is reopened by a task this owns.
pub(crate) struct Listeners {
    hub: Arc<Hub>,
    /// Asks each connection to settle: to hand the hub every notice committed before the ask.
    settling: Vec<mpsc::UnboundedSender<Settled>>,
    timeout: Duration,
    tasks: Vec<JoinHandle<()>>,
}

/// Answered once a connection has handed the hub every notice committed before the ask.
type Settled = oneshot::Sender<()>;

impl Listeners {
    /// Opens the listen connections, each of which listens and passes the self-test: a notice sent over a command
    /// connection arrives on it. A node that cannot be told of notices is not to start as if it could.
    pub(crate) async fn start(
        settings: ListenSettings,
        pool: CommandPool,
    ) -> Result<Self, ConnectError> {
        let hub = Hub::new();
        let timeout = settings.timeout;
        let shared = Arc::new(Shared {
            settings,
            pool,
            hub: Arc::clone(&hub),
        });
        let mut tasks = Vec::new();
        let mut settling = Vec::new();
        let mut started = Vec::new();
        for index in 0..usize::try_from(shared.settings.connections.get()).unwrap_or(usize::MAX) {
            let (first, ready) = oneshot::channel();
            let (settle, settles) = mpsc::unbounded_channel();
            tasks.push(tokio::spawn(keep_listening(
                index,
                Arc::clone(&shared),
                first,
                settles,
            )));
            settling.push(settle);
            started.push(ready);
        }
        let listeners = Self {
            hub,
            settling,
            timeout,
            tasks,
        };
        for ready in started {
            ready
                .await
                .map_err(|_task_ended| ConnectError::ListenEnded)??;
        }
        Ok(listeners)
    }

    pub(crate) fn hub(&self) -> &Hub {
        &self.hub
    }

    /// A stream of the events published on `channels` once this returns, and of none before: a notice
    /// committed before the call reaches the node after it, as it is read from a connection, so the
    /// connections settle first. A connection that is down, or that answers no query within the command timeout,
    /// is not waited for: the subscription is told `Interrupted` while one is down, and a connection that
    /// answers nothing is dropped by the check of [`Session::until_lost`].
    pub(crate) async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.settled().await;
        self.hub.subscribe(channels)
    }

    async fn settled(&self) {
        let mut answers = Vec::new();
        for (index, settle) in self.settling.iter().enumerate() {
            if self.hub.is_down(index) {
                continue;
            }
            let (ask, answer) = oneshot::channel();
            if settle.send(ask).is_ok() {
                answers.push(answer);
            }
        }
        for answer in answers {
            drop(tokio::time::timeout(self.timeout, answer).await);
        }
    }
}

impl Drop for Listeners {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Shared {
    settings: ListenSettings,
    pool: CommandPool,
    hub: Arc<Hub>,
}

/// Keeps listen connection `index` open: the first time it opens, the outcome goes to `first`, a failure ending
/// the task; after that a connection that drops is reopened at once, and then after a growing delay for as long
/// as it cannot be, and the hub is told when delivery stops and when it is back.
async fn keep_listening(
    index: usize,
    shared: Arc<Shared>,
    first: oneshot::Sender<Result<(), ConnectError>>,
    mut settles: mpsc::UnboundedReceiver<Settled>,
) {
    let mut first = Some(first);
    let mut delay = FIRST_REOPEN_DELAY;
    loop {
        match Session::open(index, &shared).await {
            Ok(mut session) => {
                delay = FIRST_REOPEN_DELAY;
                if let Some(first) = first.take() {
                    drop(first.send(Ok(())));
                } else {
                    shared.hub.connection_restored(index);
                    tracing::info!(
                        connection = index,
                        "reopened the Postgres listen connection"
                    );
                }
                session.until_lost(&shared, &mut settles).await;
                shared.hub.connection_lost(index);
                tracing::warn!(
                    connection = index,
                    "the Postgres listen connection was lost; reopening it"
                );
            }
            Err(error) => {
                if let Some(first) = first.take() {
                    drop(first.send(Err(error)));
                    return;
                }
                tracing::warn!(
                    connection = index,
                    error = %error,
                    retry_in = ?delay,
                    "cannot reopen the Postgres listen connection"
                );
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(LAST_REOPEN_DELAY);
            }
        }
    }
}

/// A notification a listen connection received: its Postgres channel and its payload.
type Received = (String, String);

/// One open listen connection.
struct Session {
    client: Client,
    received: mpsc::UnboundedReceiver<Received>,
    driver: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl Session {
    /// Opens the connection, listens on the channels it owns and runs the self-test. Each step that waits on the
    /// server is bounded by the command timeout, so that a server that accepts the connection and then goes
    /// silent fails the open instead of holding it forever.
    async fn open(index: usize, shared: &Shared) -> Result<Self, ConnectError> {
        let target = &shared.settings.target;
        let limit = shared.settings.timeout;
        let mut config = target.config.clone();
        config.application_name(LISTEN_APPLICATION_NAME);
        let (sender, received) = mpsc::unbounded_channel();
        let (client, driver) = bounded(limit, connect_error, async {
            if let Some(tls) = &target.tls {
                let (client, connection) = config.connect(tls.connector()).await?;
                Ok((client, drive(connection, sender)))
            } else {
                let (client, connection) = config.connect(NoTls).await?;
                Ok((client, drive(connection, sender)))
            }
        })
        .await?;
        let mut session = Self {
            client,
            received,
            driver,
        };
        session.listen(index, shared).await?;
        session.test(shared).await?;
        Ok(session)
    }

    async fn listen(&self, index: usize, shared: &Shared) -> Result<(), ConnectError> {
        let statements: Vec<String> = listen_indexes(index, shared.settings.connections)
            .map(|channel| {
                format!(
                    "LISTEN \"{}\"",
                    notice_channel(&shared.settings.prefix, channel)
                )
            })
            .collect();
        self.execute(shared, &statements.join("; ")).await
    }

    async fn execute(&self, shared: &Shared, statements: &str) -> Result<(), ConnectError> {
        bounded(
            shared.settings.timeout,
            |source| ConnectError::Listen { source },
            self.client.batch_execute(statements),
        )
        .await
    }

    /// Listens on a channel drawn for the test, has a command connection send a notice on it, and waits for the
    /// notice for no longer than the command timeout. Notices of the deployment that arrive meanwhile are
    /// delivered as they would be.
    async fn test(&mut self, shared: &Shared) -> Result<(), ConnectError> {
        let probe = format!(
            "ostrel_probe_{:016x}",
            RandomState::new().build_hasher().finish()
        );
        self.execute(shared, &format!("LISTEN \"{probe}\"")).await?;
        answered(
            shared.settings.timeout,
            ConnectError::Command,
            shared.pool.notify(&probe, &probe),
        )
        .await?;
        let arrived = async {
            while let Some((channel, payload)) = self.received.recv().await {
                if channel == probe {
                    return true;
                }
                shared.hub.receive(&payload);
            }
            false
        };
        match tokio::time::timeout(shared.settings.timeout, arrived).await {
            Ok(true) => {}
            Ok(false) => return Err(ConnectError::ListenEnded),
            Err(_elapsed) => {
                return Err(ConnectError::NoticeNotReceived {
                    within: shared.settings.timeout,
                });
            }
        }
        self.execute(shared, &format!("UNLISTEN \"{probe}\"")).await
    }

    /// Asks the server a query: it sends the notices this session has been signalled before the answer, and the
    /// driver hands them on before it hands the answer on, so that once the answer is in, every notice committed
    /// before the query was sent is in the inbox of this session, and is passed to the hub here. Whether the
    /// connection answered.
    async fn settle(&mut self, shared: &Shared) -> bool {
        let answered = tokio::time::timeout(
            shared.settings.timeout,
            self.client.simple_query("SELECT 1"),
        )
        .await;
        while let Ok((_channel, payload)) = self.received.try_recv() {
            shared.hub.receive(&payload);
        }
        matches!(answered, Ok(Ok(_rows)))
    }

    /// Hands notices to the hub until the connection is lost: it ended, or it answered no query in the command
    /// timeout. A peer that goes silent without closing the connection (a lost host, a partition) is never
    /// reported by the driver, since an idle connection sends nothing, so one is asked every command timeout.
    async fn until_lost(
        &mut self,
        shared: &Shared,
        settles: &mut mpsc::UnboundedReceiver<Settled>,
    ) {
        let timeout = shared.settings.timeout;
        let mut checking = tokio::time::interval(timeout);
        checking.tick().await;
        loop {
            tokio::select! {
                received = self.received.recv() => match received {
                    Some((_channel, payload)) => shared.hub.receive(&payload),
                    None => return,
                },
                asked = settles.recv() => {
                    let Some(first) = asked else { return };
                    let mut asking = vec![first];
                    while let Ok(more) = settles.try_recv() {
                        asking.push(more);
                    }
                    if !self.settle(shared).await {
                        return;
                    }
                    for asked in asking {
                        asked.send(()).unwrap_or_default();
                    }
                }
                _check = checking.tick() => {
                    if !self.settle(shared).await {
                        return;
                    }
                }
            }
        }
    }
}

/// Runs `step`, which fails with `failed` of what went wrong, for no longer than `limit`.
async fn bounded<T, E>(
    limit: Duration,
    failed: impl FnOnce(E) -> ConnectError,
    step: impl Future<Output = Result<T, E>>,
) -> Result<T, ConnectError> {
    match tokio::time::timeout(limit, step).await {
        Ok(done) => done.map_err(failed),
        Err(_elapsed) => Err(ConnectError::ListenUnanswered { within: limit }),
    }
}

/// Reads what the server sends on `connection` and passes each notification on, until the connection ends.
fn drive<T>(
    mut connection: Connection<Socket, T>,
    received: mpsc::UnboundedSender<Received>,
) -> JoinHandle<()>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        while let Some(message) = std::future::poll_fn(|cx| connection.poll_message(cx)).await {
            match message {
                Ok(AsyncMessage::Notification(notification)) => {
                    let sent = received.send((
                        notification.channel().to_owned(),
                        notification.payload().to_owned(),
                    ));
                    if sent.is_err() {
                        return;
                    }
                }
                Ok(_notice_or_other) => {}
                Err(_closed) => return,
            }
        }
    })
}

#[cfg(test)]
#[path = "listening_test.rs"]
mod listening_test;
