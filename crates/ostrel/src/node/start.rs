//! What differs between a node `serve` starts and the one `dev` starts: where each takes its inputs from, and
//! nothing else. The node that runs afterwards is the same.

use std::io::Write;

use ostrel_auth::client::Federation;
use ostrel_auth::control::ControlAuth;
use ostrel_config::{ClusterConfig, SecretSource};

use super::StartupAbort;
use super::auth::{ClientAuthentication, client_auth};
use crate::cli::Cli;
use crate::config_check::{self, CheckedConfig, Secrets};
use crate::dev;
use crate::dev::settings::DevSettings;

pub(super) enum Start<'a> {
    Serve {
        cli: &'a Cli,
    },
    Dev {
        settings: &'a DevSettings,
        banner: &'a mut dyn Write,
    },
}

impl Start<'_> {
    /// The config the node runs on, checked. A dev node reads no secret: the sections that name one are not
    /// the ones it runs on.
    pub(super) fn config(&self, secrets: &SecretSource<'_>) -> Result<CheckedConfig, StartupAbort> {
        Ok(match self {
            Self::Serve { cli } => config_check::checked(&cli.config, Secrets::Resolve, secrets)?,
            Self::Dev { settings, .. } => {
                CheckedConfig::of(settings.config.clone(), Secrets::Skip, secrets)?
            }
        })
    }

    /// The client auth of the node's Listeners: the one its config describes, or the dev one.
    pub(super) fn client_auth(
        &self,
        config: &ClusterConfig,
        secrets: &SecretSource<'_>,
        federation: Federation,
    ) -> Result<Option<ClientAuthentication>, StartupAbort> {
        Ok(match self {
            Self::Serve { .. } => client_auth(config, secrets, federation)?,
            Self::Dev { .. } => Some(dev::auth::client_auth(
                &dev::settings::client_auth_config(),
                &config.cluster.name,
            )?),
        })
    }

    /// The control auth of the control port: the one its config describes, or the dev one.
    pub(super) fn control(&self, configured: Option<ControlAuth>) -> Option<ControlAuth> {
        match self {
            Self::Serve { .. } => configured,
            Self::Dev { .. } => Some(dev::auth::control_auth()),
        }
    }

    /// Says what this node is before any port of it is bound. A dev node that cannot say it does not start.
    pub(super) fn announce(&mut self) -> Result<(), StartupAbort> {
        match self {
            Self::Serve { .. } => Ok(()),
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
