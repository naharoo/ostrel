//! The access token a Session is authenticated by, and its renewal before it expires.

use std::time::SystemTime;

use ostrel_auth::cel::ClientIdentity;
use ostrel_auth::client::{AccessTokenError, AuthenticatedClient, ClientAuth};

use crate::admission::rejection::Rejection;

/// The Client a Session authenticated as and the instant its access token expires at. A responder renews it
/// with a `ReAuth` before then; after then the Session is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToken {
    client: ClientIdentity,
    expires_at: SystemTime,
}

/// Why a Session is no longer authenticated. Every variant closes the Session with `UNAUTHENTICATED`; the
/// attempts it claimed keep their leases, so their handlers run on and their results reach another Session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unauthenticated {
    #[error("the Session's access token has expired")]
    TokenExpired { expires_at: SystemTime },
    #[error("the renewing access token is not valid: {0}")]
    TokenInvalid(AccessTokenError),
    /// A Session serves the registrations one Client was authorized to serve, so its identity never changes.
    #[error("the renewing access token belongs to client {found}, not to {expected}")]
    AnotherClient { expected: String, found: String },
}

impl SessionToken {
    pub fn new(authenticated: &AuthenticatedClient) -> Self {
        Self {
            client: authenticated.identity.clone(),
            expires_at: authenticated.expires_at,
        }
    }

    /// The Session a `Hello` opens: authenticated by the access token it carries, or, carrying none, as the
    /// Client an open cluster admits without one.
    pub fn authenticate(
        token: Option<&str>,
        auth: &ClientAuth,
        now: SystemTime,
    ) -> Result<Self, Rejection> {
        let authenticated = match token {
            Some(token) => auth
                .validate_access_token(token, now)
                .map_err(Rejection::ClientTokenInvalid)?,
            None => auth
                .tokenless_client(now)
                .ok_or(Rejection::ClientTokenMissing)?,
        };
        Ok(Self::new(&authenticated))
    }

    pub fn client(&self) -> &ClientIdentity {
        &self.client
    }

    pub fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    /// Whether the Session is still authenticated at `now`. A token is spent the instant it expires.
    pub fn check(&self, now: SystemTime) -> Result<(), Unauthenticated> {
        if now >= self.expires_at {
            return Err(Unauthenticated::TokenExpired {
                expires_at: self.expires_at,
            });
        }
        Ok(())
    }

    /// The Session's token after a `ReAuth` carrying `token`, which must arrive while the Session is still
    /// authenticated and must belong to the Client the Session authenticated as.
    pub fn renew(
        &self,
        token: &str,
        auth: &ClientAuth,
        now: SystemTime,
    ) -> Result<Self, Unauthenticated> {
        self.check(now)?;
        let renewed = auth
            .validate_access_token(token, now)
            .map_err(Unauthenticated::TokenInvalid)?;
        if renewed.identity.id != self.client.id {
            return Err(Unauthenticated::AnotherClient {
                expected: self.client.id.clone(),
                found: renewed.identity.id,
            });
        }
        Ok(Self::new(&renewed))
    }
}

#[cfg(test)]
#[path = "session_token_test.rs"]
mod session_token_test;
