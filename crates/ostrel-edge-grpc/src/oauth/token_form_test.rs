use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ostrel_auth::client::OAuthError;

use super::*;

const FORM: &str = "application/x-www-form-urlencoded";

fn form_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM));
    headers
}

fn with_authorization(value: &[u8]) -> HeaderMap {
    let mut headers = form_headers();
    headers.insert(AUTHORIZATION, HeaderValue::from_bytes(value).unwrap());
    headers
}

fn basic(credentials: &str) -> HeaderMap {
    with_authorization(format!("Basic {}", STANDARD.encode(credentials)).as_bytes())
}

fn parse(headers: &HeaderMap, body: &str) -> TokenRequest {
    parse_token_request(headers, body.as_bytes()).unwrap()
}

fn refusal(headers: &HeaderMap, body: &[u8]) -> TokenFormError {
    parse_token_request(headers, body).unwrap_err()
}

#[test]
fn every_token_parameter_is_read_from_the_form() {
    let request = parse(
        &form_headers(),
        "grant_type=client_credentials&scope=read&client_id=legacy-batch&client_secret=s3cr3t\
         &client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer\
         &client_assertion=a.b.c",
    );
    assert_eq!(request.grant_type.as_deref(), Some("client_credentials"));
    assert_eq!(request.scope.as_deref(), Some("read"));
    assert_eq!(request.client_id.as_deref(), Some("legacy-batch"));
    assert_eq!(
        request.client_secret.as_ref().map(ClientSecret::expose),
        Some("s3cr3t")
    );
    assert_eq!(
        request.client_assertion_type.as_deref(),
        Some("urn:ietf:params:oauth:client-assertion-type:jwt-bearer")
    );
    assert_eq!(
        request
            .client_assertion
            .as_ref()
            .map(ClientAssertion::expose),
        Some("a.b.c")
    );
    assert!(request.basic_credentials.is_none());
}

#[test]
fn an_empty_body_sends_no_parameters() {
    let request = parse(&form_headers(), "");
    assert_eq!(
        format!("{request:?}"),
        format!("{:?}", TokenRequest::default())
    );
}

#[test]
fn a_parameter_without_a_value_counts_as_omitted() {
    let request = parse(
        &form_headers(),
        "grant_type=client_credentials&client_id=&scope",
    );
    assert_eq!(request.grant_type.as_deref(), Some("client_credentials"));
    assert_eq!(request.client_id, None);
    assert_eq!(request.scope, None);
}

#[test]
fn unknown_parameters_and_empty_pairs_are_ignored() {
    let request = parse(
        &form_headers(),
        "&audience=x&&grant_type=client_credentials&",
    );
    assert_eq!(request.grant_type.as_deref(), Some("client_credentials"));
}

#[test]
fn names_and_values_are_form_decoded() {
    let request = parse(
        &form_headers(),
        "client%5Fid=a+b%2Bc&client_secret=%E2%82%AC%3D%26",
    );
    assert_eq!(request.client_id.as_deref(), Some("a b+c"));
    assert_eq!(
        request.client_secret.as_ref().map(ClientSecret::expose),
        Some("€=&")
    );
}

#[test]
fn a_repeated_parameter_is_refused() {
    assert_eq!(
        refusal(
            &form_headers(),
            b"client_id=a&grant_type=client_credentials&client_id=a"
        ),
        TokenFormError::RepeatedParameter {
            name: "client_id".to_owned()
        }
    );
}

#[test]
fn a_parameter_repeated_without_a_value_is_refused() {
    assert_eq!(
        refusal(&form_headers(), b"scope=&scope="),
        TokenFormError::RepeatedParameter {
            name: "scope".to_owned()
        }
    );
}

#[test]
fn a_parameter_that_decodes_to_invalid_utf8_is_refused() {
    assert_eq!(
        refusal(&form_headers(), b"client_id=%FF"),
        TokenFormError::NotUtf8
    );
    assert_eq!(refusal(&form_headers(), b"%FF=x"), TokenFormError::NotUtf8);
}

#[test]
fn a_raw_body_that_is_not_utf8_is_refused() {
    assert_eq!(
        refusal(&form_headers(), b"client_id=\xff"),
        TokenFormError::NotUtf8
    );
}

#[test]
fn the_form_media_type_may_carry_parameters_and_any_letter_case() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("Application/X-WWW-Form-URLEncoded ; charset=UTF-8"),
    );
    let request = parse(&headers, "grant_type=client_credentials");
    assert_eq!(request.grant_type.as_deref(), Some("client_credentials"));
}

#[test]
fn a_body_without_a_content_type_is_refused() {
    assert_eq!(
        refusal(&HeaderMap::new(), b"grant_type=client_credentials"),
        TokenFormError::NotFormEncoded
    );
}

#[test]
fn a_body_of_another_media_type_is_refused() {
    for media_type in [
        "application/json",
        "application/x-www-form-urlencodedx",
        "multipart/form-data; boundary=x",
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(media_type));
        assert_eq!(
            refusal(&headers, b"grant_type=client_credentials"),
            TokenFormError::NotFormEncoded,
            "{media_type}"
        );
    }
}

#[test]
fn a_content_type_that_is_not_visible_ascii_is_refused() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_bytes(b"\xffapplication").unwrap(),
    );
    assert_eq!(refusal(&headers, b""), TokenFormError::NotFormEncoded);
}

#[test]
fn basic_credentials_are_read_from_the_authorization_header() {
    let request = parse(
        &basic("legacy-batch:s3cr3t"),
        "grant_type=client_credentials",
    );
    let credentials = request.basic_credentials.unwrap();
    assert_eq!(credentials.client_id, "legacy-batch");
    assert_eq!(credentials.client_secret.expose(), "s3cr3t");
    assert_eq!(request.client_id, None);
    assert!(request.client_secret.is_none());
}

#[test]
fn the_basic_scheme_matches_in_any_letter_case() {
    let header = format!("bAsIc {}", STANDARD.encode("legacy-batch:s3cr3t"));
    let request = parse(&with_authorization(header.as_bytes()), "");
    assert_eq!(request.basic_credentials.unwrap().client_id, "legacy-batch");
}

#[test]
fn basic_credentials_are_form_decoded_and_split_at_the_first_colon() {
    let request = parse(&basic("system%3Aserviceaccount:pa:ss+w%2Bord"), "");
    let credentials = request.basic_credentials.unwrap();
    assert_eq!(credentials.client_id, "system:serviceaccount");
    assert_eq!(credentials.client_secret.expose(), "pa:ss w+ord");
}

#[test]
fn basic_credentials_may_have_an_empty_secret() {
    let request = parse(&basic("legacy-batch:"), "");
    let credentials = request.basic_credentials.unwrap();
    assert_eq!(credentials.client_id, "legacy-batch");
    assert_eq!(credentials.client_secret.expose(), "");
}

#[test]
fn another_authorization_scheme_is_refused() {
    assert_eq!(
        refusal(&with_authorization(b"Bearer abc"), b""),
        TokenFormError::UnsupportedAuthorizationScheme
    );
    assert_eq!(
        refusal(&with_authorization(b"Basicabc"), b""),
        TokenFormError::UnsupportedAuthorizationScheme
    );
}

#[test]
fn malformed_basic_credentials_are_refused() {
    let no_colon = format!("Basic {}", STANDARD.encode("legacy-batch"));
    let not_utf8 = format!("Basic {}", STANDARD.encode(b"\xff:x"));
    let bad_percent = format!("Basic {}", STANDARD.encode("a:%FF"));
    for header in [
        "Basic".to_owned(),
        "Basic ".to_owned(),
        "Basic !!!".to_owned(),
        no_colon,
        not_utf8,
        bad_percent,
    ] {
        assert_eq!(
            refusal(&with_authorization(header.as_bytes()), b""),
            TokenFormError::MalformedBasicCredentials,
            "{header}"
        );
    }
}

#[test]
fn an_authorization_header_that_is_not_visible_ascii_is_refused() {
    assert_eq!(
        refusal(&with_authorization(b"Basic \xff"), b""),
        TokenFormError::MalformedBasicCredentials
    );
}

#[test]
fn authorization_header_refusals_are_invalid_client_and_the_rest_invalid_request() {
    let cases = [
        (TokenFormError::UnreadableBody, OAuthError::InvalidRequest),
        (TokenFormError::NotFormEncoded, OAuthError::InvalidRequest),
        (
            TokenFormError::RepeatedParameter {
                name: "scope".to_owned(),
            },
            OAuthError::InvalidRequest,
        ),
        (TokenFormError::NotUtf8, OAuthError::InvalidRequest),
        (
            TokenFormError::UnsupportedAuthorizationScheme,
            OAuthError::InvalidClient,
        ),
        (
            TokenFormError::MalformedBasicCredentials,
            OAuthError::InvalidClient,
        ),
    ];
    for (form_error, oauth_error) in cases {
        assert_eq!(form_error.oauth_error(), oauth_error, "{form_error:?}");
    }
}

#[test]
fn form_errors_describe_themselves() {
    assert_eq!(
        TokenFormError::UnreadableBody.to_string(),
        "the request body could not be read within 65536 bytes"
    );
    assert_eq!(
        TokenFormError::NotFormEncoded.to_string(),
        "the request body must be application/x-www-form-urlencoded"
    );
    assert_eq!(
        TokenFormError::RepeatedParameter {
            name: "scope".to_owned()
        }
        .to_string(),
        "parameter `scope` is repeated"
    );
    assert_eq!(
        TokenFormError::NotUtf8.to_string(),
        "the form is not valid UTF-8"
    );
    assert_eq!(
        TokenFormError::UnsupportedAuthorizationScheme.to_string(),
        "the Authorization header must use the Basic scheme"
    );
    assert_eq!(
        TokenFormError::MalformedBasicCredentials.to_string(),
        "the Basic credentials are malformed"
    );
}
