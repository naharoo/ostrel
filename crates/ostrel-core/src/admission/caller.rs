//! The caller of a call: the client it authenticated as, its user and its tenant.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_auth::client::ClientAuth;
use ostrel_auth::tenancy::TenantExpression;
use ostrel_auth::token_issuers::BearerToken;
use ostrel_auth::user_auth::{RefusalLog, UserAuth};
use ostrel_config::ListenerConfig;

use crate::admission::field_bounds;
use crate::admission::rejection::Rejection;

/// The party a call comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub client: ClientIdentity,
    pub user: Attributes,
    pub tenant: String,
    /// Whether neither a client nor a user identified this caller. A caller identified by a user token alone
    /// is not anonymous, and neither is one identified by a client alone; the quota of an anonymous caller is
    /// counted under one counter all such callers share.
    pub anonymous: bool,
}

/// How the node authenticates callers and resolves their tenant.
#[derive(Clone)]
pub struct CallerAuth {
    client_auth: Arc<ClientAuth>,
    user_auth: Arc<UserAuth>,
    tenant: TenantExpression,
    authz_defaults: AuthzDefaultRules,
}

impl CallerAuth {
    /// The auth of a node whose user tokens are all refused, and say so as `refusals` allows, until
    /// [`CallerAuth::with_user_auth`] says how they are read.
    pub fn new(
        client_auth: Arc<ClientAuth>,
        tenant: TenantExpression,
        authz_defaults: AuthzDefaultRules,
        refusals: RefusalLog,
    ) -> Self {
        Self {
            client_auth,
            user_auth: Arc::new(UserAuth::verified(None, refusals)),
            tenant,
            authz_defaults,
        }
    }

    /// The same auth, reading user tokens with `user_auth`.
    #[must_use]
    pub fn with_user_auth(self, user_auth: Arc<UserAuth>) -> Self {
        Self { user_auth, ..self }
    }

    /// The authorization rules of the cluster's defaults, which stand in for an op that sets none.
    pub fn authz_defaults(&self) -> &AuthzDefaultRules {
        &self.authz_defaults
    }
}

/// The caller of a call, as the Listener and the tokens identify it.
///
/// A client token is checked first. A listener that accepts no user auth then refuses a call that carries a
/// user token, whatever the token is, before reading it. Any other user token is verified, and its attributes
/// are what the tenant is resolved from.
pub async fn identify_caller(
    listener: &ListenerConfig,
    client_token: Option<&str>,
    user_token: Option<&str>,
    auth: &CallerAuth,
    now: SystemTime,
) -> Result<Caller, Rejection> {
    let client = identify_client(listener, client_token, auth, now)?;
    let user = match user_token {
        Some(_) if !listener.accept_user_auth => return Err(Rejection::UserAuthNotAccepted),
        Some(token) => Some({
            field_bounds::user_token(token)?;
            auth.user_auth
                .attributes(&BearerToken::new(token.to_owned()), now)
                .await
                .map_err(Rejection::UserTokenInvalid)?
        }),
        None if !listener.require_client_auth => return Err(Rejection::UserTokenRequired),
        None => None,
    };
    caller_of(client, user, auth)
}

/// The caller as the metadata of an RPC alone identifies it: the client its access token names, with no user.
/// A client token that is offered is judged and identifies its client on every listener. A listener that
/// requires no client auth has no caller for an RPC that offers none until the user token of its header says
/// who it is, so it yields none there and leaves the judgement to [`identify_caller`].
pub fn identify_client_caller(
    listener: &ListenerConfig,
    client_token: Option<&str>,
    auth: &CallerAuth,
    now: SystemTime,
) -> Result<Option<Caller>, Rejection> {
    let client = identify_client(listener, client_token, auth, now)?;
    if client.is_none() {
        return Ok(None);
    }
    caller_of(client, None, auth).map(Some)
}

fn identify_client(
    listener: &ListenerConfig,
    client_token: Option<&str>,
    auth: &CallerAuth,
    now: SystemTime,
) -> Result<Option<ClientIdentity>, Rejection> {
    Ok(match client_token {
        Some(token) => Some(
            auth.client_auth
                .validate_access_token(token, now)
                .map_err(Rejection::ClientTokenInvalid)?
                .identity,
        ),
        None if listener.require_client_auth => Some(
            auth.client_auth
                .tokenless_client(now)
                .ok_or(Rejection::ClientTokenMissing)?
                .identity,
        ),
        None => None,
    })
}

/// The caller a client and a user, either of which may be unidentified, make up.
fn caller_of(
    client: Option<ClientIdentity>,
    user: Option<Attributes>,
    auth: &CallerAuth,
) -> Result<Caller, Rejection> {
    let anonymous = client.is_none() && user.is_none();
    let client = client.unwrap_or_default();
    let user = user.unwrap_or_default();
    let tenant = auth
        .tenant
        .resolve(&client, &user)
        .map_err(Rejection::TenantUnresolved)?;
    field_bounds::identity(&user)?;
    field_bounds::tenant(&tenant)?;
    Ok(Caller {
        client,
        user,
        tenant,
        anonymous,
    })
}

#[cfg(test)]
#[path = "caller_test.rs"]
mod caller_test;
