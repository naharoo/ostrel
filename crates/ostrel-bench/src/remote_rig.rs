//! The remote rig: nodes it did not start, a Backend it did not start, and the callers and Responders it spreads over
//! the nodes. It holds no process of a node, no container and no way to make one, which is what decision 35 says.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::quiet;
use ostrel_bench::remote::{ControlAuth, NodeUrls, RemoteInput, http_listeners};
use ostrel_bench::support_window::{self, Status};
use ostrel_bench::valkey_reading::{Reading, info_of};
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_sdk::{Client, ClientId, ClientSecret, Config, Credentials, Endpoint};
use serde_json::json;

use crate::rig::{BenchError, NodeProcess, Rig, contracts};

/// The reads of the nodes' calls in flight a run waits for, and how far apart they are: the gauge is sampled by one
/// node every five seconds, so a wait that gives it a minute reads it a dozen times.
const QUIET_POLLS: usize = 24;
const QUIET_PACE: std::time::Duration = std::time::Duration::from_secs(5);

/// What every request of the rig to a node is given before it is abandoned.
const REQUEST_BOUND: std::time::Duration = std::time::Duration::from_secs(15);

/// What connecting to the nodes came to.
pub(crate) enum Established {
    Rig(Box<RemoteRig>),
    /// A node is outside the support window: not a state the next try can change.
    Refused(String),
}

pub(crate) struct RemoteRig {
    nodes: Vec<NodeUrls>,
    clients: Vec<Client>,
    client_id: String,
    client_secret: String,
    control_token: String,
    backend_url: String,
    responder_binary: PathBuf,
    next_responder: AtomicUsize,
    next_caller: AtomicUsize,
    http: reqwest::Client,
    data_listener: String,
}

/// Which of `count` nodes the `number`th thing goes to: the things go round the nodes in turn.
pub(crate) fn node_of(number: usize, count: usize) -> usize {
    number.checked_rem(count).unwrap_or(0)
}

impl RemoteRig {
    /// Reads every node's announced version, and refuses the run when one is outside the support window, before
    /// anything else is asked of a node; then takes the control token and a caller for each node.
    pub(crate) async fn connect(
        input: &RemoteInput,
        nodes: Vec<NodeUrls>,
        responder_binary: PathBuf,
    ) -> Result<Established, BenchError> {
        let http = reqwest::Client::builder()
            .connect_timeout(REQUEST_BOUND)
            .timeout(REQUEST_BOUND)
            .build()?;
        let mut announced = Vec::with_capacity(nodes.len());
        for node in &nodes {
            announced.push((node.ops.clone(), metrics_of(&http, &node.ops).await?));
        }
        let statuses = match support_window::check_nodes(&announced, env!("CARGO_PKG_VERSION")) {
            Ok(statuses) => statuses,
            Err(refusal) => return Ok(Established::Refused(refusal.to_string())),
        };
        for ((node, text), (_node, status)) in announced.iter().zip(statuses) {
            let version = support_window::announced_version(node, text)?;
            let text = match status {
                Status::Supported => "supported",
                Status::Deprecated => "deprecated",
            };
            writeln!(
                std::io::stdout(),
                "node {node} announces version {version}: {text}"
            )?;
        }
        let first = nodes.first().ok_or("the remote rig has no node")?;
        let control_token = match &input.control {
            ControlAuth::Token(token) => token.expose().to_owned(),
            ControlAuth::ClientSecret { id, secret } => {
                RawClient::connect(&first.data, id, secret.expose())
                    .await?
                    .token()
                    .to_owned()
            }
        };
        let mut rig = Self {
            nodes,
            clients: Vec::new(),
            client_id: input.client_id.clone(),
            client_secret: input.client_secret.expose().to_owned(),
            control_token,
            backend_url: input.backend_url.expose().to_owned(),
            data_listener: input.data_listener.clone(),
            responder_binary,
            next_responder: AtomicUsize::new(0),
            next_caller: AtomicUsize::new(0),
            http,
        };
        for index in 0..rig.nodes.len() {
            let client = rig.connect_caller(index).await?;
            rig.clients.push(client);
        }
        Ok(Established::Rig(Box::new(rig)))
    }

    async fn connect_caller(&self, node: usize) -> Result<Client, BenchError> {
        let endpoint: Endpoint = self.data_of(node)?.parse()?;
        Ok(Client::connect(&Config::new(
            endpoint,
            Credentials::ClientSecret {
                client_id: self.client_id.parse::<ClientId>()?,
                secret: ClientSecret::try_from(self.client_secret.clone())?,
            },
        ))
        .await?)
    }

    fn data_of(&self, node: usize) -> Result<&str, BenchError> {
        self.nodes
            .get(node)
            .map(|urls| urls.data.as_str())
            .ok_or_else(|| "the remote rig has no such node".into())
    }

    /// Starts the placement of Responders and callers again from the first node, so that every run of a benchmark
    /// lays them out the same way.
    pub(crate) fn begin_run(&self) {
        self.next_responder.store(0, Ordering::Relaxed);
        self.next_caller.store(0, Ordering::Relaxed);
    }

    /// The name the data listener carries in `ostrel_connections`.
    pub(crate) fn data_listener(&self) -> &str {
        &self.data_listener
    }

    /// The ops url of every node, in node order: what the reset asks for readiness.
    pub(crate) fn ops_urls(&self) -> Vec<String> {
        self.nodes.iter().map(|node| node.ops.clone()).collect()
    }

    /// The Backend url the in-process benchmarks and the unlink are given.
    pub(crate) fn backend_url(&self) -> &str {
        &self.backend_url
    }

    /// The orders and billing contracts, pushed to every node with the control token. A reset unlinks the keys that
    /// hold them, so they are pushed again after each.
    pub(crate) async fn push_contracts(&self) -> Result<(), BenchError> {
        for node in &self.nodes {
            for (package, descriptor_set) in contracts() {
                let pushed = self
                    .http
                    .post(format!("{}/api/v1/contracts:push", node.control))
                    .bearer_auth(&self.control_token)
                    .json(&json!({
                        "package": package,
                        "descriptor_set": BASE64.encode(descriptor_set),
                        "force": false,
                    }))
                    .send()
                    .await?;
                if pushed.status().as_u16() != 200 {
                    return Err(format!(
                        "{package} was refused by {}: {}",
                        node.control,
                        pushed.status()
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    async fn metrics_of_every_node(&self) -> Result<Vec<String>, BenchError> {
        let mut texts = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            texts.push(metrics_of(&self.http, &node.ops).await?);
        }
        Ok(texts)
    }

    /// Waits for the calls in flight of every node together to read zero.
    pub(crate) async fn until_quiet(&self) -> Result<(), BenchError> {
        quiet::until_quiet(QUIET_POLLS, QUIET_PACE, async || {
            let texts = self
                .metrics_of_every_node()
                .await
                .map_err(|error| error.to_string())?;
            quiet::in_flight_of(&texts).map_err(|error| error.to_string())
        })
        .await?;
        Ok(())
    }

    /// What the Backend has used and run so far; a Backend whose `INFO` cannot be read fails the caller's row.
    pub(crate) async fn reading(&self) -> Result<Reading, BenchError> {
        Ok(Reading::parse(
            &info_of(&self.backend_url, "everything").await?,
        )?)
    }

    /// The data endpoint of `node` and an access token for it.
    pub(crate) async fn endpoint_and_token_of(
        &self,
        node: usize,
    ) -> Result<(String, String), BenchError> {
        let endpoint = self.data_of(node)?.to_owned();
        let token = RawClient::connect(&endpoint, &self.client_id, &self.client_secret)
            .await?
            .token()
            .to_owned();
        Ok((endpoint, token))
    }

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The text of `/metrics` of `node`.
    pub(crate) async fn metrics_of_node(&self, node: usize) -> Result<String, BenchError> {
        let ops = self
            .nodes
            .get(node)
            .map(|urls| urls.ops.as_str())
            .ok_or("the remote rig has no such node")?;
        metrics_of(&self.http, ops).await
    }

    async fn responder_serving(
        &self,
        group: &str,
        capacity: u32,
        feed: bool,
    ) -> Result<ResponderProcess, BenchError> {
        let node = node_of(
            self.next_responder.fetch_add(1, Ordering::Relaxed),
            self.nodes.len(),
        );
        let responder = ResponderProcess::start(
            &self.responder_binary,
            &ResponderArgs {
                instance_label: None,
                endpoint: self.data_of(node)?.to_owned(),
                client_id: self.client_id.clone(),
                secret: self.client_secret.clone(),
                group: group.to_owned(),
                capacity,
                drain_timeout_ms: 3_000,
                shipping: false,
                broadcast: false,
                notices: false,
                feed,
                token_endpoint: None,
                clock_ahead_ms: 0,
                second_group: None,
                group_label_key: None,
            },
        )?;
        responder.until_ready(GRACE * 3).await?;
        Ok(responder)
    }
}

async fn metrics_of(http: &reqwest::Client, ops: &str) -> Result<String, BenchError> {
    let answer = http.get(format!("{ops}/metrics")).send().await?;
    if !answer.status().is_success() {
        return Err(format!("{ops}/metrics answered {}", answer.status()).into());
    }
    Ok(answer.text().await?)
}

impl Rig for RemoteRig {
    #[expect(
        clippy::indexing_slicing,
        reason = "connect gives a caller to each node and refuses a rig that has none"
    )]
    fn client(&self) -> &Client {
        &self.clients[0]
    }

    fn clients(&self) -> &[Client] {
        &self.clients
    }

    async fn endpoint_and_token(&self) -> Result<(String, String), BenchError> {
        self.endpoint_and_token_of(0).await
    }

    async fn http_endpoint_and_token(&self) -> Result<(String, String), BenchError> {
        let listeners = http_listeners(&self.nodes)?;
        let url = listeners
            .into_iter()
            .next()
            .ok_or("the remote rig has no node")?;
        let (_endpoint, token) = self.endpoint_and_token_of(0).await?;
        Ok((url, token))
    }

    async fn callers(&self, count: usize) -> Result<Vec<Client>, BenchError> {
        let mut callers = Vec::with_capacity(count);
        for _ in 0..count {
            let node = node_of(
                self.next_caller.fetch_add(1, Ordering::Relaxed),
                self.nodes.len(),
            );
            callers.push(self.connect_caller(node).await?);
        }
        Ok(callers)
    }

    async fn backend_reading(&self) -> Result<Option<Reading>, BenchError> {
        Ok(Some(self.reading().await?))
    }

    fn redis_limits(&self) -> impl Future<Output = Result<Option<String>, BenchError>> {
        std::future::ready(Ok(None))
    }

    async fn redis_info(&self, section: &str) -> Result<Option<String>, BenchError> {
        let section = match section {
            "everything" => "everything",
            "stats" => "stats",
            "cpu" => "cpu",
            "commandstats" => "commandstats",
            other => return Err(format!("the remote rig does not read INFO {other}").into()),
        };
        Ok(Some(info_of(&self.backend_url, section).await?))
    }

    async fn node_metrics(&self) -> Result<Option<String>, BenchError> {
        Ok(Some(self.metrics_of_every_node().await?.concat()))
    }

    async fn redis_command_stats(&self) -> Result<Option<CommandStats>, BenchError> {
        Ok(Some(CommandStats::parse(
            &info_of(&self.backend_url, "commandstats").await?,
        )?))
    }

    async fn responder(&self, group: &str, capacity: u32) -> Result<ResponderProcess, BenchError> {
        self.responder_serving(group, capacity, false).await
    }

    async fn feed_responder(
        &self,
        group: &str,
        capacity: u32,
    ) -> Result<ResponderProcess, BenchError> {
        self.responder_serving(group, capacity, true).await
    }

    fn stream_entries(
        &self,
        _call_id: &str,
        _direction: &str,
    ) -> impl Future<Output = Result<Option<u64>, BenchError>> {
        std::future::ready(Ok(None))
    }

    fn call_field(
        &self,
        _call_id: &str,
        _field: &str,
    ) -> impl Future<Output = Result<Option<String>, BenchError>> {
        std::future::ready(Ok(None))
    }

    fn process(&self) -> Result<Option<NodeProcess>, BenchError> {
        Ok(None)
    }
}

#[cfg(test)]
#[path = "remote_rig_test.rs"]
mod remote_rig_test;
