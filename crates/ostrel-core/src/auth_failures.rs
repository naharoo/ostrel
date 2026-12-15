//! The credentials a node refused, counted by the surface that refused them and the closed reason it gave.
//!
//! A reason is one of a fixed set, chosen by an exhaustive match on the refusal the surface decided: nothing of
//! a token, a client id or a peer reaches a label.

use ostrel_auth::client::TokenEndpointError;
use ostrel_auth::control::ControlAuthError;
use ostrel_config::ListenerKind;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;

use crate::admission::rejection::Rejection;
use crate::responders::session_token::Unauthenticated;

/// Where a credential was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthSurface {
    /// A gRPC Listener, Sessions included.
    Grpc,
    /// An HTTP Listener.
    Http,
    /// The token endpoint.
    Token,
    /// The control port.
    Control,
}

impl AuthSurface {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grpc => "grpc",
            Self::Http => "http",
            Self::Token => "token",
            Self::Control => "control",
        }
    }

    /// The surface of the credentials a Listener of this kind reads.
    pub const fn of_listener(kind: ListenerKind) -> Self {
        match kind {
            ListenerKind::Grpc => Self::Grpc,
            ListenerKind::Http => Self::Http,
        }
    }
}

/// Why a credential was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthFailureReason {
    /// The request carried no credential where one is required.
    Missing,
    /// The credential is not in the shape of one: not text, no bearer scheme, an empty token.
    Malformed,
    /// A well-formed token whose lifetime has ended.
    Expired,
    /// A credential that does not verify, or names a client that may not authenticate.
    Invalid,
    /// A user token whose issuer no token issuer trusts.
    UnknownIssuer,
    /// A credential the Listener does not take at all.
    NotAccepted,
}

impl AuthFailureReason {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Malformed => "malformed",
            Self::Expired => "expired",
            Self::Invalid => "invalid",
            Self::UnknownIssuer => "unknown_issuer",
            Self::NotAccepted => "not_accepted",
        }
    }

    /// The reason a refusal of a call's credentials gives, or none for a refusal that is no credential's.
    pub fn of_rejection(_rejection: &Rejection) -> Option<Self> {
        None
    }

    /// The reason a refusal of the token endpoint gives, or none for a request that is refused for another
    /// cause than its credentials: a malformed form, an unsupported grant, a limit.
    pub fn of_token_endpoint(_refusal: &TokenEndpointError) -> Option<Self> {
        None
    }

    /// The reason the control port gives for a token it refuses, or none for a valid token that holds no role,
    /// which is a refusal of authorization.
    pub fn of_control(_error: &ControlAuthError) -> Option<Self> {
        None
    }

    /// The reason a Session gives for a token it will not renew.
    pub fn of_renewal(_refusal: &Unauthenticated) -> Self {
        Self::Missing
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
pub(crate) struct AuthFailureLabels {
    surface: &'static str,
    reason: &'static str,
}

/// A handle that counts the refusals of credentials into the node's `ostrel_auth_failures_total`. A handle made
/// by `default` counts into a counter nobody reads.
#[derive(Clone, Debug, Default)]
pub struct AuthFailures {
    pub(crate) counted: Family<AuthFailureLabels, Counter>,
}

impl AuthFailures {
    /// One credential refused by `surface` for `reason`.
    pub fn refused(&self, _surface: AuthSurface, _reason: AuthFailureReason) {}

    /// Counts a refusal of a call's credentials by `surface`, and answers it as it was.
    pub fn rejected(&self, _surface: AuthSurface, rejection: Rejection) -> Rejection {
        rejection
    }
}

#[cfg(test)]
#[path = "auth_failures_test.rs"]
mod auth_failures_test;
