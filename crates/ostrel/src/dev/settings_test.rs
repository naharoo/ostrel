use std::io;
use std::path::{Path, PathBuf};

use ostrel_config::{AuthzDefaults, BackendConfig, BackendKind, ConfigDuration, SecretSource};

use super::*;
use crate::cli::DEFAULT_CONFIG_PATH;
use crate::config_check::{self, CheckedConfig, Secrets};
use ostrel_config::UserTokens;

const PRODUCTION: &str = "\
cluster:
  name: production
backend:
  kind: redis
  redis:
    url_env: PRODUCTION_REDIS_URL
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
control:
  bind: 127.0.0.1:7790
ops:
  bind: 127.0.0.1:9090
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
  authz:
    default_call: 'true'
";

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

/// A config file in the temp directory that no other process or test shares, removed with the fixture.
struct Fixture(PathBuf);

impl Fixture {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _removed = std::fs::remove_file(&self.0);
    }
}

fn fixture_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ostrel-dev-settings-{}-{name}.yaml",
        uuid::Uuid::now_v7()
    ))
}

fn file(name: &str, yaml: &str) -> Fixture {
    let path = fixture_path(name);
    std::fs::write(&path, yaml).expect("the fixture is written");
    Fixture(path)
}

fn settings_of(name: &str, yaml: &str) -> DevSettings {
    DevSettings::from_file(file(name, yaml).path()).expect("the fixture's settings load")
}

fn binds(settings: &DevSettings) -> Vec<String> {
    settings
        .config
        .listeners
        .iter()
        .map(|listener| listener.bind.to_string())
        .chain([
            settings.config.control.bind.to_string(),
            settings.config.ops.bind.to_string(),
        ])
        .collect()
}

#[test]
fn the_built_in_settings_serve_one_grpc_listener_the_control_port_and_the_ops_port_on_loopback() {
    let settings = DevSettings::built_in();

    assert_eq!(settings.source, ConfigSource::BuiltIn);
    assert_eq!(settings.ignored, Vec::new());
    assert_eq!(
        settings
            .config
            .listeners
            .iter()
            .map(|listener| (listener.name.as_str(), listener.kind))
            .collect::<Vec<_>>(),
        [
            ("dev", ListenerKind::Grpc),
            ("dev-http", ListenerKind::Http)
        ]
    );
    assert_eq!(
        binds(&settings),
        [
            "127.0.0.1:7700",
            "127.0.0.1:7710",
            "127.0.0.1:7790",
            "127.0.0.1:9090"
        ]
    );
    assert!(settings.config.listeners[0].require_client_auth);
    assert!(settings.config.listeners[1].require_client_auth);
}

#[test]
fn the_built_in_settings_name_the_in_memory_backend_and_the_dev_cluster() {
    let settings = DevSettings::built_in();

    assert_eq!(settings.config.cluster.name, "dev");
    assert_eq!(
        settings.config.backend,
        BackendConfig {
            kind: BackendKind::Memory,
            redis: None,
            postgres: None,
        }
    );
}

#[test]
fn the_built_in_settings_pass_every_check_a_node_makes() {
    let checked = CheckedConfig::of_reading(
        DevSettings::built_in().config,
        UserTokens::ReadUnverified,
        Secrets::Skip,
        &nothing(),
    );

    assert_eq!(checked.err().map(|problems| problems.to_string()), None);
}

#[test]
fn the_settings_configure_a_placeholder_client_auth_that_no_secret_backs() {
    let client = DevSettings::built_in()
        .config
        .auth
        .client
        .expect("the dev client auth is configured");

    assert_eq!(client.issuer, "http://localhost");
    assert_eq!(client.token_ttl, ConfigDuration::from_mins(15));
    assert_eq!(client.clients, Vec::new());
    assert_eq!(client.federation, Vec::new());
    assert_eq!(client.clients_files, Vec::<String>::new());
}

#[test]
fn the_settings_allow_every_call_where_an_op_defines_no_rule() {
    assert_eq!(
        DevSettings::built_in().config.auth.authz,
        AuthzDefaults::allow_all()
    );
}

#[test]
fn a_config_file_keeps_everything_but_its_backend_and_its_auth() {
    let fixture = file("production", PRODUCTION);
    let settings = DevSettings::from_file(fixture.path()).expect("the fixture's settings load");

    assert_eq!(settings.config.cluster.name, "production");
    assert_eq!(
        binds(&settings),
        ["127.0.0.1:7700", "127.0.0.1:7790", "127.0.0.1:9090"]
    );
    assert_eq!(
        settings.source,
        ConfigSource::File(fixture.path().to_path_buf())
    );
}

#[test]
fn a_config_file_loses_the_backend_it_names() {
    let settings = settings_of("production-backend", PRODUCTION);

    assert_eq!(
        settings.config.backend,
        BackendConfig {
            kind: BackendKind::Memory,
            redis: None,
            postgres: None,
        }
    );
}

#[test]
fn a_config_file_loses_the_auth_it_configures_and_gets_the_dev_auth() {
    let settings = settings_of("production-auth", PRODUCTION);

    assert_eq!(settings.config.auth.control, None);
    assert_eq!(settings.config.auth.authz, AuthzDefaults::allow_all());
    assert_eq!(
        settings.config.auth.client,
        DevSettings::built_in().config.auth.client
    );
}

#[test]
fn every_section_a_config_file_loses_is_reported_in_the_order_of_the_file() {
    let settings = settings_of("production-ignored", PRODUCTION);

    assert_eq!(
        settings.ignored,
        [
            IgnoredSection::BackendKind(BackendKind::Redis),
            IgnoredSection::BackendRedis,
            IgnoredSection::AuthClient,
            IgnoredSection::AuthControl,
            IgnoredSection::AuthAuthz,
        ]
    );
}

#[test]
fn an_ignored_section_is_named_by_its_config_key() {
    assert_eq!(
        [
            IgnoredSection::BackendKind(BackendKind::Redis).to_string(),
            IgnoredSection::BackendRedis.to_string(),
            IgnoredSection::BackendPostgres.to_string(),
            IgnoredSection::AuthClient.to_string(),
            IgnoredSection::AuthControl.to_string(),
            IgnoredSection::AuthAuthz.to_string(),
        ],
        [
            "backend.kind: redis",
            "backend.redis",
            "backend.postgres",
            "auth.client",
            "auth.control",
            "auth.authz",
        ]
    );
}

#[test]
fn a_config_file_that_names_the_in_memory_backend_and_no_auth_loses_nothing() {
    let yaml = PRODUCTION.replace(
        "kind: redis\n  redis:\n    url_env: PRODUCTION_REDIS_URL",
        "kind: memory",
    );
    let without_auth = yaml.split("auth:").next().expect("the config has a head");

    let settings = settings_of("memory-only", without_auth);

    assert_eq!(settings.ignored, Vec::new());
}

#[test]
fn the_user_auth_of_a_config_file_is_kept_and_not_reported_as_ignored() {
    let yaml = format!(
        "{}  user:\n    issuers:\n      - name: users\n        issuer: https://users.acme.com\n        audiences: [ostrel]\n",
        PRODUCTION
            .split("  control:")
            .next()
            .expect("the config has a head")
    );

    let settings = settings_of("user-auth", &yaml);

    assert_eq!(
        settings.ignored,
        [
            IgnoredSection::BackendKind(BackendKind::Redis),
            IgnoredSection::BackendRedis,
            IgnoredSection::AuthClient,
        ]
    );
    assert_eq!(
        settings.config.auth.user.map(|user| user
            .issuers
            .into_iter()
            .map(|issuer| issuer.issuer)
            .collect::<Vec<_>>()),
        Some(vec!["https://users.acme.com".to_owned()])
    );
}

#[test]
fn the_settings_of_a_production_config_pass_every_check_a_node_makes_without_reading_a_secret() {
    let asked = std::sync::Mutex::new(Vec::new());
    let secrets = SecretSource {
        env_var: &|name| {
            asked
                .lock()
                .expect("the recorder is not poisoned")
                .push(name.to_owned());
            None
        },
        read_file: &|path| {
            asked
                .lock()
                .expect("the recorder is not poisoned")
                .push(path.display().to_string());
            Err(io::Error::from(io::ErrorKind::NotFound))
        },
    };

    let checked = CheckedConfig::of_reading(
        settings_of("production-checked", PRODUCTION).config,
        UserTokens::ReadUnverified,
        Secrets::Skip,
        &secrets,
    );

    assert_eq!(checked.err().map(|problems| problems.to_string()), None);
    assert_eq!(
        *asked.lock().expect("the recorder is not poisoned"),
        Vec::<String>::new()
    );
}

#[test]
fn a_config_file_that_cannot_be_read_is_refused_as_config_check_refuses_it() {
    let missing = PathBuf::from("/nonexistent/ostrel.yaml");

    let refused = DevSettings::from_file(&missing).err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some("cannot read config file `/nonexistent/ostrel.yaml`".to_owned())
    );
}

#[test]
fn a_config_file_with_a_key_dev_mode_would_need_is_refused_as_config_check_refuses_it() {
    let fixture = file("dev-key", &format!("dev: true\n{PRODUCTION}"));
    let path = fixture.path();
    let as_check_refuses_it = config_check::checked(path, Secrets::Skip, &nothing())
        .err()
        .map(|problems| problems.to_string());

    let refused = DevSettings::from_file(path).err();

    assert!(as_check_refuses_it.is_some());
    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        as_check_refuses_it
    );
}

const OPEN: &str = "\
cluster:
  name: open
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
";

#[test]
fn a_bind_that_is_not_loopback_is_refused_with_the_key_that_sets_it() {
    let refused = DevSettings::from_file(file("open", OPEN).path()).err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some(
            "`listeners[0].bind` is `0.0.0.0:7700`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)\n\
             `control.bind` is `0.0.0.0:7790`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)\n\
             `ops.bind` is `0.0.0.0:9090`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn only_the_binds_that_are_not_loopback_are_named() {
    let yaml = "\
cluster:
  name: half-open
backend:
  kind: memory
listeners:
  - name: one
    kind: grpc
    bind: 127.0.0.1:7700
  - name: two
    kind: grpc
    bind: '[::]:7701'
control:
  bind: 127.0.0.1:7790
ops:
  bind: 127.0.0.1:9090
";

    let refused = DevSettings::from_file(file("half-open", yaml).path()).err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some(
            "`listeners[1].bind` is `[::]:7701`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn localhost_and_the_loopback_literals_are_accepted() {
    let yaml = "\
cluster:
  name: loopback
backend:
  kind: memory
listeners:
  - name: one
    kind: grpc
    bind: localhost:7700
  - name: two
    kind: grpc
    bind: '[::1]:7701'
  - name: three
    kind: grpc
    bind: 127.0.0.2:7702
control:
  bind: 127.0.0.1:7790
ops:
  bind: 127.0.0.1:9090
";

    let settings = settings_of("loopback", yaml);

    assert_eq!(
        binds(&settings),
        [
            "localhost:7700",
            "[::1]:7701",
            "127.0.0.2:7702",
            "127.0.0.1:7790",
            "127.0.0.1:9090"
        ]
    );
}

#[test]
fn the_default_config_path_that_is_absent_gives_the_built_in_settings() {
    let loaded = DevSettings::load(Path::new(DEFAULT_CONFIG_PATH), &|_| false, None, None);

    assert_eq!(
        loaded.map(|settings| settings.source).ok(),
        Some(ConfigSource::BuiltIn)
    );
}

#[test]
fn a_config_path_the_user_gave_that_is_absent_is_refused_not_replaced_by_the_built_in_settings() {
    let loaded = DevSettings::load(Path::new("/nonexistent/mine.yaml"), &|_| false, None, None);

    assert_eq!(
        loaded.err().map(|refusal| refusal.to_string()),
        Some("cannot read config file `/nonexistent/mine.yaml`".to_owned())
    );
}

#[test]
fn the_default_config_path_that_is_present_is_read_not_replaced_by_the_built_in_settings() {
    let loaded = DevSettings::load(Path::new(DEFAULT_CONFIG_PATH), &|_| true, None, None);

    assert_eq!(
        loaded.err().map(|refusal| refusal.to_string()),
        Some("cannot read config file `/etc/ostrel/ostrel.yaml`".to_owned())
    );
}

#[test]
fn free_ports_ask_for_port_zero_on_every_bind_of_the_built_in_settings() {
    let settings = DevSettings::built_in().on_free_ports();

    assert_eq!(
        binds(&settings),
        ["127.0.0.1:0", "127.0.0.1:0", "127.0.0.1:0", "127.0.0.1:0"]
    );
}

#[test]
fn free_ports_keep_the_loopback_host_of_every_bind() {
    let yaml = "\
cluster:
  name: dev
backend:
  kind: memory
listeners:
  - name: first
    kind: grpc
    bind: localhost:7701
  - name: second
    kind: grpc
    bind: '[::1]:7702'
control:
  bind: 127.0.0.1:7790
ops:
  bind: localhost:9090
";
    let settings = settings_of("free-ports-hosts", yaml).on_free_ports();

    assert_eq!(
        binds(&settings),
        ["localhost:0", "[::1]:0", "127.0.0.1:0", "localhost:0"]
    );
    assert!(
        settings
            .config
            .listeners
            .iter()
            .all(|l| l.bind.is_loopback())
    );
}

#[test]
fn free_ports_change_nothing_but_the_ports() {
    let settings = DevSettings::built_in();

    let freed = settings.clone().on_free_ports();

    assert_eq!(freed.source, settings.source);
    assert_eq!(freed.ignored, settings.ignored);
    assert_eq!(freed.config.backend, settings.config.backend);
    assert_eq!(freed.config.cluster, settings.config.cluster);
}

// ---- --control-bind

fn bind(address: &str) -> HostPort {
    address.parse().expect("an address")
}

#[test]
fn a_control_bind_that_is_not_loopback_replaces_the_control_bind_and_is_named_as_exposed() {
    let settings = DevSettings::load(
        Path::new(DEFAULT_CONFIG_PATH),
        &|_| false,
        Some(bind("0.0.0.0:7791")),
        None,
    )
    .expect("the control bind was asked for");

    assert_eq!(
        binds(&settings),
        [
            "127.0.0.1:7700",
            "127.0.0.1:7710",
            "0.0.0.0:7791",
            "127.0.0.1:9090"
        ]
    );
    assert_eq!(settings.exposed_control, Some(bind("0.0.0.0:7791")));
}

#[test]
fn a_control_bind_that_is_loopback_replaces_the_control_bind_and_exposes_nothing() {
    let settings = DevSettings::load(
        Path::new(DEFAULT_CONFIG_PATH),
        &|_| false,
        Some(bind("localhost:7791")),
        None,
    )
    .expect("the control bind was asked for");

    assert_eq!(settings.config.control.bind, bind("localhost:7791"));
    assert_eq!(settings.exposed_control, None);
}

#[test]
fn no_control_bind_exposes_nothing_and_leaves_the_control_bind_of_the_config() {
    let settings = DevSettings::load(Path::new(DEFAULT_CONFIG_PATH), &|_| false, None, None)
        .expect("the built-in settings");

    assert_eq!(settings.config.control.bind, bind("127.0.0.1:7790"));
    assert_eq!(settings.exposed_control, None);
}

#[test]
fn the_flag_wins_over_a_control_bind_of_the_file_that_is_not_loopback() {
    let yaml = "\
cluster:
  name: open-control
backend:
  kind: memory
listeners:
  - name: one
    kind: grpc
    bind: 127.0.0.1:7700
control:
  bind: 0.0.0.0:7790
ops:
  bind: 127.0.0.1:9090
";
    let fixture = file("open-control", yaml);

    let refused = DevSettings::load(fixture.path(), &|_| true, None, None).err();
    let loaded = DevSettings::load(
        fixture.path(),
        &|_| true,
        Some(bind("127.0.0.1:7791")),
        None,
    )
    .expect("the flag names a loopback control bind");

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some(
            "`control.bind` is `0.0.0.0:7790`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
    assert_eq!(loaded.config.control.bind, bind("127.0.0.1:7791"));
}

#[test]
fn the_flag_opens_the_control_port_and_nothing_else_the_other_binds_are_still_refused() {
    let refused = DevSettings::load(
        fixture_open().path(),
        &|_| true,
        Some(bind("0.0.0.0:7791")),
        None,
    )
    .err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some(
            "`listeners[0].bind` is `0.0.0.0:7700`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)\n\
             `ops.bind` is `0.0.0.0:9090`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

fn fixture_open() -> Fixture {
    file("open-others", OPEN)
}

#[test]
fn settings_the_flag_exposed_pass_the_loopback_check_of_the_start_and_others_do_not() {
    let exposed = DevSettings::built_in().with_control_bind(bind("10.0.0.1:7791"));
    let mut forgot_the_flag = DevSettings::built_in();
    forgot_the_flag.config.control.bind = bind("10.0.0.1:7791");

    assert!(exposed.loopback_only().is_ok());
    assert_eq!(
        forgot_the_flag
            .loopback_only()
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "`control.bind` is `10.0.0.1:7791`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn an_exposure_that_is_not_the_control_bind_does_not_open_it() {
    let mut settings = DevSettings::built_in().with_control_bind(bind("10.0.0.1:7791"));
    settings.config.control.bind = bind("10.0.0.2:7791");

    assert_eq!(
        settings
            .loopback_only()
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "`control.bind` is `10.0.0.2:7791`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn an_exposed_control_bind_that_is_moved_to_a_free_port_is_still_the_one_that_was_exposed() {
    let freed = DevSettings::built_in()
        .with_control_bind(bind("10.0.0.1:7791"))
        .on_free_ports();

    assert_eq!(freed.config.control.bind, bind("10.0.0.1:0"));
    assert_eq!(freed.exposed_control, Some(bind("10.0.0.1:0")));
    assert!(freed.loopback_only().is_ok());
}

#[test]
fn free_ports_expose_nothing_of_a_control_bind_that_was_not_exposed() {
    let freed = DevSettings::built_in().on_free_ports();

    assert_eq!(freed.exposed_control, None);
}

// ---- --data-bind

const TWO_GRPC: &str = "\
cluster:
  name: two
backend:
  kind: memory
listeners:
  - name: first
    kind: grpc
    bind: 127.0.0.1:7700
  - name: second
    kind: grpc
    bind: 127.0.0.1:7701
";

const ONLY_HTTP: &str = "\
cluster:
  name: web
backend:
  kind: memory
listeners:
  - name: web
    kind: http
    bind: 127.0.0.1:7710
";

fn loaded_with_data_bind(address: &str) -> DevSettings {
    DevSettings::load(
        Path::new(DEFAULT_CONFIG_PATH),
        &|_| false,
        None,
        Some(bind(address)),
    )
    .expect("the data bind was asked for")
}

#[test]
fn a_data_bind_that_is_not_loopback_replaces_the_bind_of_the_grpc_listener_and_is_named_as_exposed()
{
    let settings = loaded_with_data_bind("0.0.0.0:7701");

    assert_eq!(
        binds(&settings),
        [
            "0.0.0.0:7701",
            "127.0.0.1:7710",
            "127.0.0.1:7790",
            "127.0.0.1:9090"
        ]
    );
    assert_eq!(settings.exposed_data, Some(bind("0.0.0.0:7701")));
    assert_eq!(settings.exposed_control, None);
}

#[test]
fn a_data_bind_that_is_loopback_replaces_the_bind_of_the_grpc_listener_and_exposes_nothing() {
    let settings = loaded_with_data_bind("localhost:7701");

    assert_eq!(settings.config.listeners[0].bind, bind("localhost:7701"));
    assert_eq!(settings.exposed_data, None);
}

#[test]
fn no_data_bind_exposes_nothing_and_leaves_the_binds_of_the_config() {
    let settings = DevSettings::built_in();

    assert_eq!(settings.exposed_data, None);
    assert_eq!(settings.config.listeners[0].bind, bind("127.0.0.1:7700"));
}

#[test]
fn a_data_bind_is_refused_when_the_config_has_no_grpc_listener() {
    let fixture = file("only-http", ONLY_HTTP);

    let refused =
        DevSettings::load(fixture.path(), &|_| true, None, Some(bind("0.0.0.0:7701"))).err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some("`--data-bind` needs exactly one gRPC Listener in the config, which has 0".to_owned())
    );
}

#[test]
fn a_data_bind_is_refused_when_the_config_has_several_grpc_listeners() {
    let fixture = file("two-grpc", TWO_GRPC);

    let refused =
        DevSettings::load(fixture.path(), &|_| true, None, Some(bind("0.0.0.0:7701"))).err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some("`--data-bind` needs exactly one gRPC Listener in the config, which has 2".to_owned())
    );
}

#[test]
fn the_data_flag_opens_the_data_port_and_nothing_else_the_other_binds_are_still_refused() {
    let refused = DevSettings::load(
        fixture_open().path(),
        &|_| true,
        None,
        Some(bind("0.0.0.0:7700")),
    )
    .err();

    assert_eq!(
        refused.map(|refusal| refusal.to_string()),
        Some(
            "`control.bind` is `0.0.0.0:7790`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)\n\
             `ops.bind` is `0.0.0.0:9090`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn a_grpc_bind_the_flag_did_not_give_is_refused_by_the_loopback_check() {
    let mut forgot_the_flag = DevSettings::built_in();
    forgot_the_flag.config.listeners[0].bind = bind("10.0.0.1:7701");

    assert_eq!(
        forgot_the_flag
            .loopback_only()
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "`listeners[0].bind` is `10.0.0.1:7701`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn an_exposure_that_is_not_the_bind_of_the_grpc_listener_does_not_open_it() {
    let mut settings = DevSettings::built_in()
        .with_data_bind(bind("10.0.0.1:7701"))
        .expect("the built-in settings have one gRPC Listener");
    settings.config.listeners[0].bind = bind("10.0.0.2:7701");

    assert_eq!(
        settings
            .loopback_only()
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "`listeners[0].bind` is `10.0.0.2:7701`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn an_http_listener_on_the_address_the_data_flag_exposed_is_refused() {
    let mut settings = DevSettings::built_in()
        .with_data_bind(bind("10.0.0.1:7701"))
        .expect("the built-in settings have one gRPC Listener");
    settings.config.listeners[1].bind = bind("10.0.0.1:7701");

    assert_eq!(settings.config.listeners[1].kind, ListenerKind::Http);
    assert_eq!(
        settings
            .loopback_only()
            .err()
            .map(|refusal| refusal.to_string()),
        Some(
            "`listeners[1].bind` is `10.0.0.1:7701`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
                .to_owned()
        )
    );
}

#[test]
fn a_data_port_the_flag_exposed_stays_exposed_when_every_port_is_left_to_the_operating_system() {
    let freed = loaded_with_data_bind("0.0.0.0:7701").on_free_ports();

    assert_eq!(freed.config.listeners[0].bind, bind("0.0.0.0:0"));
    assert_eq!(freed.exposed_data, Some(bind("0.0.0.0:0")));
    assert!(freed.loopback_only().is_ok());
}

#[test]
fn a_postgres_backend_and_its_section_are_lost_and_reported() {
    let yaml = PRODUCTION.replace(
        "kind: redis\n  redis:\n    url_env: PRODUCTION_REDIS_URL",
        "kind: postgres\n  postgres:\n    url_env: PRODUCTION_POSTGRES_URL",
    );

    let settings = settings_of("production-postgres", &yaml);

    assert_eq!(
        settings.ignored[..2],
        [
            IgnoredSection::BackendKind(BackendKind::Postgres),
            IgnoredSection::BackendPostgres,
        ]
    );
    assert_eq!(
        settings.config.backend,
        BackendConfig {
            kind: BackendKind::Memory,
            redis: None,
            postgres: None,
        }
    );
}
