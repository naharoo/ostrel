//! One `ostrel serve` process of a test cluster.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::interference::{CHAOS_DIR_VAR, LAUNCH_TOKEN_VAR};
use crate::node_config::{Extra, NodeConfig, SIGNING_KEYS_VAR, Timing};
use crate::ports::Ports;
use crate::proxy::Proxy;
use crate::shared_clock::{CLOCK_FILE_NAME, CLOCK_FILE_VAR, CLOCK_TOKEN_VAR};
use crate::wait::{Alarms, GRACE, POLL_INTERVAL, Stalled, bounded};

/// How long any read of a node's ops port is given before it fails: the suite's own failure bound.
pub const HTTP_READ_BOUND: Duration = GRACE;

/// The name of the one data listener every node of a cluster has.
const DATA_LISTENER: &str = "internal";

/// The message a node logs once every port it serves is bound and every condition of its readiness holds.
const READY_MESSAGE: &str = "this node is ready";

/// Everything a node needs that its ports do not decide.
#[derive(Debug, Clone)]
pub struct Launch {
    pub binary: PathBuf,
    pub dir: PathBuf,
    pub cluster_name: String,
    pub backend_url: String,
    pub control_issuer: String,
    pub control_jwks_uri: String,
    pub timing: Timing,
    pub extra: Extra,
}

/// The directory whose arm files the node honours, or none where the scenario arms nothing.
pub(crate) fn chaos_dir_of(launch: &Launch) -> Option<&Path> {
    launch.extra.interference.then_some(launch.dir.as_path())
}

/// The file the node writes its profile to, or none where the launch asks for none.
pub(crate) fn profile_output_of(launch: &Launch) -> Option<&Path> {
    launch.extra.profile_output.as_deref()
}

/// The region a node of a scenario with a fake key service is configured for.
pub const KMS_REGION: &str = "eu-west-1";

/// The environment that points a node at the fake key service of the launch and gives it a credential named by
/// its launch token, which is empty where the launch names no key service.
pub(crate) fn kms_environment_of(launch: &Launch, launch_token: &str) -> Vec<(String, String)> {
    let Some(endpoint) = &launch.extra.kms_endpoint else {
        return Vec::new();
    };
    [
        ("AWS_ENDPOINT_URL_KMS", endpoint.as_str()),
        ("AWS_ACCESS_KEY_ID", launch_token),
        ("AWS_SECRET_ACCESS_KEY", "test-secret"),
        ("AWS_REGION", KMS_REGION),
        ("AWS_EC2_METADATA_DISABLED", "true"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect()
}

/// Why a node did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the config file cannot be written: {0}")]
    Config(std::io::Error),
    #[error("the relay between the node and its Backend cannot be started: {0}")]
    Relay(std::io::Error),
    #[error("the node cannot be started: {0}")]
    Spawn(std::io::Error),
    #[error("the node was not ready: {0}")]
    Unready(#[from] Stalled),
    #[error("the node exited with {status} while it started: {output}")]
    Exited { status: ExitStatus, output: String },
}

/// What a node printed, line by line, on either stream.
#[derive(Debug, Clone)]
pub struct Logs {
    lines: Arc<Mutex<Vec<String>>>,
    open_streams: Arc<watch::Sender<usize>>,
    alarms: Arc<Alarms>,
}

impl Default for Logs {
    /// Logs whose warnings and errors join those every stall reports.
    fn default() -> Self {
        Self::noting_in(Arc::clone(Alarms::global()))
    }
}

impl Logs {
    /// Logs that note the warnings and errors of the streams collected from in `alarms`.
    pub fn noting_in(alarms: Arc<Alarms>) -> Self {
        Self {
            lines: Arc::default(),
            open_streams: Arc::new(watch::Sender::new(0)),
            alarms,
        }
    }
}

/// A process that exited whose output did not end in time: what it exited with and what it printed so far.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{stalled}: the process exited with {status} and printed so far: {output}")]
pub struct OutputStalled {
    pub stalled: Stalled,
    pub status: ExitStatus,
    pub output: String,
}

/// Why a process was not seen to exit with all its output: it did not exit in time, or its output did not end.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExitError {
    #[error("{0}")]
    Exit(#[from] Stalled),
    #[error("{0}")]
    Output(#[from] OutputStalled),
}

impl Logs {
    /// Returns once every collected stream reached its end, so that the lines hold all the process printed, and
    /// returns again, at once, for as long as they stay ended; a stall leaves the streams as they were, so that a
    /// later call waits for them again. The streams of a process end when it exits.
    pub async fn completed(&self, within: Duration) -> Result<(), Stalled> {
        let mut open = self.open_streams.subscribe();
        bounded("the output of the process ending", within, async {
            drop(open.wait_for(|streams| *streams == 0).await);
        })
        .await
    }

    /// As [`Logs::completed`] for the output of a process that exited with `status`: a stall reports the status
    /// and the lines collected so far.
    pub async fn completed_after_exit(
        &self,
        status: ExitStatus,
        within: Duration,
    ) -> Result<ExitStatus, OutputStalled> {
        match self.completed(within).await {
            Ok(()) => Ok(status),
            Err(stalled) => Err(OutputStalled {
                stalled,
                status,
                output: self.lines().join("\n"),
            }),
        }
    }

    /// Whether every stream collected from has reached its end, so that nothing more will be added.
    pub fn ended(&self) -> bool {
        *self.open_streams.borrow() == 0
    }

    /// Whether a node logged `message` with `field` set to `value`, as one line of JSON.
    pub fn says(&self, message: &str, field: &str, value: &str) -> bool {
        self.times_said(message, field, value) > 0
    }

    /// How many lines of JSON a node logged with `message` and `field` set to `value`.
    pub fn times_said(&self, message: &str, field: &str, value: &str) -> usize {
        self.lines()
            .iter()
            .filter(|line| {
                serde_json::from_str::<serde_json::Value>(line).is_ok_and(|line| {
                    line.get("msg").and_then(serde_json::Value::as_str) == Some(message)
                        && line.get(field).and_then(serde_json::Value::as_str) == Some(value)
                })
            })
            .count()
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn push(&self, line: String) {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line);
    }

    pub(crate) fn collect_from(&self, stream: impl AsyncRead + Unpin + Send + 'static) {
        let logs = self.clone();
        self.open_streams.send_modify(|streams| *streams += 1);
        tokio::spawn(async move {
            let _ended = StreamEnded(Arc::clone(&logs.open_streams));
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                logs.alarms.note(&line);
                logs.push(line);
            }
        });
    }
}

/// Counts a stream as ended when its reader ends, however it ends.
struct StreamEnded(Arc<watch::Sender<usize>>);

impl Drop for StreamEnded {
    fn drop(&mut self) {
        self.0.send_modify(|streams| *streams -= 1);
    }
}

/// A node process, killed when this value is dropped.
pub struct Node {
    child: Mutex<Child>,
    pub ports: Ports,
    pub logs: Logs,
    config_path: PathBuf,
    http: reqwest::Client,
    backend_relay: Option<Proxy>,
    launch_token: String,
}

impl Node {
    /// Starts a node that binds ports of its own choosing and returns once it is ready.
    pub async fn start(launch: &Launch, backend_url: &str) -> Result<Self, StartError> {
        Self::start_on(launch, backend_url, Ports::ANY).await
    }

    /// Starts a node whose ports are `binds`, where port zero leaves a port to the node, and says why it did not
    /// start. A node that exits while it starts is not started again.
    pub async fn start_on(
        launch: &Launch,
        backend_url: &str,
        binds: Ports,
    ) -> Result<Self, StartError> {
        let backend_relay = if launch.extra.redis_relay || launch.extra.backend_latency.is_some() {
            let latency = launch.extra.backend_latency.unwrap_or(Duration::ZERO);
            Some(
                relay_to(backend_url, latency)
                    .await
                    .map_err(StartError::Relay)?,
            )
        } else {
            None
        };
        let backend_url = match &backend_relay {
            Some(relay) => relayed_url(backend_url, relay.address()).map_err(StartError::Relay)?,
            None => backend_url.to_owned(),
        };
        let config = NodeConfig {
            cluster_name: launch.cluster_name.clone(),
            ports: binds,
            timing: launch.timing,
            control_issuer: launch.control_issuer.clone(),
            control_jwks_uri: launch.control_jwks_uri.clone(),
            extra: launch.extra.clone(),
        };
        let config_path = launch
            .dir
            .join(format!("node-{}.yaml", uuid::Uuid::now_v7()));
        std::fs::write(&config_path, config.render()).map_err(StartError::Config)?;
        let launch_token = uuid::Uuid::now_v7().to_string();
        let mut command = Command::new(&launch.binary);
        if let Some(level) = &launch.extra.log_level {
            command.arg("--log-level").arg(level);
        }
        command
            .arg("--config")
            .arg(&config_path)
            .arg("serve")
            .envs(launch.extra.backend.environment(&backend_url))
            .envs(launch.extra.more_shards_environment())
            .env(SIGNING_KEYS_VAR, launch.extra.options.signing_keys_json())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = chaos_dir_of(launch) {
            command
                .env(CHAOS_DIR_VAR, dir)
                .env(LAUNCH_TOKEN_VAR, &launch_token);
        }
        command.envs(kms_environment_of(launch, &launch_token));
        if let Some(path) = profile_output_of(launch) {
            command.env(ostrel::profiling::OUTPUT_VAR, path);
        }
        if launch.extra.options.manual_clock {
            command
                .env(CLOCK_FILE_VAR, launch.dir.join(CLOCK_FILE_NAME))
                .env(CLOCK_TOKEN_VAR, &launch_token);
        }
        let mut child = command.spawn().map_err(StartError::Spawn)?;
        let logs = Logs::default();
        if let Some(stdout) = child.stdout.take() {
            logs.collect_from(stdout);
        }
        if let Some(stderr) = child.stderr.take() {
            logs.collect_from(stderr);
        }
        let mut node = Self {
            child: Mutex::new(child),
            ports: Ports::ANY,
            logs,
            config_path,
            http: reqwest::Client::new(),
            backend_relay,
            launch_token,
        };
        node.until_ready().await?;
        Ok(node)
    }

    async fn until_ready(&mut self) -> Result<(), StartError> {
        let within = GRACE * 3;
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if let Some(exited) = self.exited_while_starting().await? {
                return Err(exited);
            }
            if let Some(bound) = Ports::bound_in(&self.logs.lines(), DATA_LISTENER) {
                self.ports = bound;
                if self.is_ready().await {
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(StartError::Unready(Stalled {
                    what: "the node answering /readyz with 200",
                    within,
                }));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The exit of the node, with everything it printed, or none while it runs.
    async fn exited_while_starting(&mut self) -> Result<Option<StartError>, StartError> {
        let Some(status) = self.child().try_wait().map_err(StartError::Spawn)? else {
            return Ok(None);
        };
        let output = match self.logs.completed_after_exit(status, GRACE).await {
            Ok(_exited) => self.logs.lines().join("\n"),
            Err(stalled) => stalled.to_string(),
        };
        Ok(Some(StartError::Exited { status, output }))
    }

    /// Whether the node said it is ready on its own streams and its ops port answers `/readyz` with 200.
    async fn is_ready(&self) -> bool {
        self.said_it_is_ready() && matches!(self.ready_status().await, Ok(Some(200)))
    }

    fn said_it_is_ready(&self) -> bool {
        self.logs
            .lines()
            .iter()
            .any(|line| line.contains(READY_MESSAGE))
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn data_endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.data)
    }

    /// The address of the data listener `name` of this node, over `scheme` (`http` or `https`), once the node
    /// logged that it bound it.
    pub fn listener_endpoint(&self, name: &str, scheme: &str) -> Option<String> {
        Ports::listener_in(&self.logs.lines(), name)
            .map(|port| format!("{scheme}://127.0.0.1:{port}"))
    }

    pub fn control_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.control)
    }

    pub fn ops_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.ops)
    }

    /// The status `/readyz` answers, none if the port does not answer at all, or the stall if it answers
    /// nothing within [`HTTP_READ_BOUND`].
    pub async fn ready_status(&self) -> Result<Option<u16>, Stalled> {
        self.status_within("/readyz", HTTP_READ_BOUND).await
    }

    pub async fn live_status(&self) -> Result<Option<u16>, Stalled> {
        self.status_within("/livez", HTTP_READ_BOUND).await
    }

    async fn status_within(
        &self,
        path: &'static str,
        bound: Duration,
    ) -> Result<Option<u16>, Stalled> {
        let sent = self
            .http
            .get(format!("{}{path}", self.ops_url()))
            .timeout(bound)
            .send()
            .await;
        match sent {
            Ok(answer) => Ok(Some(answer.status().as_u16())),
            Err(failed) if failed.is_timeout() => Err(Stalled {
                what: match path {
                    "/readyz" => "the answer of /readyz",
                    _ => "the answer of /livez",
                },
                within: bound,
            }),
            Err(_unreachable) => Ok(None),
        }
    }

    /// The text of `/metrics`; a node that answers nothing within [`HTTP_READ_BOUND`] is an error.
    pub async fn metrics(&self) -> Result<String, reqwest::Error> {
        self.http
            .get(format!("{}/metrics", self.ops_url()))
            .timeout(HTTP_READ_BOUND)
            .send()
            .await?
            .text()
            .await
    }

    /// Ends the node with `SIGKILL`: it gets no chance to drain, give up its lease or say anything.
    pub async fn kill(&mut self) -> std::io::Result<ExitStatus> {
        let child = self.child();
        child.kill().await?;
        let status = child.wait().await?;
        self.logs
            .completed_after_exit(status, GRACE)
            .await
            .map_err(std::io::Error::other)
    }

    /// Asks the node to drain, as an orchestrator does: `SIGTERM`.
    pub fn terminate(&self) -> std::io::Result<()> {
        self.signal("TERM")
    }

    /// `SIGINT`, as a terminal sends it.
    pub fn interrupt(&self) -> std::io::Result<()> {
        self.signal("INT")
    }

    fn signal(&self, name: &str) -> std::io::Result<()> {
        let pid = self
            .pid()
            .ok_or_else(|| std::io::Error::other("the node has already exited"))?;
        let sent = std::process::Command::new("kill")
            .arg(format!("-{name}"))
            .arg(pid.to_string())
            .status()?;
        sent.success()
            .then_some(())
            .ok_or_else(|| std::io::Error::other(format!("kill -{name} {pid} failed")))
    }

    /// The exit of a node that was asked to drain, within `within`.
    pub async fn exited_within(&mut self, within: Duration) -> Result<ExitStatus, ExitError> {
        let ended = bounded("the node exiting", within, self.child().wait()).await?;
        let status = ended.map_err(|_unwaitable| Stalled {
            what: "the node exiting",
            within,
        })?;
        Ok(self.logs.completed_after_exit(status, GRACE).await?)
    }

    /// The name of this launch of the node: the manual clock's moves are acknowledged under it and the files of
    /// the chaos interference are named by it, where a process id is reused once its process has ended.
    pub fn launch_token(&self) -> &str {
        &self.launch_token
    }

    /// The process id of the node, until it has exited: a process that exited and was not yet waited for has
    /// none either.
    pub fn pid(&self) -> Option<u32> {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        match child.try_wait() {
            Ok(None) => child.id(),
            Ok(Some(_)) | Err(_) => None,
        }
    }

    /// Whether the node process is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child().try_wait(), Ok(None))
    }

    /// The relay this node's connections to its Backend pass, Redis or Postgres, when the launch asked for one or
    /// for a latency. The connections `listen_url` names bypass it.
    pub fn backend_relay(&self) -> Option<&Proxy> {
        self.backend_relay.as_ref()
    }

    fn child(&mut self) -> &mut Child {
        self.child.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

const BACKEND_SCHEMES: [&str; 2] = ["redis://", "postgres://"];

/// The part of `url` between the scheme and the path: the credentials, the host and the port.
fn split_url(url: &str) -> std::io::Result<(&'static str, &str, &str)> {
    let (scheme, rest) = BACKEND_SCHEMES
        .into_iter()
        .find_map(|scheme| url.strip_prefix(scheme).map(|rest| (scheme, rest)))
        .ok_or_else(|| {
            std::io::Error::other(format!("`{url}` is not a redis:// or postgres:// URL"))
        })?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    Ok((scheme, authority, tail))
}

/// The host and port `url` names.
fn backend_authority(url: &str) -> std::io::Result<&str> {
    let (_scheme, authority, _tail) = split_url(url)?;
    Ok(authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host))
}

/// `url` with its host and port replaced by `address`, its credentials, database and options kept.
fn relayed_url(url: &str, address: SocketAddr) -> std::io::Result<String> {
    let (scheme, authority, tail) = split_url(url)?;
    let credentials = authority
        .rsplit_once('@')
        .map_or(String::new(), |(credentials, _)| format!("{credentials}@"));
    Ok(format!("{scheme}{credentials}{address}{tail}"))
}

/// A relay in front of the Backend at `url`.
async fn relay_to(url: &str, latency: Duration) -> std::io::Result<Proxy> {
    let authority = backend_authority(url)?;
    let address = tokio::net::lookup_host(authority)
        .await?
        .next()
        .ok_or_else(|| std::io::Error::other(format!("`{authority}` names no address")))?;
    Proxy::start_delayed(vec![address], latency).await
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;
