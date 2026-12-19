//! The `http` listener of a node and the OAuth routes of its ports, through the real node on ports the operating
//! system picked.

use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::StartupAbort;
use ostrel::node::embedding::{BoundPorts, Embedding, dev_embedded};
use ostrel_backend::ManualClock;
use ostrel_gateway_proto::identifiers::Ts;
use tokio::sync::oneshot;

type Done = Result<(), Box<dyn Error>>;

/// A failure bound of the waits below, never a quantity a test asserts on.
const PATIENCE: Duration = Duration::from_secs(20);

/// The burst of the token endpoint's limits in the config of a dev node.
const TOKEN_BURST: usize = 40;

/// Well past the 15 minutes a token of a dev node lives and the skew its expiry is read with.
const PAST_TOKEN_EXPIRY: Duration = Duration::from_hours(1);

const HTTP_LISTENER: &str = "dev-http";

struct Running {
    clock: Arc<ManualClock>,
    ports: BoundPorts,
    stop: oneshot::Sender<()>,
    node: std::thread::JoinHandle<Result<(), StartupAbort>>,
}

impl Running {
    async fn start() -> Result<Self, Box<dyn Error>> {
        let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
        let (embedding, bound) =
            Embedding::on(Arc::clone(&clock) as Arc<dyn ostrel_backend::Clock>);
        let (stop, stopped) = oneshot::channel::<()>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let node = std::thread::spawn(move || {
            let settings = DevSettings::built_in().on_free_ports();
            runtime.block_on(dev_embedded(&settings, embedding, async move {
                let _asked = stopped.await;
            }))
        });
        let ports = tokio::time::timeout(PATIENCE, bound)
            .await
            .map_err(|_stalled| "the node did not report its ports in time")??;
        Ok(Self {
            clock,
            ports,
            stop,
            node,
        })
    }

    async fn stop(self) -> Done {
        let _asked = self.stop.send(());
        let joined = tokio::task::spawn_blocking(move || self.node.join());
        let ended = tokio::time::timeout(PATIENCE, joined)
            .await
            .map_err(|_stalled| "the node did not stop in time")??;
        ended
            .map_err(|_panicked| "the node panicked")?
            .map_err(|abort| format!("the node aborted: {abort}"))?;
        Ok(())
    }

    fn http(&self) -> Result<SocketAddr, Box<dyn Error>> {
        self.ports
            .listener(HTTP_LISTENER)
            .ok_or_else(|| format!("the node serves no listener `{HTTP_LISTENER}`").into())
    }

    fn control(&self) -> Result<SocketAddr, Box<dyn Error>> {
        self.ports
            .control
            .ok_or_else(|| "the node serves no control port".into())
    }
}

async fn token_request(address: SocketAddr) -> Result<reqwest::Response, Box<dyn Error>> {
    Ok(reqwest::Client::new()
        .post(format!("http://{address}/oauth2/token"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=client_credentials&client_id=probe&client_secret=unused")
        .send()
        .await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_http_listener_serves_the_call_api_to_a_caller_with_a_client_token() -> Done {
    let node = Running::start().await?;
    let address = node.http()?;
    let issued = token_request(address).await?;
    assert_eq!(issued.status().as_u16(), 200);
    let token = issued.json::<serde_json::Value>().await?["access_token"]
        .as_str()
        .ok_or("the token endpoint issued no access token")?
        .to_owned();

    let answer = reqwest::Client::new()
        .post(format!(
            "http://{address}/v1/ops/acme.nothing.v1.Nothing/Call"
        ))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await?;

    assert_eq!(answer.status().as_u16(), 404);
    assert_eq!(
        answer
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/problem+json")
    );
    node.stop().await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_port_issues_tokens() -> Done {
    let node = Running::start().await?;

    let issued = token_request(node.control()?).await?;

    assert_eq!(issued.status().as_u16(), 200);
    node.stop().await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_budget_a_source_spends_on_the_http_listener_is_spent_on_the_control_port() -> Done
{
    let node = Running::start().await?;
    let http = node.http()?;
    for spent in 0..TOKEN_BURST {
        let issued = token_request(http).await?;
        assert_eq!(issued.status().as_u16(), 200, "request {spent}");
    }
    let spent_on_the_listener = token_request(http).await?;
    assert_eq!(spent_on_the_listener.status().as_u16(), 429);

    let on_the_control_port = token_request(node.control()?).await?;

    assert_eq!(on_the_control_port.status().as_u16(), 429);
    node.stop().await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_budget_a_source_spends_on_the_control_port_is_spent_on_the_http_listener() -> Done
{
    let node = Running::start().await?;
    let control = node.control()?;
    for spent in 0..TOKEN_BURST {
        let issued = token_request(control).await?;
        assert_eq!(issued.status().as_u16(), 200, "request {spent}");
    }

    let refused = token_request(node.http()?).await?;

    assert_eq!(refused.status().as_u16(), 429);
    node.stop().await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_budget_a_source_spends_on_the_grpc_listener_is_spent_on_the_http_listener()
-> Done {
    let node = Running::start().await?;
    let grpc = node
        .ports
        .listener("dev")
        .ok_or("the node serves no listener `dev`")?;
    for spent in 0..TOKEN_BURST {
        let issued = token_request(grpc).await?;
        assert_eq!(issued.status().as_u16(), 200, "request {spent}");
    }

    let refused = token_request(node.http()?).await?;

    assert_eq!(refused.status().as_u16(), 429);
    node.stop().await
}

/// The call a client token is judged on, which no op exists for: a token the node accepts is answered 404 as an
/// unknown op, and one it refuses is answered 401.
async fn call_unknown_op(address: SocketAddr, token: &str) -> Result<u16, Box<dyn Error>> {
    Ok(reqwest::Client::new()
        .post(format!(
            "http://{address}/v1/ops/acme.nothing.v1.Nothing/Call"
        ))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await?
        .status()
        .as_u16())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_token_is_judged_by_the_clock_of_the_node_on_the_http_listener() -> Done {
    let node = Running::start().await?;
    let address = node.http()?;
    let token = token_request(address)
        .await?
        .json::<serde_json::Value>()
        .await?["access_token"]
        .as_str()
        .ok_or("the token endpoint issued no access token")?
        .to_owned();
    assert_eq!(call_unknown_op(address, &token).await?, 404);

    node.clock.advance(PAST_TOKEN_EXPIRY)?;

    assert_eq!(call_unknown_op(address, &token).await?, 401);
    node.stop().await
}
