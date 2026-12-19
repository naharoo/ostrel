use std::time::Duration;

use axum::body::to_bytes;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, PRAGMA, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use ostrel_auth::client::{
    BasicCredentials, ClientLookupError, ClientSecret, IssueError, RateLimited, TokenEndpointError,
    TokenEndpointLimits, TokenRequest, TokenRequestError,
};
use serde_json::{Value, json};

use super::*;
use ostrel_auth::oauth_fixture::{NOW, at, client_auth};

async fn into_parts(response: Response) -> (StatusCode, HeaderMap, Value) {
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap(),
    )
}

fn rate_limited(retry_after: Duration) -> OAuthErrorResponse {
    OAuthErrorResponse::from(&TokenEndpointError::RateLimited(RateLimited {
        retry_after,
    }))
}

#[test]
fn oauth_errors_map_to_their_statuses() {
    let cases = [
        (OAuthError::InvalidRequest, StatusCode::BAD_REQUEST),
        (OAuthError::InvalidClient, StatusCode::UNAUTHORIZED),
        (OAuthError::UnsupportedGrantType, StatusCode::BAD_REQUEST),
        (OAuthError::InvalidScope, StatusCode::BAD_REQUEST),
        (OAuthError::ServerError, StatusCode::INTERNAL_SERVER_ERROR),
        (
            OAuthError::TemporarilyUnavailable,
            StatusCode::TOO_MANY_REQUESTS,
        ),
    ];
    for (error, status) in cases {
        assert_eq!(status_of(error), status, "{error:?}");
    }
}

#[test]
fn a_malformed_request_is_described() {
    assert_eq!(
        OAuthErrorResponse::from(&TokenEndpointError::Request(
            TokenRequestError::UnsupportedGrantType {
                grant_type: "password".to_owned()
            }
        )),
        OAuthErrorResponse {
            error: OAuthError::UnsupportedGrantType,
            description: Some(
                "grant type `password` is not supported; only client_credentials is".to_owned()
            ),
            retry_after: None,
        }
    );
}

#[test]
fn a_refused_credential_is_not_described() {
    assert_eq!(
        OAuthErrorResponse::from(&TokenEndpointError::Client(
            ClientLookupError::SecretMismatch {
                client_id: "legacy-batch".to_owned()
            }
        )),
        OAuthErrorResponse {
            error: OAuthError::InvalidClient,
            description: None,
            retry_after: None,
        }
    );
}

#[test]
fn a_failure_of_ostrel_is_not_described() {
    assert_eq!(
        OAuthErrorResponse::from(&TokenEndpointError::Issue(IssueError::Signing)),
        OAuthErrorResponse {
            error: OAuthError::ServerError,
            description: None,
            retry_after: None,
        }
    );
}

#[test]
fn a_rate_limited_request_carries_its_retry_after() {
    assert_eq!(
        rate_limited(Duration::from_millis(50)),
        OAuthErrorResponse {
            error: OAuthError::TemporarilyUnavailable,
            description: None,
            retry_after: Some(Duration::from_millis(50)),
        }
    );
}

#[test]
fn a_form_error_is_described() {
    assert_eq!(
        OAuthErrorResponse::from(&TokenFormError::MalformedBasicCredentials),
        OAuthErrorResponse {
            error: OAuthError::InvalidClient,
            description: Some("the Basic credentials are malformed".to_owned()),
            retry_after: None,
        }
    );
}

#[tokio::test]
async fn an_error_response_is_uncached_json_with_the_rfc6749_members() {
    let (status, headers, body) =
        into_parts(OAuthErrorResponse::from(&TokenFormError::NotFormEncoded).into_response()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(headers[CONTENT_TYPE], "application/json");
    assert_eq!(headers[CACHE_CONTROL], "no-store");
    assert_eq!(headers[PRAGMA], "no-cache");
    assert_eq!(headers.get(WWW_AUTHENTICATE), None);
    assert_eq!(headers.get(RETRY_AFTER), None);
    assert_eq!(
        body,
        json!({
            "error": "invalid_request",
            "error_description": "the request body must be application/x-www-form-urlencoded",
        })
    );
}

#[tokio::test]
async fn an_undescribed_error_has_no_description_member() {
    let response = OAuthErrorResponse::from(&TokenEndpointError::Issue(IssueError::Signing));
    let (status, _, body) = into_parts(response.into_response()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, json!({"error": "server_error"}));
}

#[tokio::test]
async fn an_invalid_client_challenges_for_basic_credentials() {
    let response = OAuthErrorResponse::from(&TokenEndpointError::Client(
        ClientLookupError::UnknownClient {
            client_id: "nobody".to_owned(),
        },
    ));
    let (status, headers, body) = into_parts(response.into_response()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers[WWW_AUTHENTICATE], r#"Basic realm="ostrel""#);
    assert_eq!(body, json!({"error": "invalid_client"}));
}

#[tokio::test]
async fn a_rate_limited_response_says_when_to_retry_in_whole_seconds_rounded_up() {
    let cases = [
        (Duration::from_millis(50), "1"),
        (Duration::from_secs(1), "1"),
        (Duration::from_millis(1_001), "2"),
        (Duration::from_secs(2), "2"),
    ];
    for (retry_after, header) in cases {
        let (status, headers, body) = into_parts(rate_limited(retry_after).into_response()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(headers[RETRY_AFTER], header, "{retry_after:?}");
        assert_eq!(headers[CACHE_CONTROL], "no-store");
        assert_eq!(body, json!({"error": "temporarily_unavailable"}));
    }
}

#[tokio::test]
async fn an_issued_token_is_an_uncached_bearer_token_response() {
    let auth = client_auth();
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        basic_credentials: Some(BasicCredentials {
            client_id: "legacy-batch".to_owned(),
            client_secret: ClientSecret::new("s3cr3t".to_owned()),
        }),
        ..TokenRequest::default()
    };
    let issued = auth
        .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await
        .unwrap();
    let (status, headers, body) = into_parts(token_response(&issued)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[CONTENT_TYPE], "application/json");
    assert_eq!(headers[CACHE_CONTROL], "no-store");
    assert_eq!(headers[PRAGMA], "no-cache");
    assert_eq!(
        body,
        json!({
            "access_token": issued.token.expose(),
            "token_type": "Bearer",
            "expires_in": 900,
        })
    );
}
