//! The remote rig: nodes it did not start, a Backend it did not start, and the callers and Responders it spreads over
//! the nodes. It holds no process of a node, no container and no way to make one, which is what decision 35 says.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::quiet;
use ostrel_bench::remote::{NodeUrls, RemoteInput, http_listeners};
use ostrel_bench::valkey_reading::{Reading, info_of};
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_sdk::{Client, ClientId, ClientSecret, Config, Credentials, Endpoint};
use serde_json::json;

use crate::cloud::Connected;
use crate::rig::{Backend, BenchError, NodeProcess, Rig, contracts};

/// The reads of the nodes' calls in flight a run waits for, and how far apart they are: the gauge is sampled by one
/// node every five seconds, so a wait that gives it a minute reads it a dozen times.
const QUIET_POLLS: usize = 24;
const QUIET_PACE: std::time::Duration = std::time::Duration::from_secs(5);

/// What every request of the rig to a node is given before it is abandoned.
pub(crate) const REQUEST_BOUND: std::time::Duration = std::time::Duration::from_secs(15);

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
    backend: Backend,
}

/// What a node said when it refused a contract: the status and the problem it described, which is where a node says
/// why it did not accept the token.
fn push_refusal(
    package: &str,
    control: &str,
    status: reqwest::StatusCode,
    problem: &str,
) -> String {
    format!("{package} was refused by {control}: {status}: {problem}")
}

/// Which of `count` nodes the `number`th thing goes to: the things go round the nodes in turn.
pub(crate) fn node_of(number: usize, count: usize) -> usize {
    number.checked_rem(count).unwrap_or(0)
}

impl RemoteRig {
    /// The rig of one establishing: the nodes it found, the token it took and the caller it connected to each.
    pub(crate) fn new(
        input: &RemoteInput,
        connected: Connected<Client>,
        responder_binary: PathBuf,
        http: reqwest::Client,
        backend: Backend,
    ) -> Self {
        Self {
            nodes: connected.nodes,
            clients: connected.callers,
            client_id: input.client_id.clone(),
            client_secret: input.client_secret.expose().to_owned(),
            control_token: connected.control_token,
            backend_url: input.backend_url.expose().to_owned(),
            data_listener: input.data_listener.clone(),
            responder_binary,
            next_responder: AtomicUsize::new(0),
            next_caller: AtomicUsize::new(0),
            http,
            backend,
        }
    }

    /// A caller connected to the node at `data`.
    pub(crate) async fn caller_of(
        data: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Result<Client, BenchError> {
        let endpoint: Endpoint = data.parse()?;
        Ok(Client::connect(&Config::new(
            endpoint,
            Credentials::ClientSecret {
                client_id: client_id.parse::<ClientId>()?,
                secret: ClientSecret::try_from(client_secret.to_owned())?,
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

    /// The Backend url the rig reads `INFO` with and the in-process benchmarks are given: the bench-runner user's.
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
                    let status = pushed.status();
                    let problem = pushed.text().await.unwrap_or_default();
                    return Err(push_refusal(package, &node.control, status, &problem).into());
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

pub(crate) async fn metrics_of(http: &reqwest::Client, ops: &str) -> Result<String, BenchError> {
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
            callers.push(
                Self::caller_of(self.data_of(node)?, &self.client_id, &self.client_secret).await?,
            );
        }
        Ok(callers)
    }

    async fn backend_reading(&self) -> Result<Option<Reading>, BenchError> {
        match self.backend {
            Backend::Postgres(_) => Ok(None),
            Backend::Redis | Backend::Memory => Ok(Some(self.reading().await?)),
        }
    }

    fn redis_limits(&self) -> impl Future<Output = Result<Option<String>, BenchError>> {
        std::future::ready(Ok(None))
    }

    async fn redis_info(&self, section: &str) -> Result<Option<String>, BenchError> {
        if matches!(self.backend, Backend::Postgres(_)) {
            return Ok(None);
        }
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
        if matches!(self.backend, Backend::Postgres(_)) {
            return Ok(None);
        }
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
