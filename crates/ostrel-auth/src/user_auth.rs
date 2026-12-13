//! How a node reads the user token of a call: verified by the issuers of `auth.user`, or, on a dev node only, by
//! its claims alone.

use std::sync::Arc;
use std::time::SystemTime;

use crate::cel::{AttributeValue, Attributes};
use crate::client::{JwksCache, JwksCacheError};
use crate::jwt::UnverifiedJws;
use crate::token_issuers::{BearerToken, IssuedTokenError, TokenIssuers};
#[cfg(doc)]
use crate::untrusted::Untrusted;

/// The attribute a dev node maps the claim `sub` to.
const SUBJECT_ATTRIBUTE: &str = "subject";

/// The attribute a dev node gives every user it reads, for the issuer the default dedup scope names.
const ISSUER_ATTRIBUTE: &str = "issuer";

/// The issuer of every user a dev node reads from an unverified token. No token issuer is configured on a dev
/// node, so no real issuer can share it, and a scope it forms is never one a verified user's can be.
pub const UNVERIFIED_ISSUER: &str = "ostrel:unverified-claims";

/// How the user tokens of a node's calls are turned into the attributes of the user.
pub struct UserAuth(Reading);

enum Reading {
    /// The signature, the issuer, the audience and the time claims are verified, and the issuer's mappings apply.
    Verified(TokenIssuers),
    /// Nothing is verified; see [`UserAuth::unverified_claims`].
    UnverifiedClaims(TokenIssuers),
}

impl UserAuth {
    /// The user auth of a node that verifies every token with `issuers`, the issuers of its `auth.user`; a node
    /// that has none trusts no issuer, so every user token is refused.
    pub fn verified(issuers: Option<TokenIssuers>) -> Self {
        Self(Reading::Verified(
            issuers.unwrap_or_else(TokenIssuers::none),
        ))
    }

    /// The user auth of a dev node: a token is parsed and its claims are used as they are. The mapping of the
    /// `configured` issuer the token's `iss` names applies to them; a token that names none gets the fixed
    /// mapping of `subject` from `sub`, [`UNVERIFIED_ISSUER`] as `issuer` and no other attribute. Nothing about
    /// the token is verified, and no key of an issuer is fetched. Only the dev composition path names this.
    pub fn unverified_claims(configured: Option<TokenIssuers>) -> Self {
        Self(Reading::UnverifiedClaims(
            configured.unwrap_or_else(TokenIssuers::none),
        ))
    }

    /// The attributes of the user `token` names, or why it is refused.
    pub async fn attributes(
        &self,
        token: &BearerToken,
        now: SystemTime,
    ) -> Result<Attributes, IssuedTokenError> {
        match &self.0 {
            Reading::Verified(issuers) => issuers
                .verify(token, now)
                .await
                .inspect_err(|error| log_refusal(issuers, token, error)),
            Reading::UnverifiedClaims(configured) => {
                let jws = UnverifiedJws::parse(token.expose())?;
                if let Some(mapped) =
                    configured.attributes_as_claimed(jws.claims_without_verification())
                {
                    return mapped;
                }
                let mut attributes = Attributes::default();
                if let Some(subject) = jws
                    .claims_without_verification()
                    .get("sub")
                    .and_then(serde_json::Value::as_str)
                {
                    attributes.insert(
                        SUBJECT_ATTRIBUTE.to_owned(),
                        AttributeValue::String(subject.to_owned()),
                    );
                    attributes.insert(
                        ISSUER_ATTRIBUTE.to_owned(),
                        AttributeValue::String(UNVERIFIED_ISSUER.to_owned()),
                    );
                }
                Ok(attributes)
            }
        }
    }

    /// The key-set caches to warm, named by their issuer; none where nothing is verified.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        match &self.0 {
            Reading::Verified(issuers) => issuers.warmup_targets(),
            Reading::UnverifiedClaims(_configured) => Vec::new(),
        }
    }
}

/// Says at the node why a user token was refused: the cause, and the configured issuer the token names where the
/// node trusts it. The cause may quote a value the token chose (its `iss`, its `alg`, its `kid`), shown by
/// [`Untrusted`] escaped and cut; nothing else of the token is logged. The caller is told none of it.
fn log_refusal(issuers: &TokenIssuers, token: &BearerToken, error: &IssuedTokenError) {
    let issuer = issuers.trusted_issuer_of(token).unwrap_or("none trusted");
    if matches!(
        error,
        IssuedTokenError::Keys(JwksCacheError::Fetch(_) | JwksCacheError::KeysUnavailable)
    ) {
        tracing::warn!(%issuer, reason = %error, "the user token was refused: the keys of its issuer are unavailable");
    } else {
        tracing::info!(%issuer, reason = %error, "the user token was refused");
    }
}

#[cfg(test)]
#[path = "user_auth_test.rs"]
mod user_auth_test;
