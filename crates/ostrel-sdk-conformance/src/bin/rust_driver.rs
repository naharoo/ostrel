//! The driver of the Rust SDK: it speaks the line protocol of `sdks/conformance/PROTOCOL.md` and does with the
//! public API of `ostrel-sdk` what the scenarios tell it to, on a manual clock it fills the time seam with.

use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use opentelemetry::baggage::BaggageExt as _;
use opentelemetry::trace::{
    FutureExt as _, SpanContext, SpanId, TraceContextExt as _, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{Context, KeyValue};
use ostrel_contract_fixtures::example_contract::{CONTENT_HASH, DESCRIPTOR_SET};
use ostrel_sdk::backoff::ReconnectBackoff;
use ostrel_sdk::identifiers::{CallId, GroupName, OpId};
use ostrel_sdk::{
    Attachment, BranchResult, BroadcastAttachment, Call, CallHandle, CallSnapshot, CallTimeout,
    CancelError, CancelReason, Client, Collected, Completion, Config, Credentials, Endpoint,
    Failure, ItemSender, ItemStream, MetadataName, ResponseWait, StatusRead, StreamEnded,
    UserToken,
};
use ostrel_sdk::{
    Cancelled, Ctx, DeclaredReply, Handled, Handler, HandlerFuture, Handlers, IncomingError,
    RawIncoming, RawSender, Ready,
};
use ostrel_sdk_conformance::deprecation_warnings::DeprecationWarnings;
use ostrel_sdk_conformance::manual_clock::ManualClock;
use ostrel_sdk_conformance::vocabulary::unknown_argument;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot};

type Reply = Result<Value, Value>;

struct Driver {
    clock: ManualClock,
    draw: Arc<AtomicU64>,
    client: Mutex<Option<Client>>,
    assertions: Mutex<Option<tempfile::TempDir>>,
    handles: AsyncMutex<HashMap<String, CallHandle>>,
    broadcasts: AsyncMutex<HashMap<String, BroadcastAttachment>>,
    senders: AsyncMutex<HashMap<String, ItemSender>>,
    streams: AsyncMutex<HashMap<String, ItemStream>>,
    responses: AsyncMutex<HashMap<String, ResponseWait>>,
    shared: Arc<Observed>,
    serving: AsyncMutex<HashMap<String, Serving>>,
    warnings: DeprecationWarnings,
}

struct Serving {
    ready: Option<Ready>,
    shutdown: Option<oneshot::Sender<()>>,
    ended: Option<tokio::task::JoinHandle<Result<(), ostrel_sdk::ServeError>>>,
}

/// What the handlers of the driver saw and the gates they wait at, which the scenarios read and release.
#[derive(Default)]
struct Observed {
    reports: Mutex<Vec<Value>>,
    changed: Notify,
    released: Mutex<Vec<String>>,
}

impl Observed {
    fn report(&self, report: Value) {
        locked(&self.reports).push(report);
        self.changed.notify_waiters();
    }

    fn release(&self, gate: &str) {
        locked(&self.released).push(gate.to_owned());
        self.changed.notify_waiters();
    }

    async fn passed(&self, gate: &str) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if locked(&self.released)
                .iter()
                .any(|released| released == gate)
            {
                return;
            }
            changed.await;
        }
    }

    async fn until_reports(&self, count: usize) -> Vec<Value> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let reports = locked(&self.reports);
                if reports.len() >= count {
                    return reports.clone();
                }
            }
            changed.await;
        }
    }
}

fn identity_of(identity: &ostrel_sdk::Identity) -> Value {
    let attributes: serde_json::Map<String, Value> =
        identity
            .attributes()
            .map_or_else(serde_json::Map::new, |attributes| {
                attributes
                    .iter()
                    .map(|(name, value)| (name.to_owned(), attribute_of(value)))
                    .collect()
            });
    json!({"id": identity.id(), "labels": identity.labels(), "attributes": attributes})
}

fn attribute_of(value: &ostrel_sdk::AttributeValue) -> Value {
    if let Some(flag) = value.as_bool() {
        json!({"type": "bool", "value": flag})
    } else if let Some(number) = value.as_int() {
        json!({"type": "int", "value": number.to_string()})
    } else if let Some(text) = value.as_str() {
        json!({"type": "string", "value": text})
    } else {
        json!({"type": "string_list", "value": value.as_string_list()})
    }
}

fn trace_seen() -> Value {
    let context = Context::current();
    let span = context.span();
    let span_context = span.span_context();
    let baggage: std::collections::BTreeMap<String, String> = context
        .baggage()
        .iter()
        .map(|(key, (value, _metadata))| (key.to_string(), value.to_string()))
        .collect();
    json!({
        "trace_id": span_context.is_valid().then(|| span_context.trace_id().to_string()),
        "baggage": baggage,
    })
}

fn why_stopped(cancelled: &Cancelled) -> Value {
    match cancelled {
        Cancelled::Requested { reason } => json!({"why": "requested", "reason": reason}),
        Cancelled::DeadlinePassed => json!({"why": "deadline_passed"}),
        Cancelled::Gone => json!({"why": "gone"}),
        Cancelled::DrainTimeout => json!({"why": "drain_timeout"}),
        Cancelled::StreamEnded { code, detail_code } => {
            json!({"why": "stream_ended", "code": named(code), "detail_code": detail_code})
        }
        Cancelled::SessionLost => json!({"why": "session_lost"}),
        _ => json!({"why": "unknown"}),
    }
}

fn stopped(observed: &Observed, ctx: &Ctx, cancelled: &Cancelled) {
    let mut report = serde_json::Map::new();
    report.insert("call_id".to_owned(), json!(ctx.call_id().to_string()));
    if let Value::Object(why) = why_stopped(cancelled) {
        report.extend(why);
    }
    observed.report(json!({"cancelled": report}));
}

#[expect(
    clippy::panic,
    reason = "a handler that panics is what a scenario provokes"
)]
async fn scripted(observed: Arc<Observed>, ctx: Ctx, request: Vec<u8>) -> Handled {
    let text = String::from_utf8_lossy(&request).into_owned();
    observed.report(json!({
        "started": {
            "call_id": ctx.call_id().to_string(),
            "attempt": ctx.attempt().to_string(),
            "key": ctx.idempotency_key(),
            "request": text,
            "request_type": ctx.request_type(),
            "response_type": ctx.response_type(),
            "declared_errors": ctx.declared_errors(),
            "tenant": ctx.tenant(),
            "client": identity_of(ctx.client()),
            "user": ctx.user().map(identity_of),
            "metadata": ctx.metadata(),
            "forwarded_token": ctx.forwarded_token().map(ostrel_sdk::ForwardedToken::expose),
            "trace": trace_seen(),
        }
    }));
    let mut parts = text.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("gate"), Some(name), _) => {
            tokio::select! {
                () = observed.passed(name) => Handled::Response(format!("released:{name}").into_bytes()),
                cancelled = ctx.cancelled() => {
                    stopped(&observed, &ctx, &cancelled);
                    Handled::Cancelled
                }
            }
        }
        (Some("cancel"), _, _) => {
            let cancelled = ctx.cancelled().await;
            stopped(&observed, &ctx, &cancelled);
            Handled::Cancelled
        }
        (Some("cancelled_now"), _, _) => Handled::Cancelled,
        (Some("reporting"), Some(percent), Some(name)) => {
            ctx.progress(percent.parse().ok(), "working");
            tokio::select! {
                () = observed.passed(name) => Handled::Response(format!("released:{name}").into_bytes()),
                cancelled = ctx.cancelled() => {
                    stopped(&observed, &ctx, &cancelled);
                    Handled::Cancelled
                }
            }
        }
        (Some("app_error"), Some(type_name), payload) => Handled::Declared(
            DeclaredReply::new(type_name, payload.unwrap_or("").as_bytes().to_vec()).retryable(),
        ),
        (Some("fail"), _, _) => Handled::Undeclared {
            description: "the secret the handler knew".to_owned(),
        },
        (Some("progress"), Some(percent), message) => {
            ctx.progress(percent.parse().ok(), message.unwrap_or(""));
            Handled::Response(b"progressed".to_vec())
        }
        (Some("panic"), _, _) => panic!("the secret the handler knew"),
        _ => Handled::Response(text.into_bytes()),
    }
}

fn handlers_of(observed: &Arc<Observed>, ops: &[String]) -> Result<Handlers, Value> {
    let mut handlers = Vec::new();
    for name in ops {
        let op: OpId = name
            .parse()
            .map_err(|error| failure("argument", format!("op {name}: {error}")))?;
        let observed = Arc::clone(observed);
        let handler = match name.as_str() {
            "acme.orders.v1.Feed/Watch" => {
                Handler::for_request_stream(op, move |ctx, request, sender| {
                    streaming_out(Arc::clone(&observed), ctx, request, sender)
                })
            }
            "acme.orders.v1.Feed/Sync" => Handler::for_stream_request(op, move |ctx, incoming| {
                streaming_in(Arc::clone(&observed), ctx, incoming)
            }),
            "acme.orders.v1.Feed/Chat" => Handler::for_channel(op, move |ctx, incoming, sender| {
                streaming_both(Arc::clone(&observed), ctx, incoming, sender)
            }),
            _ => Handler::for_op(op, move |ctx, request| -> HandlerFuture {
                Box::pin(scripted(Arc::clone(&observed), ctx, request))
            }),
        };
        handlers.push(handler);
    }
    Handlers::new(DESCRIPTOR_SET, CONTENT_HASH, handlers)
        .map_err(|error| failure("handlers", error))
}

fn incoming_failed(observed: &Observed, error: &IncomingError) {
    observed.report(match error {
        IncomingError::Stopped(cancelled) => json!({"incoming_stopped": why_stopped(cancelled)}),
        other @ (IncomingError::Undecodable(_)
        | IncomingError::OutOfOrder { .. }
        | IncomingError::ItemAfterHalfClose
        | _) => json!({"incoming_failed": other.to_string()}),
    });
}

fn streaming_out(
    observed: Arc<Observed>,
    ctx: Ctx,
    request: Vec<u8>,
    sender: RawSender,
) -> HandlerFuture {
    Box::pin(async move {
        observed.report(
            json!({"started": {"call_id": ctx.call_id().to_string(), "request": text(&request)}}),
        );
        for item in text(&request).split(',').filter(|item| !item.is_empty()) {
            if let Err(error) = sender.send(item.as_bytes().to_vec()).await {
                observed.report(json!({"send_failed": error.to_string()}));
                return Handled::Cancelled;
            }
        }
        Handled::Response(Vec::new())
    })
}

fn streaming_in(observed: Arc<Observed>, ctx: Ctx, mut incoming: RawIncoming) -> HandlerFuture {
    Box::pin(async move {
        observed.report(json!({"started": {"call_id": ctx.call_id().to_string()}}));
        let mut items = Vec::new();
        while let Some(item) = incoming.next().await {
            match item {
                Ok(item) => items.push(text(&item)),
                Err(error) => {
                    incoming_failed(&observed, &error);
                    return Handled::Cancelled;
                }
            }
        }
        observed.report(json!({"items": items}));
        Handled::Response(items.join(",").into_bytes())
    })
}

fn streaming_both(
    observed: Arc<Observed>,
    ctx: Ctx,
    mut incoming: RawIncoming,
    sender: RawSender,
) -> HandlerFuture {
    Box::pin(async move {
        observed.report(json!({"started": {"call_id": ctx.call_id().to_string()}}));
        if let Err(error) = sender.send(b"hi".to_vec()).await {
            observed.report(json!({"send_failed": error.to_string()}));
            return Handled::Cancelled;
        }
        while let Some(item) = incoming.next().await {
            if let Err(error) = item {
                incoming_failed(&observed, &error);
                return Handled::Cancelled;
            }
        }
        Handled::Response(Vec::new())
    })
}

fn failure(kind: &str, message: impl std::fmt::Display) -> Value {
    json!({"kind": kind, "message": message.to_string()})
}

fn serve_failure(error: &ostrel_sdk::ServeError) -> Value {
    let mut body = failure("serve", error);
    if let (
        ostrel_sdk::ServeError::RegistrationRefused { reason, .. }
        | ostrel_sdk::ServeError::OneRegistrationRefused { reason, .. },
        Some(fields),
    ) = (error, body.as_object_mut())
    {
        fields.insert("reject_reason".to_owned(), json!(named(reason)));
    }
    body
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

fn describe_branch(branch: &BranchResult) -> Value {
    json!({"group": branch.group(), "completion": describe_completion(branch.completion())})
}

fn describe_collected(collected: &Collected) -> Value {
    json!({"collected": {
        "outcome": describe_completion(collected.outcome()),
        "branches": collected.branches().iter().map(describe_branch).collect::<Vec<_>>(),
    }})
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

/// The context a command runs in: the remote span and the baggage a scenario gives, as an application that
/// received a request would hold them.
fn context_of(trace: &Value) -> Result<Context, Value> {
    let mut context = Context::new();
    if let Some(traceparent) = trace.get("traceparent").and_then(Value::as_str) {
        let fields: Vec<&str> = traceparent.split('-').collect();
        let [_version, trace_id, span_id, flags] = fields.as_slice() else {
            return Err(failure("argument", "traceparent has four fields"));
        };
        let invalid = |what: &str| failure("argument", format!("traceparent {what} is no hex"));
        let flags = u8::from_str_radix(flags, 16).map_err(|_error| invalid("flags"))?;
        let state = match trace.get("tracestate").and_then(Value::as_str) {
            Some(state) => state
                .parse::<TraceState>()
                .map_err(|_error| failure("argument", "tracestate is not valid"))?,
            None => TraceState::default(),
        };
        context = context.with_remote_span_context(SpanContext::new(
            TraceId::from_hex(trace_id).map_err(|_error| invalid("trace id"))?,
            SpanId::from_hex(span_id).map_err(|_error| invalid("span id"))?,
            TraceFlags::new(flags),
            true,
            state,
        ));
    }
    if let Some(baggage) = trace.get("baggage").and_then(Value::as_str) {
        let members: Vec<KeyValue> = baggage
            .split(',')
            .filter_map(|member| member.split_once('='))
            .map(|(key, value)| {
                KeyValue::new(
                    key.to_owned(),
                    percent_encoding::percent_decode_str(value)
                        .decode_utf8_lossy()
                        .into_owned(),
                )
            })
            .collect();
        context = context.with_baggage(members);
    }
    Ok(context)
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
        if let Some(refusal) = unknown_argument(name, command) {
            return Err(failure("argument", refusal));
        }
        match command.get("trace") {
            Some(trace) => {
                let context = context_of(trace)?;
                self.dispatch(name, command).with_context(context).await
            }
            None => self.dispatch(name, command).await,
        }
    }

    async fn dispatch(&self, name: &str, command: &Value) -> Reply {
        match name {
            "connect" => self.connect(command).await,
            "advance" => {
                let by = milliseconds(command, "ms")?
                    .ok_or_else(|| failure("argument", "`ms` is required"))?;
                self.clock.advance(by).ran().await;
                Ok(
                    json!({"now_ms": u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)}),
                )
            }
            "asleep" => {
                let wait = string_of(command, "wait")?;
                match (command.get("count"), command.get("began")) {
                    (Some(_), Some(_)) => {
                        return Err(failure("argument", "`count` and `began` are alternatives"));
                    }
                    (None, Some(began)) => {
                        let began = began.as_u64().filter(|began| *began > 0).ok_or_else(|| {
                            failure("argument", "`began` is a positive whole number")
                        })?;
                        self.clock.begun(wait, began).await;
                    }
                    (count, None) => {
                        let count = count.and_then(Value::as_u64).unwrap_or(1);
                        self.clock.settled(wait, count).await;
                    }
                }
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
            "start_broadcast" | "attach_broadcast" | "next_branch" | "collect_broadcast" => {
                self.broadcasting(name, command).await
            }
            "open_stream" | "send_item" | "close_sender" | "drop_sender" | "next_item"
            | "stream_response" | "cancel_stream" => self.streams(name, command).await,
            "serve" | "ready" | "shutdown" | "release" | "reports" | "served" => {
                self.responding(name, command).await
            }
            "warned" => Ok(json!({"deprecated": self.warnings.count()})),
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
                            reports.push(
                                json!({"percent": report.percent(), "message": report.message()}),
                            );
                        })
                        .await;
                    return Ok(
                        json!({"completion": describe_completion(&completion), "progress": reports}),
                    );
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
                let snapshot = cancelled.map_err(|error| {
                    if let CancelError::InvalidReason(refused) = error {
                        failure("argument", refused)
                    } else {
                        failure("rpc", error)
                    }
                })?;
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

    async fn broadcasting(&self, name: &str, command: &Value) -> Reply {
        let handle = string_of(command, "handle");
        match name {
            "start_broadcast" => {
                let started = self
                    .client()?
                    .start_broadcast(call_of(command)?)
                    .await
                    .map_err(|failed| describe_failure(&failed))?;
                let call_id = started.call_id().to_string();
                self.broadcasts.lock().await.insert(
                    handle?.to_owned(),
                    BroadcastAttachment::Running(Box::new(started)),
                );
                Ok(json!({"started": {"call_id": call_id}}))
            }
            "attach_broadcast" => {
                let attached = self
                    .client()?
                    .attach_broadcast(call_id_of(command)?, None)
                    .await
                    .map_err(|failed| describe_failure(&failed))?;
                let call_id = match &attached {
                    BroadcastAttachment::Running(running) => Some(running.call_id().to_string()),
                    BroadcastAttachment::Ended(_ended) => None,
                };
                self.broadcasts
                    .lock()
                    .await
                    .insert(handle?.to_owned(), attached);
                Ok(json!({"started": {"call_id": call_id}}))
            }
            "next_branch" => {
                let mut broadcasts = self.broadcasts.lock().await;
                let Some(BroadcastAttachment::Running(running)) = broadcasts.get_mut(handle?)
                else {
                    return Ok(json!({"branch": null}));
                };
                Ok(match running.next_branch().await {
                    Some(branch) => json!({"branch": describe_branch(&branch)}),
                    None => json!({"branch": null}),
                })
            }
            _ => {
                let attached = self
                    .broadcasts
                    .lock()
                    .await
                    .remove(handle?)
                    .ok_or_else(|| failure("argument", "no such broadcast"))?;
                let collected = match attached {
                    BroadcastAttachment::Running(running) => running.collect().await,
                    BroadcastAttachment::Ended(collected) => collected,
                };
                Ok(describe_collected(&collected))
            }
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
            "cancel_stream" => {
                let stream = string_of(command, "stream")?;
                let reason = reason_of(command)?;
                let cancelled = if let Some(items) = self.streams.lock().await.get(stream) {
                    items.cancel(reason).await
                } else if let Some(response) = self.responses.lock().await.get(stream) {
                    response.cancel(reason).await
                } else {
                    return Err(failure("argument", "no such stream"));
                };
                let snapshot = cancelled.map_err(|error| failure("rpc", error))?;
                Ok(json!({"snapshot": describe_snapshot(&snapshot)}))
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

    async fn serve(&self, command: &Value) -> Reply {
        let ops: Vec<String> =
            command
                .get("ops")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |ops| {
                    ops.iter()
                        .filter_map(|op| op.as_str().map(str::to_owned))
                        .collect()
                });
        let handlers = handlers_of(&self.shared, &ops)?;
        let mut serve = self.client()?.serve(handlers);
        if let Some(group) = command.get("group").and_then(Value::as_str) {
            serve = serve.group(group);
        }
        if let Some(capacity) = command.get("capacity").and_then(Value::as_u64) {
            serve = serve.capacity(u32::try_from(capacity).unwrap_or(u32::MAX));
        }
        if let Some(timeout) = milliseconds(command, "drain_timeout_ms")? {
            serve = serve.drain_timeout(timeout);
        }
        if let Some(labels) = command.get("labels").and_then(Value::as_object) {
            for (label, value) in labels {
                serve = serve.label(label, value.as_str().unwrap_or(""));
            }
        }
        for also in command
            .get("and")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
        {
            let ops: Vec<String> =
                also.get("ops")
                    .and_then(Value::as_array)
                    .map_or_else(Vec::new, |ops| {
                        ops.iter()
                            .filter_map(|op| op.as_str().map(str::to_owned))
                            .collect()
                    });
            serve = serve.and_serve(handlers_of(&self.shared, &ops)?);
            if let Some(group) = also.get("group").and_then(Value::as_str) {
                serve = serve.group(group);
            }
            if let Some(capacity) = also.get("capacity").and_then(Value::as_u64) {
                serve = serve.capacity(u32::try_from(capacity).unwrap_or(u32::MAX));
            }
        }
        let ready = serve.ready();
        let (shutdown, stopped) = oneshot::channel::<()>();
        let ended = tokio::task::spawn_local(async move {
            serve
                .run_until(async move {
                    drop(stopped.await);
                })
                .await
        });
        self.serving.lock().await.insert(
            string_of(command, "as")?.to_owned(),
            Serving {
                ready: Some(ready),
                shutdown: Some(shutdown),
                ended: Some(ended),
            },
        );
        Ok(json!({"serving": true}))
    }

    async fn responding(&self, name: &str, command: &Value) -> Reply {
        match name {
            "serve" => self.serve(command).await,
            "ready" => {
                let ready = self
                    .serving
                    .lock()
                    .await
                    .get_mut(string_of(command, "serve")?)
                    .and_then(|serving| serving.ready.take())
                    .ok_or_else(|| {
                        failure("argument", "no such responder, or ready was asked already")
                    })?;
                ready.wait().await.map_err(|error| serve_failure(&error))?;
                Ok(json!({"ready": true}))
            }
            "shutdown" => {
                let (shutdown, ended) = {
                    let mut serving = self.serving.lock().await;
                    let one = serving
                        .get_mut(string_of(command, "serve")?)
                        .ok_or_else(|| failure("argument", "no such responder"))?;
                    (one.shutdown.take(), one.ended.take())
                };
                if let Some(shutdown) = shutdown {
                    match shutdown.send(()) {
                        Ok(()) | Err(()) => {}
                    }
                }
                let ended = ended.ok_or_else(|| failure("argument", "shut down already"))?;
                match ended.await {
                    Ok(Ok(())) => Ok(json!({"ended": true})),
                    Ok(Err(error)) => Err(serve_failure(&error)),
                    Err(error) => Err(failure("serve", error)),
                }
            }
            "served" => {
                let ended = self
                    .serving
                    .lock()
                    .await
                    .get_mut(string_of(command, "serve")?)
                    .and_then(|serving| serving.ended.take())
                    .ok_or_else(|| failure("argument", "no such responder"))?;
                match ended.await {
                    Ok(Ok(())) => Ok(json!({"ended": true})),
                    Ok(Err(error)) => Err(serve_failure(&error)),
                    Err(error) => Err(failure("serve", error)),
                }
            }
            "release" => {
                self.shared.release(string_of(command, "gate")?);
                Ok(json!({"released": true}))
            }
            _ => {
                let count =
                    usize::try_from(command.get("count").and_then(Value::as_u64).unwrap_or(1))
                        .unwrap_or(usize::MAX);
                Ok(json!({"reports": self.shared.until_reports(count).await}))
            }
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
                let directory = tempfile::tempdir().map_err(|error| failure("connect", error))?;
                let file = directory.path().join("assertion");
                std::fs::write(&file, assertion).map_err(|error| failure("connect", error))?;
                *locked(&self.assertions) = Some(directory);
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

#[expect(
    clippy::print_stderr,
    reason = "a driver that cannot start has no protocol to say it on, so the runner reads standard error"
)]
fn refuse(reason: &str) {
    eprintln!("{reason}");
}

async fn serve() -> ExitCode {
    let warnings = DeprecationWarnings::default();
    if let Err(error) = tracing::subscriber::set_global_default(warnings.clone()) {
        refuse(&format!(
            "the driver could not count the deprecation warnings: {error}"
        ));
        return ExitCode::FAILURE;
    }
    let driver = Arc::new(Driver {
        clock: ManualClock::new(),
        draw: Arc::new(AtomicU64::new(0.0_f64.to_bits())),
        client: Mutex::new(None),
        assertions: Mutex::new(None),
        handles: AsyncMutex::default(),
        broadcasts: AsyncMutex::default(),
        senders: AsyncMutex::default(),
        streams: AsyncMutex::default(),
        responses: AsyncMutex::default(),
        shared: Arc::default(),
        serving: AsyncMutex::default(),
        warnings,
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
            drop(locked(&driver.assertions).take());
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
