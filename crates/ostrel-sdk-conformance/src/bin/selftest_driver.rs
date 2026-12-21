//! A driver with no SDK behind it, which proves the runner and the scripted node before a real SDK is put to
//! them. It speaks the driver line protocol and does what a bare HTTP/2 client does when it is told to:
//! `echo`, `fail`, `crash`, `quit`, `raw_invoke`, `raw_reset`, `raw_token` and `raw_connect`. With `--anonymous` it announces no SDK. With `--idle` it answers every
//! command with a null result and does nothing, which every scenario must fail against.

use std::process::ExitCode;
use std::sync::Arc;

use ostrel_sdk_conformance::frames::Messages;
use ostrel_sdk_conformance::names::{reason_name, reason_named};
use ostrel_sdk_conformance::raw_client::{RawClient, RawError, RawStream, post_form};
use ostrel_sdk_conformance::rpc::Rpc;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::{Mutex, mpsc};

type Held = Arc<Mutex<Vec<(RawClient, RawStream)>>>;

#[tokio::main]
async fn main() -> ExitCode {
    let idle = std::env::args().any(|argument| argument == "--idle");
    let anonymous = std::env::args().any(|argument| argument == "--anonymous");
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
    let ready = if anonymous {
        json!({"ready": true})
    } else {
        json!({"ready": true, "sdk": "ostrel-selftest/1.0.0"})
    };
    drop(lines.send(ready.to_string()));
    let held: Held = Held::default();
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
        if name == "crash" {
            return ExitCode::from(3);
        }
        let lines = lines.clone();
        let held = Arc::clone(&held);
        tokio::spawn(async move {
            let reply = if idle {
                Ok(Value::Null)
            } else {
                run(&name, &command, &held).await
            };
            let line = match reply {
                Ok(ok) => json!({"id": id, "ok": ok}),
                Err(err) => json!({"id": id, "err": err}),
            };
            drop(lines.send(line.to_string()));
        });
    }
    ExitCode::SUCCESS
}

fn failure(kind: &str, message: &str) -> Value {
    json!({"kind": kind, "message": message})
}

async fn run(name: &str, command: &Value, held: &Held) -> Result<Value, Value> {
    match name {
        "echo" => {
            let mut arguments = command.clone();
            if let Some(object) = arguments.as_object_mut() {
                object.remove("id");
                object.remove("cmd");
            }
            Ok(json!({"echoed": arguments}))
        }
        "fail" => Err(failure(
            "selftest",
            command.get("message").and_then(Value::as_str).unwrap_or(""),
        )),
        "raw_invoke" => raw_invoke(command, held)
            .await
            .map_err(|error| failure("raw_invoke", &error.to_string())),
        "raw_reset" => raw_reset(command, held).await,
        "raw_token" => raw_token(command)
            .await
            .map_err(|error| failure("raw_token", &error.to_string())),
        "raw_connect" => {
            let client = RawClient::connect(&address("OSTREL_ENDPOINT"))
                .await
                .map_err(|error| failure("raw_connect", &error.to_string()))?;
            drop(client.closed().await);
            Ok(json!({"ended": true}))
        }
        other => Err(failure("unknown_command", other)),
    }
}

fn address(variable: &str) -> String {
    let url = std::env::var(variable).unwrap_or_default();
    let without_scheme = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
    without_scheme
        .split_once('/')
        .map_or(without_scheme, |(authority, _)| authority)
        .to_owned()
}

async fn raw_reset(command: &Value, held: &Held) -> Result<Value, Value> {
    let code = command.get("code").and_then(Value::as_str).unwrap_or("");
    let reason = reason_named(code).ok_or_else(|| failure("raw_reset", "no such code"))?;
    let mut streams = held.lock().await;
    let (_client, stream) = streams
        .last_mut()
        .ok_or_else(|| failure("raw_reset", "no stream was opened"))?;
    stream.reset(reason);
    Ok(json!({"reset": code}))
}

async fn raw_token(command: &Value) -> Result<Value, RawError> {
    let form = command.get("form").and_then(Value::as_str).unwrap_or("");
    let (status, body) =
        post_form(&address("OSTREL_TOKEN_ENDPOINT"), "/oauth2/token", form).await?;
    let body = serde_json::from_str::<Value>(&body).unwrap_or(Value::String(body));
    Ok(json!({"status": status, "body": body}))
}

async fn raw_invoke(command: &Value, held: &Held) -> Result<Value, RawError> {
    let rpc: Rpc = serde_json::from_value(command.get("rpc").cloned().unwrap_or(Value::Null))
        .map_err(|error| RawError::Io(std::io::Error::other(error.to_string())))?;
    let messages = Messages::gateway();
    let headers: Vec<(String, String)> = command
        .get("headers")
        .and_then(Value::as_object)
        .map_or_else(Vec::new, |object| {
            object
                .iter()
                .map(|(name, value)| (name.clone(), value.as_str().unwrap_or("").to_owned()))
                .collect()
        });
    let headers: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let mut client = RawClient::connect(&address("OSTREL_ENDPOINT")).await?;
    let mut stream = client.open(rpc, &headers).await?;
    let client_type = rpc.client_type().unwrap_or("");
    let frames = command
        .get("send")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for frame in &frames {
        let bytes = messages
            .to_bytes(client_type, frame)
            .map_err(|error| RawError::Io(std::io::Error::other(error.to_string())))?;
        stream.send_message(&bytes, false)?;
    }
    if command.get("half_close").and_then(Value::as_bool) == Some(true) {
        stream.half_close()?;
    }
    if let Some(code) = command.get("reset_after_send").and_then(Value::as_str) {
        let reason = reason_named(code)
            .ok_or_else(|| RawError::Io(std::io::Error::other(format!("no reason {code}"))))?;
        stream.reset(reason);
        held.lock().await.push((client, stream));
        return Ok(json!({"reset": code}));
    }
    let wanted = command
        .get("read_frames")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if wanted == 0 {
        held.lock().await.push((client, stream));
        return Ok(json!({"sent": frames.len()}));
    }
    let mut outcome = read_answer(&mut stream, &messages, rpc, wanted).await;
    let without_reason = outcome
        .get("failed")
        .is_some_and(|failed| failed.get("reason").is_some_and(Value::is_null));
    if without_reason {
        if let Err(error) = client.closed().await
            && let (Some(reason), Some(failed)) = (error.reason(), outcome.get_mut("failed"))
        {
            failed["reason"] = json!(reason_name(reason));
        }
        return Ok(outcome);
    }
    held.lock().await.push((client, stream));
    Ok(outcome)
}

async fn read_answer(stream: &mut RawStream, messages: &Messages, rpc: Rpc, wanted: u64) -> Value {
    if let Err(error) = stream.head().await {
        return failed(&error);
    }
    let server_type = rpc.server_type().unwrap_or("");
    let mut frames = Vec::new();
    for _ in 0..wanted {
        match stream.next_message().await {
            Ok(Some(message)) => match messages.to_json(server_type, &message) {
                Ok(json) => frames.push(json),
                Err(error) => return json!({"failed": {"message": error.to_string()}}),
            },
            Ok(None) => break,
            Err(error) => return failed(&error),
        }
    }
    let trailers = match stream.next_message().await {
        Ok(None) => stream.trailers().await.map_err(|error| failed(&error)),
        Ok(Some(_)) => Ok(std::collections::BTreeMap::default()),
        Err(error) => Err(failed(&error)),
    };
    match trailers {
        Ok(trailers) => json!({"frames": frames, "trailers": trailers}),
        Err(failed) => failed,
    }
}

fn failed(error: &RawError) -> Value {
    let reason = match error {
        RawError::H2(error) => error.reason().map(reason_name),
        RawError::Io(_) | RawError::Request(_) | RawError::Grpc(_) => None,
    };
    json!({"failed": {"reason": reason, "message": error.to_string()}})
}
