use super::*;
use crate::client::{ClientAssertion, ClientSecret};

const JWT_BEARER: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

fn client_credentials() -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        ..TokenRequest::default()
    }
}

fn with_post_secret(client_id: &str, secret: &str) -> TokenRequest {
    TokenRequest {
        client_id: Some(client_id.to_owned()),
        client_secret: Some(ClientSecret::new(secret.to_owned())),
        ..client_credentials()
    }
}

fn with_basic(client_id: &str, secret: &str) -> TokenRequest {
    TokenRequest {
        basic_credentials: Some(BasicCredentials {
            client_id: client_id.to_owned(),
            client_secret: ClientSecret::new(secret.to_owned()),
        }),
        ..client_credentials()
    }
}

fn with_assertion(client_id: Option<&str>) -> TokenRequest {
    TokenRequest {
        client_id: client_id.map(str::to_owned),
        client_assertion_type: Some(JWT_BEARER.to_owned()),
        client_assertion: Some(ClientAssertion::new("a.b.c".to_owned())),
        ..client_credentials()
    }
}

fn error(request: &TokenRequest) -> TokenRequestError {
    request.client_authentication().unwrap_err()
}

#[test]
fn client_secret_basic_authenticates_with_the_header_credentials() {
    let request = with_basic("legacy-batch", "s3cr3t");
    match request.client_authentication().unwrap() {
        ClientAuthentication::ClientSecret { client_id, secret } => {
            assert_eq!(client_id, "legacy-batch");
            assert_eq!(secret.expose(), "s3cr3t");
        }
        other @ ClientAuthentication::Assertion { .. } => panic!("{other:?}"),
    }
}

#[test]
fn client_secret_post_authenticates_with_the_body_credentials() {
    let request = with_post_secret("legacy-batch", "s3cr3t");
    match request.client_authentication().unwrap() {
        ClientAuthentication::ClientSecret { client_id, secret } => {
            assert_eq!(client_id, "legacy-batch");
            assert_eq!(secret.expose(), "s3cr3t");
        }
        other @ ClientAuthentication::Assertion { .. } => panic!("{other:?}"),
    }
}

#[test]
fn client_secret_basic_accepts_an_equal_client_id_in_the_body() {
    let request = TokenRequest {
        client_id: Some("legacy-batch".to_owned()),
        ..with_basic("legacy-batch", "s3cr3t")
    };
    match request.client_authentication().unwrap() {
        ClientAuthentication::ClientSecret { client_id, secret } => {
            assert_eq!(client_id, "legacy-batch");
            assert_eq!(secret.expose(), "s3cr3t");
        }
        other @ ClientAuthentication::Assertion { .. } => panic!("{other:?}"),
    }
}

#[test]
fn client_secret_basic_rejects_another_client_id_in_the_body() {
    let request = TokenRequest {
        client_id: Some("someone-else".to_owned()),
        ..with_basic("legacy-batch", "s3cr3t")
    };
    assert_eq!(error(&request), TokenRequestError::ClientIdMismatch);
}

#[test]
fn a_client_assertion_authenticates_with_or_without_a_client_id() {
    for client_id in [None, Some("billing-worker")] {
        let request = with_assertion(client_id);
        match request.client_authentication().unwrap() {
            ClientAuthentication::Assertion {
                assertion,
                client_id: requested,
            } => {
                assert_eq!(assertion.expose(), "a.b.c");
                assert_eq!(requested, client_id);
            }
            other @ ClientAuthentication::ClientSecret { .. } => panic!("{other:?}"),
        }
    }
}

#[test]
fn the_grant_type_is_required() {
    let request = TokenRequest {
        grant_type: None,
        ..with_basic("legacy-batch", "s3cr3t")
    };
    assert_eq!(error(&request), TokenRequestError::MissingGrantType);
}

#[test]
fn only_the_client_credentials_grant_is_supported() {
    for grant_type in ["authorization_code", "refresh_token", "password", ""] {
        let request = TokenRequest {
            grant_type: Some(grant_type.to_owned()),
            ..with_basic("legacy-batch", "s3cr3t")
        };
        assert_eq!(
            error(&request),
            TokenRequestError::UnsupportedGrantType {
                grant_type: grant_type.to_owned()
            }
        );
    }
}

#[test]
fn a_requested_scope_is_rejected_because_ostrel_defines_none() {
    let request = TokenRequest {
        scope: Some("calls:invoke".to_owned()),
        ..with_basic("legacy-batch", "s3cr3t")
    };
    assert_eq!(error(&request), TokenRequestError::ScopeNotSupported);
}

#[test]
fn an_empty_scope_requests_no_scope() {
    for scope in ["", "  "] {
        let request = TokenRequest {
            scope: Some(scope.to_owned()),
            ..with_basic("legacy-batch", "s3cr3t")
        };
        match request.client_authentication().unwrap() {
            ClientAuthentication::ClientSecret { client_id, .. } => {
                assert_eq!(client_id, "legacy-batch", "{scope:?}");
            }
            other @ ClientAuthentication::Assertion { .. } => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_request_without_client_authentication_is_rejected() {
    assert_eq!(
        error(&client_credentials()),
        TokenRequestError::NoClientAuthentication
    );
    let only_id = TokenRequest {
        client_id: Some("legacy-batch".to_owned()),
        ..client_credentials()
    };
    assert_eq!(error(&only_id), TokenRequestError::NoClientAuthentication);
}

#[test]
fn a_body_secret_needs_a_client_id() {
    let request = TokenRequest {
        client_secret: Some(ClientSecret::new("s3cr3t".to_owned())),
        ..client_credentials()
    };
    assert_eq!(error(&request), TokenRequestError::MissingClientId);
}

#[test]
fn more_than_one_client_authentication_method_is_rejected() {
    let basic_and_post = TokenRequest {
        client_secret: Some(ClientSecret::new("s3cr3t".to_owned())),
        ..with_basic("legacy-batch", "s3cr3t")
    };
    let basic_and_assertion = TokenRequest {
        basic_credentials: with_basic("legacy-batch", "s3cr3t").basic_credentials,
        ..with_assertion(None)
    };
    let post_and_assertion = TokenRequest {
        client_secret: Some(ClientSecret::new("s3cr3t".to_owned())),
        ..with_assertion(Some("legacy-batch"))
    };
    for request in [basic_and_post, basic_and_assertion, post_and_assertion] {
        assert_eq!(
            error(&request),
            TokenRequestError::MultipleClientAuthentications
        );
    }
}

#[test]
fn an_assertion_needs_its_type_and_a_type_needs_its_assertion() {
    let without_type = TokenRequest {
        client_assertion_type: None,
        ..with_assertion(None)
    };
    assert_eq!(
        error(&without_type),
        TokenRequestError::MissingAssertionType
    );
    let without_assertion = TokenRequest {
        client_assertion: None,
        ..with_assertion(None)
    };
    assert_eq!(
        error(&without_assertion),
        TokenRequestError::MissingAssertion
    );
}

#[test]
fn only_jwt_bearer_assertions_are_supported() {
    let request = TokenRequest {
        client_assertion_type: Some(
            "urn:ietf:params:oauth:client-assertion-type:saml2-bearer".to_owned(),
        ),
        ..with_assertion(None)
    };
    assert_eq!(
        error(&request),
        TokenRequestError::UnsupportedAssertionType {
            assertion_type: "urn:ietf:params:oauth:client-assertion-type:saml2-bearer".to_owned()
        }
    );
}

#[test]
fn every_request_error_maps_to_its_oauth_error_code() {
    let cases = [
        (
            TokenRequestError::MissingGrantType,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::UnsupportedGrantType {
                grant_type: "password".to_owned(),
            },
            OAuthError::UnsupportedGrantType,
        ),
        (
            TokenRequestError::ScopeNotSupported,
            OAuthError::InvalidScope,
        ),
        (
            TokenRequestError::NoClientAuthentication,
            OAuthError::InvalidClient,
        ),
        (
            TokenRequestError::MultipleClientAuthentications,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::MissingClientId,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::ClientIdMismatch,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::MissingAssertionType,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::MissingAssertion,
            OAuthError::InvalidRequest,
        ),
        (
            TokenRequestError::UnsupportedAssertionType {
                assertion_type: "x".to_owned(),
            },
            OAuthError::InvalidRequest,
        ),
    ];
    for (request_error, oauth_error) in cases {
        assert_eq!(
            request_error.oauth_error(),
            oauth_error,
            "{request_error:?}"
        );
    }
}

#[test]
fn oauth_errors_use_the_rfc6749_codes() {
    assert_eq!(OAuthError::InvalidRequest.code(), "invalid_request");
    assert_eq!(OAuthError::InvalidClient.code(), "invalid_client");
    assert_eq!(
        OAuthError::UnsupportedGrantType.code(),
        "unsupported_grant_type"
    );
    assert_eq!(OAuthError::InvalidScope.code(), "invalid_scope");
}

#[test]
fn debug_output_shows_no_credentials() {
    assert_eq!(
        format!("{:?}", with_basic("legacy-batch", "s3cr3t")),
        r#"TokenRequest { grant_type: Some("client_credentials"), scope: None, client_id: None, client_secret: None, client_assertion_type: None, client_assertion: None, basic_credentials: Some(BasicCredentials { client_id: "legacy-batch", client_secret: ClientSecret(<redacted>) }) }"#
    );
    assert_eq!(
        format!(
            "{:?}",
            with_post_secret("legacy-batch", "s3cr3t").client_secret
        ),
        "Some(ClientSecret(<redacted>))"
    );
    assert_eq!(
        format!("{:?}", with_assertion(None).client_assertion),
        "Some(ClientAssertion(<redacted>))"
    );
}

#[test]
fn a_rate_limited_request_is_temporarily_unavailable() {
    assert_eq!(
        OAuthError::TemporarilyUnavailable.code(),
        "temporarily_unavailable"
    );
}

#[test]
fn basic_credentials_claim_their_client_id() {
    let request = with_basic("legacy-batch", "s3cr3t");
    assert_eq!(
        request.client_authentication().unwrap().claimed_client_id(),
        Some("legacy-batch")
    );
}

#[test]
fn a_posted_secret_claims_its_client_id() {
    let request = with_post_secret("legacy-batch", "s3cr3t");
    assert_eq!(
        request.client_authentication().unwrap().claimed_client_id(),
        Some("legacy-batch")
    );
}

#[test]
fn an_assertion_claims_the_client_id_parameter() {
    let request = with_assertion(Some("system:serviceaccount:payments:billing-worker"));
    assert_eq!(
        request.client_authentication().unwrap().claimed_client_id(),
        Some("system:serviceaccount:payments:billing-worker")
    );
}

#[test]
fn an_assertion_without_a_client_id_parameter_claims_no_client() {
    let request = with_assertion(None);
    assert_eq!(
        request.client_authentication().unwrap().claimed_client_id(),
        None
    );
}

fn open_client(request: &TokenRequest) -> Result<&str, TokenRequestError> {
    request.open_client_id()
}

#[test]
fn an_open_request_names_its_client_by_the_client_id_parameter() {
    let request = TokenRequest {
        client_id: Some("billing".to_owned()),
        ..client_credentials()
    };
    assert_eq!(open_client(&request), Ok("billing"));
}

#[test]
fn an_open_request_names_its_client_by_its_basic_credentials() {
    assert_eq!(
        open_client(&with_basic("billing", "any secret")),
        Ok("billing")
    );
}

#[test]
fn an_open_request_names_its_client_by_the_id_it_sends_with_an_assertion() {
    assert_eq!(
        open_client(&with_assertion(Some("billing"))),
        Ok("billing")
    );
}

#[test]
fn an_open_request_with_a_client_id_that_differs_from_its_basic_credentials_is_refused() {
    let request = TokenRequest {
        client_id: Some("other".to_owned()),
        ..with_basic("billing", "s3cr3t")
    };
    assert_eq!(
        open_client(&request),
        Err(TokenRequestError::ClientIdMismatch)
    );
}

#[test]
fn an_open_request_with_no_client_id_is_refused() {
    assert_eq!(
        open_client(&client_credentials()),
        Err(TokenRequestError::MissingClientId)
    );
}

#[test]
fn an_open_request_with_an_empty_client_id_is_refused() {
    let request = TokenRequest {
        client_id: Some(String::new()),
        ..client_credentials()
    };
    assert_eq!(
        open_client(&request),
        Err(TokenRequestError::MissingClientId)
    );
}

#[test]
fn an_open_request_keeps_the_grant_type_rules() {
    assert_eq!(
        open_client(&TokenRequest::default()),
        Err(TokenRequestError::MissingGrantType)
    );
    let request = TokenRequest {
        grant_type: Some("password".to_owned()),
        client_id: Some("billing".to_owned()),
        ..TokenRequest::default()
    };
    assert_eq!(
        open_client(&request),
        Err(TokenRequestError::UnsupportedGrantType {
            grant_type: "password".to_owned()
        })
    );
}

#[test]
fn an_open_request_keeps_the_scope_rule() {
    let request = TokenRequest {
        client_id: Some("billing".to_owned()),
        scope: Some("admin".to_owned()),
        ..client_credentials()
    };
    assert_eq!(
        open_client(&request),
        Err(TokenRequestError::ScopeNotSupported)
    );
}
