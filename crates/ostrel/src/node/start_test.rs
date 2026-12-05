use std::io::{self, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use clap::Parser as _;
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::{ControlAuth, ControlPrincipal, ControlRole};
use ostrel_auth::token_issuers::BearerToken;
use ostrel_config::{BackendKind, SecretSource};

use super::*;
use crate::dev::banner;
use crate::dev::settings::{DevRefused, DevSettings};
use crate::node::embedding::Embedding;

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

fn serve_cli(path: &str) -> Cli {
    Cli::try_parse_from(["ostrel", "--config", path, "serve"]).expect("the command line parses")
}

fn config_file(name: &str, yaml: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("ostrel-start-{name}.yaml"));
    std::fs::write(&path, yaml).expect("the fixture is written");
    path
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
control:
  ui:
    enabled: false
";

#[test]
fn a_serve_start_reads_the_config_file_the_command_line_names() {
    let path = config_file("serve-config", WITHOUT_AUTH);
    let cli = serve_cli(&path.display().to_string());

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
    let cli = serve_cli(&path.display().to_string());
    let start = Start::Serve { cli: &cli };
    let checked = start.config(&nothing()).expect("the config holds");

    let client = start.client_auth(&checked.config, &nothing(), checked.federation);

    assert_eq!(client.map(|client| client.is_some()).ok(), Some(false));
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
        .client_auth(&checked.config, &nothing(), checked.federation)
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
        ostrel_proto::identifiers::Ts::UNIX_EPOCH,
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
