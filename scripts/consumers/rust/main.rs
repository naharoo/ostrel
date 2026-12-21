//! The Rust consumer of the harness: the stubs of `contract/` written by the installed `ostrel-codegen`, called and
//! served through the installed `ostrel-sdk`.
//!
//! `describe <file>` writes the descriptor set of the contract; `respond` and `call` take `--endpoint <url>
//! --client-id <id> --secret <secret>`, `respond` also `--group <name>`, `call` also `--text`, `--numbers`
//! (comma separated) and `--blob-hex`.

use std::collections::BTreeMap;
use std::error::Error;
use std::future::{Future, ready};
use std::time::Duration;

use ostrel_sdk::{Client, Config, Credentials, Ctx, Endpoint, HandlerError};
use tokio::signal::unix::{SignalKind, signal};

#[expect(dead_code, reason = "the stub has a handle, an attachment and a stream for every shape of op, of which this consumer calls one")]
mod words {
    include!(concat!(env!("OUT_DIR"), "/consumer.words.v1.rs"));
}

use words::{ReverseReply, ReverseRequest, Words, WordsClient, WordsHandler, WordsReverseError};

const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let command = arguments
        .next()
        .ok_or("a command: describe, respond or call")?;
    let runtime = tokio::runtime::Runtime::new()?;
    match command.as_str() {
        "describe" => {
            let path = arguments.next().ok_or("describe needs the file to write")?;
            std::fs::write(path, words::DESCRIPTOR_SET)?;
            Ok(())
        }
        "respond" => runtime.block_on(respond(flags(arguments)?)),
        "call" => runtime.block_on(call(flags(arguments)?)),
        other => Err(format!("`{other}` is not a command of the consumer").into()),
    }
}

fn flags(
    arguments: impl Iterator<Item = String>,
) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    let mut read = BTreeMap::new();
    let mut arguments = arguments;
    while let Some(flag) = arguments.next() {
        let name = flag
            .strip_prefix("--")
            .ok_or_else(|| format!("`{flag}` is not a flag"))?;
        let value = arguments
            .next()
            .ok_or_else(|| format!("`{flag}` needs a value"))?;
        read.insert(name.to_owned(), value);
    }
    Ok(read)
}

fn flag<'a>(read: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str, Box<dyn Error>> {
    read.get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("`--{name}` is missing").into())
}

async fn connected(read: &BTreeMap<String, String>) -> Result<Client, Box<dyn Error>> {
    let endpoint: Endpoint = flag(read, "endpoint")?.parse()?;
    let credentials = Credentials::ClientSecret {
        client_id: flag(read, "client-id")?.parse()?,
        secret: flag(read, "secret")?.to_owned().try_into()?,
    };
    Ok(Client::connect(&Config::new(endpoint, credentials)).await?)
}

struct Reverser;

impl WordsHandler for Reverser {
    fn reverse(
        &self,
        _ctx: Ctx,
        request: ReverseRequest,
    ) -> impl Future<Output = Result<ReverseReply, HandlerError<WordsReverseError>>> + Send {
        println!("handled {}", request.text);
        ready(Ok(ReverseReply {
            reversed: request.text.chars().rev().collect(),
            sum: request
                .numbers
                .iter()
                .map(|number| i64::from(*number))
                .sum(),
            blob_reversed: request.blob.iter().rev().copied().collect(),
            answered_by: ostrel_sdk::SDK_NAME.to_owned(),
        }))
    }
}

async fn respond(read: BTreeMap<String, String>) -> Result<(), Box<dyn Error>> {
    let client = connected(&read).await?;
    let mut terminated = signal(SignalKind::terminate())?;
    let mut serving = client
        .serve(WordsHandler::handlers(Reverser)?)
        .only(&[Words::REVERSE])
        .group(flag(&read, "group")?)
        .capacity(4)
        .drain_timeout(DRAIN_TIMEOUT);
    let ready = serving.ready();
    let announcing = tokio::spawn(async move {
        match ready.wait().await {
            Ok(()) => println!("ready"),
            Err(not_ready) => println!("not ready: {not_ready}"),
        }
    });
    let served = serving
        .run_until(async move {
            terminated.recv().await;
        })
        .await;
    announcing.await?;
    Ok(served?)
}

async fn call(read: BTreeMap<String, String>) -> Result<(), Box<dyn Error>> {
    let client = connected(&read).await?;
    let numbers = flag(&read, "numbers")?
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<i32>, _>>()?;
    let answered = WordsClient::new(&client)
        .reverse(ReverseRequest {
            text: flag(&read, "text")?.to_owned(),
            numbers,
            blob: hex_to_bytes(flag(&read, "blob-hex")?)?,
        })
        .timeout(CALL_TIMEOUT)
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    println!(
        "reply reversed={} sum={} blob={} by={} run={}",
        answered.reversed,
        answered.sum,
        answered
            .blob_reversed
            .iter()
            .map(|octet| format!("{octet:02x}"))
            .collect::<String>(),
        answered.answered_by,
        words::Run::default().as_str_name()
    );
    Ok(())
}

fn hex_to_bytes(text: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    (0..text.len())
        .step_by(2)
        .map(|at| {
            Ok(u8::from_str_radix(
                text.get(at..at + 2).ok_or("odd hex")?,
                16,
            )?)
        })
        .collect()
}
