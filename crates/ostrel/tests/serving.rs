//! A node as a cluster meets it: the ports it serves once it is ready, what it refuses to start on, and the
//! exit it leaves behind when it drains.

use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Parser as _;
use ostrel::cli::Cli;
use ostrel::node::{StartupAbort, serve};
use ostrel_config::SecretSource;

type Ok = Result<(), Box<dyn Error>>;

/// The variable the node's signing keys are read from.
const SIGNING_KEYS_VAR: &str = "OSTREL_TEST_SIGNING_KEYS";

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";

/// One active signing key, so that the node can issue and validate access tokens.
fn signing_keys() -> OsString {
    OsString::from(format!(
        r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
    ))
}

fn secrets() -> SecretSource<'static> {
    SecretSource {
        env_var: &|name| (name == SIGNING_KEYS_VAR).then(signing_keys),
        read_file: &|_| Err(io::Error::other("no secret files in these tests")),
    }
}

/// A port nothing is listening on, taken by binding it and letting it go again.
fn free_port() -> Result<u16, Box<dyn Error>> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// The ports one node of these tests serves.
struct Ports {
    data: u16,
    control: u16,
    ops: u16,
}

impl Ports {
    fn free() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            data: free_port()?,
            control: free_port()?,
            ops: free_port()?,
        })
    }
}

/// A node with the in-memory Backend, client auth, control auth and one gRPC Listener.
fn config(ports: &Ports) -> String {
    format!(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:{data}
control:
  bind: 127.0.0.1:{control}
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:{ops}
auth:
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: {SIGNING_KEYS_VAR}
  control:
    issuers:
      - name: corporate
        issuer: https://login.acme.com
        audiences: [ostrel]
    roles:
      admin: 'true'
",
        data = ports.data,
        control = ports.control,
        ops = ports.ops,
    )
}

fn config_file(name: &str, yaml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.yaml"));
    std::fs::write(&path, yaml)?;
    Ok(path)
}

fn cli(path: &Path) -> Result<Cli, Box<dyn Error>> {
    Ok(Cli::try_parse_from([
        "ostrel",
        "--config",
        &path.display().to_string(),
        "serve",
    ])?)
}

/// Posts to a port of the node, which is how the Admin API is asked anything.
async fn posted(url: &str) -> Result<u16, Box<dyn Error>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    Ok(client.post(url).send().await?.status().as_u16())
}

/// Reads a port of the node until it answers, or gives up.
async fn answered(url: &str) -> Result<(u16, String), Box<dyn Error>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    for _try in 0..100u32 {
        match client.get(url).send().await {
            Ok(answer) => {
                let status = answer.status().as_u16();
                return Ok((status, answer.text().await?));
            }
            Err(_not_yet) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    Err(format!("{url} never answered").into())
}

/// Reads `/readyz` of the node until it answers 200, or gives up with the last answer. A port the node has
/// bound answers before the node is ready, and then it answers 503 with what it still waits for.
async fn ready(url: &str) -> Result<(u16, String), Box<dyn Error>> {
    let mut last = answered(url).await?;
    for _try in 0..100u32 {
        if last.0 == 200 {
            return Ok(last);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        last = answered(url).await?;
    }
    Err(format!("{url} never became ready, and last answered {last:?}").into())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_serves_its_probes_and_its_ports_and_drains_with_a_zero_exit() -> Ok {
    let ports = Ports::free()?;
    let path = config_file("serving", &config(&ports))?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let ops = format!("http://127.0.0.1:{}", ports.ops);

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    });
    let probing = async {
        let ready = ready(&format!("{ops}/readyz")).await?;
        let alive = answered(&format!("{ops}/livez")).await?;
        let metrics = answered(&format!("{ops}/metrics")).await?;
        let control = posted(&format!(
            "http://127.0.0.1:{}/api/v1/contracts:check",
            ports.control
        ))
        .await?;
        let data = tokio::net::TcpStream::connect(format!("127.0.0.1:{}", ports.data)).await;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((ready, alive, metrics, control, data.is_ok()))
    };

    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    let (ready, alive, metrics, control, data_accepted) = probed?;

    assert!(served.is_ok(), "a node that drained exits zero");
    assert_eq!(ready, (200, "ok".to_owned()));
    assert_eq!(alive, (200, "ok".to_owned()));
    assert_eq!(metrics.0, 200);
    assert_eq!(
        control, 401,
        "the control port answers, and refuses a request with no bearer token"
    );
    assert!(data_accepted, "the data listener accepts connections");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_refuses_to_start_on_a_listener_this_release_cannot_serve() -> Ok {
    let ports = Ports::free()?;
    let with_http = format!(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: public
    kind: http
    bind: 127.0.0.1:{}
control:
  ui:
    enabled: false
",
        ports.data
    );
    let path = config_file("serving-http-listener", &with_http)?;
    let cli = cli(&path)?;
    let secrets = secrets();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

    assert!(
        matches!(aborted, Err(StartupAbort::Listeners(_))),
        "an http listener has no edge to serve it"
    );
    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(
            "listener `public`: an http listener needs the HTTP+SSE edge, which this release does not serve"
                .to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_refuses_to_start_a_listener_that_needs_client_auth_the_config_has_not_got() -> Ok {
    let without_client_auth = format!(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:{}
control:
  ui:
    enabled: false
",
        free_port()?
    );
    let path = config_file("serving-no-client-auth", &without_client_auth)?;
    let cli = cli(&path)?;
    let secrets = secrets();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(
            "listener `internal` requires client auth, which needs the `auth.client` section the config has not got"
                .to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_refuses_to_start_on_a_config_it_would_not_check() -> Ok {
    let path = config_file(
        "serving-broken",
        "cluster:\n  name: \"\"\nbackend:\n  kind: memory\nlisteners: []\n",
    )?;
    let cli = cli(&path)?;
    let secrets = secrets();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

    assert!(
        aborted.err().is_some_and(|abort| abort
            .to_string()
            .contains("`cluster.name`: must not be empty")),
        "the config's problems are the abort"
    );
    Ok(())
}

/// The JSON lines a logger wrote to a buffer the test reads back.
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Captured {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Captured {
    fn lines(&self) -> Vec<serde_json::Value> {
        let bytes = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

/// Runs a node of `config`, with `extra` appended to it, until its ops port has answered `/metrics`, and
/// returns what it answered and what the node's own task logged on the way.
async fn scraped_and_logged(
    name: &str,
    extra: &str,
) -> Result<(String, Vec<serde_json::Value>), Box<dyn Error>> {
    use tracing::instrument::WithSubscriber as _;

    let ports = Ports::free()?;
    let path = config_file(name, &format!("{}{extra}", config(&ports)))?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let ops = format!("http://127.0.0.1:{}", ports.ops);
    let captured = Captured::default();
    let logger = ostrel::telemetry::json_subscriber(
        tracing_subscriber::filter::LevelFilter::INFO,
        captured.clone(),
    );

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger);
    let scraping = async {
        answered(&format!("{ops}/readyz")).await?;
        let metrics = answered(&format!("{ops}/metrics")).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(metrics.1)
    };
    let (served, scraped) = tokio::join!(Box::pin(serving), scraping);
    served?;
    Ok((scraped?, captured.lines()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_names_itself_the_same_in_its_logs_and_in_its_metrics() -> Ok {
    let (exposition, logged) = scraped_and_logged("serving-names", "").await?;

    let build_info = exposition
        .lines()
        .find(|line| line.starts_with("ostrel_build_info{"))
        .ok_or("the node exposes its build")?;
    assert!(
        build_info.contains("protocol=\"ostrel.gateway.v1\""),
        "{build_info}"
    );
    assert!(build_info.ends_with(" 1"), "{build_info}");
    let node = build_info
        .split("node=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .ok_or("the build names its node")?;
    let ready = logged
        .iter()
        .find(|line| line["msg"] == "this node is ready")
        .ok_or("the node logs that it is ready")?;
    assert_eq!(ready["node_id"], node);
    assert!(
        exposition.contains(&format!("ostrel_registry_invalid_ops{{node=\"{node}\"}} 0")),
        "{exposition}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_metrics_of_a_node_count_the_requests_it_made_of_its_backend() -> Ok {
    let (exposition, _logged) = scraped_and_logged("serving-backend", "").await?;

    assert!(
        exposition.lines().any(|line| {
            line.starts_with("ostrel_backend_requests_seconds_count{")
                && line.contains("method=\"node_heartbeat\"")
        }),
        "the node registered its lease through the measured Backend: {exposition}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_configured_to_export_spans_says_that_this_release_does_not() -> Ok {
    let (_exposition, logged) = scraped_and_logged(
        "serving-otlp",
        "observability:\n  otlp:\n    endpoint: http://127.0.0.1:4317\n",
    )
    .await?;

    let warned = logged
        .iter()
        .find(|line| {
            line["level"] == "WARN"
                && line["msg"]
                    .as_str()
                    .is_some_and(|msg| msg.starts_with("observability.otlp"))
        })
        .ok_or("the node warns about the endpoint")?;
    assert_eq!(
        warned["msg"],
        "observability.otlp is configured, and this release exports no spans: nothing is sent to its endpoint"
    );
    Ok(())
}
