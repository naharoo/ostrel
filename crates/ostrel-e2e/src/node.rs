//! One `ostrel serve` process of a test cluster.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::{Child, Command};

use crate::node_config::{Extra, NodeConfig, REDIS_URL_VAR, SIGNING_KEYS_VAR, Timing};
use crate::ports::Ports;
use crate::shared_clock::{CLOCK_FILE_NAME, CLOCK_FILE_VAR};
use crate::wait::{GRACE, POLL_INTERVAL, Stalled, bounded};

/// How many times a node that exits while it starts is started again on other ports, before the start fails.
const START_ATTEMPTS: u32 = 3;

/// The message a node logs once every port it serves is bound and every condition of its readiness holds.
const READY_MESSAGE: &str = "this node is ready";

/// Everything a node needs that its ports do not decide.
#[derive(Debug, Clone)]
pub struct Launch {
    pub binary: PathBuf,
    pub dir: PathBuf,
    pub cluster_name: String,
    pub redis_url: String,
    pub control_issuer: String,
    pub control_jwks_uri: String,
    pub timing: Timing,
    pub extra: Extra,
}

/// Why a node did not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("no ports to give the node: {0}")]
    Ports(std::io::Error),
    #[error("the config file cannot be written: {0}")]
    Config(std::io::Error),
    #[error("the node cannot be started: {0}")]
    Spawn(std::io::Error),
    #[error("the node was not ready: {0}")]
    Unready(#[from] Stalled),
    #[error("the node exited with {status} while it started: {output}")]
    Exited { status: ExitStatus, output: String },
}

/// What a node printed, line by line, on either stream.
#[derive(Debug, Clone, Default)]
pub struct Logs {
    lines: Arc<Mutex<Vec<String>>>,
    open_streams: Arc<AtomicUsize>,
}

impl Logs {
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

    /// Whether every stream collected from has reached its end, so that nothing more will be added.
    pub fn ended(&self) -> bool {
        self.open_streams.load(Ordering::SeqCst) == 0
    }

    pub(crate) fn collect_from(&self, stream: impl AsyncRead + Unpin + Send + 'static) {
        let logs = self.clone();
        logs.open_streams.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                logs.push(line);
            }
            logs.open_streams.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// A node process, killed when this value is dropped.
pub struct Node {
    child: Mutex<Child>,
    pub ports: Ports,
    pub logs: Logs,
    config_path: PathBuf,
    http: reqwest::Client,
}

impl Node {
    /// Starts a node and returns once it answers `/readyz` with 200.
    pub async fn start(launch: &Launch, redis_url: &str) -> Result<Self, StartError> {
        let mut last = None;
        for _attempt in 0..START_ATTEMPTS {
            match Self::start_once(launch, redis_url).await {
                Ok(node) => return Ok(node),
                Err(exited @ StartError::Exited { .. }) => last = Some(exited),
                Err(other) => return Err(other),
            }
        }
        Err(last.unwrap_or_else(|| StartError::Spawn(std::io::Error::other("no attempt was made"))))
    }

    async fn start_once(launch: &Launch, redis_url: &str) -> Result<Self, StartError> {
        let ports = Ports::allocate().map_err(StartError::Ports)?;
        let config = NodeConfig {
            cluster_name: launch.cluster_name.clone(),
            ports,
            timing: launch.timing,
            control_issuer: launch.control_issuer.clone(),
            control_jwks_uri: launch.control_jwks_uri.clone(),
            extra: launch.extra.clone(),
        };
        let config_path = launch.dir.join(format!("node-{}.yaml", ports.data));
        std::fs::write(&config_path, config.render()).map_err(StartError::Config)?;
        let mut command = Command::new(&launch.binary);
        if let Some(level) = &launch.extra.log_level {
            command.arg("--log-level").arg(level);
        }
        command
            .arg("--config")
            .arg(&config_path)
            .arg("serve")
            .env(REDIS_URL_VAR, redis_url)
            .env(SIGNING_KEYS_VAR, launch.extra.options.signing_keys_json())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if launch.extra.options.manual_clock {
            command.env(CLOCK_FILE_VAR, launch.dir.join(CLOCK_FILE_NAME));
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
            ports,
            logs,
            config_path,
            http: reqwest::Client::new(),
        };
        node.until_ready().await?;
        Ok(node)
    }

    async fn until_ready(&mut self) -> Result<(), StartError> {
        let within = GRACE * 3;
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if let Some(status) = self.child().try_wait().map_err(StartError::Spawn)? {
                return Err(StartError::Exited {
                    status,
                    output: self.logs.lines().join("\n"),
                });
            }
            if self.is_ready().await {
                return Ok(());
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

    /// Whether the node said it is ready on its own streams and its ops port answers `/readyz` with 200: the
    /// ports are allocated before the node binds them, so another process can hold the ops port, and its 200
    /// says nothing of this node. The node says it is ready only after every port it serves is bound.
    async fn is_ready(&self) -> bool {
        self.said_it_is_ready() && self.ready_status().await == Some(200)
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

    pub fn control_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.control)
    }

    pub fn ops_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.ops)
    }

    /// The status `/readyz` answers, or none if the port does not answer.
    pub async fn ready_status(&self) -> Option<u16> {
        self.status_of("/readyz").await
    }

    pub async fn live_status(&self) -> Option<u16> {
        self.status_of("/livez").await
    }

    async fn status_of(&self, path: &str) -> Option<u16> {
        let answer = self
            .http
            .get(format!("{}{path}", self.ops_url()))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()?;
        Some(answer.status().as_u16())
    }

    /// The text of `/metrics`.
    pub async fn metrics(&self) -> Result<String, reqwest::Error> {
        self.http
            .get(format!("{}/metrics", self.ops_url()))
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .text()
            .await
    }

    /// Ends the node with `SIGKILL`: it gets no chance to drain, give up its lease or say anything.
    pub async fn kill(&mut self) -> std::io::Result<ExitStatus> {
        let child = self.child();
        child.kill().await?;
        child.wait().await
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
    pub async fn exited_within(&mut self, within: Duration) -> Result<ExitStatus, Stalled> {
        let ended = bounded("the node exiting", within, self.child().wait()).await?;
        ended.map_err(|_unwaitable| Stalled {
            what: "the node exiting",
            within,
        })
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

    fn child(&mut self) -> &mut Child {
        self.child.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;
