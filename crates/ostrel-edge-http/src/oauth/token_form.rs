use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use axum::http::HeaderMap;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ostrel_auth::client::{
    BasicCredentials, ClientAssertion, ClientSecret, OAuthError, TokenRequest,
};
use percent_encoding::percent_decode_str;

pub(super) const TOKEN_REQUEST_BODY_LIMIT: usize = 64 * 1024;
const FORM_MEDIA_TYPE: &str = "application/x-www-form-urlencoded";
const BASIC_SCHEME: &str = "Basic";

/// Why a token request cannot be read into a [`TokenRequest`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum TokenFormError {
    #[error("the request body could not be read within {TOKEN_REQUEST_BODY_LIMIT} bytes")]
    UnreadableBody,
    #[error("the request body did not arrive within the body read timeout of the listener")]
    BodyTooSlow,
    #[error("the request body must be {FORM_MEDIA_TYPE}")]
    NotFormEncoded,
    #[error("parameter `{name}` is repeated")]
    RepeatedParameter { name: String },
    #[error("the form is not valid UTF-8")]
    NotUtf8,
    #[error("the Authorization header must use the {BASIC_SCHEME} scheme")]
    UnsupportedAuthorizationScheme,
    #[error("the {BASIC_SCHEME} credentials are malformed")]
    MalformedBasicCredentials,
}

impl TokenFormError {
    pub(super) fn oauth_error(&self) -> OAuthError {
        match self {
            Self::UnreadableBody
            | Self::BodyTooSlow
            | Self::NotFormEncoded
            | Self::RepeatedParameter { .. }
            | Self::NotUtf8 => OAuthError::InvalidRequest,
            Self::UnsupportedAuthorizationScheme | Self::MalformedBasicCredentials => {
                OAuthError::InvalidClient
            }
        }
    }
}

/// Reads the form body and the `client_secret_basic` header of a token request. Parameters sent without a value
/// count as omitted; unknown parameters are ignored.
pub(super) fn parse_token_request(
    headers: &HeaderMap,
    body: &[u8],
) -> Result<TokenRequest, TokenFormError> {
    if !is_form_encoded(headers) {
        return Err(TokenFormError::NotFormEncoded);
    }
    let mut parameters = form_parameters(body)?;
    let mut take = |name: &str| parameters.remove(name).filter(|value| !value.is_empty());
    Ok(TokenRequest {
        grant_type: take("grant_type"),
        scope: take("scope"),
        client_id: take("client_id"),
        client_secret: take("client_secret").map(ClientSecret::new),
        client_assertion_type: take("client_assertion_type"),
        client_assertion: take("client_assertion").map(ClientAssertion::new),
        basic_credentials: basic_credentials(headers)?,
    })
}

fn is_form_encoded(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case(FORM_MEDIA_TYPE))
}

fn form_parameters(body: &[u8]) -> Result<BTreeMap<String, String>, TokenFormError> {
    let body = str::from_utf8(body).map_err(|_not_utf8| TokenFormError::NotUtf8)?;
    let mut parameters = BTreeMap::new();
    for pair in body.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        match parameters.entry(form_decode(name)?) {
            Entry::Occupied(repeated) => {
                return Err(TokenFormError::RepeatedParameter {
                    name: repeated.key().clone(),
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(form_decode(value)?);
            }
        }
    }
    Ok(parameters)
}

fn form_decode(text: &str) -> Result<String, TokenFormError> {
    percent_decode_str(&text.replace('+', " "))
        .decode_utf8()
        .map(Cow::into_owned)
        .map_err(|_not_utf8| TokenFormError::NotUtf8)
}

/// Reads `Authorization: Basic`, whose client id and secret are each form-encoded before base64.
fn basic_credentials(headers: &HeaderMap) -> Result<Option<BasicCredentials>, TokenFormError> {
    let Some(header) = headers.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let header = header.to_str().map_err(malformed)?;
    let (scheme, encoded) = header.split_once(' ').unwrap_or((header, ""));
    if !scheme.eq_ignore_ascii_case(BASIC_SCHEME) {
        return Err(TokenFormError::UnsupportedAuthorizationScheme);
    }
    let decoded = STANDARD.decode(encoded.trim()).map_err(malformed)?;
    let decoded = String::from_utf8(decoded).map_err(malformed)?;
    let (client_id, secret) = decoded
        .split_once(':')
        .ok_or(TokenFormError::MalformedBasicCredentials)?;
    Ok(Some(BasicCredentials {
        client_id: form_decode(client_id).map_err(malformed)?,
        client_secret: ClientSecret::new(form_decode(secret).map_err(malformed)?),
    }))
}

fn malformed<Cause>(_cause: Cause) -> TokenFormError {
    TokenFormError::MalformedBasicCredentials
}

#[cfg(test)]
#[path = "token_form_test.rs"]
mod token_form_test;
