//! A node as a cluster meets it: the ports it serves once it is ready, what it refuses to start on, and the
//! exit it leaves behind when it drains.

use std::error::Error;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Parser as _;
use ostrel::cli::Cli;
use ostrel::node::{DecorateBackend, StartupAbort, serve, serve_decorated};
use ostrel_backend::Backend as _;
use ostrel_backend::conformance::{FaultyBackend, Hold, PassOf};
use ostrel_backend::types::SweepKind;
use ostrel_backend_memory::MemoryBackend;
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

#[path = "common/captured.rs"]
mod captured;
#[path = "common/ports.rs"]
mod ports;
#[path = "common/waiting.rs"]
mod waiting;

use captured::Captured;
use ports::says;
use tracing::instrument::WithSubscriber as _;

/// The ports one node of these tests serves, as the node logged them: every node binds port zero.
struct Ports {
    data: u16,
    control: u16,
    ops: u16,
}

impl Ports {
    /// The ports of the node that logged `logs`, once it said it is ready.
    async fn of_the_ready_node(logs: &Captured) -> Result<Self, Box<dyn Error>> {
        logs.until_logged("this node is ready").await?;
        let bound = |port: &'static str| {
            logs.port(port)
                .ok_or_else(|| format!("the node did not log its {port} port"))
        };
        Ok(Self {
            ops: bound("ops")?,
            control: bound("control")?,
            data: bound("listener")?,
        })
    }
}

/// A node with the in-memory Backend, client auth, control auth and one gRPC Listener.
fn config() -> String {
    format!(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:0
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
"
    )
}

fn config_file(name: &str, yaml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}.yaml", uuid::Uuid::now_v7()));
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

/// How long a wait for the node to answer lasts before the test fails, saying what it last saw.
const FAILURE_BOUND: Duration = Duration::from_secs(30);

/// Posts to a port of the node, which is how the Admin API is asked anything.
async fn posted(url: &str) -> Result<u16, Box<dyn Error>> {
    let client = reqwest::Client::builder().timeout(FAILURE_BOUND).build()?;
    Ok(client.post(url).send().await?.status().as_u16())
}

/// Reads a port of the node until it answers, or fails at `FAILURE_BOUND` saying why the last try failed.
async fn answered(url: &str) -> Result<(u16, String), Box<dyn Error>> {
    let client = reqwest::Client::builder().timeout(FAILURE_BOUND).build()?;
    let deadline = Instant::now() + FAILURE_BOUND;
    loop {
        match client.get(url).send().await {
            Ok(answer) => {
                let status = answer.status().as_u16();
                return Ok((status, answer.text().await?));
            }
            Err(not_yet) if Instant::now() >= deadline => {
                return Err(format!("{url} never answered: {not_yet}").into());
            }
            Err(_not_yet) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Reads `/readyz` of the node until it answers 200, or fails at `FAILURE_BOUND` with the last answer. A port
/// the node has bound answers before the node is ready, and then it answers 503 with what it still waits for.
async fn ready(url: &str) -> Result<(u16, String), Box<dyn Error>> {
    let deadline = Instant::now() + FAILURE_BOUND;
    loop {
        let last = answered(url).await?;
        if last.0 == 200 {
            return Ok(last);
        }
        if Instant::now() >= deadline {
            return Err(format!("{url} never became ready, and last answered {last:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_serves_its_probes_and_its_ports_and_drains_with_a_zero_exit() -> Ok {
    let path = config_file("serving", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let ops = format!("http://127.0.0.1:{}", ports.ops);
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

/// What the control port of a node on `yaml` answers to a request for the CLI login, which carries no token.
async fn login_answered(yaml: &str) -> Result<(u16, String), Box<dyn Error>> {
    let path = config_file("login", yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let answer = answered(&format!("http://127.0.0.1:{}/api/v1/login", ports.control)).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(answer)
    };
    let (served, answer) = tokio::join!(Box::pin(serving), probing);
    assert!(served.is_ok(), "a node that drained exits zero");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_port_tells_anyone_the_issuer_and_the_client_the_cli_logs_in_with() -> Ok {
    let yaml = format!(
        "{}    cli:\n      issuer: corporate\n      client_id: ostrel-cli\n",
        config()
    );

    let (status, body) = login_answered(&yaml).await?;

    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body)?,
        serde_json::json!({"issuer": "https://login.acme.com", "clientId": "ostrel-cli", "scopes": ["openid"]})
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_port_without_a_cli_login_answers_the_discovery_not_found() -> Ok {
    let (status, body) = login_answered(&config()).await?;

    assert_eq!(status, 404);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body)?["detail"],
        "this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`"
    );
    Ok(())
}

/// A migrated in-memory Backend for a node, whose subscriptions alone wait at the returned gate.
async fn backend_holding_subscriptions()
-> Result<(DecorateBackend, std::sync::Arc<Hold>), Box<dyn Error>> {
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let faulty = FaultyBackend::new(memory);
    let hold = faulty.faults().hold_subscriptions();
    let decorate: DecorateBackend = Box::new(move |_opened| Box::new(faulty));
    Ok((decorate, hold))
}

/// The contract of `acme.tokens.v1`, whose one op forwards the user token of each call.
const FORWARDING_PACKAGE: &str = "acme.tokens.v1";
const FORWARDING_OP: &str = "acme.tokens.v1.Tokens/Forward";
const FORWARDING_WARNING: &str = "this op forwards the user token of each call and the cluster has no crypto.payload_encryption provider, so the token is kept unencrypted in the Backend until the call ends";

/// A migrated in-memory Backend that already holds the contract of [`FORWARDING_PACKAGE`], as a Backend that
/// another node pushed it to does, and the decoration that gives it to a node.
async fn backend_holding_the_forwarding_contract() -> Result<DecorateBackend, Box<dyn Error>> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let compiled = ostrel::contract::descriptor_set(
        &[manifest.join("tests/contracts/acme/tokens/v1/tokens.proto")],
        &[
            manifest.join("tests/contracts"),
            manifest.join("../../proto"),
        ],
    )?;
    let canonical = ostrel_gateway_proto::canonical_descriptor_set::canonicalize(&compiled)?;
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    memory
        .put_revision(
            ostrel_backend::types::RevisionWrite {
                package: FORWARDING_PACKAGE.parse()?,
                content_hash: canonical.content_hash().clone(),
                descriptor_set: bytes::Bytes::from(canonical.into_bytes()),
                pushed_by: "another-node".to_owned(),
                forced: false,
                change_summary: String::new(),
            },
            ostrel_backend::types::Seq::ZERO,
        )
        .await?;
    Ok(Box::new(move |_opened| Box::new(memory)))
}

/// Starts a node on `decorate`, waits until it says it is ready and stops it; every line it logged.
async fn lines_logged_by_a_node_on(decorate: DecorateBackend) -> Result<Captured, Box<dyn Error>> {
    let path = config_file("serving-token-warning", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve_decorated(&cli, &secrets, decorate, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        logs.until_logged("this node is ready").await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };
    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    probed?;
    served?;
    Ok(logs)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_started_on_a_backend_that_holds_a_contract_whose_op_forwards_the_token_warns_of_that_op_once()
-> Ok {
    let decorate = backend_holding_the_forwarding_contract().await?;

    let logs = lines_logged_by_a_node_on(decorate).await?;

    let warned: Vec<_> = logs
        .lines()
        .into_iter()
        .filter(|line| says(line, FORWARDING_WARNING))
        .collect();
    assert_eq!(warned.len(), 1, "one warning, for the one op: {warned:?}");
    assert_eq!(warned[0]["op"], FORWARDING_OP);
    assert_eq!(warned[0]["level"], "WARN");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_started_on_a_backend_with_no_contract_warns_of_no_op_forwarding_the_token() -> Ok {
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let decorate: DecorateBackend = Box::new(move |_opened| Box::new(memory));

    let logs = lines_logged_by_a_node_on(decorate).await?;

    assert!(
        logs.lines()
            .iter()
            .all(|line| !says(line, FORWARDING_WARNING)),
        "no op forwards a token on this node"
    );
    Ok(())
}

/// Reads `url` until it answers `expected`; fails at `FAILURE_BOUND` saying what it last saw.
async fn until_answered_as(
    url: &str,
    expected: (u16, String),
) -> Result<(u16, String), Box<dyn Error>> {
    let deadline = Instant::now() + FAILURE_BOUND;
    loop {
        let last = answered(url).await?;
        if last == expected {
            return Ok(last);
        }
        if Instant::now() >= deadline {
            return Err(
                format!("{url} never answered {expected:?}, and last said {last:?}").into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Reads `/readyz` until the only condition it names as failing is `contracts_loaded`, which is every other
/// startup step done; fails at `FAILURE_BOUND` saying what it last saw, and at once on a node that is ready.
async fn until_only_contracts_are_missing(url: &str) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + FAILURE_BOUND;
    loop {
        let last = answered(url).await?;
        if last.0 == 200 {
            return Err(
                "the node was ready while its contracts follower had not subscribed".into(),
            );
        }
        if last == (503, r#"{"failing":["contracts_loaded"]}"#.to_owned()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(
                format!("{url} never named only contracts_loaded, and last said {last:?}").into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_ready_only_once_its_contracts_follower_has_subscribed_and_then_answers_readyz_with_200_on_the_first_read()
-> Ok {
    let path = config_file("serving-ready-after-subscribed", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let (decorate, hold) = backend_holding_subscriptions().await?;

    let serving = serve_decorated(&cli, &secrets, decorate, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        tokio::time::timeout(FAILURE_BOUND, hold.until_calls(1))
            .await
            .map_err(|_elapsed| "the contracts follower never subscribed")?;
        logs.until_logged(BOUND).await?;
        let ops = logs
            .port("ops")
            .ok_or("the node did not log its ops port")?;
        let readyz = format!("http://127.0.0.1:{ops}/readyz");
        until_only_contracts_are_missing(&readyz).await?;
        let ready_while_held = logs
            .lines()
            .iter()
            .any(|line| says(line, "this node is ready"));

        hold.release();
        let ports = Ports::of_the_ready_node(&logs).await?;
        let first = answered(&format!("http://127.0.0.1:{}/readyz", ports.ops)).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((ready_while_held, first))
    };

    let (served, probed) = tokio::join!(Box::pin(serving), probing);

    assert_eq!(probed?, (false, (200, "ok".to_owned())));
    assert!(served.is_ok(), "a node that drained exits zero");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_contracts_follower_can_never_subscribe_still_drains_on_a_stop_signal() -> Ok {
    let path = config_file("serving-never-subscribed", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let (decorate, hold) = backend_holding_subscriptions().await?;

    let serving = tokio::time::timeout(
        FAILURE_BOUND,
        Box::pin(
            serve_decorated(&cli, &secrets, decorate, async move {
                let _asked = stopped.await;
            })
            .with_subscriber(logger_of(&logs)),
        ),
    );
    let probing = async {
        tokio::time::timeout(FAILURE_BOUND, hold.until_calls(1))
            .await
            .map_err(|_elapsed| "the contracts follower never subscribed")?;
        logs.until_logged(BOUND).await?;
        let ops = logs
            .port("ops")
            .ok_or("the node did not log its ops port")?;
        until_only_contracts_are_missing(&format!("http://127.0.0.1:{ops}/readyz")).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };

    let (served, probed) = tokio::join!(serving, probing);

    probed?;
    let drained = served.map_err(|_elapsed| "the node did not drain while its follower waited")?;
    assert!(drained.is_ok(), "a node that drained exits zero");
    assert!(
        !logs
            .lines()
            .iter()
            .any(|line| says(line, "this node is ready")),
        "the node said it was ready although it never subscribed"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_hands_the_backend_it_opened_to_its_decorator_once_and_runs_on_what_it_returns() -> Ok
{
    let path = config_file("serving-decorated", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let decorated = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&decorated);

    let serving = serve_decorated(
        &cli,
        &secrets,
        Box::new(move |opened| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            opened
        }),
        async move {
            let _asked = stopped.await;
        },
    )
    .with_subscriber(logger_of(&logs));
    let watching = async {
        logs.until_logged("this node is ready").await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };
    let (served, watched) = tokio::join!(Box::pin(serving), watching);
    served?;
    watched?;

    assert_eq!(decorated.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_decorator_returns_a_backend_that_cannot_answer_aborts_its_start_on_it() -> Ok
{
    let path = config_file("serving-decorated-unavailable", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let logs = Captured::default();

    let serving = serve_decorated(
        &cli,
        &secrets,
        Box::new(|_opened| {
            let unavailable = FaultyBackend::new(MemoryBackend::new(std::sync::Arc::new(
                ostrel_backend::SystemClock,
            )));
            unavailable.faults().make_unavailable(1);
            Box::new(unavailable)
        }),
        std::future::pending::<()>(),
    )
    .with_subscriber(logger_of(&logs));
    let served = tokio::time::timeout(FAILURE_BOUND, Box::pin(serving))
        .await
        .map_err(|_elapsed| "the node did not abort its start on the Backend of its decorator")?;

    assert!(
        matches!(served, Err(StartupAbort::BackendUnreadable(_))),
        "{served:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_gave_a_housekeeping_kind_up_drains_and_exits_with_the_abort_that_names_it()
-> Ok {
    let yaml = format!("{}housekeeping:\n  sweep_interval: 100ms\n", config());
    let path = config_file("serving-given-up-kind", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let logs = Captured::default();

    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let faulty = FaultyBackend::new(memory);
    faulty
        .faults()
        .panic_pass_of(PassOf::Sweeper(SweepKind::Audit), 1_000);

    let serving = serve_decorated(
        &cli,
        &secrets,
        Box::new(move |_opened| Box::new(faulty)),
        std::future::pending::<()>(),
    )
    .with_subscriber(logger_of(&logs));
    let served = tokio::time::timeout(FAILURE_BOUND, Box::pin(serving))
        .await
        .map_err(|_elapsed| "the node kept serving after it gave a kind up")?;

    let Err(StartupAbort::HousekeepingGivenUp { kind }) = &served else {
        return Err(format!("expected the abort of a given up kind, got {served:?}").into());
    };
    assert_eq!(kind, "sweeper:audit");
    assert_eq!(
        served.unwrap_err().to_string(),
        "the node drained and ends: its housekeeping loop sweeper:audit was given up, and nothing else repairs it"
    );
    assert!(
        logs.lines()
            .iter()
            .any(|line| says(line, "this node drained")),
        "the node ended without draining"
    );
    Ok(())
}

/// The mutations that fail it: a node that gave a kind up answers `/livez` with anything but 200, or `/readyz` with
/// 200. The drain is held open by a pass of another kind that is in flight and never finishes until the test
/// releases it, so the ports are read while the node is draining with the kind given up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_gave_a_kind_up_is_live_and_not_ready_while_it_drains() -> Ok {
    let yaml = format!(
        "{}housekeeping:\n  sweep_interval: 100ms\n  reaper_interval: 100ms\nnode:\n  drain_timeout: 1h\n",
        config()
    );
    let path = config_file("serving-given-up-kind-probes", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let logs = Captured::default();
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let faulty = FaultyBackend::new(memory);
    let in_flight = faulty
        .faults()
        .hold_pass_of(PassOf::Reaper(ostrel_backend::types::ExpiryKind::Queue));
    faulty
        .faults()
        .panic_pass_of(PassOf::Sweeper(SweepKind::Audit), 1_000);

    let serving = tokio::time::timeout(
        FAILURE_BOUND,
        Box::pin(
            serve_decorated(
                &cli,
                &secrets,
                Box::new(move |_opened| Box::new(faulty)),
                std::future::pending::<()>(),
            )
            .with_subscriber(logger_of(&logs)),
        ),
    );
    let probing = async {
        logs.until_logged("this node is ready").await?;
        let ports = Ports::of_the_ready_node(&logs).await?;
        tokio::time::timeout(FAILURE_BOUND, in_flight.until_calls(1))
            .await
            .map_err(|_elapsed| "no pass of the reaper was in flight")?;
        logs.until_logged("this node drains and ends: a housekeeping loop was given up")
            .await?;
        let ops = format!("http://127.0.0.1:{}", ports.ops);
        let readiness = until_answered_as(
            &format!("{ops}/readyz"),
            (
                503,
                r#"{"failing":["not_draining","tasks_running"]}"#.to_owned(),
            ),
        )
        .await?;
        let alive = answered(&format!("{ops}/livez")).await?;
        in_flight.release();
        Ok::<_, Box<dyn Error>>((alive, readiness))
    };
    let (served, probed) = tokio::join!(serving, probing);

    let (alive, readiness) = probed?;
    assert_eq!(alive, (200, "ok".to_owned()));
    assert_eq!(
        readiness,
        (
            503,
            r#"{"failing":["not_draining","tasks_running"]}"#.to_owned()
        )
    );
    let served = served.map_err(|_elapsed| "the node did not end")?;
    assert!(
        matches!(&served, Err(StartupAbort::HousekeepingGivenUp { kind }) if kind == "sweeper:audit"),
        "{served:?}"
    );
    Ok(())
}

/// The config hash a node recorded in its `node.started` audit line, for a node whose client registry file
/// holds `clients`.
async fn config_hash_of_a_node_whose_client_file_holds(
    registry: &Path,
    clients: &str,
) -> Result<String, Box<dyn Error>> {
    std::fs::write(registry, clients)?;
    let yaml = config().replace(
        "    signing_keys_env:",
        &format!(
            "    clients_files: ['{}']\n    signing_keys_env:",
            registry.display()
        ),
    );
    let path = config_file("hash-node", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        logs.until_logged("this node is ready").await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };
    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    probed?;
    served?;
    let recorded: Vec<String> = logs
        .lines()
        .iter()
        .map(ToString::to_string)
        .filter(|line| line.contains("config_hash"))
        .collect();
    let [line] = recorded.as_slice() else {
        return Err(format!("expected one node.started line, got {recorded:?}").into());
    };
    let start = line.find("sha256:").ok_or("the line names no hash")?;
    line.get(start..start + "sha256:".len() + 64)
        .map(str::to_owned)
        .ok_or_else(|| "the hash is cut short".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_nodes_whose_client_files_differ_record_two_config_hashes_and_equal_files_one() -> Ok {
    let registry = config_file("hash-clients", "")?;
    let held =
        |clients: &'static str| config_hash_of_a_node_whose_client_file_holds(&registry, clients);
    let one = held("- id: billing-app\n").await?;
    let same = held("- id: billing-app\n").await?;
    let other = held("- id: billing-app\n  enabled: false\n").await?;

    assert_eq!(one, same);
    assert_ne!(one, other);
    Ok(())
}

const SERVES: &str = "this node serves a port";
const BOUND: &str = "this node bound a port";
const LISTENS: &str = "this node listens on a port";

/// The `address` of each line of `lines` that says `msg`, in the order they were logged.
fn addresses_of(lines: &[serde_json::Value], msg: &str) -> Vec<String> {
    lines
        .iter()
        .filter(|line| line["msg"] == msg)
        .filter_map(|line| line["address"].as_str().map(str::to_owned))
        .collect()
}

/// Where the first line of `lines` that says `msg` of `address` is.
fn position_of(lines: &[serde_json::Value], msg: &str, address: &str) -> Option<usize> {
    lines
        .iter()
        .position(|line| line["msg"] == msg && line["address"] == address)
}

/// A config of two gRPC Listeners, the second on `second`.
fn config_with_second_listener(second: &str) -> String {
    config().replacen(
        "control:\n  bind",
        &format!("  - name: second\n    kind: grpc\n    bind: {second}\ncontrol:\n  bind"),
        1,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_binds_every_port_before_any_of_its_control_and_data_ports_serves() -> Ok {
    let path = config_file(
        "serving-bind-before-serve",
        &config_with_second_listener("127.0.0.1:0"),
    )?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let watching = async {
        logs.until_logged("this node is ready").await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };
    let (served, watched) = tokio::join!(Box::pin(serving), watching);
    served?;
    watched?;

    let lines = logs.lines();
    let bound = addresses_of(&lines, BOUND);
    assert_eq!(
        bound.len(),
        4,
        "ops, control and two data listeners: {bound:?}"
    );
    let last_bound = bound
        .iter()
        .filter_map(|address| position_of(&lines, BOUND, address))
        .max()
        .ok_or("no port was bound")?;
    for address in &bound[1..] {
        let listening_at = position_of(&lines, LISTENS, address)
            .ok_or_else(|| format!("{address} was bound and never listened: {lines:?}"))?;
        let serving_at = position_of(&lines, SERVES, address)
            .ok_or_else(|| format!("{address} was bound and never served: {lines:?}"))?;
        assert!(
            last_bound < listening_at,
            "{address} listened before every port was bound: {lines:?}"
        );
        assert!(
            listening_at < serving_at,
            "{address} served before it listened: {lines:?}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_second_data_listener_cannot_bind_served_on_none_of_its_control_and_data_ports()
-> Ok {
    let held = std::net::TcpListener::bind("127.0.0.1:0")?;
    let path = config_file(
        "serving-second-listener-held",
        &config_with_second_listener(&held.local_addr()?.to_string()),
    )?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let logs = Captured::default();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending()))
        .with_subscriber(logger_of(&logs))
        .await;

    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(format!(
            "cannot bind {}: Address already in use (os error 98)",
            held.local_addr()?
        ))
    );
    let lines = logs.lines();
    let bound = addresses_of(&lines, BOUND);
    assert_eq!(
        bound.len(),
        3,
        "ops, control and the first data listener: {bound:?}"
    );
    assert_eq!(
        addresses_of(&lines, SERVES)
            .into_iter()
            .filter(|address| bound[1..].contains(address))
            .count(),
        0,
        "a control or data port served although the node did not start: {lines:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_refuses_to_start_on_a_config_whose_client_auth_listener_has_no_auth_client_section()
-> Ok {
    let without_client_auth = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
";
    let path = config_file("serving-no-client-auth", without_client_auth)?;
    let cli = cli(&path)?;
    let secrets = secrets();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

    assert!(
        matches!(aborted, Err(StartupAbort::Config(_))),
        "the config's validation is what refuses it"
    );
    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(
            "`listeners[0].require_client_auth`: needs the `auth.client` section, which the config does not have"
                .to_owned()
        )
    );
    Ok(())
}

/// An issuer that accepts the connection of a fetch and then says nothing, for as long as the test holds it.
struct SilentIssuer {
    base: String,
    connected: tokio::sync::mpsc::UnboundedReceiver<tokio::net::TcpStream>,
}

impl SilentIssuer {
    async fn bind() -> Result<Self, Box<dyn Error>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let (connections, connected) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _peer)) = listener.accept().await {
                if connections.send(stream).is_err() {
                    break;
                }
            }
        });
        Ok(Self { base, connected })
    }

    /// The connection of the next fetch, which stays open and unanswered while the test keeps it.
    async fn fetch_arrives(&mut self) -> Result<tokio::net::TcpStream, Box<dyn Error>> {
        tokio::time::timeout(FAILURE_BOUND, self.connected.recv())
            .await
            .map_err(|_elapsed| "the node never fetched the keys of its issuer")?
            .ok_or_else(|| "the issuer stopped listening".into())
    }
}

/// The config of a node whose control issuer is `control`, with a federation entry at `federation` and a user
/// issuer at `user` where given. Each is an address of an issuer double, so no node of these tests asks a real
/// host for keys.
fn config_trusting(
    control: &SilentIssuer,
    federation: Option<&SilentIssuer>,
    user: Option<&SilentIssuer>,
) -> String {
    let mut yaml = config()
        .replace("https://login.acme.com", &control.base)
        .replace(
            "        audiences: [ostrel]",
            &format!(
                "        jwks_uri: {}/keys\n        audiences: [ostrel]",
                control.base
            ),
        );
    if let Some(federation) = federation {
        yaml = yaml.replace(
            &format!("    signing_keys_env: {SIGNING_KEYS_VAR}\n"),
            &format!(
                "    signing_keys_env: {SIGNING_KEYS_VAR}\n    federation:\n      - name: workloads\n        issuer: {base}\n        jwks_uri: {base}/keys\n        audience: ostrel\n        client_id: claims.sub\n",
                base = federation.base
            ),
        );
    }
    if let Some(user) = user {
        yaml = format!(
            "{yaml}  user:\n    issuers:\n      - name: people\n        issuer: {base}\n        jwks_uri: {base}/keys\n        audiences: [ostrel]\n",
            base = user.base
        );
    }
    yaml
}

/// Runs a node of `yaml` and `probing` it, then stops it and returns what the probe returned once the node
/// drained with a zero exit.
async fn served_while<T, Fut>(
    name: &str,
    yaml: &str,
    probing: impl FnOnce(Captured) -> Fut,
) -> Result<T, Box<dyn Error>>
where
    Fut: Future<Output = Result<T, Box<dyn Error>>>,
{
    let path = config_file(name, yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let probed = probing(logs.clone()).await;
        let _asked = stop.send(());
        probed
    };

    let (served, probed) = tokio::join!(Box::pin(serving), probing);

    assert!(served.is_ok(), "a node that drained exits zero");
    probed
}

/// Whether the connection a fetch made is still open and unanswered: the request it sent is read, and nothing
/// more arrives and nothing closes it.
async fn is_held_open(held: &tokio::net::TcpStream) -> Result<bool, Box<dyn Error>> {
    held.readable().await?;
    loop {
        match held.try_read(&mut [0_u8; 1024]) {
            Ok(0) => return Ok(false),
            Ok(_request) => {}
            Err(not_yet) if not_yet.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(failed) => return Err(failed.into()),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_fetches_the_keys_of_its_issuers_at_startup_and_is_ready_while_the_fetch_is_held()
-> Ok {
    let mut issuer = SilentIssuer::bind().await?;
    let yaml = config_trusting(&issuer, None, None);

    let (ready, still_held) = served_while("serving-warm-jwks", &yaml, |logs| async move {
        let held = issuer.fetch_arrives().await?;
        let ports = Ports::of_the_ready_node(&logs).await?;
        let ready = ready(&format!("http://127.0.0.1:{}/readyz", ports.ops)).await?;
        Ok((ready, is_held_open(&held).await?))
    })
    .await?;

    assert_eq!(ready, (200, "ok".to_owned()));
    assert!(
        still_held,
        "the node was ready only after the fetch ended, not while the issuer still held it"
    );
    Ok(())
}

/// Reads what the node sent on `held` until it closes the connection; fails at `FAILURE_BOUND` if it never does.
async fn until_closed(mut held: tokio::net::TcpStream) -> Result<(), Box<dyn Error>> {
    use tokio::io::AsyncReadExt as _;
    let mut buffer = [0_u8; 1024];
    tokio::time::timeout(FAILURE_BOUND, async {
        loop {
            if held.read(&mut buffer).await? == 0 {
                return Ok::<_, io::Error>(());
            }
        }
    })
    .await
    .map_err(|_elapsed| "the node never closed the fetch its warm-up held")??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_is_stopped_ends_the_fetch_its_warm_up_holds() -> Ok {
    let mut issuer = SilentIssuer::bind().await?;
    let yaml = config_trusting(&issuer, None, None);
    let path = config_file("serving-stop-ends-warm-up", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let held = issuer.fetch_arrives().await?;
        let _ports = Ports::of_the_ready_node(&logs).await?;
        let _asked = stop.send(());
        until_closed(held).await
    };

    let (served, probed) = tokio::join!(Box::pin(serving), probing);

    probed?;
    assert!(served.is_ok(), "a node that drained exits zero");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_fetches_the_keys_of_the_issuers_of_its_control_port() -> Ok {
    let mut control = SilentIssuer::bind().await?;
    let yaml = config_trusting(&control, None, None);

    served_while("serving-warm-control", &yaml, |_logs| async move {
        control.fetch_arrives().await.map(drop)
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_fetches_the_keys_of_its_federation_entries() -> Ok {
    let control = SilentIssuer::bind().await?;
    let mut federation = SilentIssuer::bind().await?;
    let yaml = config_trusting(&control, Some(&federation), None);

    served_while("serving-warm-federation", &yaml, |_logs| async move {
        federation.fetch_arrives().await.map(drop)
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_fetches_the_keys_of_its_user_issuers_with_the_others() -> Ok {
    let control = SilentIssuer::bind().await?;
    let mut user = SilentIssuer::bind().await?;
    let yaml = config_trusting(&control, None, Some(&user));

    served_while("serving-warm-user", &yaml, |_logs| async move {
        user.fetch_arrives().await.map(drop)
    })
    .await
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

/// A logger that writes the lines of a node to `logs`.
fn logger_of(logs: &Captured) -> impl tracing::Subscriber + Send + Sync + 'static {
    ostrel::telemetry::json_subscriber(tracing_subscriber::filter::LevelFilter::INFO, logs.clone())
}

/// Runs a node of `config`, with `extra` appended to it, until its ops port has answered `/metrics`, and
/// returns what it answered and what the node's own task logged on the way.
async fn scraped_and_logged(
    name: &str,
    extra: &str,
) -> Result<(String, Vec<serde_json::Value>), Box<dyn Error>> {
    let path = config_file(name, &format!("{}{extra}", config()))?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let captured = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&captured));
    let scraping = async {
        let ports = Ports::of_the_ready_node(&captured).await?;
        let ops = format!("http://127.0.0.1:{}", ports.ops);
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

/// A migrated in-memory Backend that already holds the live registration of a responder of `acme.orders.v1.Orders/Create`
/// in the group `blue`, as a Backend that another node took it to does, and the decoration that gives it to a node.
async fn backend_holding_a_registration() -> Result<DecorateBackend, Box<dyn Error>> {
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    memory
        .register(ostrel_backend::types::Registration {
            reg_id: ostrel_gateway_proto::identifiers::RegId::generate(),
            client_id: "orders-app".to_owned(),
            session_id: ostrel_backend::types::SessionId::try_from("session-1")?,
            node_id: ostrel_gateway_proto::identifiers::NodeId::generate(),
            group: "blue".parse()?,
            ops: vec!["acme.orders.v1.Orders/Create".parse()?],
            capacity: 4,
            labels: std::collections::BTreeMap::new(),
            lease_ttl: Duration::from_secs(3_600),
            sdk: None,
        })
        .await?;
    Ok(Box::new(move |_opened| Box::new(memory)))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_holds_the_sampler_lease_exposes_the_cluster_gauges_with_no_node_label_by_the_time_it_is_ready()
-> Ok {
    let path = config_file("serving-cluster-gauges", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let captured = Captured::default();
    let serving = serve_decorated(
        &cli,
        &secrets,
        backend_holding_a_registration().await?,
        async move {
            let _asked = stopped.await;
        },
    )
    .with_subscriber(logger_of(&captured));
    let scraping = async {
        let ports = Ports::of_the_ready_node(&captured).await?;
        let metrics = answered(&format!("http://127.0.0.1:{}/metrics", ports.ops)).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(metrics.1)
    };
    let (served, scraped) = tokio::join!(Box::pin(serving), scraping);
    served?;
    let exposition = scraped?;

    for expected in [
        "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 1",
        "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\",group=\"blue\"} 4",
    ] {
        assert!(
            exposition.lines().any(|line| line == expected),
            "the holder exposes {expected}: {exposition}"
        );
    }
    assert!(
        exposition
            .lines()
            .filter(|line| line.starts_with("ostrel_build_info{"))
            .all(|line| line.contains("node=\"")),
        "every other metric keeps its node label"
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
async fn a_node_configured_to_export_spans_serves_and_does_not_say_that_it_exports_none() -> Ok {
    let (exposition, logged) = scraped_and_logged(
        "serving-otlp",
        "observability:\n  otlp:\n    endpoint: http://127.0.0.1:4317\n",
    )
    .await?;

    assert!(
        exposition.contains("ostrel_backend_requests_seconds"),
        "the node served its metrics: {exposition}"
    );
    assert!(
        !logged.iter().any(|line| line["msg"]
            .as_str()
            .is_some_and(|msg| msg.starts_with("observability.otlp"))),
        "{logged:?}"
    );
    Ok(())
}

/// The record a TLS listener sends before it ends the connection of a client that opened with something
/// other than a TLS handshake: a fatal alert, `decode_error`.
const TLS_FATAL_ALERT: [u8; 7] = [0x15, 3, 3, 0, 2, 2, 50];
const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_SETTINGS: u8 = 0x4;
const FLAG_ACK: u8 = 0x1;
const SETTING_MAX_CONCURRENT_STREAMS: u16 = 0x3;

/// The number of concurrent streams the node at `address` says a connection to it may have open, read from
/// the first SETTINGS frame it sends to an HTTP/2 client, or none if that frame sets no limit.
async fn advertised_streams(address: &str) -> Result<Option<u32>, Box<dyn Error>> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let read = async {
        let mut client = tokio::net::TcpStream::connect(address).await?;
        client.write_all(H2_PREFACE).await?;
        client
            .write_all(&[0, 0, 0, FRAME_SETTINGS, 0, 0, 0, 0, 0])
            .await?;
        loop {
            let mut header = [0_u8; 9];
            client.read_exact(&mut header).await?;
            let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
            let mut payload = vec![0_u8; usize::try_from(length)?];
            client.read_exact(&mut payload).await?;
            if header[3] != FRAME_SETTINGS || header[4] & FLAG_ACK != 0 {
                continue;
            }
            let (settings, _rest) = payload.as_chunks::<6>();
            for &[id_high, id_low, v0, v1, v2, v3] in settings {
                if u16::from_be_bytes([id_high, id_low]) == SETTING_MAX_CONCURRENT_STREAMS {
                    return Ok(Some(u32::from_be_bytes([v0, v1, v2, v3])));
                }
            }
            return Ok::<_, Box<dyn Error>>(None);
        }
    };
    tokio::time::timeout(FAILURE_BOUND, read)
        .await
        .map_err(|_elapsed| format!("{address} sent no SETTINGS frame in time"))?
}

#[tokio::test(flavor = "multi_thread")]
async fn each_data_listener_advertises_its_own_limit_of_concurrent_streams_and_the_default_when_unset()
-> Ok {
    let yaml = config_with_second_listener("127.0.0.1:0").replacen(
        "    bind: 127.0.0.1:0\n  - name: second",
        "    bind: 127.0.0.1:0\n    max_concurrent_streams_per_connection: 3\n  - name: second",
        1,
    );
    let path = config_file("serving-stream-limits", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        logs.until_logged("this node is ready").await?;
        let bound = addresses_of(&logs.lines(), BOUND);
        let first = advertised_streams(bound.get(2).ok_or("no first listener")?).await;
        let second = advertised_streams(bound.get(3).ok_or("no second listener")?).await;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((first?, second?))
    };
    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    served?;

    assert_eq!(probed?, (Some(3), Some(1000)));
    Ok(())
}

/// A connection to `address` that has been served its first frame and is kept open until it is dropped.
async fn held_open(address: &str) -> Result<tokio::net::TcpStream, Box<dyn Error>> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let held = async {
        let mut client = tokio::net::TcpStream::connect(address).await?;
        client.write_all(H2_PREFACE).await?;
        client
            .write_all(&[0, 0, 0, FRAME_SETTINGS, 0, 0, 0, 0, 0])
            .await?;
        let mut header = [0_u8; 9];
        client.read_exact(&mut header).await?;
        Ok::<_, Box<dyn Error>>(client)
    };
    tokio::time::timeout(FAILURE_BOUND, held)
        .await
        .map_err(|_elapsed| format!("{address} served no frame in time"))?
}

fn connections_gauge(exposition: &str, listener: &str) -> Option<String> {
    let label = format!("listener=\"{listener}\"");
    exposition
        .lines()
        .find(|line| line.starts_with("ostrel_connections{") && line.contains(&label))
        .and_then(|line| line.rsplit_once(' '))
        .map(|(_series, value)| value.to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_counts_the_connections_each_listener_and_the_control_port_hold_and_none_for_the_ops_port()
-> Ok {
    let path = config_file("serving-connections", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let scraping = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let ops = format!("http://127.0.0.1:{}/metrics", ports.ops);
        let before = answered(&ops).await?.1;
        let on = |port: u16| format!("127.0.0.1:{port}");
        let data = held_open(&on(ports.data)).await?;
        let other_data = held_open(&on(ports.data)).await?;
        let control = held_open(&on(ports.control)).await?;
        let during = answered(&ops).await?.1;
        drop((data, other_data, control));
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((before, during))
    };
    let (served, scraped) = tokio::join!(Box::pin(serving), scraping);
    served?;
    let (before, during) = scraped?;

    assert_eq!(
        connections_gauge(&before, "internal").as_deref(),
        Some("0"),
        "{before}"
    );
    assert_eq!(
        connections_gauge(&before, "control").as_deref(),
        Some("0"),
        "{before}"
    );
    assert_eq!(
        connections_gauge(&during, "internal").as_deref(),
        Some("2"),
        "{during}"
    );
    assert_eq!(
        connections_gauge(&during, "control").as_deref(),
        Some("1"),
        "{during}"
    );
    assert!(
        before
            .lines()
            .any(|line| line.starts_with("ostrel_sessions{node=\"") && line.ends_with("} 0")),
        "a node with no Session shows zero: {before}"
    );
    assert_eq!(
        during
            .lines()
            .filter(|line| line.starts_with("ostrel_connections{"))
            .count(),
        2,
        "the ops port has no series: {during}"
    );
    Ok(())
}

/// Sends one HTTP/1.1 request to `address` and answers the status line.
async fn status_of(address: &str, request: &str) -> Result<String, Box<dyn Error>> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let exchange = async {
        let mut client = tokio::net::TcpStream::connect(address).await?;
        client.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).await?;
        Ok::<_, Box<dyn Error>>(String::from_utf8_lossy(&answer).into_owned())
    };
    let answer = tokio::time::timeout(FAILURE_BOUND, exchange)
        .await
        .map_err(|_elapsed| format!("{address} did not answer in time"))??;
    Ok(answer.lines().next().unwrap_or_default().to_owned())
}

fn failures_counted(exposition: &str, surface: &str, reason: &str) -> Option<String> {
    let labels = [
        format!("surface=\"{surface}\""),
        format!("reason=\"{reason}\""),
    ];
    exposition
        .lines()
        .find(|line| {
            line.starts_with("ostrel_auth_failures_total{")
                && labels.iter().all(|label| line.contains(label))
        })
        .and_then(|line| line.rsplit_once(' '))
        .map(|(_series, value)| value.to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_counts_the_credentials_its_control_port_and_token_endpoint_refuse() -> Ok {
    let path = config_file("serving-auth-failures", &config())?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let scraping = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let ops = format!("http://127.0.0.1:{}/metrics", ports.ops);
        let before = answered(&ops).await?.1;
        let control = status_of(
            &format!("127.0.0.1:{}", ports.control),
            "GET /api/v1/contracts HTTP/1.1\r\nHost: node\r\nConnection: close\r\n\r\n",
        )
        .await?;
        let form = "grant_type=client_credentials";
        let token = status_of(
            &format!("127.0.0.1:{}", ports.data),
            &format!(
                "POST /oauth2/token HTTP/1.1\r\nHost: node\r\nConnection: close\r\n\
                 Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{form}",
                form.len()
            ),
        )
        .await?;
        let after = answered(&ops).await?.1;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((before, control, token, after))
    };
    let (served, scraped) = tokio::join!(Box::pin(serving), scraping);
    served?;
    let (before, control, token, after) = scraped?;

    assert!(control.contains("401"), "{control}");
    assert!(token.contains("401"), "{token}");
    assert_eq!(failures_counted(&before, "control", "missing"), None);
    assert_eq!(
        failures_counted(&after, "control", "missing").as_deref(),
        Some("1"),
        "{after}"
    );
    assert_eq!(
        failures_counted(&after, "token", "missing").as_deref(),
        Some("1"),
        "{after}"
    );
    Ok(())
}

/// What the metrics of a node with the listener config `yaml` show before and after `refuse` sent a call without a
/// credential to the port of its one data Listener.
async fn scraped_around_a_call_without_a_credential<Refusing, Refused>(
    name: &str,
    yaml: &str,
    refuse: Refusing,
) -> Result<(String, String), Box<dyn Error>>
where
    Refusing: FnOnce(u16) -> Refused,
    Refused: Future<Output = Result<(), Box<dyn Error>>>,
{
    let path = config_file(name, yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let scraping = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let ops = format!("http://127.0.0.1:{}/metrics", ports.ops);
        let before = answered(&ops).await?.1;
        refuse(ports.data).await?;
        let after = answered(&ops).await?.1;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((before, after))
    };
    let (served, scraped) = tokio::join!(Box::pin(serving), scraping);
    served?;
    scraped
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grpc_listener_counts_a_call_credential_it_refuses_under_the_grpc_surface() -> Ok {
    use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
    use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;

    let (before, after) = scraped_around_a_call_without_a_credential(
        "serving-grpc-call-credential",
        &config(),
        |port| async move {
            let channel =
                tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}"))?
                    .connect()
                    .await?;
            let refused = GatewayClient::new(channel)
                .get_call(GetCallRequest::default())
                .await
                .err()
                .ok_or("a call without a credential was served")?;
            assert_eq!(refused.code(), tonic::Code::Unauthenticated, "{refused:?}");
            Ok(())
        },
    )
    .await?;

    assert_eq!(
        failures_counted(&before, "grpc", "missing"),
        None,
        "{before}"
    );
    assert_eq!(
        failures_counted(&after, "grpc", "missing").as_deref(),
        Some("1"),
        "{after}"
    );
    assert_eq!(failures_counted(&after, "http", "missing"), None, "{after}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_http_listener_counts_a_call_credential_it_refuses_under_the_http_surface() -> Ok {
    let yaml = config().replacen("    kind: grpc\n", "    kind: http\n", 1);

    let (before, after) = scraped_around_a_call_without_a_credential(
        "serving-http-call-credential",
        &yaml,
        |port| async move {
            let status = status_of(
                &format!("127.0.0.1:{port}"),
                "POST /v1/ops/acme.orders.v1.Orders/Create HTTP/1.1\r\nHost: node\r\n\
                 Connection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
            )
            .await?;
            assert!(status.contains("401"), "{status}");
            Ok(())
        },
    )
    .await?;

    assert_eq!(
        failures_counted(&before, "http", "missing"),
        None,
        "{before}"
    );
    assert_eq!(
        failures_counted(&after, "http", "missing").as_deref(),
        Some("1"),
        "{after}"
    );
    assert_eq!(failures_counted(&after, "grpc", "missing"), None, "{after}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_and_ops_ports_advertise_one_hundred_concurrent_streams_whatever_a_data_listener_is_given()
-> Ok {
    let yaml = config().replacen(
        "    kind: grpc\n    bind: 127.0.0.1:0\n",
        "    kind: grpc\n    bind: 127.0.0.1:0\n    max_concurrent_streams_per_connection: 7\n",
        1,
    );
    let path = config_file("serving-fixed-stream-limits", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let on = |port: u16| format!("127.0.0.1:{port}");
        let data = advertised_streams(&on(ports.data)).await;
        let control = advertised_streams(&on(ports.control)).await;
        let ops = advertised_streams(&on(ports.ops)).await;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((data?, control?, ops?))
    };
    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    served?;

    assert_eq!(probed?, (Some(7), Some(100), Some(100)));
    Ok(())
}

fn certificate_files(name: &str) -> Result<(PathBuf, PathBuf, String), Box<dyn Error>> {
    let issued = rcgen::generate_simple_self_signed(vec![name.to_owned()])?;
    let id = uuid::Uuid::now_v7();
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let cert = tmp.join(format!("serving-{id}-cert.pem"));
    let key = tmp.join(format!("serving-{id}-key.pem"));
    std::fs::write(&cert, issued.cert.pem())?;
    std::fs::write(&key, issued.signing_key.serialize_pem())?;
    Ok((cert, key, issued.cert.pem()))
}

fn with_tls_on_the_first_listener(yaml: &str, cert: &Path, key: &Path) -> String {
    yaml.replacen(
        "    kind: grpc\n    bind: 127.0.0.1:0\n",
        &format!(
            "    kind: grpc\n    bind: 127.0.0.1:0\n    tls:\n      cert_file: {}\n      key_file: {}\n",
            cert.display(),
            key.display()
        ),
        1,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_listener_names_tls_files_it_cannot_load_refuses_to_start_naming_the_key() -> Ok
{
    let (cert, _key, _pem) = certificate_files("ostrel.test")?;
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-such-key.pem");
    let yaml = with_tls_on_the_first_listener(&config(), &cert, &missing);
    let path = config_file("serving-bad-tls", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();

    let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

    assert!(
        matches!(aborted, Err(StartupAbort::Tls(_))),
        "a listener that cannot load its TLS material is no start"
    );
    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(format!(
            "listeners[0].tls.key_file: cannot read `{}`: entity not found",
            missing.display()
        ))
    );
    Ok(())
}

/// Everything the node at `address` sends to a client that opens a plaintext HTTP/2 connection, until it
/// ends the connection. The client's bytes leave in one write, so the node has read every one of them when it
/// closes and the close is orderly: bytes still unread at the close would make the kernel reset the connection
/// and discard what the node had sent.
async fn sent_to_a_plaintext_http2_client(address: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut client = tokio::net::TcpStream::connect(address).await?;
    let mut opening = H2_PREFACE.to_vec();
    opening.extend_from_slice(&[0, 0, 0, FRAME_SETTINGS, 0, 0, 0, 0, 0]);
    client.write_all(&opening).await?;
    let mut received = Vec::new();
    tokio::time::timeout(FAILURE_BOUND, client.read_to_end(&mut received))
        .await
        .map_err(|_elapsed| {
            format!("the node never ended the connection of a client that spoke no TLS; it had sent {received:?}")
        })??;
    Ok(received)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_serves_tls_on_the_listener_that_names_it_and_plaintext_on_the_one_that_does_not()
-> Ok {
    let (cert, key, _pem) = certificate_files("ostrel.test")?;
    let yaml =
        with_tls_on_the_first_listener(&config_with_second_listener("127.0.0.1:0"), &cert, &key);
    let path = config_file("serving-tls-and-plain", &yaml)?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        logs.until_logged("this node is ready").await?;
        let bound = addresses_of(&logs.lines(), BOUND);
        let with_tls = bound.get(2).ok_or("no first listener")?;
        let without = bound.get(3).ok_or("no second listener")?;
        let secured = sent_to_a_plaintext_http2_client(with_tls).await;
        let plain = advertised_streams(without).await;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((secured?, plain?))
    };
    let (served, probed) = tokio::join!(Box::pin(serving), probing);
    served?;

    let (secured, plain) = probed?;
    assert_eq!(
        secured, TLS_FATAL_ALERT,
        "the listener with TLS answers a plaintext client with a TLS alert and ends the connection"
    );
    assert_eq!(
        plain,
        Some(1000),
        "the listener without TLS serves plaintext"
    );
    Ok(())
}

/// What the audit log says of a record it gave up appending, and of which record.
const NOT_STORED: &str =
    "the audit record was not stored in the Backend; its log line is its only copy";

/// Whether `logs` holds the line that says the record of `action` was not stored, with `why`.
fn says_not_stored(logs: &Captured, action: &str, why: &str) -> bool {
    logs.lines().iter().any(|line| {
        says(line, NOT_STORED)
            && line.get("action").and_then(serde_json::Value::as_str) == Some(action)
            && line.get("error").and_then(serde_json::Value::as_str) == Some(why)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_drains_waits_for_its_audit_log_and_reports_the_record_the_backend_never_appended()
-> Ok {
    let path = config_file(
        "serving-audit-finish",
        &format!(
            "{}node:\n  drain_timeout: 2s\n  stream_drain_grace: 1s\n  shutdown_grace: 1s\n",
            config()
        ),
    )?;
    let cli = cli(&path)?;
    let secrets = secrets();
    let memory = MemoryBackend::new(std::sync::Arc::new(ostrel_backend::SystemClock));
    memory.migrate(ostrel_backend::LAYOUT_VERSION).await?;
    let faulty = FaultyBackend::new(memory);
    let appends = faulty.faults().hold_audit_appends();
    let decorate: DecorateBackend = Box::new(move |_opened| Box::new(faulty));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();

    let serving = tokio::time::timeout(
        FAILURE_BOUND,
        Box::pin(
            serve_decorated(&cli, &secrets, decorate, async move {
                let _asked = stopped.await;
            })
            .with_subscriber(logger_of(&logs)),
        ),
    );
    let probing = async {
        logs.until_logged("this node is ready").await?;
        tokio::time::timeout(FAILURE_BOUND, appends.until_calls(1))
            .await
            .map_err(|_elapsed| "the node never appended its first record")?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(())
    };
    let (served, probed) = tokio::join!(serving, probing);

    probed?;
    served.map_err(|_elapsed| "the node did not end")??;
    assert!(
        says_not_stored(
            &logs,
            "node.started",
            "the node stopped before the Backend answered"
        ),
        "{:?}",
        logs.lines()
    );
    Ok(())
}
