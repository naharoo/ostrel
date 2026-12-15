//! The credentials a node refused, counted by the surface that refused them and the closed reason it gave.
//!
//! A reason is one of a fixed set, chosen by an exhaustive match on the refusal the surface decided: nothing of
//! a token, a client id or a peer reaches a label.

use ostrel_auth::client::{AccessTokenError, IssueError, TokenEndpointError, TokenRequestError};
use ostrel_auth::control::ControlAuthError;
use ostrel_auth::jwt::{ClaimError, JwsError};
use ostrel_auth::token_issuers::IssuedTokenError;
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
    pub const ALL: [Self; 4] = [Self::Grpc, Self::Http, Self::Token, Self::Control];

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
    pub const ALL: [Self; 6] = [
        Self::Missing,
        Self::Malformed,
        Self::Expired,
        Self::Invalid,
        Self::UnknownIssuer,
        Self::NotAccepted,
    ];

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
    pub fn of_rejection(rejection: &Rejection) -> Option<Self> {
        match rejection {
            Rejection::ClientTokenMissing | Rejection::UserTokenRequired => Some(Self::Missing),
            Rejection::AuthorizationNotText | Rejection::AuthorizationNotABearerToken => {
                Some(Self::Malformed)
            }
            Rejection::UserAuthNotAccepted => Some(Self::NotAccepted),
            Rejection::ClientTokenInvalid(error) => Some(Self::of_access_token(error)),
            Rejection::UserTokenInvalid(error) => Some(Self::of_issued_token(error)),
            Rejection::TenantUnresolved(_)
            | Rejection::UnknownOp
            | Rejection::OpNotExposed
            | Rejection::SdkUnsupported
            | Rejection::OpInvalid
            | Rejection::ExpressionUncompilable { .. }
            | Rejection::PolicyUnrepresentable(_)
            | Rejection::ListenerUnsupported { .. }
            | Rejection::NotYetSupported(_)
            | Rejection::StreamsNotListed(_)
            | Rejection::PayloadMissing
            | Rejection::FirstItemRequired { .. }
            | Rejection::Payload(_)
            | Rejection::JsonPayload(_)
            | Rejection::Metadata(_)
            | Rejection::PermissionDenied(_)
            | Rejection::TimeoutNotPositive
            | Rejection::TimeoutUnderAMillisecond
            | Rejection::WaitForResponderNegative
            | Rejection::IdempotencyKeyNotAccepted
            | Rejection::IdempotencyKey(_)
            | Rejection::IdempotencyScopeAnonymous
            | Rejection::TargetGroupNotTargeted
            | Rejection::TargetGroupMissing
            | Rejection::TargetGroupInvalid(_)
            | Rejection::TargetUnresolved(_)
            | Rejection::TargetNotAGroup(_)
            | Rejection::TargetGroupMismatch { .. }
            | Rejection::ScopeUnresolved(_)
            | Rejection::QuotaDefinition(_)
            | Rejection::QuotaKeyUnresolved(_)
            | Rejection::AdmissionInvalid(_)
            | Rejection::DeadlineUnrepresentable
            | Rejection::UserAttributeNotRepresentable { .. } => None,
        }
    }

    /// The reason a refusal of the token endpoint gives, or none for a request that is refused for another
    /// cause than its credentials: a malformed form, an unsupported grant, a limit, a server that failed.
    pub fn of_token_endpoint(refusal: &TokenEndpointError) -> Option<Self> {
        match refusal {
            TokenEndpointError::Client(_) | TokenEndpointError::Federation(_) => {
                Some(Self::Invalid)
            }
            TokenEndpointError::Issue(IssueError::ClientDisabled { .. }) => Some(Self::Invalid),
            TokenEndpointError::Request(request) => match request {
                TokenRequestError::NoClientAuthentication => Some(Self::Missing),
                TokenRequestError::MultipleClientAuthentications
                | TokenRequestError::MissingClientId
                | TokenRequestError::ClientIdMismatch
                | TokenRequestError::MissingAssertionType
                | TokenRequestError::MissingAssertion
                | TokenRequestError::UnsupportedAssertionType { .. } => Some(Self::Malformed),
                TokenRequestError::MissingGrantType
                | TokenRequestError::UnsupportedGrantType { .. }
                | TokenRequestError::ScopeNotSupported => None,
            },
            TokenEndpointError::Issue(
                IssueError::ClockBeforeEpoch | IssueError::ExpiryOutOfRange | IssueError::Signing,
            )
            | TokenEndpointError::RateLimited(_) => None,
        }
    }

    /// The reason the control port gives for a token it refuses, or none for a valid token that holds no role,
    /// which is a refusal of authorization.
    pub fn of_control(error: &ControlAuthError) -> Option<Self> {
        match error {
            ControlAuthError::Token(error) => Some(Self::of_issued_token(error)),
            ControlAuthError::MissingSubject => Some(Self::Invalid),
            ControlAuthError::NoRole { .. } => None,
        }
    }

    /// The reason a Session gives for a token it will not renew.
    pub fn of_renewal(refusal: &Unauthenticated) -> Self {
        match refusal {
            Unauthenticated::TokenExpired { .. } => Self::Expired,
            Unauthenticated::TokenInvalid(error) => Self::of_access_token(error),
            Unauthenticated::AnotherClient { .. } => Self::Invalid,
        }
    }

    fn of_access_token(error: &AccessTokenError) -> Self {
        match error {
            AccessTokenError::Jws(error) => Self::of_jws(error),
            AccessTokenError::Claims(error) => Self::of_claims(error),
            AccessTokenError::WrongTokenType { .. }
            | AccessTokenError::MissingClientId
            | AccessTokenError::SubjectMismatch
            | AccessTokenError::Client(_) => Self::Invalid,
        }
    }

    fn of_issued_token(error: &IssuedTokenError) -> Self {
        match error {
            IssuedTokenError::Jws(error) => Self::of_jws(error),
            IssuedTokenError::Claims(error) => Self::of_claims(error),
            IssuedTokenError::UnknownIssuer { .. } => Self::UnknownIssuer,
            IssuedTokenError::MissingIssuer
            | IssuedTokenError::Keys(_)
            | IssuedTokenError::MissingRequiredAttribute { .. } => Self::Invalid,
        }
    }

    fn of_jws(error: &JwsError) -> Self {
        match error {
            JwsError::Malformed(_) => Self::Malformed,
            JwsError::Algorithm(_)
            | JwsError::AlgorithmNotAccepted { .. }
            | JwsError::KeySelection(_)
            | JwsError::Signature(_) => Self::Invalid,
        }
    }

    fn of_claims(error: &ClaimError) -> Self {
        match error {
            ClaimError::Expired => Self::Expired,
            ClaimError::MissingClaim { .. }
            | ClaimError::InvalidClaim { .. }
            | ClaimError::IssuerMismatch { .. }
            | ClaimError::AudienceMismatch
            | ClaimError::NotYetValid
            | ClaimError::IssuedInFuture => Self::Invalid,
        }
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
    pub fn refused(&self, surface: AuthSurface, reason: AuthFailureReason) {
        self.counted
            .get_or_create(&AuthFailureLabels {
                surface: surface.label(),
                reason: reason.label(),
            })
            .inc();
    }

    /// How many credentials `surface` refused for `reason` since this node started.
    pub fn total(&self, surface: AuthSurface, reason: AuthFailureReason) -> u64 {
        self.counted
            .get(&AuthFailureLabels {
                surface: surface.label(),
                reason: reason.label(),
            })
            .map_or(0, |counter| counter.get())
    }

    /// Counts a refusal of a call's credentials by `surface`, and answers it as it was. A refusal that is no
    /// credential's counts nothing.
    pub fn rejected(&self, surface: AuthSurface, rejection: Rejection) -> Rejection {
        if let Some(reason) = AuthFailureReason::of_rejection(&rejection) {
            self.refused(surface, reason);
        }
        rejection
    }
}

#[cfg(test)]
#[path = "auth_failures_test.rs"]
mod auth_failures_test;
