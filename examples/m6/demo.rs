//! The sixth milestone, end to end: a cluster an operator can watch and act on. A call leaves a trace, the
//! nodes expose what the workload explains, an operator's action is in the audit log, and `ostrel ctl` and
//! `ostrel version` tell what runs.
//!
//! Run it with `just demo`, which runs it after the fifth milestone's demo. It starts a Redis container, an
//! OTLP collector this process owns, and two nodes that export their spans to it; a Responder process serves
//! `Orders/Create` in the group `warehouse` with room for two calls. Then:
//!
//! 1. a call through the cluster is answered, and the collector holds one trace of it: its id and the names of
//!    its spans are printed;
//! 2. two calls the Responder holds and a third that waits for it are scraped from `/metrics`, where the
//!    counts of the workload are the values of the series: calls in flight, registrations, free credits and
//!    queue depth;
//! 3. an operator cancels a held call with `ostrel ctl`, the caller is told `CANCELLED`, and the record of the
//!    cancel is read back from the audit log with the operator's subject;
//! 4. `ostrel ctl` lists the nodes, both alive, and the registration of the Responder;
//! 5. `ostrel version` prints the report of the build's features.
//!
//! Every step asserts what it prints and ends the demo with a non-zero exit when it differs.
//!
//! What the demo does not show runs by itself: a cluster on Kubernetes started from `deploy/examples/` is
//! `just kind-acceptance`, and a call through the failover of Redis is the scenarios of `m6_acceptance` in
//! `just e2e`.

use std::collections::BTreeSet;
use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ADMIN_SUBJECT;
use ostrel_e2e::http_client::at;
use ostrel_e2e::metrics::{self, Sample};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Attachment, Call, CallHandle, CallTimeout, Client, Completion, OutcomeCode};
use ostrel_testkit::collector::Collector;
use prost::Message as _;
use serde_json::{Value, json};

/// How long a gauge that one node samples every five seconds may take to show a change.
const SAMPLED: Duration = Duration::from_secs(60);
const BILLING_PACKAGE: &str = "acme.billing.v1";
/// The spans one call of a Responder through a node leaves, each followed by the op.
const SPANS_OF_A_CALL: [&str; 3] = ["ostrel.admit", "ostrel.attempt", "ostrel.call"];
const GROUP: &str = "warehouse";
const CAPACITY: u32 = 2;
const NODES: usize = 2;
const CREATE: &str = Orders::CREATE;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    say("starting Redis, an OTLP collector and two nodes that export their spans to it");
    let collector = Collector::grpc().await?;
    let cluster = started_cluster(&collector).await?;
    let caller = cluster.client(0).await?;
    let mut responder = cluster.responder(1, GROUP, CAPACITY)?;
    responder.until_ready(GRACE).await?;
    say(&format!(
        "a Responder of {CREATE} serves in the group `{GROUP}` with room for {CAPACITY} calls"
    ));

    a_call_leaves_one_trace(&caller, &collector).await?;
    let mut held = the_metrics_of_a_workload(&cluster, &caller, &mut responder).await?;
    let operator = Operator {
        token: cluster.admin_token()?,
        server: cluster.node(0).control_url(),
    };
    let (order, handle) = held.remove(0);
    an_operator_cancels_a_call_and_it_is_audited(
        &cluster,
        &operator,
        &mut responder,
        &order,
        handle,
    )
    .await?;
    ctl_lists_the_nodes_and_a_registration(&cluster, &operator).await?;
    version_reports_the_features(&cluster, &operator).await?;
    say("done");
    Ok(())
}

async fn started_cluster(collector: &Collector) -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    let binary = |name: &str| -> Result<String, Box<dyn Error>> {
        target
            .join(name)
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| "a path is not text".into())
    };
    let mut options = ClusterOptions::new(
        &binary("ostrel-e2e-node")?,
        &binary("ostrel-e2e-responder")?,
        NODES,
    );
    options.extra = Extra {
        sections: vec![format!(
            "observability:\n  otlp:\n    endpoint: {}\n    protocol: grpc\n    sample_ratio: 1.0\n",
            collector.endpoint()
        )],
        ..Extra::default()
    };
    let cluster = Cluster::start(options).await?;
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        (BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!(
            "pushed {package} through node 0: HTTP {}",
            pushed.status
        ));
        require(pushed.status == 200, "the contract was not accepted")?;
    }
    Ok(cluster)
}

async fn a_call_leaves_one_trace(
    caller: &Client,
    collector: &Collector,
) -> Result<(), Box<dyn Error>> {
    say("1. a call through the cluster exports one trace");
    let handle = started(caller, &Behaviour::Answer.order_id("traced")).await?;
    let call_id = handle.call_id().to_string();
    let completion = bounded("the call's answer", GRACE, handle.result()).await?;
    require(
        matches!(completion, Completion::Response(_)),
        &format!("the call was not answered: {completion:?}"),
    )?;
    say(&format!("  call {call_id} was answered"));

    let spans = until("the spans of the call at the collector", GRACE, || async {
        let spans = spans_of_the_call(collector, &call_id);
        let names: BTreeSet<&str> = spans.iter().map(|span| span.name.as_str()).collect();
        (names.len() == SPANS_OF_A_CALL.len()
            && SPANS_OF_A_CALL
                .iter()
                .all(|name| names.contains(&format!("{name} {CREATE}").as_str())))
        .then_some(spans)
    })
    .await?;
    let traces: BTreeSet<&str> = spans.iter().map(|span| span.trace.as_str()).collect();
    let names: BTreeSet<&str> = spans.iter().map(|span| span.name.as_str()).collect();
    say(&format!(
        "  trace id: {}",
        traces.iter().next().copied().unwrap_or("none")
    ));
    for name in &names {
        say(&format!("  span: {name}"));
    }
    require(traces.len() == 1, &format!("the call is in {traces:?}"))?;
    Ok(())
}

/// A span the collector received, as the demo tells it.
struct Seen {
    trace: String,
    name: String,
}

/// Every span of the trace of the span that names `call_id`.
fn spans_of_the_call(collector: &Collector, call_id: &str) -> Vec<Seen> {
    let all: Vec<_> = collector
        .received()
        .into_iter()
        .flat_map(|received| received.spans)
        .collect();
    let Some(trace) = all
        .iter()
        .find(|span| {
            span.attributes
                .iter()
                .any(|pair| format!("{:?}", pair.value).contains(call_id))
        })
        .map(|span| span.trace_id.clone())
    else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|span| span.trace_id == trace)
        .map(|span| Seen {
            trace: format!(
                "{:032x}",
                u128::from_be_bytes(span.trace_id.as_slice().try_into().unwrap_or_default())
            ),
            name: span.name,
        })
        .collect()
}

/// The held calls of the workload with the order id that scripts each.
type Held = Vec<(String, CallHandle)>;

async fn the_metrics_of_a_workload(
    cluster: &Cluster,
    caller: &Client,
    responder: &mut ResponderProcess,
) -> Result<Held, Box<dyn Error>> {
    say("2. two calls held by the Responder and a third that waits: the series of /metrics");
    let mut held = Vec::new();
    for tag in ["held-1", "held-2"] {
        let order = Behaviour::AfterCancelled("answer".to_owned()).order_id(tag);
        let handle = started(caller, &order).await?;
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        held.push((order, handle));
    }
    let waiting = Behaviour::AfterCancelled("answer".to_owned()).order_id("waiting");
    let handle = started(caller, &waiting).await?;
    held.push((waiting, handle));

    let group = [("op", CREATE), ("group", GROUP)];
    let wanted = [
        Series::new("ostrel_calls_in_flight", &[("op", CREATE)], 3.0),
        Series::new("ostrel_queue_depth", &group, 1.0),
        Series::new("ostrel_registrations", &group, 1.0),
        Series::new("ostrel_responder_free_credits", &group, 0.0),
        Series::new(
            "ostrel_calls_total",
            &[("op", CREATE), ("outcome", "OK")],
            1.0,
        ),
    ];
    let samples = until(
        "the series of the cluster showing the workload",
        SAMPLED,
        || async {
            let samples = scraped(cluster).await?;
            wanted
                .iter()
                .all(|series| series.shown_by(&samples))
                .then_some(samples)
        },
    )
    .await?;
    for series in &wanted {
        say(&format!(
            "  {}{{{}}} = {}",
            series.name,
            series.labels(),
            metrics::sum(&samples, series.name, series.matching)
        ));
    }
    Ok(held)
}

/// A series the workload explains: the value its nodes' samples add up to.
struct Series<'a> {
    name: &'a str,
    matching: &'a [(&'a str, &'a str)],
    value: f64,
}

impl<'a> Series<'a> {
    const fn new(name: &'a str, matching: &'a [(&'a str, &'a str)], value: f64) -> Self {
        Self {
            name,
            matching,
            value,
        }
    }

    /// Whether the series exists and its samples add up to the value.
    fn shown_by(&self, samples: &[Sample]) -> bool {
        let exists = samples.iter().any(|sample| {
            sample.name == self.name
                && self
                    .matching
                    .iter()
                    .all(|(key, wanted)| sample.label(key) == Some(*wanted))
        });
        exists
            && (metrics::sum(samples, self.name, self.matching) - self.value).abs() < f64::EPSILON
    }

    fn labels(&self) -> String {
        self.matching
            .iter()
            .map(|(key, value)| format!("{key}=\"{value}\""))
            .collect::<Vec<_>>()
            .join(",")
    }
}

async fn scraped(cluster: &Cluster) -> Option<Vec<Sample>> {
    let mut samples = Vec::new();
    for node in 0..NODES {
        samples.extend(metrics::parse(&cluster.node(node).metrics().await.ok()?));
    }
    Some(samples)
}

/// What an operator runs `ostrel ctl` with: the token of an admin and the control port of a node.
struct Operator {
    token: String,
    server: String,
}

impl Operator {
    async fn json(&self, cluster: &Cluster, arguments: &[&str]) -> Result<Value, Box<dyn Error>> {
        let mut all = vec!["ctl", "--server", &self.server, "--output", "json"];
        all.extend_from_slice(arguments);
        let run = cluster.run_cli(&self.token, &all).await?;
        require(
            run.code == Some(0) && run.stderr.is_empty(),
            &format!("`ostrel {}` failed: {run:?}", all.join(" ")),
        )?;
        Ok(serde_json::from_str(&run.stdout)?)
    }
}

async fn an_operator_cancels_a_call_and_it_is_audited(
    cluster: &Cluster,
    operator: &Operator,
    responder: &mut ResponderProcess,
    order: &str,
    handle: CallHandle,
) -> Result<(), Box<dyn Error>> {
    say("3. an operator cancels a held call with ostrel ctl; the audit log has its record");
    let call_id = handle.call_id().to_string();
    let listed = operator
        .json(cluster, &["calls", "list", "--state", "running"])
        .await?;
    let running = array(&listed)
        .iter()
        .any(|call| at(call, "/callId") == &json!(call_id));
    say(&format!(
        "  ostrel ctl calls list --state running lists {call_id}: {running}"
    ));
    require(running, "the held call is not listed as running")?;

    let cancelled = operator
        .json(
            cluster,
            &[
                "calls",
                "cancel",
                &call_id,
                "--reason",
                "the demo says stop",
            ],
        )
        .await?;
    say(&format!(
        "  ostrel ctl calls cancel {call_id}: made = {}",
        at(&cancelled, "/made")
    ));
    require(
        at(&cancelled, "/made") == &json!(true),
        "the cancel was not made",
    )?;
    responder
        .event(
            "the Responder told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    responder.release("answer").await?;
    let told = match bounded("the caller's outcome", GRACE, handle.result()).await? {
        Completion::Failed(failure) => failure.code(),
        other @ (Completion::Response(_) | Completion::Declared(_)) => {
            return Err(format!("the caller was told {other:?}").into());
        }
    };
    say(&format!("  the caller is told {told:?}"));
    require(
        told == OutcomeCode::Cancelled,
        "the caller was not told Cancelled",
    )?;

    let record = until("the cancel in the audit log", GRACE, || async {
        let audit = operator.json(cluster, &["audit", "list"]).await.ok()?;
        array(&audit).into_iter().find(|event| {
            at(event, "/target") == &json!(call_id) && at(event, "/action") == "call.cancelled"
        })
    })
    .await?;
    say(&format!(
        "  audit: {} of {} by {} was {}, reason {}",
        text(&record, "/action"),
        text(&record, "/target"),
        text(&record, "/actor/subject"),
        text(&record, "/outcome"),
        text(&record, "/details/reason"),
    ));
    require(
        text(&record, "/actor/subject") == ADMIN_SUBJECT
            && text(&record, "/outcome") == "accepted"
            && text(&record, "/details/reason") == "the demo says stop",
        "the audit record is not the operator's cancel",
    )
}

async fn ctl_lists_the_nodes_and_a_registration(
    cluster: &Cluster,
    operator: &Operator,
) -> Result<(), Box<dyn Error>> {
    say("4. ostrel ctl lists the nodes and a registration");
    let nodes = array(&operator.json(cluster, &["nodes", "list"]).await?);
    for node in &nodes {
        say(&format!(
            "  node {} {} is {}",
            text(node, "/nodeId"),
            text(node, "/version"),
            text(node, "/health")
        ));
    }
    require(
        nodes.len() == NODES && nodes.iter().all(|node| text(node, "/health") == "alive"),
        &format!("ctl lists {nodes:?}"),
    )?;
    let registrations: Vec<Value> =
        array(&operator.json(cluster, &["registrations", "list"]).await?)
            .into_iter()
            .filter(|registration| at(registration, "/ops").to_string().contains(CREATE))
            .collect();
    for registration in &registrations {
        say(&format!(
            "  a registration of {CREATE} in the group {} on node {} with {} of {} credits advertised",
            text(registration, "/group"),
            text(registration, "/nodeId"),
            at(registration, "/advertisedCredits"),
            at(registration, "/capacity")
        ));
    }
    require(
        matches!(registrations.as_slice(), [only] if text(only, "/group") == GROUP),
        &format!("ctl lists {registrations:?}"),
    )
}

async fn version_reports_the_features(
    cluster: &Cluster,
    operator: &Operator,
) -> Result<(), Box<dyn Error>> {
    say("5. ostrel version prints the features of the build");
    let run = cluster.run_cli(&operator.token, &["version"]).await?;
    require(
        run.code == Some(0),
        &format!("`ostrel version` failed: {run:?}"),
    )?;
    let report: Value = serde_json::from_str(&run.stdout)?;
    say(&format!("  {report}"));
    require(
        at(&report, "/features/test_clock") == &json!(true)
            && at(&report, "/features/profiling") == &json!(false),
        "the demo's node is a build with the test clock and without profiling",
    )
}

async fn started(caller: &Client, order_id: &str) -> Result<CallHandle, Box<dyn Error>> {
    let request = example_contract::pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    let call = Call::of(CREATE.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
        .timeout(CallTimeout::try_from(Duration::from_hours(1))?);
    match caller.start(call).await {
        Ok(Attachment::Running(handle)) => Ok(handle),
        Ok(Attachment::Ended(completion)) => {
            Err(format!("the call ended before it was accepted: {completion:?}").into())
        }
        Err(failure) => Err(format!("the call was not accepted: {failure:?}").into()),
    }
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    at(value, pointer).as_str().unwrap_or("none")
}

fn array(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn require(holds: bool, otherwise: &str) -> Result<(), Box<dyn Error>> {
    if holds { Ok(()) } else { Err(otherwise.into()) }
}

#[expect(
    clippy::print_stdout,
    reason = "a demo tells what it does on the standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
