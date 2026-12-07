//! An `ostrel dev` process of a scenario: one node in memory on loopback ports of its own.

use std::path::{Path, PathBuf};
use std::process::Stdio;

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
    #[error("the dev node exited with {0} while it started")]
    Exited(std::process::ExitStatus),
}

/// The config file of a dev node on `ports`.
pub(crate) fn config(ports: Ports) -> String {
    let Ports { data, control, ops } = ports;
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
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:{ops}
"
    )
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
        let directory =
            std::env::temp_dir().join(format!("ostrel-e2e-dev-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&directory).map_err(DevNodeError::Config)?;
        let path = directory.join("dev.yaml");
        std::fs::write(&path, config(Ports::ANY)).map_err(DevNodeError::Config)?;
        let mut child = Command::new(binary)
            .arg("--config")
            .arg(&path)
            .arg("dev")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(DevNodeError::Spawn)?;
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
        let client = reqwest::Client::new();
        let logs = self.logs.clone();
        let ready = async {
            loop {
                if let Some(bound) = Ports::bound_in(&logs.lines(), "dev") {
                    let url = format!("http://127.0.0.1:{}/readyz", bound.ops);
                    if let Ok(answer) = client.get(&url).send().await
                        && answer.status().as_u16() == 200
                    {
                        return bound;
                    }
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        };
        if let Some(status) = self.child.try_wait().map_err(DevNodeError::Spawn)? {
            return Err(DevNodeError::Exited(status));
        }
        self.ports = bounded("the dev node answering /readyz with 200", GRACE * 3, ready).await?;
        Ok(())
    }

    pub fn data_endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.data)
    }

    pub fn control_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.ports.control)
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
