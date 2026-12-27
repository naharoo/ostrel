//! A node a test runs inside itself: the in-memory Backend, no authentication, loopback ports the operating
//! system picked, and a clock the test can hold.
//!
//! The node is `ostrel dev`'s, started through the same sequence a deployed node takes. It runs on a thread and
//! a runtime of its own, because the node's startup future is not `Send` and a test's runtime may be one that
//! finishes with the test.

use std::net::SocketAddr;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::Bytes;
use ostrel::contract::{ContractAcceptance, ContractEndpoint, ContractRefused, through_control};
use ostrel::control_client::ControlClient;
use ostrel::dev::settings::DevSettings;
use ostrel::node::StartupAbort;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel::token::Token;
use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_registry::pipeline::PushMode;
use ostrel_sdk::{
    Client, ClientError, ClientId, ClientSecret, Config, Credentials, Endpoint, Ready, Serve,
    ServeError,
};
use tokio::sync::oneshot;

use crate::stall::{PATIENCE, Stalled, within};

/// The Listener of the dev node's config a test calls through.
pub const LISTENER: &str = "dev";

const DEFAULT_CLIENT: &str = "testkit";

/// A node's control port makes an admin of any bearer token.
const CONTROL_TOKEN: &str = "testkit";

/// Why a node did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the node could not get a runtime: {0}")]
    Runtime(#[from] std::io::Error),
    #[error("{0}")]
    Aborted(StartupAbort),
    #[error("the node stopped without saying it was ready")]
    EndedUnready,
    #[error("the node panicked while it started")]
    Panicked,
    #[error(transparent)]
    Stalled(#[from] Stalled),
    #[error("the node has no listener named `{name}` to call through")]
    NoListener { name: &'static str },
}

/// Why a node did not stop cleanly.
#[derive(Debug, thiserror::Error)]
pub enum ShutdownError {
    #[error("the node ended with an error: {0}")]
    Failed(StartupAbort),
    #[error("the node panicked")]
    Panicked,
    #[error(transparent)]
    Stalled(#[from] Stalled),
}

/// Why a contract was not pushed.
#[derive(Debug, thiserror::Error)]
pub enum PushError {
    #[error(transparent)]
    Refused(#[from] ContractRefused),
    #[error(transparent)]
    Stalled(#[from] Stalled),
}

type Ended = Result<(), StartupAbort>;

/// A running node. It stops when it is shut down or dropped, and a dropped node waits until its ports are
/// released, so the next test can start one.
pub struct Node {
    ports: BoundPorts,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<Ended>>,
}

impl Node {
    /// A node on the system clock.
    pub async fn start() -> Result<Self, StartError> {
        Self::start_on(
            DevSettings::built_in().on_free_ports(),
            Arc::new(SystemClock),
        )
        .await
    }

    /// A node whose time, in the Backend and in the node, is the returned clock's, which starts at the system
    /// time and moves only when the test advances it.
    pub async fn start_with_manual_clock() -> Result<(Self, Arc<ManualClock>), StartError> {
        let clock = Arc::new(ManualClock::new(SystemClock.now()));
        let node = Self::start_on(
            DevSettings::built_in().on_free_ports(),
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
        .await?;
        Ok((node, clock))
    }

    /// A node on `settings`, which must name a listener [`LISTENER`] and should leave its ports free.
    pub async fn start_on(
        settings: DevSettings,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StartError> {
        let (embedding, bound) = Embedding::on(clock);
        Self::start_embedded(settings, embedding, bound).await
    }

    /// A node on `settings` that runs as `embedding` says: on its clock, drawing from its draws and with its
    /// Backend decorated. `bound` is the receiver [`Embedding::on`] returned with it.
    pub async fn start_embedded(
        settings: DevSettings,
        embedding: Embedding,
        bound: oneshot::Receiver<BoundPorts>,
    ) -> Result<Self, StartError> {
        let (stop, stopped) = oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let thread = std::thread::spawn(move || {
            runtime.block_on(dev_embedded(&settings, embedding, async move {
                let _stopped = stopped.await;
            }))
        });
        let reported = match within("the node getting ready", PATIENCE, bound).await {
            Ok(reported) => reported,
            Err(stalled) => {
                drop(stop);
                return Err(StartError::Stalled(stalled));
            }
        };
        match reported {
            Ok(ports) => Self::ready(ports, stop, thread),
            Err(_never_ready) => Err(match thread.join() {
                Ok(Err(abort)) => StartError::Aborted(abort),
                Ok(Ok(())) => StartError::EndedUnready,
                Err(_panicked) => StartError::Panicked,
            }),
        }
    }

    fn ready(
        ports: BoundPorts,
        stop: oneshot::Sender<()>,
        thread: JoinHandle<Ended>,
    ) -> Result<Self, StartError> {
        let node = Self {
            ports,
            stop: Some(stop),
            thread: Some(thread),
        };
        if node.ports.listener(LISTENER).is_none() {
            return Err(StartError::NoListener { name: LISTENER });
        }
        Ok(node)
    }

    pub fn ports(&self) -> &BoundPorts {
        &self.ports
    }

    /// Pushes a contract the way `ostrel contract push --server` does: through the control port. It answers
    /// once the node serves the revision it wrote.
    pub async fn push(
        &self,
        package: &str,
        descriptor_set: &'static [u8],
    ) -> Result<ContractAcceptance, PushError> {
        self.through_control(ContractEndpoint::Push, package, descriptor_set)
            .await
    }

    async fn through_control(
        &self,
        endpoint: ContractEndpoint,
        package: &str,
        descriptor_set: &'static [u8],
    ) -> Result<ContractAcceptance, PushError> {
        let control = self.control();
        let client = ControlClient::new(
            &format!("http://{control}"),
            Token::new(CONTROL_TOKEN.to_owned()),
        )
        .map_err(ContractRefused::from)?;
        let answered = within(
            "the contract push",
            PATIENCE,
            through_control(
                &client,
                endpoint,
                package,
                &Bytes::from_static(descriptor_set),
                PushMode::Normal,
            ),
        )
        .await?;
        Ok(answered?)
    }

    /// A client of the node, authenticated as `testkit`.
    pub async fn client(&self) -> Result<Client, ClientError> {
        self.client_as(client_id(DEFAULT_CLIENT)).await
    }

    /// A client of the node, authenticated as `client_id`, which a dev node admits without a credential.
    pub async fn client_as(&self, client_id: ClientId) -> Result<Client, ClientError> {
        let endpoint = self.endpoint();
        Client::connect(&Config::new(
            endpoint,
            Credentials::ClientSecret {
                client_id,
                secret: unused_secret(),
            },
        ))
        .await
    }

    /// Stops the node and waits until its ports are released.
    pub async fn shutdown(mut self) -> Result<(), ShutdownError> {
        drop(self.stop.take());
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let joined = within(
            "the node shutting down",
            PATIENCE,
            tokio::task::spawn_blocking(move || thread.join()),
        )
        .await?;
        match joined {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(abort))) => Err(ShutdownError::Failed(abort)),
            Ok(Err(_)) | Err(_) => Err(ShutdownError::Panicked),
        }
    }

    fn endpoint(&self) -> Endpoint {
        endpoint_of(self.listener())
    }

    #[expect(
        clippy::expect_used,
        reason = "a node that started has been checked to serve the listener a test calls through"
    )]
    fn listener(&self) -> SocketAddr {
        self.ports
            .listener(LISTENER)
            .expect("a started node serves the listener it was checked for")
    }

    #[expect(
        clippy::expect_used,
        reason = "the dev node always has control auth, so it always serves the control port"
    )]
    fn control(&self) -> SocketAddr {
        self.ports
            .control
            .expect("a dev node always serves its control port")
    }
}

impl Drop for Node {
    #[expect(
        clippy::print_stderr,
        reason = "a drop cannot return the stall, and panicking in it would hide the failure that dropped the node"
    )]
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take()
            && let Err(stalled) = joined_within("the dropped node stopping", PATIENCE, thread)
        {
            eprintln!("{stalled}; its thread is left running");
        }
    }
}

/// The result of `thread`, or the stall naming `what` if it has not ended after `after`, in which case the
/// thread is left running.
fn joined_within<T: Send + 'static>(
    what: &str,
    after: Duration,
    thread: JoinHandle<T>,
) -> Result<std::thread::Result<T>, Stalled> {
    let (ended, joined) = std::sync::mpsc::channel();
    std::thread::spawn(move || drop(ended.send(thread.join())));
    joined.recv_timeout(after).map_err(|_unanswered| Stalled {
        what: what.to_owned(),
        after,
    })
}

#[expect(
    clippy::expect_used,
    reason = "a socket address behind `http://` is an endpoint"
)]
fn endpoint_of(address: SocketAddr) -> Endpoint {
    format!("http://{address}")
        .parse()
        .expect("an http uri of a socket address is an endpoint")
}

#[expect(clippy::expect_used, reason = "the id is a constant of this crate")]
fn client_id(id: &str) -> ClientId {
    id.parse().expect("the testkit's client id is a client id")
}

#[expect(
    clippy::expect_used,
    reason = "the secret is a constant of this crate, and a dev node reads none"
)]
fn unused_secret() -> ClientSecret {
    ClientSecret::try_from("unused".to_owned()).expect("the placeholder secret is not empty")
}

/// A responder a test started: it serves until it is stopped or dropped.
pub struct Responder {
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<Result<(), ServeError>>,
    ready: Option<Ready>,
    readiness: Option<Result<(), StopError>>,
}

/// Why a responder did not stop cleanly.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StopError {
    #[error(transparent)]
    Serve(#[from] ServeError),
    #[error("the responder panicked")]
    Panicked,
    #[error(transparent)]
    Stalled(#[from] Stalled),
}

impl Responder {
    /// Runs `serve`, which the test built through `Client::serve`, on a task of its own, and answers once the
    /// node holds every registration of it, or fails with the reason the responder ended first, such as the
    /// node's refusal.
    pub async fn start(serve: Serve) -> Result<Self, StopError> {
        let mut responder = Self::spawn(serve);
        responder.until_ready().await?;
        Ok(responder)
    }

    /// Runs `serve` on a task of its own without waiting for it: for a test that watches a responder end or
    /// fail, or that waits for it itself.
    pub fn spawn(mut serve: Serve) -> Self {
        let ready = serve.ready();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(serve.run_until(async move {
            let _stopped = stopped.await;
        }));
        Self {
            stop: Some(stop),
            task,
            ready: Some(ready),
            readiness: None,
        }
    }

    /// Waits until the node holds every registration of the responder, or fails with the reason the responder
    /// ended first, such as the node's refusal. Asked again once it completed, it answers at once.
    pub async fn until_ready(&mut self) -> Result<(), StopError> {
        if let Some(ready) = self.ready.take() {
            let outcome = match within("the responder ready", PATIENCE, ready.wait()).await {
                Ok(waited) => waited.map_err(StopError::from),
                Err(stalled) => Err(StopError::from(stalled)),
            };
            self.readiness = Some(outcome);
        }
        self.readiness.clone().unwrap_or(Ok(()))
    }

    /// Drains the responder as `Serve::run_until` does, and answers how it ended.
    pub async fn stop(mut self) -> Result<(), StopError> {
        drop(self.stop.take());
        self.finished("the responder stopping").await
    }

    /// Ends the responder at once, as a process that was killed ends: its connections are dropped with no drain
    /// and no goodbye, so the node learns of it only as the lease of what it held running out.
    pub async fn killed(mut self) -> Result<(), Stalled> {
        self.task.abort();
        let ended = within("the killed responder ending", PATIENCE, &mut self.task).await?;
        drop(ended);
        Ok(())
    }

    /// Waits for a responder that ends on its own, as one the node refuses does.
    pub async fn ended(mut self) -> Result<(), StopError> {
        self.finished("the responder ending").await
    }

    async fn finished(&mut self, what: &str) -> Result<(), StopError> {
        let ended = within(what, PATIENCE, &mut self.task).await?;
        ended.map_err(|_panicked| StopError::Panicked)??;
        Ok(())
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;

#[cfg(test)]
#[path = "node_draws_test.rs"]
mod node_draws_test;

#[cfg(test)]
#[path = "sampler_nodes_test.rs"]
mod sampler_nodes_test;

#[cfg(test)]
#[path = "node_pacing_test.rs"]
mod node_pacing_test;
