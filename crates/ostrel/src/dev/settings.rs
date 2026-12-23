//! The settings of a dev node: the config it runs on, and what it leaves out of the config file it was given.

use std::fmt;
use std::path::{Path, PathBuf};

use ostrel_config::{
    AuthzDefaults, BackendConfig, BackendKind, ClientAuthConfig, ClusterConfig, ConfigDuration,
    HostPort, ListenerKind, SecretRef,
};

use crate::cli::DEFAULT_CONFIG_PATH;
use crate::config_check::{self, ConfigProblems};

/// The config a dev node runs on when it is given none: one gRPC Listener, one `http` Listener, the control port and the ops port,
/// on the loopback ports the deployment defaults name.
pub(crate) const BUILT_IN: &str = "\
cluster:
  name: dev
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:7700
  - name: dev-http
    kind: http
    bind: 127.0.0.1:7710
    serve_oauth: true
control:
  bind: 127.0.0.1:7790
ops:
  bind: 127.0.0.1:9090
";

/// The `iss` of the tokens a dev node issues, which nothing resolves.
const DEV_ISSUER: &str = "http://localhost";

/// The environment variable the placeholder `auth.client` names its signing keys by. A dev node signs with a
/// key it generates and never reads it, so naming it only keeps the placeholder a well-formed section.
const UNREAD_SIGNING_KEYS_VAR: &str = "OSTREL_DEV_SIGNING_KEYS_ARE_GENERATED";

/// Where the config of a dev node came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    BuiltIn,
    File(PathBuf),
}

/// A section of a config file that a dev node replaces, so that what it protects does not apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoredSection {
    BackendKind(BackendKind),
    BackendRedis,
    BackendPostgres,
    AuthClient,
    AuthControl,
    AuthAuthz,
}

impl fmt::Display for IgnoredSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BackendKind(kind) => write!(f, "backend.kind: {kind}"),
            Self::BackendRedis => f.write_str("backend.redis"),
            Self::BackendPostgres => f.write_str("backend.postgres"),
            Self::AuthClient => f.write_str("auth.client"),
            Self::AuthControl => f.write_str("auth.control"),
            Self::AuthAuthz => f.write_str("auth.authz"),
        }
    }
}

/// A bind a dev node refuses, with the config key that sets it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "`{key}` is `{address}`, but `ostrel dev` serves loopback addresses only (127.0.0.1, [::1] or localhost)"
)]
pub struct NonLoopbackBind {
    pub key: String,
    pub address: String,
}

/// Every bind a dev node refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonLoopbackBinds(Vec<NonLoopbackBind>);

impl fmt::Display for NonLoopbackBinds {
    /// One bind per line, so that a refusal is read and grepped line by line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lines: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&lines.join("\n"))
    }
}

/// Why `ostrel dev` does not start.
#[derive(Debug, thiserror::Error)]
pub enum DevRefused {
    #[error("{0}")]
    Config(#[from] ConfigProblems),
    #[error("{0}")]
    NotLoopback(NonLoopbackBinds),
    #[error("`--data-bind` needs exactly one gRPC Listener in the config, which has {0}")]
    DataBindWithoutOneGrpcListener(usize),
}

/// What a dev node runs on: the config of its file, less the sections a dev node replaces, so that none of
/// what a deployment's backend or auth sections name is reached.
#[derive(Debug, Clone)]
pub struct DevSettings {
    pub config: ClusterConfig,
    pub source: ConfigSource,
    pub ignored: Vec<IgnoredSection>,
    /// The address `--control-bind` put the control port on, where that is not loopback. It opens the control
    /// port to the network only while it is the control bind itself.
    pub exposed_control: Option<HostPort>,
    /// The address `--data-bind` put the gRPC Listener on, where that is not loopback. It opens that Listener
    /// to the network only while it is the Listener's bind itself.
    pub exposed_data: Option<HostPort>,
}

/// The `auth.client` section of a dev node. It exists so that the node sees client auth where it expects it;
/// the client auth itself is built by [`crate::dev::auth::client_auth`] and reads nothing this names.
pub fn client_auth_config() -> ClientAuthConfig {
    ClientAuthConfig {
        issuer: DEV_ISSUER.to_owned(),
        token_endpoint: None,
        audience: None,
        token_ttl: ConfigDuration::from_mins(15),
        token_rate_per_second: 20,
        token_burst: 40,
        signing_keys: SecretRef::Env(UNREAD_SIGNING_KEYS_VAR.to_owned()),
        federation: Vec::new(),
        clients: Vec::new(),
        clients_files: Vec::new(),
    }
}

impl DevSettings {
    /// The settings of a dev node that was given no config file.
    #[expect(
        clippy::expect_used,
        reason = "the built-in config is a constant of this crate, and a test parses it"
    )]
    pub fn built_in() -> Self {
        let parsed = ClusterConfig::from_yaml(BUILT_IN).expect("the built-in dev config parses");
        Self::replacing(parsed, ConfigSource::BuiltIn)
    }

    /// The settings of the config file at `path`, or why a dev node will not run on it.
    pub fn from_file(path: &Path) -> Result<Self, DevRefused> {
        Self::from_file_binding(path, None, None)
    }

    fn from_file_binding(
        path: &Path,
        control_bind: Option<HostPort>,
        data_bind: Option<HostPort>,
    ) -> Result<Self, DevRefused> {
        let parsed = config_check::read(path)?;
        let settings = Self::replacing(parsed, ConfigSource::File(path.to_owned()));
        let settings = settings.with_binds(control_bind, data_bind)?;
        settings.loopback_only()?;
        Ok(settings)
    }

    fn with_binds(
        self,
        control_bind: Option<HostPort>,
        data_bind: Option<HostPort>,
    ) -> Result<Self, DevRefused> {
        let settings = match control_bind {
            Some(bind) => self.with_control_bind(bind),
            None => self,
        };
        match data_bind {
            Some(bind) => settings.with_data_bind(bind),
            None => Ok(settings),
        }
    }

    /// The same settings with the one gRPC Listener on `bind` whatever the config says, or why there is not
    /// one to move. A bind that is not loopback is the other exposure a dev node allows, and only because it
    /// was asked for here.
    pub fn with_data_bind(mut self, bind: HostPort) -> Result<Self, DevRefused> {
        let mut grpc = self
            .config
            .listeners
            .iter_mut()
            .filter(|listener| listener.kind == ListenerKind::Grpc);
        let (Some(listener), None) = (grpc.next(), grpc.next()) else {
            let count = self
                .config
                .listeners
                .iter()
                .filter(|listener| listener.kind == ListenerKind::Grpc)
                .count();
            return Err(DevRefused::DataBindWithoutOneGrpcListener(count));
        };
        listener.bind = bind.clone();
        self.exposed_data = (!bind.is_loopback()).then_some(bind);
        Ok(self)
    }

    /// The same settings with the control port on `bind` whatever the config says. A bind that is not loopback
    /// is the one exposure a dev node allows, and only because it was asked for here.
    #[must_use]
    pub fn with_control_bind(mut self, bind: HostPort) -> Self {
        self.exposed_control = (!bind.is_loopback()).then(|| bind.clone());
        self.config.control.bind = bind;
        self
    }

    /// The settings the command line asks for: the built-in ones when it names no config file, which is to
    /// say when it leaves `path` at the default and nothing is mounted there. A path the user gave is read,
    /// and refused when it cannot be. `control_bind`, where given, is the control port's bind instead of the
    /// config's, and `data_bind` the bind of its one gRPC Listener.
    pub fn load(
        path: &Path,
        exists: &dyn Fn(&Path) -> bool,
        control_bind: Option<HostPort>,
        data_bind: Option<HostPort>,
    ) -> Result<Self, DevRefused> {
        if path == Path::new(DEFAULT_CONFIG_PATH) && !exists(path) {
            return Self::built_in().with_binds(control_bind, data_bind);
        }
        Self::from_file_binding(path, control_bind, data_bind)
    }

    /// The same settings with every port the node binds left to the operating system, so that nodes in one
    /// process or on one machine never contend for a port. The hosts stay what they were, loopback included.
    #[must_use]
    pub fn on_free_ports(mut self) -> Self {
        let config = &mut self.config;
        for listener in &mut config.listeners {
            listener.bind = listener.bind.on_port(0);
        }
        config.control.bind = config.control.bind.on_port(0);
        config.ops.bind = config.ops.bind.on_port(0);
        if self.exposed_control.is_some() {
            self.exposed_control = Some(self.config.control.bind.clone());
        }
        if self.exposed_data.is_some() {
            self.exposed_data = self
                .config
                .listeners
                .iter()
                .find(|listener| listener.kind == ListenerKind::Grpc)
                .map(|listener| listener.bind.clone());
        }
        self
    }

    fn replacing(parsed: ClusterConfig, source: ConfigSource) -> Self {
        let ignored = ignored_sections(&parsed);
        let mut config = parsed;
        config.backend = BackendConfig {
            kind: BackendKind::Memory,
            redis: None,
            postgres: None,
        };
        config.auth.client = Some(client_auth_config());
        config.auth.control = None;
        config.control.ui.enabled = true;
        config.auth.authz = AuthzDefaults::allow_all();
        Self {
            config,
            source,
            ignored,
            exposed_control: None,
            exposed_data: None,
        }
    }

    pub(crate) fn loopback_only(&self) -> Result<(), DevRefused> {
        let config = &self.config;
        let control = (self.exposed_control.as_ref() != Some(&config.control.bind))
            .then(|| ("control.bind".to_owned(), &config.control.bind));
        let binds = config
            .listeners
            .iter()
            .enumerate()
            .filter(|(_index, listener)| {
                listener.kind != ListenerKind::Grpc
                    || self.exposed_data.as_ref() != Some(&listener.bind)
            })
            .map(|(index, listener)| (format!("listeners[{index}].bind"), &listener.bind))
            .chain(control)
            .chain([("ops.bind".to_owned(), &config.ops.bind)]);
        let refused: Vec<NonLoopbackBind> = binds
            .filter(|(_key, address)| !address.is_loopback())
            .map(|(key, address)| NonLoopbackBind {
                key,
                address: address.to_string(),
            })
            .collect();
        if refused.is_empty() {
            Ok(())
        } else {
            Err(DevRefused::NotLoopback(NonLoopbackBinds(refused)))
        }
    }
}

fn ignored_sections(config: &ClusterConfig) -> Vec<IgnoredSection> {
    let auth = &config.auth;
    [
        (
            config.backend.kind != BackendKind::Memory,
            IgnoredSection::BackendKind(config.backend.kind),
        ),
        (config.backend.redis.is_some(), IgnoredSection::BackendRedis),
        (
            config.backend.postgres.is_some(),
            IgnoredSection::BackendPostgres,
        ),
        (auth.client.is_some(), IgnoredSection::AuthClient),
        (auth.control.is_some(), IgnoredSection::AuthControl),
        (
            auth.authz != AuthzDefaults::default(),
            IgnoredSection::AuthAuthz,
        ),
    ]
    .into_iter()
    .filter_map(|(set, section)| set.then_some(section))
    .collect()
}

#[cfg(test)]
#[path = "settings_test.rs"]
mod settings_test;
