//! An `ostrel dev` process of a scenario: one node in memory on loopback ports of its own.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

use crate::node::Logs;
use crate::ports::Ports;
use crate::wait::{GRACE, POLL_INTERVAL, Stalled, bounded};

/// Why a dev node did not start.
#[derive(Debug, thiserror::Error)]
pub enum DevNodeError {
    #[error("the config of the dev node cannot be written: {0}")]
    Config(std::io::Error),
    #[error("the dev node cannot be started: {0}")]
    Spawn(std::io::Error),
    #[error("the dev node did not become ready: {0}")]
    Unready(#[from] Stalled),
    #[error("the dev node exited with {status} while it started: {output}")]
    Exited {
        status: std::process::ExitStatus,
        output: String,
    },
}

/// The config file of a dev node on `ports`, whose ops time out after `op_timeout` where unset.
pub(crate) fn config(ports: Ports, op_timeout: Option<Duration>) -> String {
    let Ports { data, control, ops } = ports;
    let defaults = op_timeout.map_or_else(String::new, |timeout| {
        format!(
            "defaults:\n  op_policy:\n    timeout: {}ms\n",
            timeout.as_millis()
        )
    });
    format!(
        "\
cluster:
  name: dev
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:{data}
control:
  bind: 127.0.0.1:{control}
ops:
  bind: 127.0.0.1:{ops}
{defaults}"
    )
}

/// How a node is started: the subcommand, its config file and its environment.
struct Launch {
    subcommand: &'static str,
    config: String,
    env: Vec<(String, String)>,
}

/// A dev node, killed when this value is dropped.
pub struct DevNode {
    child: Child,
    ports: Ports,
    errors: Logs,
    logs: Logs,
    directory: PathBuf,
}

impl DevNode {
    /// Starts `binary dev` and returns once its ops port answers `/readyz` with 200.
    pub async fn start(binary: &Path) -> Result<Self, DevNodeError> {
        Self::start_with(binary, None).await
    }

    /// As [`DevNode::start`], with the timeout every op that sets none has, which is also the longest a caller
    /// can give a call; unset leaves the config's own.
    pub async fn start_with(
        binary: &Path,
        op_timeout: Option<Duration>,
    ) -> Result<Self, DevNodeError> {
        Self::start_profiled(binary, op_timeout, None).await
    }

    /// As [`DevNode::start_with`], for a node built to profile that writes its profile to `profile` when it ends.
    pub async fn start_profiled(
        binary: &Path,
        op_timeout: Option<Duration>,
        profile: Option<&Path>,
    ) -> Result<Self, DevNodeError> {
        let launch = Launch {
            subcommand: "dev",
            config: config(Ports::ANY, op_timeout),
            env: Vec::new(),
        };
        Self::start_command(binary, &launch, profile).await
    }

    /// A node of a cluster (`ostrel serve`) on the in-memory Backend, whose config and environment the scenario
    /// writes: its one data Listener must be called `dev` and every port of it `127.0.0.1:0`.
    pub async fn serve(
        binary: &Path,
        config: String,
        env: Vec<(String, String)>,
    ) -> Result<Self, DevNodeError> {
        let launch = Launch {
            subcommand: "serve",
            config,
            env,
        };
        Self::start_command(binary, &launch, None).await
    }

    async fn start_command(
        binary: &Path,
        launch: &Launch,
        profile: Option<&Path>,
    ) -> Result<Self, DevNodeError> {
        let directory =
            std::env::temp_dir().join(format!("ostrel-e2e-dev-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&directory).map_err(DevNodeError::Config)?;
        let path = directory.join("dev.yaml");
        std::fs::write(&path, &launch.config).map_err(DevNodeError::Config)?;
        let mut command = Command::new(binary);
        command
            .arg("--config")
            .arg(&path)
            .arg(launch.subcommand)
            .envs(launch.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(profile) = profile {
            command.env(ostrel::profiling::OUTPUT_VAR, profile);
        }
        let mut child = command.spawn().map_err(DevNodeError::Spawn)?;
        let errors = Logs::default();
        if let Some(stderr) = child.stderr.take() {
            errors.collect_from(stderr);
        }
        let logs = Logs::default();
        if let Some(stdout) = child.stdout.take() {
            logs.collect_from(stdout);
        }
        let mut node = Self {
            child,
            ports: Ports::ANY,
            errors,
            logs,
            directory,
        };
        node.until_ready().await?;
        Ok(node)
    }

    async fn until_ready(&mut self) -> Result<(), DevNodeError> {
        let within = GRACE * 3;
        let deadline = tokio::time::Instant::now() + within;
        let client = reqwest::Client::new();
        loop {
            if let Some(status) = self.child.try_wait().map_err(DevNodeError::Spawn)? {
                return Err(self.exited(status).await);
            }
            if let Some(bound) = Ports::bound_in(&self.logs.lines(), "dev") {
                let url = format!("http://127.0.0.1:{}/readyz", bound.ops);
                if let Ok(answer) = client
                    .get(&url)
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await
                    && answer.status().as_u16() == 200
                {
                    self.ports = bound;
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(DevNodeError::Unready(Stalled {
                    what: "the dev node answering /readyz with 200",
                    within,
                }));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The exit of the node, with everything it printed on either stream.
    async fn exited(&self, status: std::process::ExitStatus) -> DevNodeError {
        let mut stalled = Vec::new();
        for (name, stream) in [("standard error", &self.errors), ("log", &self.logs)] {
            if let Err(stall) = stream.completed(GRACE).await {
                stalled.push(format!("the {name} stream did not end: {stall}"));
            }
        }
        let output = self
            .errors
            .lines()
            .into_iter()
            .chain(self.logs.lines())
            .chain(stalled.into_iter().map(|stall| format!("({stall})")))
            .collect::<Vec<_>>()
            .join("\n");
        DevNodeError::Exited { status, output }
    }

    /// Asks the node to drain, as an orchestrator does: `SIGTERM`.
    pub fn terminate(&self) -> std::io::Result<()> {
        let pid = self
            .pid()
            .ok_or_else(|| std::io::Error::other("the dev node has already exited"))?;
        let sent = std::process::Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .status()?;
        sent.success()
            .then_some(())
            .ok_or_else(|| std::io::Error::other(format!("kill -TERM {pid} failed")))
    }

    /// The exit of a node that was asked to drain, within `within`.
    pub async fn exited_within(
        &mut self,
        within: Duration,
    ) -> Result<std::process::ExitStatus, Stalled> {
        let ended = bounded("the dev node exiting", within, self.child.wait()).await?;
        ended.map_err(|_unwaitable| Stalled {
            what: "the dev node exiting",
            within,
        })
    }

    /// The process id of the node, until it has exited.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub fn data_endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.data)
    }

    /// The port the node's control port bound.
    pub fn control_port(&self) -> u16 {
        self.ports.control
    }

    pub fn control_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.control)
    }

    /// What the node logged on its standard output, one line each.
    pub fn log_lines(&self) -> Vec<String> {
        self.logs.lines()
    }

    /// What the node printed on its standard error, which is where the banner goes.
    pub fn banner(&self) -> String {
        self.errors.lines().join("\n")
    }
}

impl Drop for DevNode {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.directory));
    }
}

#[cfg(test)]
#[path = "dev_node_test.rs"]
mod dev_node_test;
