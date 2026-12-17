use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

use crate::untrusted::Untrusted;

/// The registered-claim rules every verified JWT must satisfy for one issuer and audience.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimRules<'a> {
    /// `iss` must equal it exactly.
    pub issuer: &'a str,
    /// `aud`, a string or an array of strings, must contain it.
    pub audience: &'a str,
    pub clock_skew: Duration,
    /// How far ahead of the clock an `iat` may be beyond `clock_skew`; `exp` and `nbf` get none of it.
    pub issued_at_leeway: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClaimError {
    #[error("the `{claim}` claim is missing")]
    MissingClaim { claim: &'static str },
    #[error("the `{claim}` claim has the wrong type or range")]
    InvalidClaim { claim: &'static str },
    #[error("issued by {}, not by the expected issuer", Untrusted::new(found))]
    IssuerMismatch { found: String },
    #[error("not issued for this audience")]
    AudienceMismatch,
    #[error("the token has expired")]
    Expired,
    #[error("the token is not valid yet")]
    NotYetValid,
    #[error("the token was issued in the future")]
    IssuedInFuture,
}

impl ClaimRules<'_> {
    /// Checks `iss`, `aud`, `exp` (required), `nbf` and `iat` (when present) at `now`, tolerating `clock_skew` either
    /// way (and an `iat` ahead by `issued_at_leeway`); returns the expiry.
    pub fn check(
        &self,
        claims: &Map<String, Value>,
        now: SystemTime,
    ) -> Result<SystemTime, ClaimError> {
        self.check_issuer(claims)?;
        self.check_audience(claims)?;
        let expires_at =
            numeric_date(claims, "exp")?.ok_or(ClaimError::MissingClaim { claim: "exp" })?;
        let not_before = numeric_date(claims, "nbf")?;
        let issued_at = numeric_date(claims, "iat")?;
        if expires_at
            .checked_add(self.clock_skew)
            .is_some_and(|limit| now >= limit)
        {
            return Err(ClaimError::Expired);
        }
        let latest_acceptable = now + self.clock_skew;
        if not_before.is_some_and(|not_before| not_before > latest_acceptable) {
            return Err(ClaimError::NotYetValid);
        }
        let latest_issue = now + self.clock_skew.max(self.issued_at_leeway);
        if issued_at.is_some_and(|issued_at| issued_at > latest_issue) {
            return Err(ClaimError::IssuedInFuture);
        }
        Ok(expires_at)
    }

    fn check_issuer(&self, claims: &Map<String, Value>) -> Result<(), ClaimError> {
        let issuer = claims
            .get("iss")
            .ok_or(ClaimError::MissingClaim { claim: "iss" })?
            .as_str()
            .ok_or(ClaimError::InvalidClaim { claim: "iss" })?;
        if issuer == self.issuer {
            Ok(())
        } else {
            Err(ClaimError::IssuerMismatch {
                found: issuer.to_owned(),
            })
        }
    }

    fn check_audience(&self, claims: &Map<String, Value>) -> Result<(), ClaimError> {
        let invalid = ClaimError::InvalidClaim { claim: "aud" };
        let audiences: Vec<&str> = match claims.get("aud") {
            None => return Err(ClaimError::MissingClaim { claim: "aud" }),
            Some(Value::String(audience)) => vec![audience.as_str()],
            Some(Value::Array(audiences)) => audiences
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()
                .ok_or(invalid)?,
            Some(_) => return Err(invalid),
        };
        if audiences.contains(&self.audience) {
            Ok(())
        } else {
            Err(ClaimError::AudienceMismatch)
        }
    }
}

/// A JWT `NumericDate`: non-negative seconds since the epoch, possibly fractional.
fn numeric_date(
    claims: &Map<String, Value>,
    claim: &'static str,
) -> Result<Option<SystemTime>, ClaimError> {
    let Some(value) = claims.get(claim) else {
        return Ok(None);
    };
    let invalid = ClaimError::InvalidClaim { claim };
    let since_epoch = match value.as_u64() {
        Some(seconds) => Duration::from_secs(seconds),
        None => value
            .as_f64()
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
            .ok_or(invalid.clone())?,
    };
    SystemTime::UNIX_EPOCH
        .checked_add(since_epoch)
        .map(Some)
        .ok_or(invalid)
}

#[cfg(test)]
#[path = "claims_test.rs"]
mod claims_test;
