use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::test_support::{at, object};

const NOW: u64 = 1_000_000;

fn rules() -> ClaimRules<'static> {
    ClaimRules {
        issuer: "https://issuer.example",
        audience: "ostrel",
        clock_skew: Duration::from_secs(30),
        issued_at_leeway: Duration::ZERO,
    }
}

fn valid() -> Value {
    json!({"iss": "https://issuer.example", "aud": "ostrel", "exp": NOW + 600})
}

fn with(member: &str, value: Value) -> Value {
    let mut claims = valid();
    claims[member] = value;
    claims
}

fn without(member: &str) -> Value {
    let mut claims = valid();
    claims.as_object_mut().unwrap().remove(member);
    claims
}

fn check(claims: Value) -> Result<SystemTime, ClaimError> {
    rules().check(&object(claims), at(NOW))
}

#[test]
fn check_accepts_valid_claims_and_returns_the_expiry() {
    assert_eq!(check(valid()), Ok(at(NOW + 600)));
}

#[test]
fn the_issuer_a_token_names_is_shown_escaped_and_cut() {
    let forged = check(with("iss", json!("https://x.example\nINFO forged"))).unwrap_err();
    let flood = check(with("iss", json!("i".repeat(10_000)))).unwrap_err();

    assert_eq!(
        forged.to_string(),
        r#"issued by "https://x.example\nINFO forged", not by the expected issuer"#
    );
    assert_eq!(
        flood.to_string(),
        format!(
            r#"issued by "{}"…, not by the expected issuer"#,
            "i".repeat(64)
        )
    );
}

#[test]
fn check_requires_the_issuer_to_match_exactly() {
    assert_eq!(
        check(with("iss", json!("https://issuer.example/"))),
        Err(ClaimError::IssuerMismatch {
            found: "https://issuer.example/".to_owned()
        })
    );
    assert_eq!(
        check(without("iss")),
        Err(ClaimError::MissingClaim { claim: "iss" })
    );
    assert_eq!(
        check(with("iss", json!(["https://issuer.example"]))),
        Err(ClaimError::InvalidClaim { claim: "iss" })
    );
}

#[test]
fn check_accepts_an_audience_array_containing_the_audience() {
    assert_eq!(
        check(with("aud", json!(["other", "ostrel"]))),
        Ok(at(NOW + 600))
    );
}

#[test]
fn check_rejects_an_audience_that_does_not_contain_the_audience() {
    assert_eq!(
        check(with("aud", json!("other"))),
        Err(ClaimError::AudienceMismatch)
    );
    assert_eq!(
        check(with("aud", json!(["other"]))),
        Err(ClaimError::AudienceMismatch)
    );
    assert_eq!(
        check(with("aud", json!([]))),
        Err(ClaimError::AudienceMismatch)
    );
}

#[test]
fn check_rejects_a_missing_or_malformed_audience() {
    assert_eq!(
        check(without("aud")),
        Err(ClaimError::MissingClaim { claim: "aud" })
    );
    assert_eq!(
        check(with("aud", json!(5))),
        Err(ClaimError::InvalidClaim { claim: "aud" })
    );
    assert_eq!(
        check(with("aud", json!(["ostrel", 5]))),
        Err(ClaimError::InvalidClaim { claim: "aud" })
    );
}

#[test]
fn check_requires_exp() {
    assert_eq!(
        check(without("exp")),
        Err(ClaimError::MissingClaim { claim: "exp" })
    );
}

#[test]
fn check_rejects_time_claims_that_are_not_non_negative_numbers() {
    for member in ["exp", "nbf", "iat"] {
        for value in [json!("1000600"), json!(-1), json!(null), json!(1e300)] {
            assert_eq!(
                check(with(member, value.clone())),
                Err(ClaimError::InvalidClaim { claim: member }),
                "{member} = {value}"
            );
        }
    }
}

#[test]
fn check_accepts_an_expired_token_within_the_clock_skew() {
    assert_eq!(check(with("exp", json!(NOW - 29))), Ok(at(NOW - 29)));
}

#[test]
fn check_rejects_a_token_expired_by_the_clock_skew_or_more() {
    assert_eq!(
        check(with("exp", json!(NOW - 30))),
        Err(ClaimError::Expired)
    );
    assert_eq!(
        check(with("exp", json!(NOW - 600))),
        Err(ClaimError::Expired)
    );
}

#[test]
fn check_accepts_fractional_numeric_dates() {
    assert_eq!(
        check(with("exp", json!(1_000_600.75))),
        Ok(at(NOW + 600) + Duration::from_millis(750))
    );
}

#[test]
fn check_accepts_nbf_up_to_the_clock_skew_in_the_future() {
    assert_eq!(check(with("nbf", json!(NOW + 30))), Ok(at(NOW + 600)));
}

#[test]
fn check_rejects_nbf_beyond_the_clock_skew() {
    assert_eq!(
        check(with("nbf", json!(NOW + 31))),
        Err(ClaimError::NotYetValid)
    );
}

#[test]
fn check_accepts_iat_up_to_the_clock_skew_in_the_future() {
    assert_eq!(check(with("iat", json!(NOW + 30))), Ok(at(NOW + 600)));
}

#[test]
fn check_rejects_iat_beyond_the_clock_skew() {
    assert_eq!(
        check(with("iat", json!(NOW + 31))),
        Err(ClaimError::IssuedInFuture)
    );
}

#[test]
fn check_with_zero_skew_expires_exactly_at_exp() {
    let strict = ClaimRules {
        clock_skew: Duration::ZERO,
        issued_at_leeway: Duration::ZERO,
        ..rules()
    };
    assert_eq!(
        strict.check(&object(with("exp", json!(NOW))), at(NOW)),
        Err(ClaimError::Expired)
    );
    assert_eq!(
        strict.check(&object(with("exp", json!(NOW + 1))), at(NOW)),
        Ok(at(NOW + 1))
    );
}

#[test]
fn check_treats_a_clock_before_the_epoch_as_the_epoch() {
    let before_epoch = SystemTime::UNIX_EPOCH - Duration::from_secs(10);
    assert_eq!(
        rules().check(&object(with("exp", json!(1))), before_epoch),
        Ok(at(1))
    );
}

fn with_leeway_only() -> ClaimRules<'static> {
    ClaimRules {
        clock_skew: Duration::ZERO,
        issued_at_leeway: Duration::from_secs(10),
        ..rules()
    }
}

#[test]
fn the_issue_time_leeway_stretches_the_issue_time_and_nothing_else() {
    let rules = with_leeway_only();
    assert_eq!(
        rules.check(&object(with("iat", json!(NOW + 10))), at(NOW)),
        Ok(at(NOW + 600))
    );
    assert_eq!(
        rules.check(&object(with("iat", json!(NOW + 11))), at(NOW)),
        Err(ClaimError::IssuedInFuture)
    );
    assert_eq!(
        rules.check(&object(with("nbf", json!(NOW + 1))), at(NOW)),
        Err(ClaimError::NotYetValid)
    );
    assert_eq!(
        rules.check(&object(with("exp", json!(NOW))), at(NOW)),
        Err(ClaimError::Expired)
    );
}

#[test]
fn a_clock_skew_larger_than_the_issue_time_leeway_still_applies_to_the_issue_time() {
    let rules = ClaimRules {
        issued_at_leeway: Duration::from_secs(10),
        ..rules()
    };
    assert_eq!(
        rules.check(&object(with("iat", json!(NOW + 30))), at(NOW)),
        Ok(at(NOW + 600))
    );
    assert_eq!(
        rules.check(&object(with("iat", json!(NOW + 31))), at(NOW)),
        Err(ClaimError::IssuedInFuture)
    );
}
