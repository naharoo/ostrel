//! Runs a scenario: starts a scripted node and a driver, plays the steps, and reports the first thing that was
//! not as the scenario says, or what the client did that no step accounts for.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::driver::{Completion, Driver, Identity};
use crate::frames::Messages;
use crate::names::{grpc_code, reason_name, reason_named};
use crate::node::{self, ClientEnd, EndSought, Exchange, GrpcStatus, Incoming, Node};
use crate::pattern::{Captures, Pattern, substitute};
use crate::scenario::{Action, ConnectionMode, Counted, EndKind, Scenario};
use h2::Reason;

/// How a scenario is run.
#[derive(Debug, Clone)]
pub struct Options {
    /// The shell command that starts the driver of the SDK under test.
    pub driver_command: String,
    /// How long a step waits before the run fails saying what it waited for, which decides how long a failure
    /// takes to be reported and nothing else.
    pub bound: Duration,
}

/// Why a scenario failed, in words a person can act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Failure {
    pub message: String,
}

impl Failure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Plays `scenario` against a driver and a scripted node of its own.
pub async fn run(scenario: &Scenario, options: &Options) -> Result<(), Failure> {
    let node = Node::start()
        .await
        .map_err(|error| Failure::new(format!("the scripted node could not start: {error}")))?;
    let mut environment: BTreeMap<String, String> = scenario.driver_env.clone();
    environment.insert(
        "OSTREL_ENDPOINT".to_owned(),
        format!("http://{}", node.grpc_address()),
    );
    environment.insert(
        "OSTREL_TOKEN_ENDPOINT".to_owned(),
        format!("http://{}", node.token_address()),
    );
    let driver = Driver::spawn(&options.driver_command, &environment)
        .await
        .map_err(|error| Failure::new(error.to_string()))?;
    let mut play = Play {
        node: &node,
        driver: &driver,
        bound: options.bound,
        messages: Messages::gateway(),
        captures: announced(driver.sdk()),
        exchanges: HashMap::new(),
        started: HashMap::new(),
    };
    for (index, step) in scenario.steps.iter().enumerate() {
        play.step(&step.action).await.map_err(|reason| {
            Failure::new(format!(
                "step {} ({}): {reason}",
                index + 1,
                describe(&step.action)
            ))
        })?;
    }
    play.finish().await
}

/// What a scenario may name without knowing which port it is played against: the SDK its driver announced.
fn announced(sdk: &Identity) -> Captures {
    let mut captures = Captures::new();
    for (name, value) in [
        ("driver_sdk", sdk.name.clone()),
        ("driver_sdk_version", sdk.version.clone()),
        ("driver_sdk_header", sdk.header()),
    ] {
        captures.bind(name, &Value::String(value));
    }
    captures
}

fn describe(action: &Action) -> String {
    match action {
        Action::Command(command) => format!("command {}", command.cmd),
        Action::Completes(completes) => format!("completes {}", completes.command),
        Action::Accept(accept) => format!("accept {:?} as {}", accept.rpc, accept.id),
        Action::Expect(expect) => format!("expect from {}", expect.from),
        Action::Send(send) => format!("send to {}", send.to),
        Action::Reply(reply) => format!("reply to {}", reply.to),
        Action::Finish(finish) => format!("finish {}", finish.stream),
        Action::Reset(reset) => format!("reset {}", reset.stream),
        Action::GoAway(_) => "go_away".to_owned(),
        Action::Hangup(_) => "hangup".to_owned(),
        Action::Connections(mode) => format!("connections {mode:?}").to_lowercase(),
        Action::Until(_) => "until".to_owned(),
        Action::Counted(_) => "counted".to_owned(),
        Action::ExpectNone(none) => match (&none.rpc, &none.stream) {
            (Some(rpc), _) => format!("expect_none {rpc:?} after {}", none.after),
            (None, Some(stream)) => format!("expect_none {stream} after {}", none.after),
            (None, None) => format!("expect_none after {}", none.after),
        },
    }
}

struct Play<'run> {
    node: &'run Node,
    driver: &'run Driver,
    bound: Duration,
    messages: Messages,
    captures: Captures,
    exchanges: HashMap<String, Arc<Exchange>>,
    started: HashMap<String, String>,
}

/// How many of the driver's last words a step that waited in vain repeats.
const LAST_WORDS: usize = 8;

/// What a step that waited in vain says: what the node saw, and the last the driver said on its standard error.
/// The node's counters say what arrived; only the driver says what it decided not to send, which is the
/// difference between an SDK that never noticed its connection die and one that noticed and could not dial.
fn timed_out(bound: Duration, seen: &node::Counters, said: &str) -> String {
    let waited = format!(
        "nothing came within {}s; the node has seen {} connections, {} refused, {} exchanges",
        bound.as_secs(),
        seen.connections,
        seen.refused,
        seen.exchanges
    );
    let lines: Vec<&str> = said
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return format!("{waited}; the driver said nothing");
    }
    let last = lines.len().saturating_sub(LAST_WORDS);
    let words: Vec<&str> = lines.into_iter().skip(last).collect();
    format!("{waited}; the driver last said: {}", words.join(" | "))
}

impl Play<'_> {
    async fn waited<T>(&self, waiting: impl Future<Output = T>) -> Result<T, String> {
        tokio::time::timeout(self.bound, waiting)
            .await
            .map_err(|_elapsed| timed_out(self.bound, &self.node.counters(), &self.driver.stderr()))
    }

    fn exchange(&self, name: &str) -> Result<Arc<Exchange>, String> {
        self.exchanges
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no stream `{name}` was accepted"))
    }

    fn filled(&self, template: &Value) -> Result<Value, String> {
        substitute(template, &self.captures).map_err(|error| error.to_string())
    }

    fn matched(&mut self, pattern: &Value, actual: &Value) -> Result<(), String> {
        Pattern::parse(pattern)
            .map_err(|error| error.to_string())?
            .matches(actual, &mut self.captures)
            .map_err(|mismatch| mismatch.to_string())
    }

    fn connection_number(&self, connection: &Value) -> Result<u64, String> {
        self.filled(connection)?
            .as_u64()
            .ok_or_else(|| "the connection is no number".to_owned())
    }

    async fn step(&mut self, action: &Action) -> Result<(), String> {
        match action {
            Action::Command(command) => self.command(command).await,
            Action::Completes(completes) => {
                self.completed(
                    &completes.command,
                    completes.result.as_ref(),
                    completes.error.as_ref(),
                )
                .await
            }
            Action::Accept(accept) => self.accept(accept).await,
            Action::Expect(expect) => self.expect(expect).await,
            Action::Send(send) => {
                let exchange = self.exchange(&send.to)?;
                let bytes = self.encoded(&exchange, &send.frame)?;
                if send.frame.get("final").is_some() {
                    exchange.last_frame_sent();
                }
                exchange
                    .send(&bytes)
                    .await
                    .map_err(|error| error.to_string())
            }
            Action::Reply(reply) => self.reply(reply).await,
            Action::Finish(finish) => {
                let exchange = self.exchange(&finish.stream)?;
                let code = grpc_code(&finish.status)
                    .ok_or_else(|| format!("`{}` is no gRPC status", finish.status))?;
                exchange
                    .finish(&GrpcStatus::new(
                        code,
                        finish.message.as_deref().unwrap_or(""),
                    ))
                    .map_err(|error| error.to_string())
            }
            Action::Reset(reset) => {
                let exchange = self.exchange(&reset.stream)?;
                let reason = reason_named(&reset.code)
                    .ok_or_else(|| format!("`{}` is no HTTP/2 error code", reset.code))?;
                exchange.reset(reason);
                Ok(())
            }
            Action::GoAway(go_away) => self.go_away(go_away),
            Action::Hangup(hangup) => {
                let connection = self.connection_number(&hangup.connection)?;
                self.node
                    .hang_up(connection)
                    .map_err(|error| error.to_string())
            }
            Action::Connections(mode) => {
                self.node.connections(*mode);
                if *mode == ConnectionMode::Closed {
                    self.waited(self.node.until_gateway_closed()).await?;
                }
                Ok(())
            }
            Action::Counted(counted) => self.counted(counted),
            Action::Until(until) => {
                let (connections, refused, exchanges) =
                    (until.connections, until.refused, until.exchanges);
                self.waited(self.node.until(move |seen| {
                    connections.is_none_or(|wanted| seen.connections >= wanted)
                        && refused.is_none_or(|wanted| seen.refused >= wanted)
                        && exchanges.is_none_or(|wanted| seen.exchanges >= wanted)
                }))
                .await
            }
            Action::ExpectNone(none) => self.expect_none(none),
        }
    }

    async fn command(&mut self, command: &crate::scenario::Command) -> Result<(), String> {
        let id = command
            .id
            .clone()
            .unwrap_or_else(|| format!("command-{}", self.started.len()));
        let arguments = match &command.with {
            Some(with) => self.filled(with)?,
            None => Value::Null,
        };
        self.driver
            .send(&id, &command.cmd, &arguments)
            .await
            .map_err(|error| error.to_string())?;
        self.started.insert(id.clone(), command.cmd.clone());
        if command.wait {
            self.completed(&id, command.result.as_ref(), command.error.as_ref())
                .await?;
        }
        Ok(())
    }

    async fn expect(&mut self, expect: &crate::scenario::Expect) -> Result<(), String> {
        let exchange = self.exchange(&expect.from)?;
        match (&expect.frame, &expect.end) {
            (Some(frame), _) => {
                let incoming = self.waited(exchange.next()).await?;
                let actual = self.decoded(&exchange, &incoming)?;
                self.matched(frame, &actual)
            }
            (None, Some(end)) => self.ended_with(&exchange, end).await,
            (None, None) => Err("the step names no frame and no end".to_owned()),
        }
    }

    /// The end the step asks for, waited for by kind: a step that asks for a reset is not answered by the
    /// half-close of a client that goes on to reset, which is the only reading that does not depend on how
    /// the two frames were chunked. The frames the step never read are an error even though the end came,
    /// because an end that passed over them would pass over data nothing looked at.
    async fn ended_with(&self, exchange: &Exchange, end: &str) -> Result<(), String> {
        let sought = match EndKind::parse(end).ok_or_else(|| format!("`{end}` is no end"))? {
            EndKind::HalfClose => EndSought::HalfClose,
            EndKind::Reset(_) => EndSought::Reset,
        };
        let actual = self.waited(exchange.until_ended(sought)).await?;
        if let Some(unread) = exchange.unread().first() {
            return Err(format!(
                "the client sent {}, an end was expected",
                self.described(exchange, unread)
            ));
        }
        ended(&actual, end)
    }

    async fn reply(&mut self, reply: &crate::scenario::Reply) -> Result<(), String> {
        let exchange = self.exchange(&reply.to)?;
        match (&reply.message, reply.http_status) {
            (Some(message), _) => {
                let bytes = self.encoded(&exchange, message)?;
                exchange
                    .send(&bytes)
                    .await
                    .map_err(|error| error.to_string())?;
                exchange
                    .finish(&GrpcStatus::new(0, ""))
                    .map_err(|error| error.to_string())
            }
            (None, Some(status)) => {
                let body = match &reply.body {
                    Some(body) => {
                        let body = self.filled(body)?;
                        body.as_str()
                            .map_or_else(|| body.to_string(), str::to_owned)
                    }
                    None => String::new(),
                };
                exchange
                    .reply_http(status, &body)
                    .map_err(|error| error.to_string())
            }
            (None, None) => Err("the step names no message and no http status".to_owned()),
        }
    }

    fn go_away(&self, go_away: &crate::scenario::GoAway) -> Result<(), String> {
        let connection = self.connection_number(&go_away.connection)?;
        let how = match (&go_away.code, go_away.graceful) {
            (Some(code), _) => node::GoAway::Abrupt(
                reason_named(code).ok_or_else(|| format!("`{code}` is no HTTP/2 error code"))?,
            ),
            (None, true) => node::GoAway::Graceful,
            (None, false) => node::GoAway::Abrupt(Reason::NO_ERROR),
        };
        self.node
            .go_away(connection, how)
            .map_err(|error| error.to_string())
    }

    fn counted(&mut self, counted: &Counted) -> Result<(), String> {
        let seen = self.node.counters().as_json();
        let wanted: serde_json::Map<String, Value> = counted
            .patterns()
            .into_iter()
            .map(|(name, pattern)| (name.to_owned(), pattern.clone()))
            .collect();
        self.matched(&Value::Object(wanted), &seen)
            .map_err(|reason| format!("the counters: {reason}"))
    }

    fn expect_none(&self, none: &crate::scenario::ExpectNone) -> Result<(), String> {
        if let Some(rpc) = none.rpc {
            let unclaimed = self.node.unclaimed();
            if let Some(found) = unclaimed.iter().find(|exchange| exchange.rpc() == rpc) {
                return Err(format!(
                    "an {rpc:?} the client opened was not accepted: {rpc:?} on connection {}",
                    found.connection()
                ));
            }
        }
        if let Some(stream) = &none.stream {
            let exchange = self.exchange(stream)?;
            if let Some(unread) = exchange.unread().first() {
                return Err(format!(
                    "the client sent on {stream} what the scenario did not read: {}",
                    self.described(&exchange, unread)
                ));
            }
        }
        Ok(())
    }

    async fn accept(&mut self, accept: &crate::scenario::Accept) -> Result<(), String> {
        let exchange = self.waited(self.node.accept(accept.rpc)).await?;
        if let Some(connection) = &accept.connection {
            self.matched(connection, &json!(exchange.connection()))
                .map_err(|reason| format!("the connection: {reason}"))?;
        }
        if let Some(headers) = &accept.headers {
            let actual = json!(exchange.headers());
            self.matched(headers, &actual)
                .map_err(|reason| format!("the headers: {reason}"))?;
        }
        if let Some(request) = &accept.request {
            let incoming = self.waited(exchange.next()).await?;
            let actual = self.decoded(&exchange, &incoming)?;
            self.matched(request, &actual)
                .map_err(|reason| format!("the request: {reason}"))?;
        }
        self.exchanges.insert(accept.id.clone(), exchange);
        Ok(())
    }

    async fn completed(
        &mut self,
        id: &str,
        result: Option<&Value>,
        error: Option<&Value>,
    ) -> Result<(), String> {
        if !self.started.contains_key(id) {
            return Err(format!("no command `{id}` was started"));
        }
        let completion = self
            .waited(self.driver.completion(id))
            .await?
            .map_err(|error| error.to_string())?;
        match (completion, result, error) {
            (Completion::Ok(ok), Some(expected), _) => self
                .matched(expected, &ok)
                .map_err(|reason| format!("the result of the driver: {reason}")),
            (Completion::Ok(_), None, None) => Ok(()),
            (Completion::Ok(ok), None, Some(_)) => Err(format!(
                "the driver answered with a result, an error was expected: {ok}"
            )),
            (Completion::Err(err), _, Some(expected)) => self
                .matched(expected, &err)
                .map_err(|reason| format!("the error of the driver: {reason}")),
            (Completion::Err(err), _, None) => {
                Err(format!("the driver answered with an error: {err}"))
            }
        }
    }

    fn decoded(&self, exchange: &Exchange, incoming: &Incoming) -> Result<Value, String> {
        match incoming {
            Incoming::Message(bytes) => match exchange.rpc().client_type() {
                Some(type_name) => self
                    .messages
                    .to_json(type_name, bytes)
                    .map_err(|error| error.to_string()),
                None => serde_json::from_slice(bytes).map_err(|error| error.to_string()),
            },
            Incoming::Violation(what) => Err(format!("the client broke the protocol: {what}")),
        }
    }

    fn encoded(&self, exchange: &Exchange, frame: &Value) -> Result<Vec<u8>, String> {
        let type_name = exchange
            .rpc()
            .server_type()
            .ok_or_else(|| "the stream takes no message".to_owned())?;
        self.messages
            .to_bytes(type_name, &self.filled(frame)?)
            .map_err(|error| error.to_string())
    }

    fn described(&self, exchange: &Exchange, incoming: &Incoming) -> String {
        match incoming {
            Incoming::Message(_) => self
                .decoded(exchange, incoming)
                .map_or_else(|reason| reason, |json| json.to_string()),
            Incoming::Violation(what) => format!("a violation: {what}"),
        }
    }

    async fn finish(self) -> Result<(), Failure> {
        const LAST: &str = "after the last step";
        self.node.closing();
        let exit = self
            .driver
            .quit()
            .await
            .map_err(|error| Failure::new(format!("{LAST}: {error}")))?;
        self.waited(self.node.until_quiet())
            .await
            .map_err(|reason| {
                Failure::new(format!(
                    "{LAST}: {reason}; {} connections are still open",
                    self.node.counters().live
                ))
            })?;
        if let Some(first) = self.node.unclaimed().first() {
            return Err(Failure::new(format!(
                "{LAST}: the client opened what no step accepted: {:?} on connection {}",
                first.rpc(),
                first.connection()
            )));
        }
        let mut names: Vec<&String> = self.exchanges.keys().collect();
        names.sort();
        for name in names {
            if let Some(exchange) = self.exchanges.get(name)
                && let Some(unread) = exchange.unread().first()
            {
                {
                    return Err(Failure::new(format!(
                        "{LAST}: the client sent what no step read: {name} ({:?}, connection {}) sent {}",
                        exchange.rpc(),
                        exchange.connection(),
                        self.described(exchange, unread)
                    )));
                }
            }
            if let Some(exchange) = self.exchanges.get(name)
                && let Some(end) = exchange.unread_end()
            {
                return Err(Failure::new(format!(
                    "{LAST}: the client ended what no step read: {name} ({:?}, connection {}) {end}",
                    exchange.rpc(),
                    exchange.connection(),
                )));
            }
        }
        if let Some(path) = self.node.strays().first() {
            return Err(Failure::new(format!(
                "{LAST}: the client opened a path the node does not serve: {path}"
            )));
        }
        if let Some(problem) = self.driver.problems().first() {
            return Err(Failure::new(format!(
                "{LAST}: the driver wrote what is no part of the protocol: {problem}"
            )));
        }
        if !exit.success() {
            let stderr = self.driver.stderr_of_an_exited_driver().await;
            return Err(Failure::new(format!(
                "{LAST}: the driver exited with {exit}: {stderr}"
            )));
        }
        Ok(())
    }
}

fn ended(actual: &ClientEnd, wanted: &str) -> Result<(), String> {
    let wanted = EndKind::parse(wanted).ok_or_else(|| format!("`{wanted}` is no end"))?;
    match (actual, wanted) {
        (ClientEnd::HalfClose, EndKind::HalfClose) => Ok(()),
        (
            ClientEnd::Reset {
                reason,
                after_half_close,
            },
            EndKind::Reset(code),
        ) => reset_as_wanted(*reason, *after_half_close, code.as_deref()),
        (ClientEnd::HalfClose | ClientEnd::Reset { .. }, _) => {
            Err(format!("the client ended otherwise: {}", named(actual)))
        }
    }
}

/// A reset the client sent after half-closing is reported as the two acts it was, whatever code the step
/// asked for: a client that ends its request body and then resets has not abandoned the stream outright,
/// and a step that let that pass would be checking nothing.
fn reset_as_wanted(
    reason: Option<Reason>,
    after_half_close: bool,
    code: Option<&str>,
) -> Result<(), String> {
    let actual = reason.map_or_else(|| "none".to_owned(), reason_name);
    if after_half_close {
        return Err(format!("the client half-closed, then reset ({actual})"));
    }
    match code {
        None => Ok(()),
        Some(code) if code == actual => Ok(()),
        Some(code) => Err(format!("the client reset with {actual}, expected {code}")),
    }
}

fn named(end: &ClientEnd) -> String {
    match end {
        ClientEnd::HalfClose => "a half-close".to_owned(),
        ClientEnd::Reset { reason: None, .. } => "a reset".to_owned(),
        ClientEnd::Reset {
            reason: Some(reason),
            ..
        } => format!("a reset ({})", reason_name(*reason)),
    }
}

#[cfg(test)]
#[path = "runner_test.rs"]
mod runner_test;
