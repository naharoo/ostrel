//! The caller of the acceptance run of the example manifests: a process outside the cluster that reaches the
//! nodes through the data port and the control port the cluster exposes, as `scripts/kind-acceptance.sh` runs it.
//!
//! `push` pushes the contracts the responder serves, `nodes` waits until the cluster lists the nodes it was told to
//! expect, `call` calls an op until it is answered, and `stream` calls it again and again until it is sent `SIGTERM`
//! and says how many calls were answered; the first call that is not answered ends it with that call's outcome.

use std::error::Error;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract;
use ostrel_e2e::persistence::{OnTheClock, until_answered, warm_up_refusal};
use ostrel_e2e::waiting_billing::waiting_for_a_responder;
use ostrel_sdk::{
    Attachment, Call, CallTimeout, Client, Completion, Config, Credentials, Endpoint, Interruption,
};
use prost::Message as _;
use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};

const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const SERVED_WITHIN: Duration = Duration::from_secs(120);
const NODES_WITHIN: Duration = Duration::from_secs(120);
const PUSH_WITHIN: Duration = Duration::from_secs(120);
const BETWEEN_ATTEMPTS: Duration = Duration::from_millis(500);
const CONTROL_REQUEST: Duration = Duration::from_secs(10);
/// How many clients, each with a connection of its own, the single call is made through: the cluster's Service
/// spreads connections over its nodes.
const CALLERS: usize = 12;
/// How many answered calls of a stream pass between two lines that say how far it is.
const PROGRESS_EVERY: u64 = 25;

struct Args {
    mode: String,
    endpoint: String,
    control: String,
    client_id: String,
    secret: String,
    nodes: usize,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mode = args.next().ok_or("a mode: push, nodes, call or stream")?;
        let (mut endpoint, mut control, mut client_id, mut secret, mut nodes) =
            (None, None, None, None, 3);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or(format!("`{flag}` needs a value"))?;
            match flag.as_str() {
                "--endpoint" => endpoint = Some(value),
                "--control" => control = Some(value),
                "--client-id" => client_id = Some(value),
                "--secret" => secret = Some(value),
                "--nodes" => {
                    nodes = value
                        .parse()
                        .map_err(|error| format!("`{value}` is no count: {error}"))?;
                }
                other => return Err(format!("`{other}` is not an argument")),
            }
        }
        let need = |value: Option<String>, flag: &str| value.ok_or(format!("needs `{flag}`"));
        Ok(Self {
            mode,
            endpoint: need(endpoint, "--endpoint")?,
            control: need(control, "--control")?,
            client_id: need(client_id, "--client-id")?,
            secret: need(secret, "--secret")?,
            nodes,
        })
    }
}

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(unusable) => return failed(&unusable),
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(unbuildable) => return failed(&unbuildable),
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failed(&failure),
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    match args.mode.as_str() {
        "push" => push(&args).await,
        "nodes" => nodes(&args).await,
        "call" => call(&args).await,
        "stream" => stream(&args).await,
        other => Err(format!("`{other}` is not a mode").into()),
    }
}

async fn client(args: &Args) -> Result<Client, Box<dyn Error>> {
    let endpoint: Endpoint = args.endpoint.parse()?;
    let credentials = Credentials::ClientSecret {
        client_id: args.client_id.parse()?,
        secret: args.secret.clone().try_into()?,
    };
    Ok(Client::connect(&Config::new(endpoint, credentials)).await?)
}

/// A token of the client the arguments name, from the token endpoint of the data port.
async fn token(args: &Args) -> Result<String, Box<dyn Error>> {
    let answer: Value = reqwest::Client::new()
        .post(format!("{}/oauth2/token", args.endpoint))
        .basic_auth(&args.client_id, Some(&args.secret))
        .form(&[("grant_type", "client_credentials")])
        .timeout(CONTROL_REQUEST)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    answer
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("the token endpoint answered no access_token: {answer}").into())
}

/// Why a request of the control port failed, and whether a cluster that is coming up gives such a failure.
#[derive(Debug)]
struct Refused {
    outlasted: bool,
    what: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.what)
    }
}

impl Error for Refused {}

impl Refused {
    /// A failure to send or to read the answer: the cluster not reachable yet, unless the answer was no JSON.
    fn of_transport(failure: &reqwest::Error) -> Self {
        let outlasted = match failure.status() {
            Some(status) => warm_up_refusal(status.as_u16()),
            None => failure.is_connect() || failure.is_timeout() || failure.is_request(),
        };
        Self {
            outlasted,
            what: failure.to_string(),
        }
    }

    fn of_status(status: reqwest::StatusCode, text: &str) -> Self {
        Self {
            outlasted: warm_up_refusal(status.as_u16()),
            what: format!("the control port answered {status}: {text}"),
        }
    }

    fn of_token(failure: &(dyn Error + 'static)) -> Self {
        match failure.downcast_ref::<reqwest::Error>() {
            Some(transport) => Self::of_transport(transport),
            None => Self {
                outlasted: false,
                what: failure.to_string(),
            },
        }
    }
}

async fn control(args: &Args, path: &str, body: Option<Value>) -> Result<Value, Refused> {
    let token = token(args)
        .await
        .map_err(|failure| Refused::of_token(&*failure))?;
    let url = format!("{}/api/v1/{path}", args.control);
    let http = reqwest::Client::new();
    let request = match body {
        Some(body) => http.post(url).json(&body),
        None => http.get(url),
    };
    let answer = request
        .bearer_auth(token)
        .timeout(CONTROL_REQUEST)
        .send()
        .await
        .map_err(|failure| Refused::of_transport(&failure))?;
    let status = answer.status();
    let text = answer
        .text()
        .await
        .map_err(|failure| Refused::of_transport(&failure))?;
    if !status.is_success() {
        return Err(Refused::of_status(status, &text));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// Pushes each contract, repeating a push the control port refuses. A node refuses a token until it has fetched the
/// keys of the issuer, which it can only after the Service that reaches the issuer has endpoints, so a refusal is one
/// more thing the bounded wait outlasts; a repeated push of the same content changes nothing.
async fn push(args: &Args) -> Result<(), Box<dyn Error>> {
    let billing_descriptor_set = waiting_for_a_responder()?;
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        ("acme.billing.v1", billing_descriptor_set.as_slice()),
    ] {
        let body = json!({
            "package": package,
            "descriptor_set": BASE64.encode(descriptor_set),
            "force": false,
        });
        let patience = OnTheClock::starting_now(PUSH_WITHIN, BETWEEN_ATTEMPTS);
        let pushed = until_answered(
            &patience,
            |refused: &Refused| refused.outlasted,
            async || control(args, "contracts:push", Some(body.clone())).await,
        )
        .await?;
        say(&format!("pushed {package}: {pushed}"));
    }
    Ok(())
}

/// Waits until the cluster lists `nodes` nodes alive. The ports the cluster exposes come up after the nodes do, so
/// a request that is refused is one more thing the bounded wait outlasts.
async fn nodes(args: &Args) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    loop {
        let last = match control(args, "nodes", None).await {
            Ok(listed) => {
                let alive = listed
                    .get("items")
                    .and_then(Value::as_array)
                    .map_or(0, |items| {
                        items
                            .iter()
                            .filter(|node| {
                                node.get("health").and_then(Value::as_str) == Some("alive")
                            })
                            .count()
                    });
                if alive == args.nodes {
                    say(&format!("{alive} nodes alive"));
                    return Ok(());
                }
                format!("{alive} nodes alive: {listed}")
            }
            Err(refused) => refused.to_string(),
        };
        if started.elapsed() > NODES_WITHIN {
            return Err(format!(
                "not {} nodes alive after {NODES_WITHIN:?}; the last answer: {last}",
                args.nodes
            )
            .into());
        }
        tokio::time::sleep(BETWEEN_ATTEMPTS).await;
    }
}

fn issue(order_id: &str) -> Result<Call, Box<dyn Error>> {
    let request = billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    };
    Ok(Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(CALL_TIMEOUT)?))
}

fn invoice(payload: &[u8]) -> Result<String, Box<dyn Error>> {
    Ok(billing_contract::pb::Invoice::decode(payload)?.number)
}

/// Makes calls through `CALLERS` clients, each until the Responder that serves the op through some node has
/// answered: a call before the nodes have read the contract, or before the Responder registered, ends
/// `NO_RESPONDERS`, which only the bounded wait outlasts.
async fn call(args: &Args) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    for caller in 0..CALLERS {
        let client = client(args).await?;
        loop {
            match client.call(issue(&format!("order-{caller}"))?).await {
                Completion::Response(payload) => {
                    say(&format!("caller {caller}: invoice {}", invoice(&payload)?));
                    break;
                }
                other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                    if started.elapsed() > SERVED_WITHIN {
                        return Err(format!(
                            "no answer within {SERVED_WITHIN:?}; the last call ended {other:?}"
                        )
                        .into());
                    }
                    tokio::time::sleep(BETWEEN_ATTEMPTS).await;
                }
            }
        }
    }
    Ok(())
}

/// Calls without end until it is sent `SIGTERM`. A call whose stream broke before the node accepted it, which a
/// node that drains does to the call it was reading, ends with an interruption that says the call may have been
/// admitted. The op takes no idempotency key, so the SDK does not resubmit it; the caller repeats it knowingly,
/// and each such call is counted. A call that was accepted is never repeated: it is answered, or the run fails.
async fn stream(args: &Args) -> Result<(), Box<dyn Error>> {
    let mut terminated = signal(SignalKind::terminate())?;
    let client = client(args).await?;
    let mut answered: u64 = 0;
    let mut repeated: u64 = 0;
    loop {
        let order = format!("stream-{answered}");
        let handle = loop {
            match client.start(issue(&order)?).await {
                Ok(Attachment::Running(handle)) => break handle,
                Ok(Attachment::Ended(completion)) => {
                    return Err(format!(
                        "call {order} ended before it was accepted: {completion:?}"
                    )
                    .into());
                }
                Err(failure)
                    if matches!(
                        failure.interruption(),
                        Some(Interruption::BeforeAccepted { .. })
                    ) =>
                {
                    repeated += 1;
                    say(&format!(
                        "repeated {order} after a break before it was accepted: {failure}"
                    ));
                }
                Err(failure) => {
                    return Err(format!(
                        "call {order} was refused after {answered} answered calls: {failure:?}"
                    )
                    .into());
                }
            }
        };
        let call_id = handle.call_id().to_string();
        let completion = tokio::select! {
            biased;
            _stopped = terminated.recv() => {
                say(&format!("answered {answered} in total, {repeated} repeated"));
                return Ok(());
            }
            completion = handle.result() => completion,
        };
        match completion {
            Completion::Response(payload) => {
                invoice(&payload)?;
                answered += 1;
                if answered == 1 {
                    say("streaming");
                }
                if answered.is_multiple_of(PROGRESS_EVERY) {
                    say(&format!("answered {answered}"));
                }
            }
            other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                return Err(format!(
                    "call {order} ({call_id}) was accepted and not answered after {answered} answered calls: {other:?}"
                )
                .into());
            }
        }
    }
}

#[expect(
    clippy::print_stdout,
    reason = "the script that started this process reads its progress from standard output"
)]
fn say(line: &str) {
    println!("{line}");
}

#[expect(
    clippy::print_stderr,
    reason = "the process says why it ended on the one stream a script collects for that"
)]
fn failed(why: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}
