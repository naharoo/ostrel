//! The driver of an SDK under test, as a process the runner speaks to in lines of JSON: it is told what to do on
//! its standard input, says what came of it on its standard output, and says why it failed on its standard
//! error. The protocol is written down in `sdks/conformance/PROTOCOL.md`.

use std::collections::{BTreeMap, HashMap};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Notify;

/// Held while a child is being forked and until it has executed, and while the node closes its listener. A child
/// inherits every descriptor of the process until it executes, so a listener closed in between would go on
/// listening in the child, and the operating system would not refuse the connections it is said to refuse.
pub(crate) static CHILD_BEING_STARTED: Mutex<()> = Mutex::new(());

/// How a command ended, as the driver reported it.
#[derive(Debug, Clone, PartialEq)]
pub enum Completion {
    Ok(Value),
    Err(Value),
}

/// Why the driver could not be spoken to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DriverError {
    #[error("the driver could not be started: {0}")]
    Unstartable(String),
    #[error("the driver exited ({status}) before it said it was ready")]
    ExitedBeforeReady { status: String },
    #[error("the driver said it was ready without naming its SDK as `<name>/<version>`")]
    ReadyWithoutSdk,
    #[error("the driver exited ({status}) before it answered")]
    Exited { status: String },
    #[error("the command `{0}` names `id` or `cmd` in its arguments, which the protocol sets")]
    ReservedArgument(String),
    #[error("the arguments of the command `{0}` are no JSON object")]
    ArgumentsNotAnObject(String),
}

#[derive(Default)]
struct Heard {
    ready: bool,
    sdk: Option<String>,
    closed: bool,
    stderr_closed: bool,
    completions: HashMap<String, Completion>,
    problems: Vec<String>,
    stderr: String,
}

struct Shared {
    heard: Mutex<Heard>,
    changed: Notify,
}

impl Shared {
    fn heard(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut Heard)) {
        change(&mut self.heard());
        self.changed.notify_waiters();
    }

    async fn wait<T>(&self, mut take: impl FnMut(&mut Heard) -> Option<T>) -> T {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(found) = take(&mut self.heard()) {
                return found;
            }
            changed.await;
        }
    }
}

/// The SDK a driver announced in its ready line, as the `ostrel-sdk` header and the Hello of that SDK name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub version: String,
}

impl Identity {
    fn parse(announced: &str) -> Option<Self> {
        let (name, version) = announced.split_once('/')?;
        (!name.is_empty() && !version.is_empty()).then(|| Self {
            name: name.to_owned(),
            version: version.to_owned(),
        })
    }

    /// `<name>/<version>`, the value of the `ostrel-sdk` header.
    pub fn header(&self) -> String {
        format!("{}/{}", self.name, self.version)
    }
}

/// A running driver.
pub struct Driver {
    sdk: Identity,
    child: tokio::sync::Mutex<Child>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    shared: Arc<Shared>,
}

impl Driver {
    /// Starts `command` with `environment` added to the runner's own, and waits until it says it is ready or
    /// exits, whichever comes first.
    pub async fn spawn(
        command: &str,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, DriverError> {
        let started = {
            let _starting = CHILD_BEING_STARTED
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            Command::new("sh")
                .arg("-c")
                .arg(format!("exec {command}"))
                .envs(environment)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
        };
        let mut child = started.map_err(|error| DriverError::Unstartable(error.to_string()))?;
        let shared = Arc::new(Shared {
            heard: Mutex::new(Heard::default()),
            changed: Notify::new(),
        });
        let stdin = child.stdin.take();
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(reading_stdout(stdout, Arc::clone(&shared)));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(reading_stderr(stderr, Arc::clone(&shared)));
        }
        let child = tokio::sync::Mutex::new(child);
        let stdin = tokio::sync::Mutex::new(stdin);
        let announced = shared
            .wait(|heard| {
                (heard.ready || heard.closed).then(|| heard.ready.then(|| heard.sdk.clone()))
            })
            .await;
        let Some(sdk) = announced else {
            let status = child.lock().await.wait().await;
            return Err(DriverError::ExitedBeforeReady {
                status: status.map_or_else(|error| error.to_string(), |status| status.to_string()),
            });
        };
        let sdk = sdk
            .as_deref()
            .and_then(Identity::parse)
            .ok_or(DriverError::ReadyWithoutSdk)?;
        Ok(Self {
            sdk,
            child,
            stdin,
            shared,
        })
    }

    /// The SDK the driver announced.
    pub fn sdk(&self) -> &Identity {
        &self.sdk
    }

    async fn exit_status(&self) -> String {
        let status: Result<ExitStatus, _> = self.child.lock().await.wait().await;
        status.map_or_else(|error| error.to_string(), |status| status.to_string())
    }

    /// Tells the driver to run `command` with `arguments`, which it answers under `id` when it is done.
    pub async fn send(
        &self,
        id: &str,
        command: &str,
        arguments: &Value,
    ) -> Result<(), DriverError> {
        let mut line: Map<String, Value> = match arguments {
            Value::Object(arguments) => arguments.clone(),
            Value::Null => Map::new(),
            Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
                return Err(DriverError::ArgumentsNotAnObject(command.to_owned()));
            }
        };
        if line.contains_key("id") || line.contains_key("cmd") {
            return Err(DriverError::ReservedArgument(command.to_owned()));
        }
        line.insert("id".to_owned(), Value::String(id.to_owned()));
        line.insert("cmd".to_owned(), Value::String(command.to_owned()));
        let text = format!("{}\n", Value::Object(line));
        let mut stdin = self.stdin.lock().await;
        let written = match stdin.as_mut() {
            Some(stdin) => {
                stdin.write_all(text.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
            }
            None => false,
        };
        drop(stdin);
        if written {
            Ok(())
        } else {
            Err(DriverError::Exited {
                status: self.exit_status().await,
            })
        }
    }

    /// Waits for the answer to the command sent under `id`, or for the driver to exit without one.
    pub async fn completion(&self, id: &str) -> Result<Completion, DriverError> {
        let answered = self
            .shared
            .wait(|heard| match heard.completions.remove(id) {
                Some(completion) => Some(Some(completion)),
                None if heard.closed => Some(None),
                None => None,
            })
            .await;
        match answered {
            Some(completion) => Ok(completion),
            None => Err(DriverError::Exited {
                status: self.exit_status().await,
            }),
        }
    }

    /// Tells the driver to stop and waits for it to exit, and says how it ended.
    pub async fn quit(&self) -> Result<ExitStatus, DriverError> {
        if let Err(error) = self.send("quit", "quit", &Value::Null).await {
            self.shared
                .update(|heard| heard.problems.push(error.to_string()));
        }
        drop(self.stdin.lock().await.take());
        self.shared.wait(|heard| heard.closed.then_some(())).await;
        self.child
            .lock()
            .await
            .wait()
            .await
            .map_err(|error| DriverError::Unstartable(error.to_string()))
    }

    /// What the driver wrote on its standard error so far.
    pub fn stderr(&self) -> String {
        self.shared.heard().stderr.clone()
    }

    /// Everything the driver wrote on its standard error, once it exited and the stream ended.
    pub async fn stderr_of_an_exited_driver(&self) -> String {
        self.shared
            .wait(|heard| heard.stderr_closed.then(|| heard.stderr.clone()))
            .await
    }

    /// What the driver wrote on its standard output that is no part of the protocol.
    pub fn problems(&self) -> Vec<String> {
        self.shared.heard().problems.clone()
    }
}

async fn reading_stdout(stdout: tokio::process::ChildStdout, shared: Arc<Shared>) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(&line) else {
            shared.update(|heard| {
                heard
                    .problems
                    .push(format!("a line that is no JSON object: {line}"));
            });
            continue;
        };
        let id = message.get("id").and_then(Value::as_str).map(str::to_owned);
        match (id, message.get("ok"), message.get("err")) {
            (Some(id), Some(ok), None) => {
                shared.update(|heard| {
                    heard.completions.insert(id, Completion::Ok(ok.clone()));
                });
            }
            (Some(id), None, Some(err)) => {
                shared.update(|heard| {
                    heard.completions.insert(id, Completion::Err(err.clone()));
                });
            }
            (None, None, None) if message.get("ready") == Some(&Value::Bool(true)) => {
                let sdk = message
                    .get("sdk")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                shared.update(|heard| {
                    heard.ready = true;
                    heard.sdk = sdk;
                });
            }
            (None, None, None) if message.contains_key("event") => {}
            _ => shared.update(|heard| {
                heard.problems.push(format!(
                    "a line that is no answer, no ready and no event: {line}"
                ));
            }),
        }
    }
    shared.update(|heard| heard.closed = true);
}

async fn reading_stderr(mut stderr: tokio::process::ChildStderr, shared: Arc<Shared>) {
    let mut chunk = [0_u8; 4096];
    while let Ok(read) = stderr.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        let text = String::from_utf8_lossy(chunk.get(..read).unwrap_or_default()).into_owned();
        shared.update(|heard| heard.stderr.push_str(&text));
    }
    shared.update(|heard| heard.stderr_closed = true);
}
