//! The caller of a call: the client it authenticated as, its user and its tenant.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_auth::client::ClientAuth;
use ostrel_auth::tenancy::TenantExpression;
use ostrel_config::ListenerConfig;

use crate::admission::rejection::Rejection;

/// The party a call comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub client: ClientIdentity,
    pub user: Attributes,
    pub tenant: String,
}

/// How the node authenticates callers and resolves their tenant.
#[derive(Clone)]
pub struct CallerAuth {
    client_auth: Arc<ClientAuth>,
    tenant: TenantExpression,
    authz_defaults: AuthzDefaultRules,
}

impl CallerAuth {
    pub fn new(
        client_auth: Arc<ClientAuth>,
        tenant: TenantExpression,
        authz_defaults: AuthzDefaultRules,
    ) -> Self {
        Self {
            client_auth,
            tenant,
            authz_defaults,
        }
    }

    /// The authorization rules of the cluster's defaults, which stand in for an op that sets none.
    pub fn authz_defaults(&self) -> &AuthzDefaultRules {
        &self.authz_defaults
    }
}

/// The caller of a call, as the Listener and the tokens identify it.
pub fn identify_caller(
    listener: &ListenerConfig,
    client_token: Option<&str>,
    user_token: Option<&str>,
    auth: &CallerAuth,
    now: SystemTime,
) -> Result<Caller, Rejection> {
    let client = match client_token {
        Some(token) => {
            auth.client_auth
                .validate_access_token(token, now)
                .map_err(Rejection::ClientTokenInvalid)?
                .identity
        }
        None if listener.require_client_auth => {
            auth.client_auth
                .tokenless_client(now)
                .ok_or(Rejection::ClientTokenMissing)?
                .identity
        }
        None => ClientIdentity::default(),
    };
    if user_token.is_some() {
        return Err(Rejection::UserTokenUnsupported);
    }
    if !listener.require_client_auth {
        return Err(Rejection::UserTokenRequired);
    }
    let user = Attributes::default();
    let tenant = auth
        .tenant
        .resolve(&client, &user)
        .map_err(Rejection::TenantUnresolved)?;
    Ok(Caller {
        client,
        user,
        tenant,
    })
}

#[cfg(test)]
#[path = "caller_test.rs"]
mod caller_test;
