//! The UI of a node: whether it is served, and how a person comes by a session on it.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use ostrel_auth::control::{ControlAuth, SessionKey, SessionKeyError};
use ostrel_config::{ClusterConfig, SecretResolutionError, SecretSource};
use ostrel_control::ClientSource;
use ostrel_control::admin_api::WallClock;
use ostrel_control::ui::{SignInParams, UiAccess, UiParts, UiSetupError, router};
use ostrel_core::audit::AuditLog;

/// Why a node that serves the UI cannot, which ends its start: the key it names is the one to set.
#[derive(Debug, thiserror::Error)]
pub enum UiMountError {
    #[error("`control.ui.enabled` is true and `control.public_url` is not set")]
    NoPublicUrl,
    #[error("`control.ui.enabled` is true and `auth.control.ui` is not set")]
    NoLogin,
    #[error(
        "`auth.control.ui.issuer` names `{0}`, which no `auth.control.issuers` entry is called"
    )]
    UnknownIssuer(String),
    #[error(
        "`control.ui.enabled` is true and `control.session.cookie_key_env` or `cookie_key_file` is not set"
    )]
    NoCookieKey,
    #[error("the session cookie key cannot be read: {0}")]
    CookieKeyUnreadable(#[source] SecretResolutionError),
    #[error("the session cookie key is not usable: {0}")]
    CookieKey(#[from] SessionKeyError),
    #[error("`auth.control.ui.client_secret` cannot be read: {0}")]
    ClientSecretUnreadable(#[source] SecretResolutionError),
    #[error(
        "`auth.control.ui.client_secret` is not text: a node that cannot read it would sign in as a public client, so it does not start"
    )]
    ClientSecretNotText,
    #[error("the UI cannot be set up: {0}")]
    Setup(#[from] UiSetupError),
}

/// What the UI needs of the node that the node alone holds.
pub(super) struct Mount<'a> {
    pub(super) config: &'a ClusterConfig,
    pub(super) secrets: &'a SecretSource<'a>,
    pub(super) control_auth: Arc<ControlAuth>,
    pub(super) admin: Router,
    pub(super) bound: SocketAddr,
    pub(super) now: WallClock,
    pub(super) audit: Arc<AuditLog>,
    pub(super) source: ClientSource,
    /// Whether people sign in, as on a node of a cluster; a dev node has no sign-in.
    pub(super) signs_in: bool,
}

/// The UI's routes, when the config serves it.
pub(super) fn ui_routes(mount: Mount<'_>) -> Result<Option<Router>, UiMountError> {
    let Mount {
        config,
        secrets,
        control_auth,
        admin,
        bound,
        now,
        audit,
        source,
        signs_in,
    } = mount;
    if !config.control.ui.enabled {
        return Ok(None);
    }
    let (access, key) = if signs_in {
        let public_url = config
            .control
            .public_url
            .clone()
            .ok_or(UiMountError::NoPublicUrl)?;
        let login = config
            .auth
            .control
            .as_ref()
            .and_then(|control| control.ui.as_ref().map(|ui| (control, ui)))
            .ok_or(UiMountError::NoLogin)?;
        let (control, ui) = login;
        let issuer = control
            .issuers
            .iter()
            .find(|issuer| issuer.name == ui.issuer)
            .ok_or_else(|| UiMountError::UnknownIssuer(ui.issuer.clone()))?;
        let cookie_key = config
            .control
            .session
            .cookie_key
            .as_ref()
            .ok_or(UiMountError::NoCookieKey)?
            .resolve(secrets)
            .map_err(UiMountError::CookieKeyUnreadable)?;
        let client_secret = ui
            .client_secret
            .as_ref()
            .map(|secret| secret.resolve(secrets))
            .transpose()
            .map_err(UiMountError::ClientSecretUnreadable)?
            .map(|secret| {
                secret
                    .expose_str()
                    .map(|text| text.trim().to_owned())
                    .map_err(|_not_text| UiMountError::ClientSecretNotText)
            })
            .transpose()?;
        let access = UiAccess::sign_in(SignInParams {
            public_url,
            redirect_path: ui.redirect_path.clone(),
            session_ttl: config.control.session.ttl.into(),
            issuer_name: ui.issuer.clone(),
            issuer_url: issuer.issuer.clone(),
            client_id: ui.client_id.clone(),
            client_secret,
            scopes: ui.scopes.clone(),
        })?;
        (access, SessionKey::from_secret(cookie_key.expose())?)
    } else {
        let port = bound.port();
        let hosts = [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ];
        let origins = hosts.iter().map(|host| format!("http://{host}")).collect();
        (
            UiAccess::dev(origins, hosts.to_vec()),
            SessionKey::random()?,
        )
    };
    Ok(Some(router(UiParts {
        auth: control_auth,
        key,
        access,
        cluster_name: config.cluster.name.clone(),
        now,
        audit,
        source,
        admin,
    })))
}

#[cfg(test)]
#[path = "ui_mount_test.rs"]
mod ui_mount_test;
