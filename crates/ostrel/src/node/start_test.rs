use std::io::{self, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use clap::Parser as _;
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::{ControlAuth, ControlPrincipal, ControlRole};
use ostrel_auth::token_issuers::{BearerToken, IssuedTokenError, TokenIssuers};
use ostrel_config::{BackendKind, ClusterConfig, SecretSource};

use super::*;
use crate::config_check::{CheckedConfig, Secrets};
use crate::dev::banner;
use crate::dev::settings::{DevRefused, DevSettings};
use crate::node::draws::{BackoffDraw, SpanIdDraw};
use crate::node::embedding::{Embedding, Port};

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

fn serve_cli(path: &str) -> Cli {
    Cli::try_parse_from(["ostrel", "--config", path, "serve"]).expect("the command line parses")
}

/// A config file in the temp directory that no other process or test shares, removed with the fixture.
struct ConfigFile(PathBuf);

impl Drop for ConfigFile {
    fn drop(&mut self) {
        let _removed = std::fs::remove_file(&self.0);
    }
}

fn config_file(name: &str, yaml: &str) -> ConfigFile {
    let path =
        std::env::temp_dir().join(format!("ostrel-start-{}-{name}.yaml", uuid::Uuid::now_v7()));
    std::fs::write(&path, yaml).expect("the fixture is written");
    ConfigFile(path)
}

const WITHOUT_AUTH: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
";

#[test]
fn a_serve_start_reads_the_config_file_the_command_line_names() {
    let path = config_file("serve-config", WITHOUT_AUTH);
    let cli = serve_cli(&path.0.display().to_string());

    let checked = Start::Serve { cli: &cli }.config(&nothing());

    assert_eq!(
        checked.map(|checked| checked.config.cluster.name).ok(),
        Some("test-cluster".to_owned())
    );
}

#[test]
fn a_serve_start_whose_config_file_is_missing_aborts_naming_the_file() {
    let cli = serve_cli("/nonexistent/ostrel.yaml");

    let aborted = Start::Serve { cli: &cli }.config(&nothing()).err();

    assert_eq!(
        aborted.map(|abort| abort.to_string()),
        Some("cannot read config file `/nonexistent/ostrel.yaml`".to_owned())
    );
}

#[test]
fn a_serve_start_configures_no_client_auth_the_config_has_not_got() {
    let path = config_file("serve-no-client-auth", WITHOUT_AUTH);
    let cli = serve_cli(&path.0.display().to_string());
    let start = Start::Serve { cli: &cli };
    let checked = start.config(&nothing()).expect("the config holds");

    let client = start.client_auth(
        &checked.config,
        &nothing(),
        checked.federation,
        Arc::new(|_throttled| {}),
    );

    assert_eq!(client.map(|client| client.is_some()).ok(), Some(false));
}

#[test]
fn a_serve_start_whose_token_limits_break_the_rules_aborts_before_it_reads_a_secret() {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();
    let mut checked = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    }
    .config(&nothing())
    .expect("the settings hold");
    let client = checked
        .config
        .auth
        .client
        .as_mut()
        .expect("the dev settings configure client auth");
    client.token_rate_per_second = 0;
    client.token_burst = 10_001;
    let cli = serve_cli("/nonexistent/ostrel.yaml");

    let aborted = Start::Serve { cli: &cli }
        .client_auth(
            &checked.config,
            &nothing(),
            checked.federation,
            Arc::new(|_throttled| {}),
        )
        .err();

    assert_eq!(
        aborted.map(|abort| abort.to_string()),
        Some("auth.client: the token endpoint limits are refused: `auth.client.token_rate_per_second`: must be greater than zero; `auth.client.token_burst`: must be at most 10000".to_owned())
    );
}

#[test]
fn a_serve_start_keeps_the_control_auth_it_was_given_and_invents_none() {
    let cli = serve_cli("/nonexistent/ostrel.yaml");

    assert!(Start::Serve { cli: &cli }.control(None).is_none());
}

#[test]
fn a_serve_start_announces_nothing() {
    let cli = serve_cli("/nonexistent/ostrel.yaml");

    let announced = Start::Serve { cli: &cli }.announce();

    assert_eq!(announced.map_err(|abort| abort.to_string()), Ok(()));
}

#[test]
fn a_dev_start_runs_the_config_of_its_settings_over_the_in_memory_backend() {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();

    let checked = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    }
    .config(&nothing());

    assert_eq!(
        checked.map(|checked| checked.config.backend.kind).ok(),
        Some(BackendKind::Memory)
    );
}

#[test]
fn a_dev_start_gives_its_listeners_an_open_client_auth() {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();
    let start = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    };
    let checked = start.config(&nothing()).expect("the settings hold");

    let client = start
        .client_auth(
            &checked.config,
            &nothing(),
            checked.federation,
            Arc::new(|_throttled| {}),
        )
        .expect("the dev client auth builds")
        .expect("a dev node authenticates its clients");

    assert_eq!(
        client
            .auth
            .tokenless_client(SystemTime::now())
            .map(|client| client.identity.id),
        Some("dev".to_owned())
    );
}

#[tokio::test]
async fn a_dev_start_replaces_whatever_control_auth_it_was_given_with_an_open_one() {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();

    let control = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    }
    .control(None)
    .expect("a dev node has control auth");

    assert_eq!(
        control_principal(&control).await,
        Ok(ControlPrincipal {
            subject: "dev".to_owned(),
            control: Attributes::default(),
            role: ControlRole::Admin,
        })
    );
}

async fn control_principal(
    control: &ControlAuth,
) -> Result<ControlPrincipal, ostrel_auth::control::ControlAuthError> {
    control
        .authenticate(&BearerToken::new("anything".to_owned()), SystemTime::now())
        .await
}

#[test]
fn a_dev_start_announces_the_banner_of_its_settings() {
    let settings = DevSettings::built_in();
    let mut written = Vec::new();

    let announced = Start::Dev {
        settings: &settings,
        banner: &mut written,
    }
    .announce();

    assert_eq!(announced.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(
        String::from_utf8(written).ok(),
        Some(banner::text(&settings))
    );
}

#[test]
fn a_dev_start_that_cannot_show_its_banner_aborts() {
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("the stream is closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("the stream is closed"))
        }
    }
    let settings = DevSettings::built_in();

    let announced = Start::Dev {
        settings: &settings,
        banner: &mut Closed,
    }
    .announce();

    assert_eq!(
        announced.err().map(|abort| abort.to_string()),
        Some(
            "the dev banner cannot be written, so the node does not start: the stream is closed"
                .to_owned()
        )
    );
}

fn reachable_from_the_network() -> DevSettings {
    let mut settings = DevSettings::built_in();
    settings.config.listeners[0].bind = "0.0.0.0:7001".parse().expect("an address");
    settings.config.control.bind = "10.0.0.1:7003".parse().expect("an address");
    settings.config.ops.bind = "192.168.1.1:7004".parse().expect("an address");
    settings
}

const REFUSED_BINDS: &str = "\
`listeners[0].bind` is `0.0.0.0:7001`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)
`control.bind` is `10.0.0.1:7003`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)
`ops.bind` is `192.168.1.1:7004`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)";

#[test]
fn a_dev_start_refuses_a_bind_that_is_not_loopback_whoever_set_it() {
    let settings = reachable_from_the_network();
    let mut banner = Vec::new();

    let aborted = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    }
    .config(&nothing())
    .err();

    assert_eq!(
        aborted.map(|abort| abort.to_string()),
        Some(REFUSED_BINDS.to_owned())
    );
}

#[test]
fn an_embedded_start_refuses_a_bind_that_is_not_loopback_whoever_set_it() {
    let settings = reachable_from_the_network();
    let (embedding, _bound) = Embedding::on(Arc::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::UNIX_EPOCH,
    )));

    let aborted = Start::Embedded {
        settings: &settings,
        embedding,
    }
    .config(&nothing())
    .err();

    assert!(
        matches!(aborted, Some(StartupAbort::Dev(DevRefused::NotLoopback(_)))),
        "{aborted:?} is the dev refusal"
    );
    assert_eq!(
        aborted.map(|abort| abort.to_string()),
        Some(REFUSED_BINDS.to_owned())
    );
}

#[test]
fn an_embedded_start_refuses_a_control_bind_that_is_not_the_one_it_was_exposed_on() {
    let mut settings =
        DevSettings::built_in().with_control_bind("10.0.0.1:7003".parse().expect("an address"));
    settings.config.control.bind = "10.0.0.9:7003".parse().expect("an address");
    let (embedding, _bound) = Embedding::on(Arc::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::UNIX_EPOCH,
    )));

    let aborted = Start::Embedded {
        settings: &settings,
        embedding,
    }
    .config(&nothing())
    .err();

    assert_eq!(
        aborted.map(|abort| abort.to_string()),
        Some(
            "`control.bind` is `10.0.0.9:7003`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn an_embedded_start_accepts_a_control_bind_that_it_was_exposed_on() {
    let settings = DevSettings::built_in()
        .with_control_bind("10.0.0.1:7003".parse().expect("an address"))
        .on_free_ports();
    let (embedding, _bound) = Embedding::on(Arc::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::UNIX_EPOCH,
    )));

    let checked = Start::Embedded {
        settings: &settings,
        embedding,
    }
    .config(&nothing());

    assert_eq!(
        checked.err().map(|abort| abort.to_string()),
        None,
        "the exposure the embedder asked for is the one the node binds"
    );
}

fn embedded_on(
    clock: Arc<ostrel_backend::ManualClock>,
) -> (
    Start<'static>,
    tokio::sync::oneshot::Receiver<crate::node::embedding::BoundPorts>,
) {
    let settings: &'static DevSettings = Box::leak(Box::new(DevSettings::built_in()));
    let (embedding, bound) = Embedding::on(clock);
    (
        Start::Embedded {
            settings,
            embedding,
        },
        bound,
    )
}

fn manual_clock() -> Arc<ostrel_backend::ManualClock> {
    Arc::new(ostrel_backend::ManualClock::new(
        ostrel_gateway_proto::identifiers::Ts::UNIX_EPOCH,
    ))
}

#[test]
fn an_embedded_start_runs_the_config_of_its_settings_over_the_in_memory_backend() {
    let (start, _bound) = embedded_on(manual_clock());

    let checked = start.config(&nothing());

    assert_eq!(
        checked.map(|checked| checked.config.backend.kind).ok(),
        Some(BackendKind::Memory)
    );
}

#[test]
fn an_embedded_start_reads_the_clock_of_its_embedding_and_not_the_system_s() {
    let clock = manual_clock();
    let (start, _bound) = embedded_on(Arc::clone(&clock));
    clock
        .advance(std::time::Duration::from_secs(90))
        .expect("the clock advances");

    assert_eq!(
        start.local_clock().now(),
        ostrel_gateway_proto::identifiers::Ts::try_from(90_000_000_i64).expect("an instant")
    );
}

#[test]
fn a_serve_start_and_a_dev_start_read_the_system_clock() {
    let cli = serve_cli("/nonexistent/ostrel.yaml");
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();

    let serving = Start::Serve { cli: &cli }.local_clock().now();
    let developing = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    }
    .local_clock()
    .now();

    let epoch = ostrel_gateway_proto::identifiers::Ts::UNIX_EPOCH;
    assert!(serving > epoch && developing > epoch);
}

#[test]
fn an_embedded_start_gives_its_listeners_the_dev_client_auth_and_the_control_port_an_open_one() {
    let (start, _bound) = embedded_on(manual_clock());
    let checked = start.config(&nothing()).expect("the settings hold");

    let client = start
        .client_auth(
            &checked.config,
            &nothing(),
            checked.federation,
            Arc::new(|_throttled| {}),
        )
        .expect("the dev client auth builds")
        .expect("a dev node authenticates its clients");

    assert_eq!(
        client
            .auth
            .tokenless_client(SystemTime::now())
            .map(|client| client.identity.id),
        Some("dev".to_owned())
    );
    assert!(start.control(None).is_some());
}

#[test]
fn an_embedded_start_announces_nothing_because_nobody_is_there_to_read_a_banner() {
    let (mut start, _bound) = embedded_on(manual_clock());

    assert_eq!(start.announce().map_err(|abort| abort.to_string()), Ok(()));
}

#[tokio::test]
async fn an_embedded_start_tells_its_embedding_the_ports_it_took_once_it_is_ready() {
    let (mut start, bound) = embedded_on(manual_clock());
    let any = "127.0.0.1:0".parse().expect("an address");
    let ops = start.bind(Port::Ops, &any).await.expect("a port is taken");
    let control = start
        .bind(Port::Control, &any)
        .await
        .expect("a port is taken");
    let data = start
        .bind(Port::Listener("dev"), &any)
        .await
        .expect("a port is taken");

    start.ready();

    let ports = bound.await.expect("the ports are reported");
    assert_eq!(ports.ops, ops.local_addr());
    assert_eq!(ports.control, Some(control.local_addr()));
    assert_eq!(ports.listener("dev"), Some(data.local_addr()));
}

#[tokio::test]
async fn an_embedded_start_that_is_not_ready_has_told_its_embedding_nothing() {
    let (mut start, bound) = embedded_on(manual_clock());
    let any = "127.0.0.1:0".parse().expect("an address");
    let _ops = start.bind(Port::Ops, &any).await.expect("a port is taken");

    drop(start);

    assert!(bound.await.is_err());
}

#[tokio::test]
async fn an_address_that_cannot_be_taken_is_a_bind_that_failed_for_every_kind_of_start() {
    let (mut start, _bound) = embedded_on(manual_clock());
    let taken = start
        .bind(Port::Ops, &"127.0.0.1:0".parse().expect("an address"))
        .await
        .expect("a port is taken");
    let address = taken.local_addr();
    let _listening = taken.listen().expect("the port listens");

    let failed = start
        .bind(
            Port::Control,
            &address.to_string().parse().expect("an address"),
        )
        .await
        .err();

    assert_eq!(
        failed.map(|failed| failed.address),
        Some(address.to_string())
    );
}

#[derive(Clone, Default)]
struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

impl io::Write for Logs {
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

impl tracing_subscriber::fmt::MakeWriter<'_> for Logs {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Logs {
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

/// What the node logs while it binds `ports`, each on port zero, of every start there is.
async fn logged_binding(ports: &[Port<'_>]) -> (Vec<std::net::SocketAddr>, Vec<serde_json::Value>) {
    use tracing::instrument::WithSubscriber as _;

    let logs = Logs::default();
    let logger = crate::telemetry::json_subscriber(
        tracing_subscriber::filter::LevelFilter::INFO,
        logs.clone(),
    );
    let cli = serve_cli("/nonexistent/ostrel.yaml");
    let mut start = Start::Serve { cli: &cli };
    let any = "127.0.0.1:0".parse().expect("an address");
    let mut taken = Vec::new();
    let mut held = Vec::new();
    async {
        for port in ports {
            let listener = start.bind(*port, &any).await.expect("a port is taken");
            taken.push(listener.local_addr());
            held.push(listener);
        }
    }
    .with_subscriber(logger)
    .await;
    (taken, logs.lines())
}

#[tokio::test]
async fn a_node_logs_each_address_it_bound_once_with_the_port_it_is() {
    let (taken, lines) = logged_binding(&[
        Port::Ops,
        Port::Control,
        Port::Listener("internal"),
        Port::Listener("second"),
    ])
    .await;

    let bound: Vec<_> = lines
        .iter()
        .map(|line| {
            (
                line["msg"].as_str().unwrap_or_default(),
                line["port"].as_str().unwrap_or_default(),
                line["listener"].as_str(),
                line["address"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let (ops, control, internal, second) = (
        taken[0].to_string(),
        taken[1].to_string(),
        taken[2].to_string(),
        taken[3].to_string(),
    );
    assert_eq!(
        bound,
        vec![
            ("this node bound a port", "ops", None, ops.as_str()),
            ("this node bound a port", "control", None, control.as_str()),
            (
                "this node bound a port",
                "listener",
                Some("internal"),
                internal.as_str()
            ),
            (
                "this node bound a port",
                "listener",
                Some("second"),
                second.as_str()
            ),
        ]
    );
}

#[tokio::test]
async fn an_address_that_cannot_be_taken_is_not_logged_as_bound() {
    use tracing::instrument::WithSubscriber as _;

    let logs = Logs::default();
    let logger = crate::telemetry::json_subscriber(
        tracing_subscriber::filter::LevelFilter::INFO,
        logs.clone(),
    );
    let cli = serve_cli("/nonexistent/ostrel.yaml");
    let mut start = Start::Serve { cli: &cli };
    let held = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port is taken");
    let busy = held.local_addr().expect("an address");

    let failed = start
        .bind(Port::Ops, &busy.to_string().parse().expect("an address"))
        .with_subscriber(logger)
        .await;

    assert!(failed.is_err());
    assert_eq!(logs.lines(), Vec::<serde_json::Value>::new());
}

const WITH_A_USER_ISSUER: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  user:
    issuers:
      - name: corp
        issuer: https://idp.acme.com
        audiences: [ostrel-api]
        attributes: { subject: claims.sub }
";

/// A token no key signed: three parts, the last empty, naming the issuer `https://idp.acme.com`.
const UNSIGNED_USER_TOKEN: &str =
    "eyJhbGciOiJub25lIn0.eyJpc3MiOiJodHRwczovL2lkcC5hY21lLmNvbSIsInN1YiI6ImFubiJ9.";

fn configured_user_issuers() -> Option<TokenIssuers> {
    CheckedConfig::of(
        ClusterConfig::from_yaml(WITH_A_USER_ISSUER).expect("the fixture parses"),
        Secrets::Skip,
        &nothing(),
    )
    .expect("the fixture checks")
    .user_tokens
}

/// A well-formed token (an algorithm every issuer may accept, a `kid`, a signature of the right length, an
/// audience and an expiry far ahead) of an issuer no config of these tests trusts, naming the user `ann`.
const TOKEN_OF_AN_ISSUER_NOBODY_TRUSTS: &str = "eyJhbGciOiJFZERTQSIsImtpZCI6ImsxIn0.eyJpc3MiOiJodHRwczovL2V2aWwuZXhhbXBsZSIsInN1YiI6ImFubiIsImF1ZCI6Im9zdHJlbC1hcGkiLCJleHAiOjQxMDI0NDQ4MDB9.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

#[tokio::test]
async fn a_serve_start_verifies_user_tokens_with_the_issuers_its_config_names() {
    let cli = serve_cli("/unused.yaml");
    let users =
        Start::Serve { cli: &cli }.user_auth(configured_user_issuers(), Arc::new(SystemClock));

    let refused = users
        .attributes(
            &BearerToken::new(TOKEN_OF_AN_ISSUER_NOBODY_TRUSTS.to_owned()),
            SystemTime::UNIX_EPOCH,
        )
        .await;

    assert_eq!(
        refused,
        Err(IssuedTokenError::UnknownIssuer {
            issuer: "https://evil.example".to_owned()
        }),
        "a well-formed token of an issuer the config does not name is refused by verification, not by its shape"
    );
    assert_eq!(users.warmup_targets().len(), 1);
}

#[tokio::test]
async fn a_serve_start_whose_config_names_no_user_issuer_trusts_none() {
    let cli = serve_cli("/unused.yaml");
    let users = Start::Serve { cli: &cli }.user_auth(None, Arc::new(SystemClock));

    let refused = users
        .attributes(
            &BearerToken::new(UNSIGNED_USER_TOKEN.to_owned()),
            SystemTime::UNIX_EPOCH,
        )
        .await;

    assert_eq!(
        refused,
        Err(IssuedTokenError::UnknownIssuer {
            issuer: "https://idp.acme.com".to_owned()
        })
    );
}

#[tokio::test]
async fn a_dev_start_reads_the_claims_of_a_user_token_nobody_signed_and_warms_no_keys() {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();
    let start = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    };

    let users = start.user_auth(configured_user_issuers(), Arc::new(SystemClock));

    let attributes = users
        .attributes(
            &BearerToken::new(UNSIGNED_USER_TOKEN.to_owned()),
            SystemTime::UNIX_EPOCH,
        )
        .await;
    assert_eq!(
        attributes.map(|attributes| attributes.get("subject").cloned()),
        Ok(Some(ostrel_auth::cel::AttributeValue::String(
            "ann".to_owned()
        )))
    );
    assert_eq!(
        users.warmup_targets().len(),
        0,
        "a dev node never fetches the keys of an issuer"
    );
}

#[tokio::test]
async fn a_dev_start_gives_a_token_of_a_configured_issuer_the_issuer_the_config_names_and_any_other_the_fixed_one()
 {
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();
    let start = Start::Dev {
        settings: &settings,
        banner: &mut banner,
    };
    let users = start.user_auth(configured_user_issuers(), Arc::new(SystemClock));
    let issuer_of = |token: &'static str| {
        let users = &users;
        async move {
            users
                .attributes(&BearerToken::new(token.to_owned()), SystemTime::UNIX_EPOCH)
                .await
                .map(|attributes| attributes.get("issuer").cloned())
        }
    };

    assert_eq!(
        issuer_of(UNSIGNED_USER_TOKEN).await,
        Ok(Some(ostrel_auth::cel::AttributeValue::String(
            "https://idp.acme.com".to_owned()
        )))
    );
    assert_eq!(
        issuer_of(TOKEN_OF_AN_ISSUER_NOBODY_TRUSTS).await,
        Ok(Some(ostrel_auth::cel::AttributeValue::String(
            ostrel_auth::user_auth::UNVERIFIED_ISSUER.to_owned()
        )))
    );
}

#[tokio::test]
async fn an_embedded_start_reads_user_claims_unverified_like_a_dev_start() {
    let (start, _bound) = embedded_on(manual_clock());

    let users = start.user_auth(None, Arc::new(SystemClock));

    assert_eq!(
        users
            .attributes(
                &BearerToken::new(TOKEN_OF_AN_ISSUER_NOBODY_TRUSTS.to_owned()),
                SystemTime::UNIX_EPOCH
            )
            .await,
        Ok([
            (
                "subject".to_owned(),
                ostrel_auth::cel::AttributeValue::String("ann".to_owned())
            ),
            (
                "issuer".to_owned(),
                ostrel_auth::cel::AttributeValue::String(
                    ostrel_auth::user_auth::UNVERIFIED_ISSUER.to_owned()
                )
            ),
        ]
        .into_iter()
        .collect())
    );
}

/// Thirty-two draws below 2^40 of the node's backoff jitter and of its span ids. A fixed draw gives one number
/// thirty-two times and chance gives that with a probability of 2^-1240, which no run meets; a generator with a
/// fixed seed varies too, and is not told apart from chance.
fn draws_of(draws: Draws) -> (Vec<u64>, Vec<u64>) {
    let bound = std::num::NonZeroU64::new(1 << 40).expect("a bound");
    (
        (0..32).map(|_| (draws.backoff.below)(bound)).collect(),
        (0..32).map(|_| (draws.span_ids.below)(bound)).collect(),
    )
}

fn varies(drawn: &[u64]) -> bool {
    drawn.iter().any(|number| *number != drawn[0])
}

#[test]
fn a_node_that_serves_and_a_dev_node_draw_values_that_vary() {
    let cli = serve_cli("/etc/ostrel/ostrel.yaml");
    let settings = DevSettings::built_in();
    let mut banner = Vec::new();

    for (name, start) in [
        ("serve", Start::Serve { cli: &cli }),
        (
            "dev",
            Start::Dev {
                settings: &settings,
                banner: &mut banner,
            },
        ),
    ] {
        let (backoff, span_ids) = draws_of(start.draws());

        assert!(
            varies(&backoff),
            "{name}: the backoff jitter is a fixed draw"
        );
        assert!(varies(&span_ids), "{name}: the span ids are a fixed draw");
    }
}

#[test]
fn an_embedding_that_fixes_the_draws_is_told_apart_from_draws_that_vary() {
    let fixed = Draws {
        backoff: BackoffDraw { below: &|_| 7 },
        span_ids: SpanIdDraw { below: &|_| 7 },
    };
    let settings = DevSettings::built_in();
    let (embedding, _bound) = Embedding::on(Arc::new(SystemClock));
    let start = Start::Embedded {
        settings: &settings,
        embedding: embedding.drawing_by(fixed),
    };

    let (backoff, span_ids) = draws_of(start.draws());

    assert!(!varies(&backoff) && !varies(&span_ids));
    assert_eq!((backoff[0], span_ids[0]), (7, 7));
}
