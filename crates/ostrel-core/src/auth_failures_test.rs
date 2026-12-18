use std::time::{Duration, SystemTime};

use ostrel_auth::client::TokenRequestError;
use ostrel_auth::client::{
    AccessTokenError, ClientLookupError, FederationError, JwksCacheError, JwksFetchError,
    PrivateKeyJwtError, RateLimited, TokenEndpointError,
};
use ostrel_auth::control::ControlAuthError;
use ostrel_auth::jwt::{ClaimError, JwsError, JwsMalformation};
use ostrel_auth::token_issuers::IssuedTokenError;

use super::*;

fn malformed_jws() -> JwsError {
    JwsMalformation::PartCount { found: 2 }.into()
}

#[test]
fn every_surface_and_reason_is_a_fixed_label() {
    let surfaces = [
        (AuthSurface::Grpc, "grpc"),
        (AuthSurface::Http, "http"),
        (AuthSurface::Token, "token"),
        (AuthSurface::Control, "control"),
    ];
    for (surface, label) in surfaces {
        assert_eq!(surface.label(), label);
    }
    let reasons = [
        (AuthFailureReason::Missing, "missing"),
        (AuthFailureReason::Malformed, "malformed"),
        (AuthFailureReason::Expired, "expired"),
        (AuthFailureReason::Invalid, "invalid"),
        (AuthFailureReason::UnknownIssuer, "unknown_issuer"),
        (AuthFailureReason::NotAccepted, "not_accepted"),
        (AuthFailureReason::KeysUnavailable, "keys_unavailable"),
        (
            AuthFailureReason::AssertionCacheFull,
            "assertion_cache_full",
        ),
    ];
    for (reason, label) in reasons {
        assert_eq!(reason.label(), label);
    }
}

#[test]
fn a_listener_is_the_surface_of_its_kind() {
    assert_eq!(
        AuthSurface::of_listener(ListenerKind::Grpc),
        AuthSurface::Grpc
    );
    assert_eq!(
        AuthSurface::of_listener(ListenerKind::Http),
        AuthSurface::Http
    );
}

#[test]
fn a_refused_call_credential_has_the_reason_of_what_was_wrong_with_it() {
    let cases = [
        (
            Rejection::ClientTokenMissing,
            Some(AuthFailureReason::Missing),
        ),
        (
            Rejection::UserTokenRequired,
            Some(AuthFailureReason::Missing),
        ),
        (
            Rejection::AuthorizationNotText,
            Some(AuthFailureReason::Malformed),
        ),
        (
            Rejection::AuthorizationNotABearerToken,
            Some(AuthFailureReason::Malformed),
        ),
        (
            Rejection::UserAuthNotAccepted,
            Some(AuthFailureReason::NotAccepted),
        ),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::Claims(ClaimError::Expired)),
            Some(AuthFailureReason::Expired),
        ),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::Claims(ClaimError::AudienceMismatch)),
            Some(AuthFailureReason::Invalid),
        ),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::SubjectMismatch),
            Some(AuthFailureReason::Invalid),
        ),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::Jws(malformed_jws())),
            Some(AuthFailureReason::Malformed),
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::UnknownIssuer {
                issuer: "https://who.example".to_owned(),
            }),
            Some(AuthFailureReason::UnknownIssuer),
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::Claims(ClaimError::Expired)),
            Some(AuthFailureReason::Expired),
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::MissingIssuer),
            Some(AuthFailureReason::Invalid),
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::Jws(malformed_jws())),
            Some(AuthFailureReason::Malformed),
        ),
        (Rejection::UnknownOp, None),
        (Rejection::OpNotExposed, None),
        (Rejection::PayloadMissing, None),
        (Rejection::SdkUnsupported, None),
    ];
    for (rejection, reason) in cases {
        assert_eq!(
            AuthFailureReason::of_rejection(&rejection),
            reason,
            "{rejection:?}"
        );
    }
}

#[test]
fn a_refusal_of_the_token_endpoint_counts_only_where_a_credential_was_refused() {
    let unknown = || ClientLookupError::UnknownClient {
        client_id: "ghost".to_owned(),
    };
    let cases = [
        (
            TokenEndpointError::Client(unknown()),
            Some(AuthFailureReason::Invalid),
        ),
        (
            TokenEndpointError::Client(ClientLookupError::SecretMismatch {
                client_id: "ghost".to_owned(),
            }),
            Some(AuthFailureReason::Invalid),
        ),
        (
            TokenEndpointError::Request(TokenRequestError::NoClientAuthentication),
            Some(AuthFailureReason::Missing),
        ),
        (
            TokenEndpointError::Request(TokenRequestError::MultipleClientAuthentications),
            Some(AuthFailureReason::Malformed),
        ),
        (
            TokenEndpointError::Request(TokenRequestError::ClientIdMismatch),
            Some(AuthFailureReason::Malformed),
        ),
        (
            TokenEndpointError::Request(TokenRequestError::MissingGrantType),
            None,
        ),
        (
            TokenEndpointError::Request(TokenRequestError::ScopeNotSupported),
            None,
        ),
        (
            TokenEndpointError::RateLimited(RateLimited {
                retry_after: Duration::from_secs(1),
            }),
            None,
        ),
    ];
    for (refusal, reason) in cases {
        assert_eq!(
            AuthFailureReason::of_token_endpoint(&refusal),
            reason,
            "{refusal:?}"
        );
    }
}

#[test]
fn the_control_port_counts_a_token_it_refuses_and_not_a_valid_token_without_a_role() {
    assert_eq!(
        AuthFailureReason::of_control(&ControlAuthError::Token(IssuedTokenError::UnknownIssuer {
            issuer: "https://who.example".to_owned()
        })),
        Some(AuthFailureReason::UnknownIssuer)
    );
    assert_eq!(
        AuthFailureReason::of_control(&ControlAuthError::Token(IssuedTokenError::Claims(
            ClaimError::Expired
        ))),
        Some(AuthFailureReason::Expired)
    );
    assert_eq!(
        AuthFailureReason::of_control(&ControlAuthError::MissingSubject),
        Some(AuthFailureReason::Invalid)
    );
    assert_eq!(
        AuthFailureReason::of_control(&ControlAuthError::NoRole {
            subject: "someone".to_owned()
        }),
        None
    );
}

#[test]
fn a_token_a_session_will_not_renew_is_expired_or_invalid() {
    assert_eq!(
        AuthFailureReason::of_renewal(&Unauthenticated::TokenExpired {
            expires_at: SystemTime::UNIX_EPOCH
        }),
        AuthFailureReason::Expired
    );
    assert_eq!(
        AuthFailureReason::of_renewal(&Unauthenticated::TokenInvalid(
            AccessTokenError::SubjectMismatch
        )),
        AuthFailureReason::Invalid
    );
    assert_eq!(
        AuthFailureReason::of_renewal(&Unauthenticated::AnotherClient {
            expected: "a".to_owned(),
            found: "b".to_owned()
        }),
        AuthFailureReason::Invalid
    );
}

fn keys_not_fetched() -> JwksCacheError {
    JwksCacheError::Fetch(JwksFetchError::Unreachable {
        url: "https://issuer.example/jwks".to_owned(),
    })
}

#[test]
fn an_issuer_whose_keys_cannot_be_had_is_not_an_invalid_credential() {
    let cases = [
        (
            IssuedTokenError::Keys(JwksCacheError::KeysUnavailable),
            AuthFailureReason::KeysUnavailable,
        ),
        (
            IssuedTokenError::Keys(keys_not_fetched()),
            AuthFailureReason::KeysUnavailable,
        ),
        (
            IssuedTokenError::Keys(JwksCacheError::UnknownKey { kid: None }),
            AuthFailureReason::Invalid,
        ),
    ];
    for (error, reason) in cases {
        assert_eq!(
            AuthFailureReason::of_control(&ControlAuthError::Token(error.clone())),
            Some(reason),
            "{error:?}"
        );
        assert_eq!(
            AuthFailureReason::of_rejection(&Rejection::UserTokenInvalid(error.clone())),
            Some(reason),
            "{error:?}"
        );
    }
}

#[test]
fn each_refusal_of_a_client_assertion_has_the_reason_of_what_was_wrong_with_it() {
    let unknown = || ClientLookupError::UnknownClient {
        client_id: "ghost".to_owned(),
    };
    let cases = [
        (
            FederationError::Claims(ClaimError::Expired),
            AuthFailureReason::Expired,
        ),
        (
            FederationError::Claims(ClaimError::NotYetValid),
            AuthFailureReason::Invalid,
        ),
        (
            FederationError::Jws(malformed_jws()),
            AuthFailureReason::Malformed,
        ),
        (
            FederationError::UnknownIssuer {
                issuer: "https://who.example".to_owned(),
            },
            AuthFailureReason::UnknownIssuer,
        ),
        (
            FederationError::Keys(JwksCacheError::KeysUnavailable),
            AuthFailureReason::KeysUnavailable,
        ),
        (
            FederationError::Keys(keys_not_fetched()),
            AuthFailureReason::KeysUnavailable,
        ),
        (
            FederationError::Keys(JwksCacheError::UnknownKey { kid: None }),
            AuthFailureReason::Invalid,
        ),
        (FederationError::MissingIssuer, AuthFailureReason::Invalid),
        (
            FederationError::ConditionNotMet {
                entry: "ci".to_owned(),
            },
            AuthFailureReason::Invalid,
        ),
        (
            FederationError::ClientIdMismatch {
                requested: "a".to_owned(),
                mapped: "b".to_owned(),
            },
            AuthFailureReason::Invalid,
        ),
        (
            FederationError::Client(unknown()),
            AuthFailureReason::Invalid,
        ),
    ];
    for (error, reason) in cases {
        assert_eq!(
            AuthFailureReason::of_token_endpoint(&TokenEndpointError::Federation(error.clone())),
            Some(reason),
            "{error:?}"
        );
    }
}

#[test]
fn each_refusal_of_a_private_key_assertion_has_the_reason_of_what_was_wrong_with_it() {
    let cases = [
        (
            PrivateKeyJwtError::Jws(malformed_jws()),
            Some(AuthFailureReason::Malformed),
        ),
        (
            PrivateKeyJwtError::Claims(ClaimError::Expired),
            Some(AuthFailureReason::Expired),
        ),
        (
            PrivateKeyJwtError::Keys(JwksCacheError::KeysUnavailable),
            Some(AuthFailureReason::KeysUnavailable),
        ),
        (
            PrivateKeyJwtError::Client(ClientLookupError::UnknownClient {
                client_id: "ghost".to_owned(),
            }),
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::MissingIssuer,
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::SubjectMismatch,
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::LifetimeTooLong,
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::MissingJti,
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::RequestedClientMismatch {
                requested: "a".to_owned(),
                found: "b".to_owned(),
            },
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::Replayed,
            Some(AuthFailureReason::Invalid),
        ),
        (
            PrivateKeyJwtError::ReplayCacheFull,
            Some(AuthFailureReason::AssertionCacheFull),
        ),
    ];
    for (error, reason) in cases {
        assert_eq!(
            AuthFailureReason::of_token_endpoint(&TokenEndpointError::PrivateKeyJwt(error.clone())),
            reason,
            "{error:?}"
        );
    }
}

#[test]
fn a_bearer_header_the_control_port_cannot_read_is_missing_or_malformed() {
    let cases = [
        (UnreadableBearer::Absent, AuthFailureReason::Missing),
        (UnreadableBearer::NotText, AuthFailureReason::Malformed),
        (UnreadableBearer::NoToken, AuthFailureReason::Malformed),
        (UnreadableBearer::NotBearer, AuthFailureReason::Malformed),
        (UnreadableBearer::EmptyToken, AuthFailureReason::Malformed),
    ];
    for (unreadable, reason) in cases {
        assert_eq!(unreadable.reason(), reason, "{unreadable:?}");
    }
}
