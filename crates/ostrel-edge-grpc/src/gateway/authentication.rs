//! Who an RPC comes from: the Client its `authorization` metadata authenticates, and the party it acts for.

use std::fmt;
use std::time::SystemTime;

use ostrel_config::ListenerConfig;
use ostrel_core::admission::caller::{Caller, CallerAuth, identify_caller, identify_client_caller};
use ostrel_core::admission::rejection::Rejection;
use tonic::Status;
use tonic::metadata::MetadataMap;

use crate::WallClock;
use crate::gateway::status::rejection_status;

/// The metadata every RPC carries its client access token in.
const AUTHORIZATION: &str = "authorization";
const BEARER: &str = "Bearer";
/// What a caller is told when its `authorization` metadata is not a bearer token. Naming what is wrong with
/// a credential helps guessing at one, so the metadata's own shape is all a refusal describes.
const NOT_A_BEARER_TOKEN: &str = "the authorization metadata carries no bearer token";
const NOT_TEXT: &str = "the authorization metadata is not text";

/// How the Gateway service authenticates the callers of one Listener.
#[derive(Clone)]
pub struct CallerAuthentication {
    listener: ListenerConfig,
    auth: CallerAuth,
    now: WallClock,
}

/// The Client an RPC authenticated as, with the access token the admission of its call reads again.
pub struct AuthenticatedCaller {
    caller: Caller,
    client_token: Option<String>,
}

impl CallerAuthentication {
    pub fn new(listener: ListenerConfig, auth: CallerAuth, now: WallClock) -> Self {
        Self {
            listener,
            auth,
            now,
        }
    }

    /// The Listener the callers reach this node on, which the admission of every call reads.
    pub fn listener(&self) -> &ListenerConfig {
        &self.listener
    }

    /// The instant this Listener reads its access tokens against.
    pub fn now(&self) -> SystemTime {
        (self.now)()
    }

    /// The Client the RPC's metadata authenticates, or the status it is refused with before any frame of it
    /// is read.
    pub fn authenticate(&self, metadata: &MetadataMap) -> Result<AuthenticatedCaller, Status> {
        let client_token = bearer_token(metadata)?;
        let caller = identify_client_caller(
            &self.listener,
            client_token.as_deref(),
            &self.auth,
            (self.now)(),
        )
        .map_err(|rejection| rejection_status(&rejection))?;
        Ok(AuthenticatedCaller {
            caller,
            client_token,
        })
    }

    /// The party the RPC acts for: the Client it authenticated as, with the user the request names. A
    /// request that names none acts as its Client alone.
    pub async fn party(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Result<Caller, Rejection> {
        if on_behalf_of.is_empty() {
            return Ok(authenticated.caller.clone());
        }
        identify_caller(
            &self.listener,
            authenticated.client_token.as_deref(),
            Some(on_behalf_of),
            &self.auth,
            (self.now)(),
        )
        .await
    }
}

impl fmt::Debug for AuthenticatedCaller {
    /// Redacts the access token: it is a bearer credential until it expires.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticatedCaller")
            .field("caller", &self.caller)
            .finish_non_exhaustive()
    }
}

impl AuthenticatedCaller {
    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    pub fn client_token(&self) -> Option<&str> {
        self.client_token.as_deref()
    }
}

/// The bearer token of the RPC's metadata; `None` when it carries no `authorization` at all, which the
/// Listener's own settings decide about.
fn bearer_token(metadata: &MetadataMap) -> Result<Option<String>, Status> {
    let Some(authorization) = metadata.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let authorization = authorization
        .to_str()
        .map_err(|_not_text| Status::unauthenticated(NOT_TEXT))?;
    let (scheme, token) = authorization
        .split_once(' ')
        .ok_or_else(|| Status::unauthenticated(NOT_A_BEARER_TOKEN))?;
    if !scheme.eq_ignore_ascii_case(BEARER) {
        return Err(Status::unauthenticated(NOT_A_BEARER_TOKEN));
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(Status::unauthenticated(NOT_A_BEARER_TOKEN));
    }
    Ok(Some(token.to_owned()))
}

#[cfg(test)]
#[path = "authentication_test.rs"]
mod authentication_test;
