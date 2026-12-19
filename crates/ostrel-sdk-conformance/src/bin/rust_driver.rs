//! The driver of the Rust SDK: it speaks the line protocol of `sdks/conformance/PROTOCOL.md` and does with the
//! public API of `ostrel-sdk` what the scenarios tell it to, on a manual clock it fills the time seam with.

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_sdk::backoff::ReconnectBackoff;
use ostrel_sdk::identifiers::{CallId, GroupName, OpId};
use ostrel_sdk::{
    Attachment, Call, CallHandle, CallSnapshot, CallTimeout, CancelReason, Client, Completion,
    Config, Credentials, Endpoint, Failure, ItemSender, ItemStream, MetadataName, ResponseWait,
    StatusRead, StreamEnded, UserToken,
};
use ostrel_sdk_conformance::manual_clock::ManualClock;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

type Reply = Result<Value, Value>;

struct Driver {
    clock: ManualClock,
    draw: Arc<AtomicU64>,
    client: Mutex<Option<Client>>,
    handles: AsyncMutex<HashMap<String, CallHandle>>,
    senders: AsyncMutex<HashMap<String, ItemSender>>,
    streams: AsyncMutex<HashMap<String, ItemStream>>,
    responses: AsyncMutex<HashMap<String, ResponseWait>>,
}

fn failure(kind: &str, message: impl std::fmt::Display) -> Value {
    json!({"kind": kind, "message": message.to_string()})
}

fn upper_snake(camel: &str) -> String {
    let mut name = String::new();
    for (index, letter) in camel.chars().enumerate() {
        if letter.is_uppercase() && index > 0 {
            name.push('_');
        }
        name.push(letter.to_ascii_uppercase());
    }
    name
}

fn named(debug: &dyn std::fmt::Debug) -> String {
    upper_snake(&format!("{debug:?}"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn describe_failure(failure: &Failure) -> Value {
    json!({
        "code": named(&failure.code()),
        "executed": named(&failure.executed()),
        "reject_reason": named(&failure.reject_reason()),
        "detail": failure.detail(),
        "detail_code": failure.detail_code(),
        "attempts": failure.attempts(),
        "retry_after_ms": failure.retry_after().map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)),
    })
}

fn describe_completion(completion: &Completion) -> Value {
    match completion {
        Completion::Response(bytes) => json!({"response": text(bytes)}),
        Completion::Declared(declared) => json!({"declared": {
            "type": declared.type_name(),
            "payload": text(declared.payload()),
            "retryable": declared.is_retryable(),
            "message": declared.message(),
            "executed": named(&declared.executed()),
        }}),
        Completion::Failed(failed) => json!({"failed": describe_failure(failed)}),
    }
}

fn describe_ended(ended: &StreamEnded) -> Value {
    match ended {
        StreamEnded::Declared(declared) => json!({"declared": {
            "type": declared.type_name(),
            "payload": text(declared.payload()),
            "retryable": declared.is_retryable(),
            "message": declared.message(),
            "executed": named(&declared.executed()),
        }}),
        StreamEnded::Failed(failed) => json!({"failed": describe_failure(failed)}),
        _ => json!({"unknown": "an ending this driver does not know"}),
    }
}

fn describe_snapshot(snapshot: &CallSnapshot) -> Value {
    json!({
        "call_id": snapshot.call_id().to_string(),
        "op": snapshot.op().to_string(),
        "state": named(&snapshot.state()),
        "cancel_requested": snapshot.cancel_requested(),
        "completion": snapshot.completion().map(describe_completion),
    })
}

fn string_of<'a>(command: &'a Value, name: &str) -> Result<&'a str, Value> {
    command
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| failure("argument", format!("`{name}` is a required string")))
}

fn milliseconds(command: &Value, name: &str) -> Result<Option<Duration>, Value> {
    match command.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(|millis| Some(Duration::from_millis(millis)))
            .ok_or_else(|| failure("argument", format!("`{name}` is a number of milliseconds"))),
    }
}

fn call_of(command: &Value) -> Result<Call, Value> {
    let op: OpId = string_of(command, "op")?
        .parse()
        .map_err(|error| failure("argument", format!("op: {error}")))?;
    let payload = command
        .get("payload")
        .and_then(Value::as_str)
        .unwrap_or("")
        .as_bytes()
        .to_vec();
    let mut call = if command.get("opening") == Some(&Value::Bool(true)) {
        Call::opening(op)
    } else {
        Call::of(op, payload)
    };
    if let Some(item) = command.get("first_item").and_then(Value::as_str) {
        call = call.first_item(item.as_bytes().to_vec());
    }
    if let Some(timeout) = milliseconds(command, "timeout_ms")? {
        let timeout = CallTimeout::try_from(timeout)
            .map_err(|error| failure("argument", format!("timeout_ms: {error}")))?;
        call = call.timeout(timeout);
    }
    if let Some(key) = command.get("key").and_then(Value::as_str) {
        call = call.idempotency_key(key.to_owned());
    }
    match command.get("dedup").and_then(Value::as_str) {
        Some("header") => call = call.deduplicating_on_its_key(),
        Some("generated") => call = call.generating_a_missing_key(),
        Some("request") => call = call.keyed_by_its_request(),
        Some(other) => return Err(failure("argument", format!("dedup `{other}` is no mode"))),
        None => {}
    }
    if let Some(user) = command.get("user_token").and_then(Value::as_str) {
        let user: UserToken = user
            .parse()
            .map_err(|error| failure("argument", format!("user_token: {error}")))?;
        call = call.on_behalf_of(user);
    }
    if let Some(group) = command.get("target_group").and_then(Value::as_str) {
        let group: GroupName = group
            .parse()
            .map_err(|error| failure("argument", format!("target_group: {error}")))?;
        call = call.target_group(group);
    }
    if let Some(metadata) = command.get("metadata").and_then(Value::as_object) {
        for (name, value) in metadata {
            let name: MetadataName = name
                .parse()
                .map_err(|error| failure("argument", format!("metadata: {error}")))?;
            call = call.metadata(name, value.as_str().unwrap_or("").to_owned());
        }
    }
    if let Some(type_name) = command.get("request_type").and_then(Value::as_str) {
        call = call.request_type(type_name.to_owned());
    }
    Ok(call)
}

fn reason_of(command: &Value) -> Result<CancelReason, Value> {
    command
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
        .try_into()
        .map_err(|error| failure("argument", format!("reason: {error}")))
}

fn call_id_of(command: &Value) -> Result<CallId, Value> {
    string_of(command, "call_id")?
        .parse()
        .map_err(|error| failure("argument", format!("call_id: {error}")))
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Driver {
    fn client(&self) -> Result<Client, Value> {
        locked(&self.client)
            .clone()
            .ok_or_else(|| failure("not_connected", "no `connect` command ran"))
    }

    async fn run(&self, name: &str, command: &Value) -> Reply {
        match name {
            "connect" => self.connect(command).await,
            "advance" => {
                let by = milliseconds(command, "ms")?
                    .ok_or_else(|| failure("argument", "`ms` is required"))?;
                self.clock.advance(by);
                Ok(
                    json!({"now_ms": u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)}),
                )
            }
            "asleep" => {
                let wait = string_of(command, "wait")?;
                let count = command.get("count").and_then(Value::as_u64).unwrap_or(1);
                self.clock.settled(wait, count).await;
                let waits = self.clock.waits();
                Ok(json!({
                    "asleep": waits.asleep.get(wait).copied().unwrap_or(0),
                    "ended": waits.ended.get(wait).copied().unwrap_or(0),
                }))
            }
            "waits" => {
                let waits = self.clock.waits();
                Ok(json!({"asleep": waits.asleep, "began": waits.began, "ended": waits.ended}))
            }
            "jitter" => {
                let draw = command
                    .get("draw")
                    .and_then(Value::as_f64)
                    .filter(|draw| (0.0..1.0).contains(draw))
                    .ok_or_else(|| failure("argument", "`draw` is a number in [0, 1)"))?;
                self.draw.store(draw.to_bits(), Ordering::SeqCst);
                Ok(json!({"draw": draw}))
            }
            "call" | "start" | "attach" | "result" | "cancel" | "detach" | "cancel_call"
            | "cancel_by_key" | "status" => self.calls(name, command).await,
            "open_stream" | "send_item" | "close_sender" | "drop_sender" | "next_item"
            | "stream_response" => self.streams(name, command).await,
            other => Err(failure("unknown_command", other)),
        }
    }

    async fn calls(&self, name: &str, command: &Value) -> Reply {
        match name {
            "call" => {
                let completion = self.client()?.call(call_of(command)?).await;
                Ok(json!({"completion": describe_completion(&completion)}))
            }
            "start" => self.start(command).await,
            "attach" => self.attach(command).await,
            "result" => {
                let handle = self.take_handle(command).await?;
                if command.get("progress") == Some(&Value::Bool(true)) {
                    let mut reports = Vec::new();
                    let completion = handle
                        .result_reporting(|report| {
                            reports.push(json!({"percent": report.percent(), "message": report.message()}));
                        })
                        .await;
                    return Ok(json!({"completion": describe_completion(&completion), "progress": reports}));
                }
                Ok(json!({"completion": describe_completion(&handle.result().await)}))
            }
            "cancel" => {
                let name = string_of(command, "handle")?;
                let handle = self
                    .handles
                    .lock()
                    .await
                    .remove(name)
                    .ok_or_else(|| failure("argument", "no such handle"))?;
                let cancelled = handle
                    .cancel_because(command.get("reason").and_then(Value::as_str).unwrap_or(""))
                    .await;
                self.handles.lock().await.insert(name.to_owned(), handle);
                let snapshot = cancelled.map_err(|error| failure("cancel", error))?;
                Ok(json!({"snapshot": describe_snapshot(&snapshot)}))
            }
            "detach" => {
                self.take_handle(command).await?.detach().await;
                Ok(json!({"detached": true}))
            }
            "cancel_call" => {
                let snapshot = self
                    .client()?
                    .cancel(call_id_of(command)?, reason_of(command)?)
                    .await
                    .map_err(|error| failure("rpc", error))?;
                Ok(json!({"snapshot": describe_snapshot(&snapshot)}))
            }
            "cancel_by_key" => {
                let op: OpId = string_of(command, "op")?
                    .parse()
                    .map_err(|error| failure("argument", format!("op: {error}")))?;
                let snapshot = self
                    .client()?
                    .cancel_by_key(
                        op,
                        string_of(command, "key")?.to_owned(),
                        reason_of(command)?,
                    )
                    .await
                    .map_err(|error| failure("rpc", error))?;
                Ok(json!({"snapshot": describe_snapshot(&snapshot)}))
            }
            "status" => {
                let read = if command.get("with_result") == Some(&Value::Bool(true)) {
                    StatusRead::WithResult
                } else {
                    StatusRead::StateOnly
                };
                let snapshot = self
                    .client()?
                    .call_status(call_id_of(command)?, read)
                    .await
                    .map_err(|error| failure("rpc", error))?;
                Ok(json!({"snapshot": describe_snapshot(&snapshot)}))
            }
            other => Err(failure("unknown_command", other)),
        }
    }

    async fn streams(&self, name: &str, command: &Value) -> Reply {
        match name {
            "open_stream" => self.open_stream(command).await,
            "send_item" => {
                let mut senders = self.senders.lock().await;
                let sender = senders
                    .get_mut(string_of(command, "stream")?)
                    .ok_or_else(|| failure("argument", "no such sender"))?;
                sender
                    .send(string_of(command, "item")?.as_bytes().to_vec())
                    .await
                    .map_err(|error| failure("send", error))?;
                Ok(json!({"sent": true}))
            }
            "close_sender" => {
                let mut senders = self.senders.lock().await;
                let sender = senders
                    .get_mut(string_of(command, "stream")?)
                    .ok_or_else(|| failure("argument", "no such sender"))?;
                sender.close().map_err(|error| failure("send", error))?;
                Ok(json!({"closed": true}))
            }
            "drop_sender" => {
                self.senders
                    .lock()
                    .await
                    .remove(string_of(command, "stream")?);
                Ok(json!({"dropped": true}))
            }
            "next_item" => {
                let mut streams = self.streams.lock().await;
                let stream = streams
                    .get_mut(string_of(command, "stream")?)
                    .ok_or_else(|| failure("argument", "no such stream"))?;
                Ok(match stream.next().await {
                    Some(Ok(item)) => json!({"item": text(&item)}),
                    Some(Err(ended)) => json!({"ended": describe_ended(&ended)}),
                    None => json!({"ended": null}),
                })
            }
            "stream_response" => {
                let wait = self
                    .responses
                    .lock()
                    .await
                    .remove(string_of(command, "stream")?)
                    .ok_or_else(|| failure("argument", "no such response"))?;
                Ok(json!({"completion": describe_completion(&wait.await)}))
            }
            other => Err(failure("unknown_command", other)),
        }
    }

    async fn take_handle(&self, command: &Value) -> Result<CallHandle, Value> {
        self.handles
            .lock()
            .await
            .remove(string_of(command, "handle")?)
            .ok_or_else(|| failure("argument", "no such handle"))
    }

    async fn connect(&self, command: &Value) -> Reply {
        let config = match command.get("assertion").and_then(Value::as_str) {
            Some(assertion) => {
                let file =
                    std::env::temp_dir().join(format!("ostrel-conformance-{}", std::process::id()));
                std::fs::write(&file, assertion).map_err(|error| failure("connect", error))?;
                let endpoint: Endpoint = std::env::var("OSTREL_ENDPOINT")
                    .map_err(|error| failure("connect", error))?
                    .parse()
                    .map_err(|error| failure("connect", format!("{error}")))?;
                let token: Endpoint = std::env::var("OSTREL_TOKEN_ENDPOINT")
                    .map_err(|error| failure("connect", error))?
                    .parse()
                    .map_err(|error| failure("connect", format!("{error}")))?;
                let client_id = command
                    .get("client_id")
                    .and_then(Value::as_str)
                    .map(str::parse)
                    .transpose()
                    .map_err(|error| failure("connect", format!("{error}")))?;
                Config::new(
                    endpoint,
                    Credentials::Federation {
                        assertion_file: file,
                        client_id,
                    },
                )
                .with_token_endpoint(token)
            }
            None => Config::from_env().map_err(|error| failure("config", error))?,
        };
        let draw = Arc::clone(&self.draw);
        let backoff = ReconnectBackoff::drawn_by(Arc::new(move |window| {
            window.mul_f64(f64::from_bits(draw.load(Ordering::SeqCst)))
        }));
        let client = Client::connect_with_backoff(&config, self.clock.time(), backoff)
            .await
            .map_err(|error| failure("connect", error))?;
        *locked(&self.client) = Some(client);
        Ok(json!({"connected": true}))
    }

    async fn start(&self, command: &Value) -> Reply {
        let attachment = self
            .client()?
            .start(call_of(command)?)
            .await
            .map_err(|failed| describe_failure(&failed))?;
        self.attached(command, attachment).await
    }

    async fn attach(&self, command: &Value) -> Reply {
        let call_id = call_id_of(command)?;
        let timeout = milliseconds(command, "timeout_ms")?
            .map(CallTimeout::try_from)
            .transpose()
            .map_err(|error| failure("argument", format!("timeout_ms: {error}")))?;
        let client = self.client()?;
        let attachment = match command.get("expecting").and_then(Value::as_str) {
            Some(op) => {
                let op: OpId = op
                    .parse()
                    .map_err(|error| failure("argument", format!("expecting: {error}")))?;
                client.attach_expecting(&op, call_id, timeout).await
            }
            None => client.attach(call_id, timeout).await,
        }
        .map_err(|failed| describe_failure(&failed))?;
        self.attached(command, attachment).await
    }

    async fn attached(&self, command: &Value, attachment: Attachment) -> Reply {
        match attachment {
            Attachment::Running(handle) => {
                let report = json!({"started": {
                    "call_id": handle.call_id().to_string(),
                    "attached": handle.attached(),
                    "deprecated": handle.is_deprecated(),
                }});
                let name = string_of(command, "handle")?.to_owned();
                self.handles.lock().await.insert(name, handle);
                Ok(report)
            }
            Attachment::Ended(completion) => Ok(json!({"ended": describe_completion(&completion)})),
        }
    }

    async fn open_stream(&self, command: &Value) -> Reply {
        let name = string_of(command, "stream")?.to_owned();
        let client = self.client()?;
        let call = call_of(command)?;
        match string_of(command, "pattern")? {
            "request_stream" => {
                let stream = client
                    .request_stream(call)
                    .await
                    .map_err(|failed| describe_failure(&failed))?;
                let call_id = stream.call_id().to_string();
                self.streams.lock().await.insert(name, stream);
                Ok(json!({"opened": {"call_id": call_id}}))
            }
            "stream_request" => {
                let (sender, response) = client
                    .stream_request(call)
                    .await
                    .map_err(|failed| describe_failure(&failed))?;
                let call_id = sender.call_id().to_string();
                self.senders.lock().await.insert(name.clone(), sender);
                self.responses.lock().await.insert(name, response);
                Ok(json!({"opened": {"call_id": call_id}}))
            }
            "channel" => {
                let (sender, stream) = client
                    .channel(call)
                    .await
                    .map_err(|failed| describe_failure(&failed))?;
                let call_id = sender.call_id().to_string();
                self.senders.lock().await.insert(name.clone(), sender);
                self.streams.lock().await.insert(name, stream);
                Ok(json!({"opened": {"call_id": call_id}}))
            }
            other => Err(failure("argument", format!("pattern `{other}` is none"))),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    tokio::task::LocalSet::new().run_until(serve()).await
}

async fn serve() -> ExitCode {
    let driver = Arc::new(Driver {
        clock: ManualClock::new(),
        draw: Arc::new(AtomicU64::new(0.0_f64.to_bits())),
        client: Mutex::new(None),
        handles: AsyncMutex::default(),
        senders: AsyncMutex::default(),
        streams: AsyncMutex::default(),
        responses: AsyncMutex::default(),
    });
    let (lines, mut written) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = written.recv().await {
            if stdout
                .write_all(format!("{line}\n").as_bytes())
                .await
                .is_err()
                || stdout.flush().await.is_err()
            {
                return;
            }
        }
    });
    drop(lines.send(
        json!({"ready": true, "sdk": format!("{}/{}", ostrel_sdk::SDK_NAME, ostrel_sdk::SDK_VERSION)})
            .to_string(),
    ));
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = input.next_line().await {
        let Ok(command) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = command.get("id").cloned().unwrap_or(Value::Null);
        let name = command
            .get("cmd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if name == "quit" {
            drop(lines.send(json!({"id": id, "ok": null}).to_string()));
            drop(lines);
            drop(writer.await);
            return ExitCode::SUCCESS;
        }
        let lines = lines.clone();
        let driver = Arc::clone(&driver);
        tokio::task::spawn_local(async move {
            let line = match driver.run(&name, &command).await {
                Ok(ok) => json!({"id": id, "ok": ok}),
                Err(err) => json!({"id": id, "err": err}),
            };
            drop(lines.send(line.to_string()));
        });
    }
    ExitCode::SUCCESS
}
