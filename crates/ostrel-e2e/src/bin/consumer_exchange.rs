//! The exchange of a consumer harness: three nodes on Redis, a responder of the consumer on one node, a caller of
//! the consumer on another, and a verdict on what each said.
//!
//! `ostrel-e2e-consumer-exchange generator <directory>` prints the path of the binary of the released image, copied
//! into the directory, which generates the stubs of the languages that ship no generator of their own; a binary named
//! by `OSTREL_BIN` is refused for it.
//!
//! `ostrel-e2e-consumer-exchange <consumer> <sdk> <run>`, where the consumer is an executable that takes the commands
//! of `scripts/consumers`, `sdk` the name the SDK under test answers by and `run` the value of the contract's `Run`
//! enum the harness wrote for this run. The node is `OSTREL_BIN`, else the image `OSTREL_IMAGE`, else the released image of this
//! version.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::consumer_exchange::{
    Command, Expectation, NodeSource, Observed, PACKAGE, handled_line, judge, request_arguments,
};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET};
use ostrel_e2e::polyglot::participants::attempt_of;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;

const NODES: usize = 3;
const GROUP: &str = "consumers";

#[tokio::main]
async fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let command = match Command::parse(&arguments) {
        Ok(command) => command,
        Err(usage) => return refused(&usage, 2),
    };
    match command {
        Command::Exchange {
            consumer,
            sdk,
            run,
        } => {
            let expectation = Expectation {
                sdk: &sdk,
                run: &run,
            };
            match exchange(&consumer, &expectation).await {
                Ok(summary) => {
                    report(&summary);
                    ExitCode::SUCCESS
                }
                Err(failure) => refused(&format!("consumer exchange: {failure}"), 1),
            }
        }
        Command::Generator { directory } => match generator(&directory).await {
            Ok(path) => {
                report(&path.to_string_lossy());
                ExitCode::SUCCESS
            }
            Err(failure) => refused(&format!("consumer exchange: {failure}"), 1),
        },
    }
}

async fn generator(directory: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(directory)?;
    Ok(node_source()
        .released_binary_in(directory, env!("CARGO_PKG_VERSION"))
        .await?)
}

fn node_source() -> NodeSource {
    NodeSource::of(
        std::env::var("OSTREL_BIN").ok().as_deref(),
        std::env::var("OSTREL_IMAGE").ok().as_deref(),
        env!("CARGO_PKG_VERSION"),
    )
}

#[expect(
    clippy::print_stdout,
    reason = "the verdict of the harness is its standard output, which the recipe and the job log read"
)]
fn report(summary: &str) {
    println!("{summary}");
}

#[expect(
    clippy::print_stderr,
    reason = "the reason a consumer was refused is said on the error stream of the harness, which the recipe and the job log read"
)]
fn refused(why: &dyn std::fmt::Display, code: u8) -> ExitCode {
    eprintln!("{why}");
    ExitCode::from(code)
}

fn credentials(endpoint: &str) -> Vec<String> {
    [
        "--endpoint",
        endpoint,
        "--client-id",
        CLIENT_ID,
        "--secret",
        CLIENT_SECRET,
    ]
    .map(str::to_owned)
    .to_vec()
}

async fn exchange(
    consumer: &Path,
    expectation: &Expectation<'_>,
) -> Result<String, Box<dyn std::error::Error>> {
    let work = tempdir()?;
    let version = env!("CARGO_PKG_VERSION");
    let node = node_source().binary_in(&work, version).await?;
    let cluster = Cluster::start(ClusterOptions::new(
        &node.to_string_lossy(),
        &consumer.to_string_lossy(),
        NODES,
    ))
    .await?;

    let descriptor = work.join("words.descriptor");
    let (described, said) = attempt_of(
        consumer,
        &[
            "describe".to_owned(),
            descriptor.to_string_lossy().into_owned(),
        ],
    )
    .await?;
    if !described.answered {
        return Err(format!("the consumer could not describe its contract: {said:?}").into());
    }
    let pushed = cluster
        .push_everywhere(0, PACKAGE, &std::fs::read(&descriptor)?)
        .await?;
    if pushed.status != 200 {
        return Err(format!(
            "the nodes refused the contract of the consumer: {:?}",
            pushed.body
        )
        .into());
    }

    let responder_node = cluster.node(1).data_endpoint();
    let caller_node = cluster.node(0).data_endpoint();
    let mut responder_arguments = vec!["respond".to_owned()];
    responder_arguments.extend(credentials(&responder_node));
    responder_arguments.extend(["--group".to_owned(), GROUP.to_owned()]);
    let mut responder = ResponderProcess::start_with(consumer, &responder_arguments)?;
    responder.until_ready(GRACE).await?;

    let mut caller_arguments = vec!["call".to_owned()];
    caller_arguments.extend(credentials(&caller_node));
    caller_arguments.extend(request_arguments());
    let (called, _said) = attempt_of(consumer, &caller_arguments).await?;
    let handled = handled_line();
    if called.answered
        && called
            .transcript
            .lines()
            .iter()
            .any(|line| line.starts_with("reply "))
    {
        responder.until_count(&handled, 1, GRACE).await?;
    }
    // The consumer protocol never reads the responder's standard input, so a fence cannot show that nothing more
    // was printed; a responder that has ended and whose streams are drained has said everything it ever will.
    responder.terminate()?;
    responder.exited_within(GRACE).await?;
    let observed = Observed {
        caller_printed: called.transcript.lines().to_vec(),
        caller_succeeded: called.answered,
        responder_handled: responder
            .events
            .lines()
            .into_iter()
            .filter(|line| line.starts_with("handled "))
            .collect(),
    };
    judge(&observed, expectation)?;
    let records = cluster.redis.call_record_keys().await?;
    if records.is_empty() {
        return Err("Redis holds no record of the call: it did not go through the Backend".into());
    }
    Ok(format!(
        "consumer exchange: {NODES} nodes on Redis, the caller on {caller_node}, the responder on {responder_node}, {} call record keys in Redis, answered: {}",
        records.len(),
        observed.caller_printed.join(" | ")
    ))
}

fn tempdir() -> std::io::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("ostrel-consumer-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&path)?;
    Ok(path)
}
