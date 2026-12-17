use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::client::{TokenEndpointLimits, TrustedProxies};
use ostrel_config::SecretSource;

use super::*;

const BASE: &str = "\
cluster:
  name: acme-prod
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
";

const LOGIN: &str = "\
auth:
  control:
    issuers:
      - name: corp
        issuer: https://login.acme.example
        audiences: [ostrel-control]
    ui:
      issuer: corp
      client_id: ostrel-ui
control:
  public_url: https://ostrel.acme.example
  session:
    cookie_key_env: COOKIE_KEY
";

fn config(extra: &str, enabled: bool) -> ClusterConfig {
    let ui = if enabled {
        "control:\n  ui:\n    enabled: true\n"
    } else {
        "control:\n  ui:\n    enabled: false\n"
    };
    ClusterConfig::from_yaml(&format!("{BASE}{ui}{extra}")).expect("the fixture parses")
}

fn with_ui(login: &str) -> ClusterConfig {
    let merged = login.replace(
        "control:\n  public_url",
        "control:\n  ui:\n    enabled: true\n  public_url",
    );
    ClusterConfig::from_yaml(&format!("{BASE}{merged}")).expect("the fixture parses")
}

fn routes(
    config: &ClusterConfig,
    key: Option<&str>,
    signs_in: bool,
) -> Result<Option<Router>, UiMountError> {
    let value = key.map(str::to_owned);
    let secrets = SecretSource {
        env_var: &move |name| {
            (name == "COOKIE_KEY")
                .then(|| value.clone())
                .flatten()
                .map(std::ffi::OsString::from)
        },
        read_file: &|path| {
            if path.ends_with("unreadable-secret") {
                Ok(vec![0xff, 0xfe, 0xfd])
            } else {
                Err(io::Error::from(io::ErrorKind::NotFound))
            }
        },
    };
    let limits = Arc::new(TokenEndpointLimits::default());
    ui_routes(Mount {
        config,
        secrets: &secrets,
        control_auth: Arc::new(ControlAuth::open_to_anyone()),
        admin: Router::new(),
        bound: SocketAddr::from(([127, 0, 0, 1], 7790)),
        now: Arc::new(SystemTime::now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| None))),
        source: ClientSource::new(TrustedProxies::default(), limits, Arc::new(SystemTime::now)),
        signs_in,
    })
}

fn refusal(config: &ClusterConfig, key: Option<&str>) -> String {
    routes(config, key, true)
        .err()
        .map_or_else(String::new, |error| error.to_string())
}

const GOOD_KEY: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn a_node_that_does_not_enable_the_ui_serves_none() {
    assert!(routes(&config("", false), None, true).unwrap().is_none());
}

#[test]
fn a_node_with_everything_the_login_needs_serves_the_ui() {
    assert!(
        routes(&with_ui(LOGIN), Some(GOOD_KEY), true)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_node_that_enables_the_ui_without_a_public_url_refuses_naming_the_key() {
    let login = LOGIN.replace("  public_url: https://ostrel.acme.example\n", "");

    assert_eq!(
        refusal(
            &with_ui(&login.replace(
                "control:\n  session",
                "control:\n  ui:\n    enabled: true\n  session"
            )),
            Some(GOOD_KEY)
        ),
        "`control.ui.enabled` is true and `control.public_url` is not set"
    );
}

#[test]
fn a_node_that_enables_the_ui_without_a_login_refuses_naming_the_key() {
    let config = ClusterConfig::from_yaml(&format!(
        "{BASE}control:\n  ui:\n    enabled: true\n  public_url: https://ostrel.acme.example\n"
    ))
    .expect("the fixture parses");

    assert_eq!(
        refusal(&config, Some(GOOD_KEY)),
        "`control.ui.enabled` is true and `auth.control.ui` is not set"
    );
}

#[test]
fn a_login_that_names_an_issuer_nobody_configured_is_refused_naming_it() {
    let login = LOGIN.replace(
        "issuer: corp\n      client_id",
        "issuer: nobody\n      client_id",
    );

    assert_eq!(
        refusal(&with_ui(&login), Some(GOOD_KEY)),
        "`auth.control.ui.issuer` names `nobody`, which no `auth.control.issuers` entry is called"
    );
}

#[test]
fn a_cookie_key_that_is_not_there_or_is_too_short_is_refused() {
    assert!(refusal(&with_ui(LOGIN), None).starts_with("the session cookie key cannot be read"));
    assert_eq!(
        refusal(&with_ui(LOGIN), Some("short")),
        "the session cookie key is not usable: the session key is 5 bytes and must be at least 32"
    );
}

#[test]
fn a_dev_node_serves_the_ui_with_no_login_key_or_public_url() {
    assert!(routes(&config("", true), None, false).unwrap().is_some());
}

#[test]
fn a_client_secret_that_is_not_text_stops_the_node_instead_of_signing_in_as_a_public_client() {
    let login = LOGIN.replace(
        "      client_id: ostrel-ui\n",
        "      client_id: ostrel-ui\n      client_secret_file: /run/unreadable-secret\n",
    );

    let shown = refusal(&with_ui(&login), Some(GOOD_KEY));

    assert!(
        shown.starts_with("`auth.control.ui.client_secret` is not text"),
        "{shown}"
    );
}
