//! Who an RPC comes from, read from its metadata: the judgement is the core's, this adapter extracts the one
//! `authorization` value and renders a refusal as a status.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::cel::Attributes;
use ostrel_auth::user_auth::UserAuth;
use ostrel_config::ListenerConfig;
pub use ostrel_core::admission::authentication::AuthenticatedCaller;
use ostrel_core::admission::authentication::CallerAuthentication as Identification;
use ostrel_core::admission::caller::{Caller, CallerAuth, identify_caller};
use ostrel_core::admission::rejection::Rejection;
use tonic::Status;
use tonic::metadata::MetadataMap;

use crate::gateway::status::rejection_status;
use ostrel_core::wall_clock::WallClock;

/// The metadata every RPC carries its client access token in.
const AUTHORIZATION: &str = "authorization";

/// How the Gateway service authenticates the callers of one Listener.
#[derive(Clone)]
pub struct CallerAuthentication {
    identification: Identification,
    auth: CallerAuth,
}

impl CallerAuthentication {
    pub fn new(listener: ListenerConfig, auth: CallerAuth, now: WallClock) -> Self {
        Self {
            identification: Identification::new(listener, auth.clone(), now),
            auth,
        }
    }

    /// The same authentication, counting each credential it refuses into `failures`.
    #[must_use]
    pub fn counting(self, failures: ostrel_core::auth_failures::AuthFailures) -> Self {
        Self {
            identification: self.identification.counting(failures),
            ..self
        }
    }

    /// The same authentication, reading the user tokens that [`CallerAuthentication::user_of`] verifies with
    /// `users`, so that a refusal there is not counted a second time beside the one the admission counts.
    #[must_use]
    pub fn reading_users_for_stream_caps_by(self, users: Arc<UserAuth>) -> Self {
        Self {
            auth: self.auth.clone().with_user_auth(users),
            ..self
        }
    }

    /// The Listener the callers reach this node on, which the admission of every call reads.
    pub fn listener(&self) -> &ListenerConfig {
        self.identification.listener()
    }

    /// The instant this Listener reads its access tokens against.
    pub fn now(&self) -> SystemTime {
        self.identification.now()
    }

    /// The Client the RPC's metadata authenticates, or the status it is refused with before any frame of it
    /// is read.
    pub fn authenticate(&self, metadata: &MetadataMap) -> Result<AuthenticatedCaller, Status> {
        self.identification
            .authenticate(self.authorization(metadata)?)
            .map_err(|rejection| rejection_status(&rejection))
    }

    /// The Client a Responder Session's RPC authenticates.
    pub fn authenticate_session(
        &self,
        metadata: &MetadataMap,
    ) -> Result<AuthenticatedCaller, Status> {
        self.identification
            .authenticate_session(self.authorization(metadata)?)
            .map_err(|rejection| rejection_status(&rejection))
    }

    /// The `authorization` value of the RPC's metadata, or the refusal of one that is not text.
    fn authorization<'a>(&self, metadata: &'a MetadataMap) -> Result<Option<&'a str>, Status> {
        metadata
            .get(AUTHORIZATION)
            .map(|value| {
                value.to_str().map_err(|_not_text| {
                    rejection_status(
                        &self
                            .identification
                            .counted_refusal(Rejection::AuthorizationNotText),
                    )
                })
            })
            .transpose()
    }

    /// The attributes of the user the user token of a request names, verified as the admission verifies them,
    /// or none where the request names none or the node refuses the token. What it reads with is a silent auth
    /// ([`CallerAuthentication::reading_users_for_stream_caps_by`]): the admission of the same request refuses
    /// a refused token again and is the one that counts it.
    pub async fn user_of(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Option<Attributes> {
        if on_behalf_of.is_empty() {
            return None;
        }
        identify_caller(
            self.listener(),
            authenticated.client_token(),
            Some(on_behalf_of),
            &self.auth,
            self.now(),
        )
        .await
        .ok()
        .map(|caller| caller.user)
    }

    /// The party the RPC acts for: the Client it authenticated as, with the user the request names.
    pub async fn party(
        &self,
        authenticated: &AuthenticatedCaller,
        on_behalf_of: &str,
    ) -> Result<Caller, Rejection> {
        self.identification.party(authenticated, on_behalf_of).await
    }
}

#[cfg(test)]
#[path = "authentication_test.rs"]
mod authentication_test;
