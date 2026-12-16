//! Who a request comes from: the Client its `authorization` header authenticates, and the party it acts for.

use std::fmt;
use std::time::SystemTime;

use ostrel_config::ListenerConfig;

use crate::admission::caller::{Caller, CallerAuth, identify_caller, identify_client_caller};
use crate::admission::rejection::Rejection;
use crate::auth_failures::{AuthFailures, AuthSurface};
use crate::wall_clock::WallClock;

const BEARER: &str = "Bearer";

/// How the edges authenticate the callers of one Listener. Every edge hands it the raw `authorization` header
/// value, so a caller is identified the same way, and gets the same dedup scope, whichever edge it arrives on.
#[derive(Clone)]
pub struct CallerAuthentication {
    listener: ListenerConfig,
    auth: CallerAuth,
    now: WallClock,
    failures: AuthFailures,
}

/// The Client a request authenticated as, with the access token the admission of its call reads again. A
/// Listener that requires no client auth identifies nobody from the header alone.
pub struct AuthenticatedCaller {
    caller: Option<Caller>,
    client_token: Option<String>,
}

impl CallerAuthentication {
    pub fn new(listener: ListenerConfig, auth: CallerAuth, now: WallClock) -> Self {
        Self {
            listener,
            auth,
            now,
            failures: AuthFailures::default(),
        }
    }

    /// The same authentication, counting each credential it refuses into `failures`.
    #[must_use]
    pub fn counting(self, failures: AuthFailures) -> Self {
        Self { failures, ..self }
    }

    /// A refusal of a credential that an edge decides before the core is asked, counted as the core counts its
    /// own, and answered as it was.
    pub fn counted_refusal(&self, rejection: Rejection) -> Rejection {
        self.failures.rejected(self.surface(), rejection)
    }

    fn surface(&self) -> AuthSurface {
        AuthSurface::of_listener(self.listener.kind)
    }

    /// The Listener the callers reach this node on, which the admission of every call reads.
    pub fn listener(&self) -> &ListenerConfig {
        &self.listener
    }

    /// The instant this Listener reads its access tokens against.
    pub fn now(&self) -> SystemTime {
        (self.now)()
    }

    /// The Client the `authorization` header authenticates, or the refusal it earns before any frame of the
    /// request is read. A Listener that requires no client auth leaves the judgement of a request that carries
    /// no client token to [`CallerAuthentication::party`], which runs once the header that names the user is
    /// read.
    pub fn authenticate(
        &self,
        authorization: Option<&str>,
    ) -> Result<AuthenticatedCaller, Rejection> {
        let client_token =
            bearer_token(authorization).map_err(|refusal| self.counted_refusal(refusal))?;
        let caller = identify_client_caller(
            &self.listener,
            client_token.as_deref(),
            &self.auth,
            (self.now)(),
        )
        .map_err(|refusal| self.counted_refusal(refusal))?;
        Ok(AuthenticatedCaller {
            caller,
            client_token,
        })
    }

    /// The Client a Responder Session authenticates. A Session carries no call header and so no user token to
    /// stand for it: wherever the Listener requires no client auth, a Session still needs its client token.
    pub fn authenticate_session(
        &self,
        authorization: Option<&str>,
    ) -> Result<AuthenticatedCaller, Rejection> {
        let authenticated = self.authenticate(authorization)?;
        if authenticated.client_token.is_none() && !self.listener.require_client_auth {
            return Err(self.counted_refusal(Rejection::ClientTokenMissing));
        }
        Ok(authenticated)
    }

    /// The party the request acts for: the Client it authenticated as, with the user the request names. A
    /// request that names none acts as its Client alone, which a Listener that requires no client auth does
    /// not accept.
    pub async fn party(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Result<Caller, Rejection> {
        if on_behalf_of.is_empty() {
            return authenticated
                .caller
                .clone()
                .ok_or_else(|| self.counted_refusal(Rejection::UserTokenRequired));
        }
        identify_caller(
            &self.listener,
            authenticated.client_token.as_deref(),
            Some(on_behalf_of),
            &self.auth,
            (self.now)(),
        )
        .await
        .map_err(|refusal| self.counted_refusal(refusal))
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
    pub fn caller(&self) -> Option<&Caller> {
        self.caller.as_ref()
    }

    pub fn client_token(&self) -> Option<&str> {
        self.client_token.as_deref()
    }
}

/// The bearer token of an `authorization` header value; `None` when the request carries no header at all,
/// which the Listener's own settings decide about.
fn bearer_token(authorization: Option<&str>) -> Result<Option<String>, Rejection> {
    let Some(authorization) = authorization else {
        return Ok(None);
    };
    bearer_of(authorization)
        .map(|token| Some(token.to_owned()))
        .ok_or(Rejection::AuthorizationNotABearerToken)
}

/// The token a `Bearer <token>` credential carries: the scheme is any case, and the token is not empty.
pub fn bearer_of(credential: &str) -> Option<&str> {
    let (scheme, token) = credential.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case(BEARER) && !token.is_empty()).then_some(token)
}

#[cfg(test)]
#[path = "authentication_test.rs"]
mod authentication_test;
