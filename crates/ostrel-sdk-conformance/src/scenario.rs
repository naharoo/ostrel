//! A scenario: a script of what a driver is told to do and of what the scripted node does and must see, as the
//! language-neutral data under `sdks/conformance/scenarios`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::frames::Messages;
use crate::pattern::Pattern;
use crate::raw_forms;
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
    #[error(
        "step {step} reads an absence after `{after}`, which gave the opposite no chance: {reason}"
    )]
    AbsenceWithoutOpportunity {
        step: usize,
        after: String,
        reason: String,
    },
    #[error(
        "step {step} reads an absence after `{after}`, but an `advance` came after `{after}`: read it from `waits`, or label a step that follows the advance"
    )]
    AbsenceAcrossAnAdvance { step: usize, after: String },
    #[error("step {step}: {reason}")]
    BadPattern { step: usize, reason: String },
    #[error("step {step}: {reason}")]
    BadFrame { step: usize, reason: String },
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
    Counted(Counted),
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
    /// Takes the TCP connection and drops it at once, counting it as refused.
    Refuse,
    /// Stops listening, for good: the operating system refuses every connection and the node counts none.
    Closed,
}

/// A condition on what the node has seen, which a step waits for.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Until {
    #[serde(default)]
    pub connections: Option<u64>,
    #[serde(default)]
    pub refused: Option<u64>,
    #[serde(default)]
    pub exchanges: Option<u64>,
}

/// What the node must have counted by now, each count matched against a pattern, so that a scenario can bound a
/// count from above where `until` can only wait for it from below.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counted {
    #[serde(default)]
    pub connections: Option<Value>,
    #[serde(default)]
    pub refused: Option<Value>,
    #[serde(default)]
    pub live: Option<Value>,
    #[serde(default)]
    pub exchanges: Option<Value>,
}

impl Counted {
    /// The patterns, by the name of the count each is matched against.
    pub fn patterns(&self) -> Vec<(&'static str, &Value)> {
        [
            ("connections", &self.connections),
            ("refused", &self.refused),
            ("live", &self.live),
            ("exchanges", &self.exchanges),
        ]
        .into_iter()
        .filter_map(|(name, pattern)| pattern.as_ref().map(|pattern| (name, pattern)))
        .collect()
    }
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

/// A directory of scenarios that cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    #[error("{path}: {reason}")]
    Unreadable { path: String, reason: String },
    #[error("{0}")]
    Scenario(ScenarioError),
    #[error("the scenario `{name}` is in both {first} and {second}")]
    Duplicate {
        name: String,
        first: String,
        second: String,
    },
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    name: String,
    summary: String,
    #[serde(default)]
    covers: Vec<String>,
    #[serde(default)]
    driver_env: BTreeMap<String, String>,
    steps: Vec<Value>,
}

impl Scenario {
    /// Every `*.yaml` under `directory`, at any depth, as scenarios in the order of their names.
    pub fn load_directory(directory: &std::path::Path) -> Result<Vec<Self>, LoadError> {
        let mut files = Vec::new();
        collect_yaml(directory, directory, &mut files)?;
        files.sort();
        let mut scenarios: Vec<(String, Self)> = Vec::new();
        for relative in files {
            let path = directory.join(&relative);
            let yaml = std::fs::read_to_string(&path).map_err(|error| LoadError::Unreadable {
                path: relative.clone(),
                reason: error.to_string(),
            })?;
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            let scenario = Self::from_yaml(stem, &yaml).map_err(LoadError::Scenario)?;
            if let Some((first, _)) = scenarios
                .iter()
                .find(|(_, seen)| seen.name == scenario.name)
            {
                return Err(LoadError::Duplicate {
                    name: scenario.name,
                    first: first.clone(),
                    second: relative,
                });
            }
            scenarios.push((relative, scenario));
        }
        let mut scenarios: Vec<Self> = scenarios
            .into_iter()
            .map(|(_, scenario)| scenario)
            .collect();
        scenarios.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(scenarios)
    }

    /// Reads a scenario from its YAML and checks it, so that a mistake in the script is found before a driver
    /// is started. `name` is the stem of the file, which the scenario must carry as its name.
    pub fn from_yaml(name: &str, yaml: &str) -> Result<Self, ScenarioError> {
        let failed = |problem| ScenarioError {
            scenario: name.to_owned(),
            problem,
        };
        let document: Value = serde_saphyr::from_str(yaml)
            .map_err(|error| failed(Problem::Unreadable(error.to_string())))?;
        let raw: Raw = serde_json::from_value(document)
            .map_err(|error| failed(Problem::Unreadable(error.to_string())))?;
        if raw.name != name || !is_scenario_name(&raw.name) {
            return Err(failed(Problem::BadName(raw.name)));
        }
        let steps = raw
            .steps
            .into_iter()
            .enumerate()
            .map(|(index, step)| read_step(index + 1, step))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Validation::default().check(&steps).map_err(failed)?;
        Ok(Self {
            name: raw.name,
            summary: raw.summary,
            covers: raw.covers,
            driver_env: raw.driver_env,
            steps,
        })
    }
}

fn collect_yaml(
    root: &std::path::Path,
    directory: &std::path::Path,
    found: &mut Vec<String>,
) -> Result<(), LoadError> {
    let unreadable = |path: &std::path::Path, error: std::io::Error| LoadError::Unreadable {
        path: path.display().to_string(),
        reason: error.to_string(),
    };
    for entry in std::fs::read_dir(directory).map_err(|error| unreadable(directory, error))? {
        let path = entry.map_err(|error| unreadable(directory, error))?.path();
        if path.is_dir() {
            collect_yaml(root, &path, found)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "yaml")
        {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            found.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn is_scenario_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn read_step(number: usize, step: Value) -> Result<Step, Problem> {
    let bad = |reason: String| Problem::BadStep {
        step: number,
        reason,
    };
    let Value::Object(mut fields) = step else {
        return Err(bad("a step is a map".to_owned()));
    };
    let label = match fields.remove("label") {
        None => None,
        Some(Value::String(label)) => Some(label),
        Some(other) => return Err(bad(format!("a label is a string, not {other}"))),
    };
    let mut actions = fields.into_iter();
    let (Some((kind, body)), None) = (actions.next(), actions.next()) else {
        return Err(bad("a step has one action and a label at most".to_owned()));
    };
    let action = serde_json::from_value(serde_json::json!({ kind.clone(): body }))
        .map_err(|error| bad(format!("`{kind}`: {error}")))?;
    Ok(Step { label, action })
}

/// What the steps before the one being checked introduced.
#[derive(Default)]
struct Validation {
    exchanges: BTreeMap<String, Rpc>,
    commands: BTreeMap<String, bool>,
    labels: BTreeMap<String, (bool, usize)>,
    advances: usize,
    listener_closed: bool,
}

impl Validation {
    fn check(mut self, steps: &[Step]) -> Result<(), Problem> {
        for (index, step) in steps.iter().enumerate() {
            let number = index + 1;
            self.action(number, &step.action)?;
            if let Some(label) = &step.label {
                let shows_the_opposite = shows_what_arrived(&step.action);
                if self
                    .labels
                    .insert(label.clone(), (shows_the_opposite, self.advances))
                    .is_some()
                {
                    return Err(Problem::DuplicateLabel(label.clone()));
                }
            }
        }
        Ok(())
    }

    fn exchange(&self, step: usize, name: &str) -> Result<Rpc, Problem> {
        self.exchanges
            .get(name)
            .copied()
            .ok_or_else(|| Problem::Unknown {
                step,
                name: name.to_owned(),
            })
    }

    fn frame(step: usize, rpc: Rpc, frame: &Value) -> Result<(), Problem> {
        match rpc.server_type() {
            Some(type_name) => Self::checked(step, type_name, frame),
            None => Ok(()),
        }
    }

    fn checked(step: usize, type_name: &str, frame: &Value) -> Result<(), Problem> {
        Messages::gateway()
            .check_forms(type_name, frame)
            .map_err(|error| Problem::BadFrame {
                step,
                reason: error.to_string(),
            })
    }

    fn action(&mut self, step: usize, action: &Action) -> Result<(), Problem> {
        match action {
            Action::Command(command) => self.command(step, command),
            Action::Completes(completes) => self.completes(step, completes),
            Action::Accept(accept) => self.accept(step, accept),
            Action::Expect(expect) => {
                self.exchange(step, &expect.from)?;
                Self::expectation(step, expect)
            }
            Action::Send(send) => {
                let rpc = self.exchange(step, &send.to)?;
                if !rpc.is_streaming() {
                    return Err(misplaced(
                        step,
                        "only a streaming rpc takes a frame from the node",
                    ));
                }
                Self::frame(step, rpc, &send.frame)
            }
            Action::Reply(reply) => self.reply(step, reply),
            Action::Finish(finish) => self.ending(step, &finish.stream),
            Action::Reset(reset) => self.ending(step, &reset.stream),
            Action::Until(until) => {
                if until.connections.is_none()
                    && until.refused.is_none()
                    && until.exchanges.is_none()
                {
                    return Err(misplaced(step, "an `until` names a condition"));
                }
                Ok(())
            }
            Action::Counted(counted) => {
                let patterns = counted.patterns();
                if patterns.is_empty() {
                    return Err(misplaced(step, "a `counted` names a count"));
                }
                parse_patterns(
                    step,
                    patterns.into_iter().map(|(_name, pattern)| Some(pattern)),
                )
            }
            Action::ExpectNone(none) => self.absence(step, none),
            Action::Connections(mode) => {
                if self.listener_closed {
                    return Err(misplaced(
                        step,
                        "the listener of the node was closed, and no connection mode follows `closed`",
                    ));
                }
                self.listener_closed = *mode == ConnectionMode::Closed;
                Ok(())
            }
            Action::GoAway(_) | Action::Hangup(_) => Ok(()),
        }
    }

    fn command(&mut self, step: usize, command: &Command) -> Result<(), Problem> {
        if command.cmd == "advance" {
            self.advances += 1;
        }
        if command.result.is_some() && command.error.is_some() {
            return Err(misplaced(
                step,
                "a command ends in a result or an error, not both",
            ));
        }
        if !command.wait && command.id.is_none() {
            return Err(misplaced(
                step,
                "a command that is not waited for needs an `as`",
            ));
        }
        if let Some(id) = &command.id
            && self.commands.insert(id.clone(), command.wait).is_some()
        {
            return Err(Problem::Duplicate {
                step,
                name: id.clone(),
            });
        }
        if command.cmd == "raw_invoke" {
            Self::raw_invoke_frames(step, command)?;
        }
        parse_patterns(step, [command.result.as_ref(), command.error.as_ref()])
    }

    /// The client frames the selftest driver writes for a `raw_invoke` are resolved by the driver the way the
    /// runner resolves a frame the node sends, so they are checked here the same way.
    fn raw_invoke_frames(step: usize, command: &Command) -> Result<(), Problem> {
        let Some(with) = &command.with else {
            return Ok(());
        };
        let Some(type_name) = with
            .get("rpc")
            .and_then(|rpc| serde_json::from_value::<Rpc>(rpc.clone()).ok())
            .and_then(Rpc::client_type)
        else {
            return Ok(());
        };
        let Some(Value::Array(frames)) = with.get("send") else {
            return Ok(());
        };
        frames
            .iter()
            .try_for_each(|frame| Self::checked(step, type_name, frame))
    }

    fn completes(&self, step: usize, completes: &Completes) -> Result<(), Problem> {
        match self.commands.get(&completes.command) {
            None => {
                return Err(Problem::Unknown {
                    step,
                    name: completes.command.clone(),
                });
            }
            Some(true) => {
                return Err(misplaced(
                    step,
                    "the command was waited for where it started",
                ));
            }
            Some(false) => {}
        }
        if completes.result.is_some() && completes.error.is_some() {
            return Err(misplaced(
                step,
                "a command ends in a result or an error, not both",
            ));
        }
        parse_patterns(step, [completes.result.as_ref(), completes.error.as_ref()])
    }

    fn accept(&mut self, step: usize, accept: &Accept) -> Result<(), Problem> {
        if accept.request.is_some() && accept.rpc.is_streaming() {
            return Err(misplaced(
                step,
                "only a unary rpc or a token request has a request to match",
            ));
        }
        if self
            .exchanges
            .insert(accept.id.clone(), accept.rpc)
            .is_some()
        {
            return Err(Problem::Duplicate {
                step,
                name: accept.id.clone(),
            });
        }
        parse_patterns(
            step,
            [
                accept.connection.as_ref(),
                accept.headers.as_ref(),
                accept.request.as_ref(),
            ],
        )
    }

    fn expectation(step: usize, expect: &Expect) -> Result<(), Problem> {
        match (&expect.frame, &expect.end) {
            (Some(frame), None) => parse_patterns(step, [Some(frame)]),
            (None, Some(end)) => EndKind::parse(end).map(|_| ()).ok_or_else(|| {
                misplaced(step, "an end is `half_close`, `reset` or `reset:<CODE>`")
            }),
            (Some(_), Some(_)) => Err(misplaced(
                step,
                "an `expect` names a frame or an end, not both",
            )),
            (None, None) => Err(misplaced(step, "an `expect` names a frame or an end")),
        }
    }

    fn reply(&self, step: usize, reply: &Reply) -> Result<(), Problem> {
        match self.exchange(step, &reply.to)? {
            rpc @ (Rpc::Cancel | Rpc::GetCall) => match &reply.message {
                Some(message) if reply.http_status.is_none() && reply.body.is_none() => {
                    Self::frame(step, rpc, message)
                }
                Some(_) | None => Err(misplaced(step, "the reply of a gateway rpc is a `message`")),
            },
            Rpc::Token => {
                if reply.http_status.is_none() || reply.message.is_some() {
                    return Err(misplaced(
                        step,
                        "the reply of a token request is an `http_status` and a `body`",
                    ));
                }
                if reply.body.as_ref().is_some_and(raw_forms::holds_a_form) {
                    return Err(misplaced(
                        step,
                        "the body of a token reply is literal JSON and takes no `$raw_enum` or `$unset`",
                    ));
                }
                Ok(())
            }
            Rpc::Invoke | Rpc::Attach | Rpc::Session => Err(misplaced(
                step,
                "a streaming rpc is answered with `send` and `finish`, not `reply`",
            )),
        }
    }

    fn ending(&self, step: usize, stream: &str) -> Result<(), Problem> {
        if self.exchange(step, stream)? == Rpc::Token {
            return Err(misplaced(step, "a token request is answered with `reply`"));
        }
        Ok(())
    }

    fn absence(&self, step: usize, none: &ExpectNone) -> Result<(), Problem> {
        let Some(&(shows, advances)) = self.labels.get(&none.after) else {
            return Err(Problem::Unknown {
                step,
                name: none.after.clone(),
            });
        };
        match (&none.rpc, &none.stream) {
            (Some(_), None) => {}
            (None, Some(stream)) => {
                self.exchange(step, stream)?;
            }
            (Some(_), Some(_)) | (None, None) => {
                return Err(misplaced(step, "an `expect_none` names an rpc or a stream"));
            }
        }
        if advances != self.advances {
            Err(Problem::AbsenceAcrossAnAdvance {
                step,
                after: none.after.clone(),
            })
        } else if shows {
            Ok(())
        } else {
            Err(Problem::AbsenceWithoutOpportunity {
                step,
                after: none.after.clone(),
                reason: "only a step that waits for something the client does shows that the client had its chance"
                    .to_owned(),
            })
        }
    }
}

fn misplaced(step: usize, reason: &str) -> Problem {
    Problem::Misplaced {
        step,
        reason: reason.to_owned(),
    }
}

fn shows_what_arrived(action: &Action) -> bool {
    match action {
        Action::Command(command) => command.wait,
        Action::Completes(_) | Action::Accept(_) | Action::Expect(_) | Action::Until(_) => true,
        Action::Send(_)
        | Action::Reply(_)
        | Action::Finish(_)
        | Action::Reset(_)
        | Action::GoAway(_)
        | Action::Hangup(_)
        | Action::Connections(_)
        | Action::Counted(_)
        | Action::ExpectNone(_) => false,
    }
}

fn parse_patterns<'a>(
    step: usize,
    patterns: impl IntoIterator<Item = Option<&'a Value>>,
) -> Result<(), Problem> {
    for pattern in patterns.into_iter().flatten() {
        Pattern::parse(pattern).map_err(|error| Problem::BadPattern {
            step,
            reason: error.to_string(),
        })?;
    }
    Ok(())
}

/// How a stream the client sends on ends, as an `expect` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndKind {
    HalfClose,
    Reset(Option<String>),
}

impl EndKind {
    /// `half_close`, `reset` for a reset of any code, or `reset:<CODE>`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "half_close" => Some(Self::HalfClose),
            "reset" => Some(Self::Reset(None)),
            other => other
                .strip_prefix("reset:")
                .filter(|code| !code.is_empty())
                .map(|code| Self::Reset(Some(code.to_owned()))),
        }
    }
}

#[cfg(test)]
#[path = "scenario_test.rs"]
mod scenario_test;
