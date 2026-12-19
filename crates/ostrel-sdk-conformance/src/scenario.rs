//! A scenario: a script of what a driver is told to do and of what the scripted node does and must see, as the
//! language-neutral data under `sdks/conformance/scenarios`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::rpc::Rpc;

/// A scenario that cannot be run, refused when it is loaded and never while it runs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("scenario `{scenario}`: {problem}")]
pub struct ScenarioError {
    pub scenario: String,
    pub problem: Problem,
}

/// What is wrong with a scenario.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("the file is not a scenario: {0}")]
    Unreadable(String),
    #[error("the name `{0}` is not lowercase letters, digits and underscores")]
    BadName(String),
    #[error("step {step} is no step: {reason}")]
    BadStep { step: usize, reason: String },
    #[error("the label `{0}` names two steps")]
    DuplicateLabel(String),
    #[error("step {step} names `{name}`, which no earlier step introduced")]
    Unknown { step: usize, name: String },
    #[error("step {step} introduces `{name}` a second time")]
    Duplicate { step: usize, name: String },
    #[error("step {step}: {reason}")]
    Misplaced { step: usize, reason: String },
    #[error("step {step} reads an absence after `{after}`, which gave the opposite no chance: {reason}")]
    AbsenceWithoutOpportunity {
        step: usize,
        after: String,
        reason: String,
    },
    #[error("step {step}: {reason}")]
    BadPattern { step: usize, reason: String },
}

/// One step, with the label other steps name it by.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub label: Option<String>,
    pub action: Action,
}

/// What a step does.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Command(Command),
    Completes(Completes),
    Accept(Accept),
    Expect(Expect),
    Send(Send),
    Reply(Reply),
    Finish(Finish),
    Reset(Reset),
    GoAway(GoAway),
    Hangup(Hangup),
    Connections(ConnectionMode),
    Until(Until),
    ExpectNone(ExpectNone),
}

/// A command to the driver.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub cmd: String,
    #[serde(rename = "as")]
    pub id: Option<String>,
    #[serde(default = "yes")]
    pub wait: bool,
    #[serde(default)]
    pub with: Option<Value>,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
}

fn yes() -> bool {
    true
}

/// The wait for a command that was started without waiting.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Completes {
    pub command: String,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
}

/// The wait for the next rpc of a kind the node was not yet shown.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accept {
    pub rpc: Rpc,
    #[serde(rename = "as")]
    pub id: String,
    #[serde(default)]
    pub connection: Option<Value>,
    #[serde(default)]
    pub headers: Option<Value>,
    #[serde(default)]
    pub request: Option<Value>,
}

/// The wait for the next message, or the end, of what the client sends on an exchange.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub from: String,
    #[serde(default)]
    pub frame: Option<Value>,
    #[serde(default)]
    pub end: Option<String>,
}

/// A frame the node writes on a stream.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    pub to: String,
    pub frame: Value,
}

/// The one answer of a unary rpc or of a token request.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub to: String,
    #[serde(default)]
    pub message: Option<Value>,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub body: Option<Value>,
}

/// The end of an exchange with a gRPC status.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub stream: String,
    #[serde(default = "ok_status")]
    pub status: String,
    #[serde(default)]
    pub message: Option<String>,
}

fn ok_status() -> String {
    "OK".to_owned()
}

/// An `RST_STREAM`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reset {
    pub stream: String,
    pub code: String,
}

/// A `GOAWAY` on a connection.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoAway {
    pub connection: Value,
    #[serde(default = "yes")]
    pub graceful: bool,
    #[serde(default)]
    pub code: Option<String>,
}

/// A connection the node drops without a word.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hangup {
    pub connection: Value,
}

/// Whether the node takes the connections it is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionMode {
    Accept,
    Refuse,
}

/// A condition on what the node has seen, which a step waits for.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Until {
    #[serde(default)]
    pub connections: Option<u64>,
    #[serde(default)]
    pub refused: Option<u64>,
}

/// A negative, read once an earlier step gave the opposite its chance.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectNone {
    pub after: String,
    #[serde(default)]
    pub rpc: Option<Rpc>,
    #[serde(default)]
    pub stream: Option<String>,
}

/// A loaded scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    pub name: String,
    pub summary: String,
    pub covers: Vec<String>,
    pub driver_env: BTreeMap<String, String>,
    pub steps: Vec<Step>,
}

impl Scenario {
    /// Reads a scenario from its YAML and checks it, so that a mistake in the script is found before a driver
    /// is started.
    pub fn from_yaml(name: &str, yaml: &str) -> Result<Self, ScenarioError> {
        let _ = (name, yaml);
        Err(ScenarioError {
            scenario: name.to_owned(),
            problem: Problem::Unreadable("not implemented".to_owned()),
        })
    }
}

#[cfg(test)]
#[path = "scenario_test.rs"]
mod scenario_test;
