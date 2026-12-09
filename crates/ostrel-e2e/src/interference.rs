//! The files through which a scenario drops notifications of a node and holds its Backend calls, and through which
//! the node says that it did.
//!
//! The node reads `chaos-<pid>.arm` in the directory its environment names, one directive per line:
//! `drop <Kind>` drops every notification of that kind that reaches the node, and `hold <method>` holds every call
//! of that Backend method. Each time the node does either it appends a line to `chaos-<pid>.ack`: `dropped <Kind>`
//! or `held <method>`. A scenario waits on that line, so that "the notification was lost" is a condition it
//! observed and never a guess. While a directive stands it applies to every notification of the kind, not to the
//! n-th: which of several notifications arrives first at a node is not an order a scenario can fix.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ostrel::node::DecorateBackend;
use ostrel_backend::types::Event;

use crate::chaos_backend::{ChaosBackend, Interference};
use crate::wait::{GRACE, Stalled, until};

/// The environment variable that names the directory of the files, which the node binary of the harness reads
/// and the `ostrel` binary does not.
pub const CHAOS_DIR_VAR: &str = "OSTREL_E2E_CHAOS_DIR";

/// The Backend methods the node asks the interference about, which is all a `hold` directive can act on.
const HOLDABLE_METHODS: [&str; 1] = ["dispatch"];

/// The name of a kind of notification, as a directive writes it.
pub fn kind_of(event: &Event) -> &'static str {
    match event {
        Event::ContractsChanged { .. } => "ContractsChanged",
        Event::MembershipChanged { .. } => "MembershipChanged",
        Event::Enqueued { .. } => "Enqueued",
        Event::CallChanged { .. } => "CallChanged",
        Event::CancelAttempt { .. } => "CancelAttempt",
        Event::StreamActivity { .. } => "StreamActivity",
    }
}

fn arm_file(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("chaos-{pid}.arm"))
}

fn ack_file(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("chaos-{pid}.ack"))
}

/// The decoration of the node's Backend by the interference of the files in the directory `CHAOS_DIR_VAR`
/// names, or none where the environment names no directory.
pub fn decorator_from_environment() -> DecorateBackend {
    match std::env::var_os(CHAOS_DIR_VAR) {
        Some(dir) => {
            let interference = Arc::new(FileInterference::of_this_process(dir.into()));
            Box::new(move |opened| Box::new(ChaosBackend::new(opened, interference)))
        }
        None => Box::new(|opened| opened),
    }
}

/// The interference of one node: what the arm file of its process says.
#[derive(Debug, Clone)]
pub struct FileInterference {
    dir: PathBuf,
    pid: u32,
}

impl FileInterference {
    pub fn of_this_process(dir: PathBuf) -> Self {
        Self::of_process(dir, std::process::id())
    }

    pub fn of_process(dir: PathBuf, pid: u32) -> Self {
        Self { dir, pid }
    }

    fn armed(&self, directive: &str, subject: &str) -> bool {
        let Ok(armed) = std::fs::read_to_string(arm_file(&self.dir, self.pid)) else {
            return false;
        };
        armed
            .split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .any(|line| {
                let (verb, what) = line.split_once(' ').unwrap_or((line, ""));
                assert!(
                    matches!(verb, "drop" | "hold") && !what.is_empty(),
                    "the chaos arm file holds `{line}`, which is no directive"
                );
                verb == directive && what == subject
            })
    }

    fn acknowledge(&self, what: &str, subject: &str) {
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(ack_file(&self.dir, self.pid))
            .and_then(|mut file| writeln!(file, "{what} {subject}"));
        assert!(
            written.is_ok(),
            "the node cannot say that it interfered: {written:?}"
        );
    }
}

impl Interference for FileInterference {
    fn delivers(&self, event: &Event) -> bool {
        let kind = kind_of(event);
        let dropped = self.armed("drop", kind);
        if dropped {
            self.acknowledge("dropped", kind);
        }
        !dropped
    }

    fn holds(&self, method: &'static str) -> bool {
        let held = self.armed("hold", method);
        if held {
            self.acknowledge("held", method);
        }
        held
    }
}

/// What a scenario writes and reads about the nodes of its cluster.
#[derive(Debug, Clone)]
pub struct Interventions {
    dir: PathBuf,
}

impl Interventions {
    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Has the node of process `pid` drop every notification of `kind` (a name of [`kind_of`]) from now on.
    pub fn drop_notifications(&self, pid: u32, kind: &str) -> std::io::Result<()> {
        self.arm(pid, &format!("drop {kind}"))
    }

    /// Has the node of process `pid` hold every call of the Backend method `method` from now on. A method the
    /// node never asks about would be armed and never applied, so it is refused.
    pub fn hold(&self, pid: u32, method: &str) -> std::io::Result<()> {
        if !HOLDABLE_METHODS.contains(&method) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "the node holds no call of the Backend method `{method}`; only `dispatch` can be held"
                ),
            ));
        }
        self.arm(pid, &format!("hold {method}"))
    }

    /// Ends every interference of the node of process `pid`.
    pub fn disarm(&self, pid: u32) -> std::io::Result<()> {
        match std::fs::remove_file(arm_file(&self.dir, pid)) {
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Adds `directive` to the arm file of `pid` by writing the whole file under another name and renaming it, so
    /// that a node reading the file never sees half a line.
    fn arm(&self, pid: u32, directive: &str) -> std::io::Result<()> {
        let armed = arm_file(&self.dir, pid);
        let mut directives = match std::fs::read_to_string(&armed) {
            Ok(directives) => directives,
            Err(absent) if absent.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(unreadable) => return Err(unreadable),
        };
        directives.push_str(directive);
        directives.push('\n');
        let writing = armed.with_extension("arm.writing");
        std::fs::write(&writing, directives)?;
        std::fs::rename(writing, armed)
    }

    /// What the node of process `pid` has said it did, in order, one line each.
    pub fn acknowledged(&self, pid: u32) -> std::io::Result<Vec<String>> {
        match std::fs::read_to_string(ack_file(&self.dir, pid)) {
            Ok(said) => Ok(said.lines().map(str::to_owned).collect()),
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(unreadable) => Err(unreadable),
        }
    }

    /// Waits until the node of process `pid` has said `line` (`dropped CallChanged`, `held dispatch`).
    pub async fn until_acknowledged(&self, pid: u32, line: &str) -> Result<(), Stalled> {
        until("the node saying what it interfered with", GRACE, || async {
            self.acknowledged(pid)
                .ok()
                .filter(|said| said.iter().any(|said| said == line))
                .map(|_said| ())
        })
        .await
    }
}

#[cfg(test)]
#[path = "interference_test.rs"]
mod interference_test;
