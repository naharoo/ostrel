//! A node `ostrel dev` starts, as a developer meets it: what it prints before it listens, what it lets in,
//! and that nothing `serve` runs can be made to behave like it.

use std::error::Error;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use clap::Parser as _;
use ostrel::cli::Cli;
use ostrel::dev::banner;
use ostrel::dev::settings::DevSettings;
use ostrel::node::{StartupAbort, dev, serve};
use ostrel::run::{Exit, run};
use ostrel_config::SecretSource;
use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use tonic::Code;
use tonic::metadata::MetadataValue;
use tonic::transport::Channel;

type Ok = Result<(), Box<dyn Error>>;

#[path = "common/captured.rs"]
mod captured;
#[path = "common/ports.rs"]
mod ports;
#[path = "common/waiting.rs"]
mod waiting;

use captured::Captured;
use tracing::instrument::WithSubscriber as _;

/// How many ports the node that logged `logs` said it bound.
fn bound_count(logs: &Captured) -> usize {
    logs.lines()
        .iter()
        .filter(|line| ports::says(line, "this node bound a port"))
        .count()
}

/// A logger that writes the lines of a node to `logs`.
fn logger_of(logs: &Captured) -> impl tracing::Subscriber + Send + Sync + 'static {
    ostrel::telemetry::json_subscriber(tracing_subscriber::filter::LevelFilter::INFO, logs.clone())
}

/// The ports one node of these tests serves, as the node logged them: every node binds port zero.
struct Ports {
    data: u16,
    control: Option<u16>,
    ops: u16,
}

impl Ports {
    /// Every port the node bound.
    fn all(&self) -> Vec<u16> {
        [Some(self.ops), self.control, Some(self.data)]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The ports of the node that logged `logs`, once it said it is ready.
    async fn of_the_ready_node(logs: &Captured) -> Result<Self, Box<dyn Error>> {
        logs.until_logged("this node is ready").await?;
        let bound = |port: &'static str| {
            logs.port(port)
                .ok_or_else(|| format!("the node did not log its {port} port"))
        };
        Ok(Self {
            ops: bound("ops")?,
            control: logs.port("control"),
            data: bound("listener")?,
        })
    }
}

fn config_file(name: &str, yaml: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dev-{name}-{}.yaml", uuid::Uuid::now_v7()));
    std::fs::write(&path, yaml)?;
    Ok(path)
}

/// What a deployment's config names: a real Redis, its own auth, and loopback binds for these tests.
fn production() -> String {
    "\
cluster:
  name: production
backend:
  kind: redis
  redis:
    url_env: PRODUCTION_REDIS_URL
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.production.acme.com
    signing_keys_env: PRODUCTION_SIGNING_KEYS
  control:
    issuers:
      - name: corporate
        issuer: https://login.acme.com
        audiences: [ostrel]
    roles:
      admin: 'true'
"
    .to_owned()
}

fn dev_cli(path: &Path) -> Result<Cli, Box<dyn Error>> {
    Ok(Cli::try_parse_from([
        "ostrel",
        "--config",
        &path.display().to_string(),
        "dev",
    ])?)
}

/// Every secret the node asked for, by name or path.
struct Asked(Mutex<Vec<String>>);

impl Asked {
    fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn note(&self, what: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(what);
    }

    fn all(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

macro_rules! recording {
    ($asked:expr) => {
        SecretSource {
            env_var: &|name| {
                $asked.note(name.to_owned());
                None
            },
            read_file: &|path| {
                $asked.note(path.display().to_string());
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
        }
    };
}

const ANSWER_DEADLINE: Duration = Duration::from_secs(10);
const ANSWER_POLL: Duration = Duration::from_millis(50);
const ANSWER_ATTEMPT: Duration = Duration::from_secs(2);

/// What `url` answers once its node listens, retrying a refused connection until `ANSWER_DEADLINE`.
async fn answered(url: &str) -> Result<(u16, String), Box<dyn Error>> {
    let client = reqwest::Client::builder().timeout(ANSWER_ATTEMPT).build()?;
    let deadline = Instant::now() + ANSWER_DEADLINE;
    loop {
        match client.get(url).send().await {
            Ok(answer) => {
                let status = answer.status().as_u16();
                return Ok((status, answer.text().await?));
            }
            Err(not_yet) if Instant::now() >= deadline => {
                return Err(
                    format!("{url} never answered within {ANSWER_DEADLINE:?}: {not_yet}").into(),
                );
            }
            Err(_not_yet) => tokio::time::sleep(ANSWER_POLL).await,
        }
    }
}

/// Whether something accepts connections on `port`. A refusal is the answer "no"; any other failure, including
/// taking longer than [`ANSWER_DEADLINE`], is a failure of the test.
fn accepting(port: u16) -> Result<bool, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    match TcpStream::connect_timeout(&address, ANSWER_DEADLINE) {
        Ok(_connected) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => Ok(false),
        Err(error) => Err(format!("{address} neither accepted nor refused: {error}")),
    }
}

/// Runs a dev node until `body` has finished with it, and answers what the node and the body returned. The body
/// is given the ports the node logged once it said it is ready.
async fn running<T, F: Future<Output = Result<T, Box<dyn Error>>>>(
    cli: &Cli,
    secrets: &SecretSource<'_>,
    banner: &mut dyn Write,
    logs: &Captured,
    body: impl FnOnce(Ports) -> F,
) -> Result<(Result<(), StartupAbort>, T), Box<dyn Error>> {
    running_with_binds(cli, None, None, secrets, banner, logs, body).await
}

/// [`running`] for a node asked to bind its control port to `control_bind` and its gRPC Listener to `data_bind`.
async fn running_with_binds<T, F: Future<Output = Result<T, Box<dyn Error>>>>(
    cli: &Cli,
    control_bind: Option<ostrel_config::HostPort>,
    data_bind: Option<ostrel_config::HostPort>,
    secrets: &SecretSource<'_>,
    banner: &mut dyn Write,
    logs: &Captured,
    body: impl FnOnce(Ports) -> F,
) -> Result<(Result<(), StartupAbort>, T), Box<dyn Error>> {
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let node = dev(cli, control_bind, data_bind, secrets, banner, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(logs));
    let driving = async {
        let ports = Ports::of_the_ready_node(logs).await?;
        let driven = body(ports).await;
        let _asked = stop.send(());
        driven
    };
    let (served, driven) = tokio::join!(Box::pin(node), driving);
    Ok((served, driven?))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_runs_the_in_memory_backend_whatever_the_config_names_and_reads_no_secret() -> Ok
{
    let path = config_file("production", &production())?;
    let cli = dev_cli(&path)?;
    let asked = Asked::new();
    let secrets = recording!(asked);
    let mut banner = Vec::new();

    let (served, ready) = running(
        &cli,
        &secrets,
        &mut banner,
        &Captured::default(),
        |ports| async move { answered(&format!("http://127.0.0.1:{}/readyz", ports.ops)).await },
    )
    .await?;

    assert!(served.is_ok(), "a node that drained exits zero");
    assert_eq!(ready, (200, "ok".to_owned()));
    assert_eq!(asked.all(), Vec::<String>::new());
    let shown = String::from_utf8(banner)?;
    assert_eq!(shown, banner::text(&DevSettings::from_file(&path)?));
    assert!(
        shown.contains("backend.kind: redis, backend.redis, auth.client, auth.control"),
        "{shown}"
    );
    Ok(())
}

/// A banner stream that notes, every time it is written to, how many ports the node has logged that it bound.
struct ProbingBanner {
    logs: Captured,
    bound_while_written: Vec<usize>,
    written: Vec<u8>,
}

impl Write for ProbingBanner {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bound_while_written.push(bound_count(&self.logs));
        self.written.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_prints_its_banner_before_any_of_its_ports_accepts() -> Ok {
    let path = config_file("order", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let logs = Captured::default();
    let mut banner = ProbingBanner {
        logs: logs.clone(),
        bound_while_written: Vec::new(),
        written: Vec::new(),
    };

    let (served, accepting_after) =
        running(&cli, &secrets, &mut banner, &logs, |ports| async move {
            Ok(ports
                .all()
                .into_iter()
                .map(accepting)
                .collect::<Result<Vec<_>, _>>()?)
        })
        .await?;

    assert!(served.is_ok());
    assert_eq!(banner.bound_while_written, [0]);
    assert_eq!(accepting_after, [true, true, true]);
    assert_eq!(
        String::from_utf8(banner.written)?,
        banner::text(&DevSettings::from_file(&path)?)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_prints_its_banner_on_every_start() -> Ok {
    let path = config_file("every-start", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banners = Vec::new();

    for _start in 0..2 {
        let mut banner = Vec::new();
        let (served, ()) = running(
            &cli,
            &secrets,
            &mut banner,
            &Captured::default(),
            |_ports| async { Ok(()) },
        )
        .await?;
        assert!(served.is_ok());
        banners.push(String::from_utf8(banner)?);
    }

    assert_eq!(banners[0], banners[1]);
    assert_eq!(banners[0], banner::text(&DevSettings::from_file(&path)?));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_that_cannot_show_its_banner_binds_no_port() -> Ok {
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("the stream is closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("the stream is closed"))
        }
    }
    let path = config_file("closed-banner", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let logs = Captured::default();

    let aborted = Box::pin(
        dev(
            &cli,
            None,
            None,
            &secrets,
            &mut Closed,
            std::future::pending(),
        )
        .with_subscriber(logger_of(&logs)),
    )
    .await;

    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(
            "the dev banner cannot be written, so the node does not start: the stream is closed"
                .to_owned()
        )
    );
    assert_eq!(
        bound_count(&logs),
        0,
        "the node bound no port before it ended: a start that refused has no port to probe, and every bind goes through the one place that logs it"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_refuses_a_bind_that_is_not_loopback_before_it_prints_or_binds_anything() -> Ok {
    let open = production().replacen("127.0.0.1:0", "0.0.0.0:0", 1);
    let path = config_file("not-loopback", &open)?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();
    let logs = Captured::default();

    let aborted = Box::pin(
        dev(
            &cli,
            None,
            None,
            &secrets,
            &mut banner,
            std::future::pending(),
        )
        .with_subscriber(logger_of(&logs)),
    )
    .await;

    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some(
            "`listeners[0].bind` is `0.0.0.0:0`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
    assert_eq!(banner, Vec::<u8>::new());
    assert_eq!(
        bound_count(&logs),
        0,
        "the node bound no port before it ended: a start that refused has no port to probe, and every bind goes through the one place that logs it"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_dev_subcommand_leaves_a_refusal_on_the_error_stream_and_exits_one() -> Ok {
    let open = production().replace("ops:\n  bind: 127.0.0.1:0", "ops:\n  bind: 0.0.0.0:0");
    let path = config_file("refused-subcommand", &open)?;
    let cli = dev_cli(&path)?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = ostrel::io::Io {
        out: &mut out,
        err: &mut err,
        input: &mut io::empty(),
        secrets: SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
        },
    };

    let exit = run(&cli, &mut io).await;

    assert_eq!(exit, Exit::Failed);
    assert_eq!(out, Vec::<u8>::new());
    assert_eq!(
        String::from_utf8(err)?,
        "`ops.bind` is `0.0.0.0:0`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)\n"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_issues_a_token_to_any_client_id_and_lets_a_caller_without_one_in() -> Ok {
    let path = config_file("open-door", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();

    let (served, (token_status, with_token, without_token)) = running(
        &cli,
        &secrets,
        &mut banner,
        &Captured::default(),
        |ports| async move {
            let issued = reqwest::Client::new()
                .post(format!("http://127.0.0.1:{}/oauth2/token", ports.data))
                .form(&[
                    ("grant_type", "client_credentials"),
                    ("client_id", "never-registered"),
                ])
                .send()
                .await?;
            let token_status = issued.status().as_u16();
            let body: serde_json::Value = issued.json().await?;
            let token = body["access_token"]
                .as_str()
                .ok_or("the token endpoint issued no access_token")?
                .to_owned();
            let with_token = get_call(ports.data, Some(&token)).await?;
            let without_token = get_call(ports.data, None).await?;
            Ok((token_status, with_token, without_token))
        },
    )
    .await?;

    assert!(served.is_ok());
    assert_eq!(token_status, 200);
    assert_eq!(with_token, Code::NotFound);
    assert_eq!(
        without_token,
        Code::NotFound,
        "a caller without a token reaches the call lookup as the client dev"
    );
    Ok(())
}

/// The code `GetCall` answers for a call that does not exist, which is the code of whoever got far enough
/// to ask.
async fn get_call(port: u16, token: Option<&str>) -> Result<Code, Box<dyn Error>> {
    get_call_on_behalf_of(port, token, "").await
}

/// The same, for a call asked about on behalf of the user `on_behalf_of` names.
async fn get_call_on_behalf_of(
    port: u16,
    token: Option<&str>,
    on_behalf_of: &str,
) -> Result<Code, Box<dyn Error>> {
    let channel = Channel::from_shared(format!("http://127.0.0.1:{port}"))?
        .connect()
        .await?;
    let mut client = GatewayClient::new(channel);
    let mut request = tonic::Request::new(GetCallRequest {
        call_id: "c_01890000-0000-7000-8000-000000000000".to_owned(),
        include_result: false,
        on_behalf_of: on_behalf_of.to_owned(),
    });
    if let Some(token) = token {
        request.metadata_mut().insert(
            "authorization",
            MetadataValue::try_from(format!("Bearer {token}"))?,
        );
    }
    Ok(client
        .get_call(request)
        .await
        .err()
        .map_or(Code::Ok, |status| status.code()))
}

/// A user token nobody signed, which names the user `ann`.
const UNSIGNED_USER_TOKEN: &str =
    "eyJhbGciOiJub25lIn0.eyJpc3MiOiJodHRwczovL2lkcC5hY21lLmNvbSIsInN1YiI6ImFubiJ9.";

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_acts_on_behalf_of_the_user_of_a_token_nobody_signed_and_refuses_what_is_no_token()
-> Ok {
    let path = config_file("unverified-user", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();

    let (served, (unsigned, not_a_token)) = running(
        &cli,
        &secrets,
        &mut banner,
        &Captured::default(),
        |ports| async move {
            let unsigned = get_call_on_behalf_of(ports.data, None, UNSIGNED_USER_TOKEN).await?;
            let not_a_token = get_call_on_behalf_of(ports.data, None, "not-a-jwt").await?;
            Ok((unsigned, not_a_token))
        },
    )
    .await?;

    assert!(served.is_ok());
    assert_eq!(
        unsigned,
        Code::NotFound,
        "the call lookup is reached: the unsigned token was parsed; that it names a user a call is admitted for is pinned by the testkit node test"
    );
    assert_eq!(not_a_token, Code::Unauthenticated);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_whose_settings_file_names_a_public_listener_starts_and_acts_on_behalf_of_the_user_of_a_token_nobody_signed()
-> Ok {
    let yaml = production().replace(
        "    bind: 127.0.0.1:0\ncontrol:",
        "    bind: 127.0.0.1:0\n    require_client_auth: false\ncontrol:",
    );
    assert_ne!(yaml, production(), "the listener is made public");
    let path = config_file("public-listener", &yaml)?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();

    let (served, (unsigned, not_a_token)) = running(
        &cli,
        &secrets,
        &mut banner,
        &Captured::default(),
        |ports| async move {
            let unsigned = get_call_on_behalf_of(ports.data, None, UNSIGNED_USER_TOKEN).await?;
            let not_a_token = get_call_on_behalf_of(ports.data, None, "not-a-jwt").await?;
            Ok((unsigned, not_a_token))
        },
    )
    .await?;

    assert!(
        served.is_ok(),
        "a dev node on a file with a public listener starts: {served:?}"
    );
    assert_eq!(
        unsigned,
        Code::NotFound,
        "the call lookup is reached on behalf of the user the unsigned token names, with no client token"
    );
    assert_eq!(not_a_token, Code::Unauthenticated);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_control_port_asks_no_token_and_answers_a_request_with_none_as_it_does_one_with_any()
-> Ok {
    let path = config_file("control", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();

    let (served, (anything, none)) = running(
        &cli,
        &secrets,
        &mut banner,
        &Captured::default(),
        |ports| async move {
            let control = ports.control.ok_or("the dev node binds a control port")?;
            let url = format!("http://127.0.0.1:{control}/api/v1/contracts:check");
            let client = reqwest::Client::new();
            let anything = client
                .post(&url)
                .bearer_auth("whatever")
                .json(&serde_json::json!({}))
                .send()
                .await?
                .status()
                .as_u16();
            let none = client.post(&url).send().await?.status().as_u16();
            Ok((anything, none))
        },
    )
    .await?;

    assert!(served.is_ok());
    assert_eq!(none, 415);
    assert_eq!(anything, 400);
    Ok(())
}

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
const SIGNING_KEYS_VAR: &str = "OSTREL_TEST_SIGNING_KEYS";

fn serve_config(extra: &str) -> String {
    format!(
        "\
{extra}cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:0
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
auth:
  client:
    issuer: https://ostrel.internal.acme.com
    signing_keys_env: {SIGNING_KEYS_VAR}
",
    )
}

fn serve_cli(path: &Path) -> Result<Cli, Box<dyn Error>> {
    Ok(Cli::try_parse_from([
        "ostrel",
        "--config",
        &path.display().to_string(),
        "serve",
    ])?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_serve_node_refuses_a_client_id_nobody_registered_and_a_caller_without_a_token() -> Ok {
    let path = config_file("serve-closed-door", &serve_config(""))?;
    let cli = serve_cli(&path)?;
    let keys = format!(
        r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
    );
    let secrets = SecretSource {
        env_var: &|name| (name == SIGNING_KEYS_VAR).then(|| keys.clone().into()),
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let node = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    })
    .with_subscriber(logger_of(&logs));
    let probing = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let issued = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/oauth2/token", ports.data))
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", "never-registered"),
            ])
            .send()
            .await?;
        let status = issued.status().as_u16();
        let body: serde_json::Value = issued.json().await?;
        let without_token = get_call(ports.data, None).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>((status, body, without_token))
    };

    let (served, probed) = tokio::join!(Box::pin(node), probing);
    let (status, body, without_token) = probed?;

    assert!(served.is_ok());
    assert_eq!(status, 401);
    assert_eq!(body["error"], "invalid_client");
    assert_eq!(without_token, Code::Unauthenticated);
    Ok(())
}

#[tokio::test]
async fn a_serve_node_refuses_the_user_token_nobody_signed_that_a_dev_node_acts_on_behalf_of() -> Ok
{
    let yaml = serve_config("")
        .replace(
            "    bind: 127.0.0.1:0\ncontrol:",
            "    bind: 127.0.0.1:0\n    require_client_auth: false\ncontrol:",
        )
        .replace(
            "auth:\n",
            "auth:\n  user:\n    issuers:\n      - name: corp\n        issuer: https://idp.acme.com\n        jwks_uri: http://127.0.0.1:1/keys\n        audiences: [ostrel-api]\n        attributes: { subject: claims.sub }\n",
        );
    let path = config_file("serve-unsigned-user", &yaml)?;
    let cli = serve_cli(&path)?;
    let keys = format!(
        r#"{{"keys":[{{"kid":"sk-1","status":"active","jwk":{{"kty":"EC","crv":"P-256","x":"{P256_X}","y":"{P256_Y}","d":"{P256_D}"}}}}]}}"#
    );
    let secrets = SecretSource {
        env_var: &|name| (name == SIGNING_KEYS_VAR).then(|| keys.clone().into()),
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let logs = Captured::default();
    let _logging = tracing::subscriber::set_default(logger_of(&logs));
    let node = serve(&cli, &secrets, async move {
        let _asked = stopped.await;
    });
    let probing = async {
        let ports = Ports::of_the_ready_node(&logs).await?;
        let unsigned = get_call_on_behalf_of(ports.data, None, UNSIGNED_USER_TOKEN).await?;
        let _asked = stop.send(());
        Ok::<_, Box<dyn Error>>(unsigned)
    };

    let (served, probed) = tokio::join!(Box::pin(node), probing);

    assert!(served.is_ok());
    assert_eq!(
        probed?,
        Code::Unauthenticated,
        "a dev node answers NotFound to this same call, because it reads the claims of the token and trusts them"
    );
    let refusals: Vec<_> = logs
        .lines()
        .into_iter()
        .filter(|line| ports::says(line, "the user token was refused"))
        .collect();
    assert_eq!(
        refusals.len(),
        1,
        "the one refusal of the one call is logged: {refusals:?}"
    );
    let refusal = &refusals[0];
    assert_eq!(
        refusal["reason"], "`alg: none` is never accepted",
        "refused for what the test names, not for any other reason"
    );
    assert_eq!(refusal["issuer"], "https://idp.acme.com");
    assert_eq!(refusal["level"], "INFO");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_serve_config_cannot_ask_for_dev_mode() -> Ok {
    let secrets = SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    };

    for (name, extra) in [("top-level", "dev: true\n"), ("auth", "")] {
        let yaml = if name == "auth" {
            serve_config("").replace("auth:\n", "auth:\n  dev: true\n")
        } else {
            serve_config(extra)
        };
        let path = config_file(&format!("serve-dev-key-{name}"), &yaml)?;
        let cli = serve_cli(&path)?;

        let aborted = Box::pin(serve(&cli, &secrets, std::future::pending())).await;

        let message = aborted.err().map(|abort| abort.to_string());
        let expected = if name == "auth" {
            format!(
                "invalid config file `{}`: line 14, column 3: unknown field `dev`, expected one of client, user, control, authz, cel, token_cache",
                path.display()
            )
        } else {
            format!(
                "invalid config file `{}`: line 1, column 1: unknown field `dev`, expected one of cluster, node, backend, listeners, control, ops, responders, defaults, caps, groups, tenancy, metadata, auth, registry, quotas, crypto, observability, audit, housekeeping, sdk",
                path.display()
            )
        };
        assert_eq!(message, Some(expected), "{name}");
    }
    Ok(())
}

/// Where each permissive name may appear: in the module that defines it, in the dev module, in test code.
const DEFINING_MODULES: [&str; 5] = [
    "ostrel-auth/src/client/client_auth.rs",
    "ostrel-auth/src/control/auth.rs",
    "ostrel-auth/src/jwt/jws.rs",
    "ostrel-auth/src/user_auth.rs",
    "ostrel-config/src/schema/auth.rs",
];
const PERMISSIVE_NAMES: [&str; 4] = [
    "open_to_anyone",
    "allow_all",
    "unverified_claims",
    "claims_without_verification",
];

/// The dev module's wrappers of the constructors above: the closed `Start` of a node picks them for a dev or an
/// embedded start, and nothing else outside the dev module names them.
const DEV_AUTH_WRAPPERS: [&str; 3] = [
    "dev::auth::user_auth",
    "dev::auth::client_auth",
    "dev::auth::control_auth",
];
const START_MODULE: &str = "ostrel/src/node/start.rs";

/// The embedded dev node is started from a test's process: only the node that implements it and the testkit
/// that embeds it name its entry point.
const EMBEDDED_ENTRY: [&str; 2] = ["node::embedding", "dev_embedded"];
const EMBEDDERS: [&str; 2] = ["ostrel/", "ostrel-testkit/"];

fn is_test_code(relative: &str) -> bool {
    relative.ends_with("_test.rs")
        || relative.ends_with("/test_support.rs")
        || relative.contains("/test_support/")
}

/// Every `name` a file of `files` (crate-relative path and text) mentions where it must not.
fn offenders_of(files: &[(String, String)]) -> Vec<String> {
    let mut offenders = Vec::new();
    for (relative, text) in files {
        if is_test_code(relative) {
            continue;
        }
        let may_open = DEFINING_MODULES.contains(&relative.as_str())
            || relative.starts_with("ostrel/src/dev/");
        let may_embed = EMBEDDERS
            .iter()
            .any(|crate_dir| relative.starts_with(crate_dir));
        let may_pick = may_open || relative == START_MODULE;
        let forbidden = PERMISSIVE_NAMES
            .iter()
            .filter(|_| !may_open)
            .chain(DEV_AUTH_WRAPPERS.iter().filter(|_| !may_pick))
            .chain(EMBEDDED_ENTRY.iter().filter(|_| !may_embed));
        for name in forbidden {
            if text.contains(name) {
                offenders.push(format!("{relative}: {name}"));
            }
        }
    }
    offenders
}

/// The `.rs` files under `directory`, as paths relative to `crates` with `/` separators.
fn collect_sources(
    crates: &Path,
    directory: &Path,
    into: &mut Vec<(String, String)>,
) -> Result<(), Box<dyn Error>> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_sources(crates, &path, into)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let relative = path
                .strip_prefix(crates)?
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            into.push((relative, std::fs::read_to_string(&path)?));
        }
    }
    Ok(())
}

fn file(relative: &str, text: &str) -> (String, String) {
    (relative.to_owned(), text.to_owned())
}

#[test]
fn a_permissive_constructor_named_in_any_crate_outside_the_dev_module_is_an_offender() {
    let files = [
        file("ostrel/src/node/mod.rs", "ClientAuth::open_to_anyone(t)"),
        file("ostrel-core/src/admission.rs", "AuthzDefaults::allow_all()"),
        file("ostrel-edge-grpc/src/lib.rs", "nothing permissive"),
    ];

    assert_eq!(
        offenders_of(&files),
        vec![
            "ostrel/src/node/mod.rs: open_to_anyone".to_owned(),
            "ostrel-core/src/admission.rs: allow_all".to_owned(),
        ]
    );
}

#[test]
fn a_constructor_that_reads_user_claims_unverified_named_outside_the_dev_module_is_an_offender() {
    let files = [
        file("ostrel/src/node/start.rs", "UserAuth::unverified_claims()"),
        file(
            "ostrel-core/src/admission/caller.rs",
            "jws.claims_without_verification()",
        ),
        file("ostrel/src/config_check.rs", "UserAuth::verified(issuers)"),
    ];

    assert_eq!(
        offenders_of(&files),
        vec![
            "ostrel/src/node/start.rs: unverified_claims".to_owned(),
            "ostrel-core/src/admission/caller.rs: claims_without_verification".to_owned(),
        ]
    );
}

#[test]
fn the_defining_modules_the_dev_module_and_test_code_may_name_the_permissive_constructors() {
    let files = [
        file("ostrel-auth/src/client/client_auth.rs", "fn open_to_anyone"),
        file("ostrel-auth/src/control/auth.rs", "fn open_to_anyone"),
        file("ostrel-config/src/schema/auth.rs", "fn allow_all"),
        file("ostrel/src/dev/auth.rs", "ClientAuth::open_to_anyone(t)"),
        file("ostrel/src/dev/auth.rs", "UserAuth::unverified_claims()"),
        file("ostrel-auth/src/user_auth.rs", "fn unverified_claims"),
        file(
            "ostrel-auth/src/jwt/jws.rs",
            "fn claims_without_verification",
        ),
        file("ostrel-auth/src/authz/rule_test.rs", "allow_all()"),
        file("ostrel-core/src/test_support.rs", "open_to_anyone(t)"),
        file("ostrel-core/src/test_support/auth.rs", "open_to_anyone(t)"),
    ];

    assert_eq!(offenders_of(&files), Vec::<String>::new());
}

#[test]
fn a_dev_wrapper_of_a_permissive_constructor_named_outside_the_dev_module_and_the_start_is_an_offender()
 {
    let files = [
        file(
            "ostrel/src/node/mod.rs",
            "let users = dev::auth::user_auth();",
        ),
        file(
            "ostrel-testkit/src/node.rs",
            "ostrel::dev::auth::control_auth()",
        ),
        file("ostrel/src/node/start.rs", "dev::auth::user_auth()"),
        file(
            "ostrel/src/node/mod.rs",
            "use crate::dev::auth::DevAuthUnavailable;",
        ),
        file("ostrel/src/dev/auth.rs", "dev::auth::client_auth"),
    ];

    assert_eq!(
        offenders_of(&files),
        vec![
            "ostrel/src/node/mod.rs: dev::auth::user_auth".to_owned(),
            "ostrel-testkit/src/node.rs: dev::auth::control_auth".to_owned(),
        ]
    );
}

#[test]
fn the_embedded_entry_point_is_named_only_by_the_node_and_the_testkit() {
    let files = [
        file("ostrel/src/node/start.rs", "Start::Embedded { embedding }"),
        file(
            "ostrel-testkit/src/node.rs",
            "use ostrel::node::embedding::dev_embedded;",
        ),
        file(
            "ostrel-sdk/src/lib.rs",
            "use ostrel::node::embedding::dev_embedded;",
        ),
        file("ostrel-core/src/lib.rs", "dev_embedded(&settings)"),
    ];

    assert_eq!(
        offenders_of(&files),
        vec![
            "ostrel-sdk/src/lib.rs: node::embedding".to_owned(),
            "ostrel-sdk/src/lib.rs: dev_embedded".to_owned(),
            "ostrel-core/src/lib.rs: dev_embedded".to_owned(),
        ]
    );
}

#[test]
fn no_crate_names_a_permissive_constructor_or_the_embedded_entry_point_where_it_must_not() -> Ok {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for member in std::fs::read_dir(&crates)? {
        let sources = member?.path().join("src");
        if sources.is_dir() {
            collect_sources(&crates, &sources, &mut files)?;
        }
    }

    assert!(
        files
            .iter()
            .any(|(relative, _)| relative == "ostrel/src/dev/auth.rs"),
        "the scan reaches the dev module"
    );
    assert_eq!(offenders_of(&files), Vec::<String>::new());
    Ok(())
}

/// The one function that takes a socket address for a node's port, and the one that logs what it took.
const SOCKET_OWNER: &str = "ostrel/src/node/serving.rs";
const BIND_LOGGER: &str = "ostrel/src/node/start.rs";

/// The login of `ostrel ctl` listens once, on a loopback port the system picks, to receive the code of an
/// authorization code flow. It is the CLI's, not a port of a node, so it is the one other file that binds.
const CLI_LOGIN_LISTENER: &str = "ostrel/src/ctl/login/pkce.rs";

/// The single binding that file may make, which the guard removes before it scans the rest of the file.
const CLI_LOGIN_BIND: &str = "TcpListener::bind((\"127.0.0.1\", 0))";

/// Whether `text` reaches `bound` or `Bound` of the module that holds them, however the `use` is written: on
/// one line or several, in braces, renamed, or with a glob, or by a path in the code.
fn imports_bound(text: &str) -> bool {
    let words = |statement: &str| {
        statement
            .split(|character: char| !character.is_alphanumeric() && character != '_')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let reaches = |statement: &str| {
        let names = words(statement);
        statement.contains("serving")
            && (statement.contains("::*")
                || names.iter().any(|word| word == "bound" || word == "Bound"))
    };
    text.split(';')
        .any(|statement| statement.contains("use ") && reaches(statement))
        || text.contains("serving::bound")
        || text.contains("serving::Bound")
        || text.contains("serving::*")
}

/// What binds a socket of its own, or a server that binds one internally, whichever crate it is in.
const BINDING_NAMES: [&str; 12] = [
    "Listener::bind",
    "TcpSocket",
    "UdpSocket",
    "socket2",
    "Server::bind",
    "axum_server",
    "axum::serve",
    ".serve(addr",
    "tonic::transport::Server",
    "Server::builder",
    "libc::bind",
    "nix::sys::socket",
];

/// The one file that names `socket2` to set the keepalive of the connections the node opens to Redis, which binds
/// no port: it may name `TcpKeepalive` of it, and any other binding name in it, `socket2` included, is still an
/// offence.
const SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS: &str = "ostrel-backend-redis/src/settings.rs";

const KEEPALIVE_OPTIONS_NAME: &str = "socket2::TcpKeepalive";

/// The crates the `ostrel` binary links, directly or through another, which could bind a port. Every crate
/// the workspace holds is either here or in `NOT_LINKED_BY_THE_NODE`, so a new crate must be placed.
const LINKED_BY_THE_NODE: [&str; 16] = [
    "ostrel",
    "ostrel-auth",
    "ostrel-backend",
    "ostrel-backend-memory",
    "ostrel-backend-postgres",
    "ostrel-backend-redis",
    "ostrel-codegen",
    "ostrel-config",
    "ostrel-control",
    "ostrel-core",
    "ostrel-crypto",
    "ostrel-edge-grpc",
    "ostrel-gateway-proto",
    "ostrel-proto",
    "ostrel-registry",
    "ostrel-values",
];

/// The crates the binary does not link: the HTTP edge the node does not serve yet, the client SDK, the benchmark harness and the
/// test crates. They are scanned all the same, except the end-to-end harness and the testkit, which bind on purpose.
const NOT_LINKED_BY_THE_NODE: [&str; 7] = [
    "ostrel-bench",
    "ostrel-contract-fixtures",
    "ostrel-edge-http",
    "ostrel-e2e",
    "ostrel-sdk",
    "ostrel-sdk-conformance",
    "ostrel-testkit",
];

/// Every file of `files` that takes a socket address where the node's ports are not taken, or reaches the
/// function that takes one without the code that logs the address.
fn unlogged_binds_of(files: &[(String, String)]) -> Vec<String> {
    let mut offenders = Vec::new();
    for (relative, whole) in files {
        let stripped;
        let text = if relative == CLI_LOGIN_LISTENER {
            stripped = whole.replacen(CLI_LOGIN_BIND, "", 1);
            &stripped
        } else {
            whole
        };
        if is_test_code(relative)
            || relative.starts_with("ostrel-e2e/")
            || relative.starts_with("ostrel-testkit/")
            || relative.starts_with("ostrel-sdk-conformance/")
        {
            continue;
        }
        let without_the_options;
        let text = if relative == SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS {
            without_the_options = text.replace(KEEPALIVE_OPTIONS_NAME, "");
            &without_the_options
        } else {
            text
        };
        if relative != SOCKET_OWNER
            && let Some(name) = BINDING_NAMES.iter().find(|name| text.contains(**name))
        {
            offenders.push(format!("{relative}: binds a socket by `{name}`"));
        }
        if relative != SOCKET_OWNER && relative != BIND_LOGGER && imports_bound(text) {
            offenders.push(format!("{relative}: takes a port without logging it"));
        }
    }
    offenders
}

#[test]
fn the_file_that_sets_the_options_of_redis_connections_may_name_socket2_and_nothing_that_binds() {
    let files = [
        file(
            SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS,
            "use redis::io::tcp::socket2::TcpKeepalive;",
        ),
        file("ostrel-backend-redis/src/other.rs", "use socket2::Socket;"),
    ];
    assert_eq!(
        unlogged_binds_of(&files),
        vec!["ostrel-backend-redis/src/other.rs: binds a socket by `socket2`".to_owned()]
    );

    let socket2_bind = [file(
        SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS,
        "use redis::io::tcp::socket2::TcpKeepalive; redis::io::tcp::socket2::Socket::bind(&socket, &address)",
    )];
    assert_eq!(
        unlogged_binds_of(&socket2_bind),
        vec![format!(
            "{SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS}: binds a socket by `socket2`"
        )]
    );

    let binding = [file(
        SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS,
        "use socket2::Socket; TcpSocket::new_v4()",
    )];
    assert_eq!(
        unlogged_binds_of(&binding),
        vec![format!(
            "{SOCKET_OPTIONS_OF_OUTGOING_CONNECTIONS}: binds a socket by `TcpSocket`"
        )]
    );
}

#[test]
fn a_file_that_binds_a_socket_outside_the_one_that_logs_it_is_an_offender() {
    let files = [
        file("ostrel/src/node/serving.rs", "TcpListener::bind(&address)"),
        file("ostrel/src/node/start.rs", "use super::serving::{bound}"),
        file("ostrel/src/node/mod.rs", "tokio::net::TcpListener::bind(x)"),
        file("ostrel-core/src/lib.rs", "use ostrel::node::serving::bound"),
        file(
            "ostrel-edge-grpc/src/lib.rs",
            "use ostrel::node::serving::{BindFailed, bound};",
        ),
        file("ostrel-core/src/lib_test.rs", "TcpListener::bind(x)"),
        file("ostrel-e2e/src/proxy.rs", "TcpListener::bind(x)"),
        file("ostrel-testkit/src/collector.rs", "TcpListener::bind(x)"),
        file("ostrel-sdk-conformance/src/node.rs", "TcpListener::bind(x)"),
    ];

    assert_eq!(
        unlogged_binds_of(&files),
        vec![
            "ostrel/src/node/mod.rs: binds a socket by `Listener::bind`".to_owned(),
            "ostrel-core/src/lib.rs: takes a port without logging it".to_owned(),
            "ostrel-edge-grpc/src/lib.rs: takes a port without logging it".to_owned(),
        ]
    );
}

#[test]
fn the_login_of_the_cli_may_listen_on_loopback_and_no_other_file_of_the_cli_may_bind() {
    let files = [
        file(
            "ostrel/src/ctl/login/pkce.rs",
            "TcpListener::bind((\"127.0.0.1\", 0))",
        ),
        file(
            "ostrel/src/ctl/run.rs",
            "TcpListener::bind((\"127.0.0.1\", 0))",
        ),
        file(
            "ostrel/src/ctl/login/revoke.rs",
            "use ostrel::node::serving::bound",
        ),
    ];

    assert_eq!(
        unlogged_binds_of(&files),
        vec![
            "ostrel/src/ctl/run.rs: binds a socket by `Listener::bind`".to_owned(),
            "ostrel/src/ctl/login/revoke.rs: takes a port without logging it".to_owned(),
        ]
    );
}

#[test]
fn the_login_of_the_cli_is_held_to_the_one_loopback_bind_and_to_nothing_else() {
    let files = [
        file(
            "ostrel/src/ctl/login/pkce.rs",
            "TcpListener::bind((\"0.0.0.0\", 0))",
        ),
        file(
            "ostrel/src/ctl/login/pkce.rs",
            "TcpListener::bind((\"127.0.0.1\", 0)) and TcpListener::bind(&other)",
        ),
        file(
            "ostrel/src/ctl/login/pkce.rs",
            "TcpListener::bind((\"127.0.0.1\", 0)) and use ostrel::node::serving::bound",
        ),
        file(
            "ostrel/src/ctl/login/pkce.rs",
            "TcpListener::bind((\"127.0.0.1\", 0)) and TcpSocket::new_v4()",
        ),
    ];

    let found = unlogged_binds_of(&files);

    assert_eq!(found.len(), 4, "{found:?}");
}

#[test]
fn every_other_way_to_bind_or_to_reach_the_binding_helper_is_an_offender() {
    let files = [
        file(
            "ostrel-control/src/a.rs",
            "let socket = TcpSocket::new_v4()?;",
        ),
        file("ostrel-control/src/b.rs", "use socket2::Socket;"),
        file("ostrel-control/src/c.rs", "let udp = UdpSocket::bind(x);"),
        file("ostrel-control/src/d.rs", "axum_server::bind(addr)"),
        file("ostrel-control/src/e.rs", "hyper::Server::bind(&addr)"),
        file("ostrel-control/src/f.rs", "router.serve(addr).await"),
        file("ostrel-control/src/g.rs", "axum::serve(listener, app)"),
        file(
            "ostrel-control/src/h.rs",
            "tonic::transport::Server::builder()",
        ),
        file(
            "ostrel-control/src/n.rs",
            "use tonic::transport::{Channel, Server};\nServer::builder()",
        ),
        file(
            "ostrel-control/src/o.rs",
            "use axum::serve;\nserve(listener, app)",
        ),
        file(
            "ostrel-control/src/p.rs",
            "unsafe { libc::bind(fd, addr, len) }",
        ),
        file("ostrel-control/src/q.rs", "use nix::sys::socket::bind;"),
        file(
            "ostrel-control/src/i.rs",
            "use ostrel::node::serving::{\n    BindFailed,\n    bound,\n};",
        ),
        file("ostrel-control/src/j.rs", "use ostrel::node::serving::*;"),
        file(
            "ostrel-control/src/k.rs",
            "use ostrel::node::serving::bound as take;",
        ),
        file(
            "ostrel-control/src/l.rs",
            "let b = ostrel::node::serving::bound(&a);",
        ),
        file(
            "ostrel-control/src/m.rs",
            "use ostrel::node::serving::Bound;",
        ),
        file(
            "ostrel-control/src/ok.rs",
            "use ostrel::node::serving::BindFailed;",
        ),
        file("ostrel/src/node/serving.rs", "TcpSocket::new_v4()"),
        file(
            "ostrel/src/node/start.rs",
            "use super::serving::{BindFailed, Bound, bound};",
        ),
    ];

    let offenders: Vec<String> = unlogged_binds_of(&files)
        .into_iter()
        .map(|offender| offender.split(':').next().unwrap_or_default().to_owned())
        .collect();

    assert_eq!(
        offenders,
        [
            "ostrel-control/src/a.rs",
            "ostrel-control/src/b.rs",
            "ostrel-control/src/c.rs",
            "ostrel-control/src/d.rs",
            "ostrel-control/src/e.rs",
            "ostrel-control/src/f.rs",
            "ostrel-control/src/g.rs",
            "ostrel-control/src/h.rs",
            "ostrel-control/src/n.rs",
            "ostrel-control/src/o.rs",
            "ostrel-control/src/p.rs",
            "ostrel-control/src/q.rs",
            "ostrel-control/src/i.rs",
            "ostrel-control/src/j.rs",
            "ostrel-control/src/k.rs",
            "ostrel-control/src/l.rs",
            "ostrel-control/src/m.rs",
        ]
    );
}

#[test]
fn every_crate_of_the_workspace_is_placed_as_linked_by_the_node_or_not() -> Ok {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut members = Vec::new();
    for member in std::fs::read_dir(&crates)? {
        let member = member?;
        if member.path().join("Cargo.toml").is_file() {
            members.push(member.file_name().to_string_lossy().into_owned());
        }
    }
    members.sort();
    let mut placed: Vec<String> = LINKED_BY_THE_NODE
        .iter()
        .chain(NOT_LINKED_BY_THE_NODE.iter())
        .map(|name| (*name).to_owned())
        .collect();
    placed.sort();

    assert_eq!(members, placed);
    Ok(())
}

#[test]
fn every_socket_the_node_binds_in_any_crate_it_links_goes_through_the_one_place_that_logs_it() -> Ok
{
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for member in std::fs::read_dir(&crates)? {
        let sources = member?.path().join("src");
        if sources.is_dir() {
            collect_sources(&crates, &sources, &mut files)?;
        }
    }

    for owner in [SOCKET_OWNER, BIND_LOGGER] {
        assert!(
            files.iter().any(|(relative, _)| relative == owner),
            "the scan reaches {owner}"
        );
    }
    assert_eq!(unlogged_binds_of(&files), Vec::<String>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_asked_for_a_control_bind_that_clashes_with_another_bind_is_refused_before_it_binds_anything()
-> Ok {
    for (name, yaml, key, other) in [
        (
            "control-clash-listener",
            production().replacen("127.0.0.1:0", "127.0.0.1:17711", 1),
            "control.bind",
            "listeners[0].bind",
        ),
        (
            "control-clash-ops",
            production().replace("ops:\n  bind: 127.0.0.1:0", "ops:\n  bind: 127.0.0.1:17711"),
            "control.bind",
            "ops.bind",
        ),
    ] {
        let path = config_file(name, &yaml)?;
        let cli = dev_cli(&path)?;
        let secrets = recording!(Asked::new());
        let mut banner = Vec::new();
        let logs = Captured::default();
        let asked: ostrel_config::HostPort = "0.0.0.0:17711".parse()?;

        let aborted = Box::pin(
            dev(
                &cli,
                Some(asked),
                None,
                &secrets,
                &mut banner,
                std::future::pending(),
            )
            .with_subscriber(logger_of(&logs)),
        )
        .await;

        let refusal = aborted
            .err()
            .map(|abort| abort.to_string())
            .ok_or("the node started")?;
        assert!(
            refusal.contains(key) && refusal.contains(other),
            "{name}: the refusal names both binds: {refusal}"
        );
        assert_eq!(banner, Vec::<u8>::new(), "{name}");
        assert_eq!(bound_count(&logs), 0, "{name}: no port was bound");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_asked_for_a_control_bind_listens_there_and_names_the_exposure_in_its_banner()
-> Ok {
    let path = config_file("control-bind", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();
    let asked: ostrel_config::HostPort = "0.0.0.0:0".parse()?;
    let logs = Captured::default();

    let (served, control_accepts) = running_with_binds(
        &cli,
        Some(asked.clone()),
        None,
        &secrets,
        &mut banner,
        &logs,
        |ports| async move {
            let control = ports.control.ok_or("the node bound no control port")?;
            Ok(accepting(control)?)
        },
    )
    .await?;

    let control_address = logs
        .lines()
        .iter()
        .find_map(|line| ports::address_bound(line, "control"))
        .ok_or("the node did not log its control address")?;
    assert!(
        control_address.ip().is_unspecified(),
        "the node bound the host the flag named and not the loopback: {control_address}"
    );
    assert!(served.is_ok(), "a node that drained exits zero");
    assert!(
        control_accepts,
        "the control port answers on the loopback of an all-interfaces bind"
    );
    let shown = String::from_utf8(banner)?;
    assert_eq!(
        shown,
        banner::text(&DevSettings::from_file(&path)?.with_control_bind(asked))
    );
    assert!(
        shown.contains(
            "THE CONTROL PORT IS OPEN TO THE NETWORK: `--control-bind` put it on\n  0.0.0.0:0,"
        ),
        "{shown}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_asked_for_a_data_bind_listens_there_and_names_the_exposure_in_its_banner() -> Ok
{
    let path = config_file("data-bind", &production())?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();
    let asked: ostrel_config::HostPort = "0.0.0.0:0".parse()?;
    let logs = Captured::default();

    let (served, data_accepts) = running_with_binds(
        &cli,
        None,
        Some(asked.clone()),
        &secrets,
        &mut banner,
        &logs,
        |ports| async move { Ok(accepting(ports.data)?) },
    )
    .await?;

    let data_address = logs
        .lines()
        .iter()
        .find_map(|line| ports::address_bound(line, "listener"))
        .ok_or("the node did not log its listener address")?;
    assert!(
        data_address.ip().is_unspecified(),
        "the node bound the host the flag named and not the loopback: {data_address}"
    );
    assert!(served.is_ok(), "a node that drained exits zero");
    assert!(
        data_accepts,
        "the data port answers on the loopback of an all-interfaces bind"
    );
    let shown = String::from_utf8(banner)?;
    assert_eq!(
        shown,
        banner::text(&DevSettings::from_file(&path)?.with_data_bind(asked)?)
    );
    assert!(
        shown.contains("THE DATA PORT IS OPEN TO THE NETWORK: `--data-bind`"),
        "{shown}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_asked_for_a_data_bind_it_cannot_apply_is_refused_before_it_binds_anything() -> Ok
{
    let two = production().replacen(
        "listeners:\n",
        "listeners:\n  - name: extra\n    kind: grpc\n    bind: 127.0.0.1:0\n",
        1,
    );
    let path = config_file("data-bind-ambiguous", &two)?;
    let cli = dev_cli(&path)?;
    let secrets = recording!(Asked::new());
    let mut banner = Vec::new();
    let logs = Captured::default();

    let aborted = Box::pin(
        dev(
            &cli,
            None,
            Some("0.0.0.0:0".parse()?),
            &secrets,
            &mut banner,
            std::future::pending(),
        )
        .with_subscriber(logger_of(&logs)),
    )
    .await;

    assert_eq!(
        aborted.err().map(|abort| abort.to_string()),
        Some("`--data-bind` needs exactly one gRPC Listener in the config, which has 2".to_owned())
    );
    assert_eq!(banner, Vec::<u8>::new());
    assert_eq!(bound_count(&logs), 0, "no port was bound");
    Ok(())
}
