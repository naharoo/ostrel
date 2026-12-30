//! What differs between a node `serve` starts and the one `dev` starts: where each takes its inputs from, and
//! nothing else. The node that runs afterwards is the same.

use std::io::Write;
use std::sync::Arc;

use ostrel_auth::client::{Federation, ThrottleObserver};
use ostrel_auth::control::ControlAuth;
use ostrel_auth::token_issuers::TokenIssuers;
use ostrel_auth::user_auth::UserAuth;
use ostrel_backend::types::Retention;
use ostrel_backend::{Clock, SystemClock};
use ostrel_config::{BackendConfig, ClusterConfig, SecretSource, UserTokens};
use ostrel_core::metrics::Metrics;
use ostrel_core::sdk_support::SdkVersion;

use super::StartupAbort;
use super::auth::{ClientAuthentication, client_auth};
use super::draws::Draws;
use super::embedding::{Embedding, Port};
use super::serving::{BindFailed, Bound, bound};
use super::startup::StartStep;
use super::wall_clock::refusal_log;
use crate::backend::{self, BackendOpenError, OpenedBackend};
use crate::cli::Cli;
use crate::config_check::{self, CheckedConfig, Secrets};
use crate::dev;
use crate::dev::settings::DevSettings;
use crate::version::binary_release;

pub(super) enum Start<'a> {
    Serve {
        cli: &'a Cli,
    },
    Dev {
        settings: &'a DevSettings,
        banner: &'a mut dyn Write,
    },
    Embedded {
        settings: &'a DevSettings,
        embedding: Embedding,
    },
}

impl Start<'_> {
    /// The config the node runs on, checked. A dev node reads no secret: the sections that name one are not
    /// the ones it runs on, and it refuses a bind that is not loopback however its settings were made.
    pub(super) fn config(&self, secrets: &SecretSource<'_>) -> Result<CheckedConfig, StartupAbort> {
        Ok(match self {
            Self::Serve { cli } => config_check::checked(&cli.config, Secrets::Resolve, secrets)?,
            Self::Dev { settings, .. } | Self::Embedded { settings, .. } => {
                settings.loopback_only()?;
                CheckedConfig::of_reading(
                    settings.config.clone(),
                    UserTokens::ReadUnverified,
                    Secrets::Skip,
                    secrets,
                )?
            }
        })
    }

    /// The client auth of the node's Listeners: the one its config describes, or the dev one.
    pub(super) fn client_auth(
        &self,
        config: &ClusterConfig,
        secrets: &SecretSource<'_>,
        federation: Federation,
        throttled: ThrottleObserver,
    ) -> Result<Option<ClientAuthentication>, StartupAbort> {
        Ok(match self {
            Self::Serve { .. } => client_auth(config, secrets, federation, throttled)?,
            Self::Dev { .. } | Self::Embedded { .. } => Some(dev::auth::client_auth(
                &dev::settings::client_auth_config(),
                &config.cluster.name,
                throttled,
            )?),
        })
    }

    /// How the node reads the user token of a call: verified by the issuers its config names, or, on a dev node,
    /// by its claims alone.
    pub(super) fn user_auth(
        &self,
        configured: Option<TokenIssuers>,
        clock: Arc<dyn Clock>,
    ) -> UserAuth {
        match self {
            Self::Serve { .. } => UserAuth::verified(configured, refusal_log(clock)),
            Self::Dev { .. } | Self::Embedded { .. } => dev::auth::user_auth(configured),
        }
    }

    /// Whether people sign in to the UI of this node, as on a node of a cluster; a dev node has no sign-in.
    pub(super) fn signs_in_people(&self) -> bool {
        matches!(self, Self::Serve { .. })
    }

    /// The control auth of the control port: the one its config describes, or the dev one.
    pub(super) fn control(&self, configured: Option<ControlAuth>) -> Option<ControlAuth> {
        match self {
            Self::Serve { .. } => configured,
            Self::Dev { .. } | Self::Embedded { .. } => Some(dev::auth::control_auth()),
        }
    }

    /// The Backend the config names, which reads the clock of an embedding where there is one.
    pub(super) async fn open_backend(
        &self,
        config: &BackendConfig,
        retention: Retention,
        secrets: &SecretSource<'_>,
        metrics: &Arc<Metrics>,
    ) -> Result<OpenedBackend, BackendOpenError> {
        backend::open_on(
            config,
            secrets,
            self.local_clock(),
            retention,
            Some(metrics),
        )
        .await
    }

    /// The step an embedding has the start stop at, if it named one.
    pub(super) fn stop_step(&self) -> Option<StartStep> {
        match self {
            Self::Serve { .. } | Self::Dev { .. } => None,
            Self::Embedded { embedding, .. } => embedding.stop_step(),
        }
    }

    /// Where the node draws its jitter and ids from: chance, or the draws of its embedding.
    pub(super) fn draws(&self) -> Draws {
        match self {
            Self::Serve { .. } | Self::Dev { .. } => Draws::RANDOM,
            Self::Embedded { embedding, .. } => embedding.draws(),
        }
    }

    /// The release the node judges the SDKs of its callers against: this binary's own, or the one of its embedding.
    pub(super) fn release(&self) -> SdkVersion {
        match self {
            Self::Serve { .. } | Self::Dev { .. } => binary_release(),
            Self::Embedded { embedding, .. } => embedding.release().unwrap_or_else(binary_release),
        }
    }

    /// The clock the node reads: the system's, or the one of its embedding.
    pub(super) fn local_clock(&self) -> Arc<dyn Clock> {
        match self {
            Self::Serve { .. } | Self::Dev { .. } => Arc::new(SystemClock),
            Self::Embedded { embedding, .. } => embedding.clock(),
        }
    }

    /// Takes the address of `port` without listening on it, says in the log which one it got, and tells an
    /// embedding.
    pub(super) async fn bind(
        &mut self,
        port: Port<'_>,
        address: &ostrel_config::HostPort,
    ) -> Result<Bound, BindFailed> {
        let listener = bound(address).await?;
        let taken = listener.local_addr();
        match port {
            Port::Ops => tracing::info!(port = "ops", address = %taken, "this node bound a port"),
            Port::Control => {
                tracing::info!(port = "control", address = %taken, "this node bound a port");
            }
            Port::Listener(name) => tracing::info!(
                port = "listener",
                listener = name,
                address = %taken,
                "this node bound a port"
            ),
        }
        if let Self::Embedded { embedding, .. } = self {
            embedding.note(port, taken);
        }
        Ok(listener)
    }

    /// Tells an embedding that every port is bound and the node is ready.
    pub(super) fn ready(&mut self) {
        if let Self::Embedded { embedding, .. } = self {
            embedding.report();
        }
    }

    /// Says what this node is before any port of it is bound. A dev node that cannot say it does not start.
    pub(super) fn announce(&mut self) -> Result<(), StartupAbort> {
        match self {
            Self::Serve { .. } | Self::Embedded { .. } => Ok(()),
            Self::Dev { settings, banner } => banner
                .write_all(dev::banner::text(settings).as_bytes())
                .and_then(|()| banner.flush())
                .map_err(StartupAbort::Banner),
        }
    }
}

#[cfg(test)]
#[path = "start_test.rs"]
mod start_test;
