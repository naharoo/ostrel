use std::fmt::Write as _;

use super::*;

fn hex(hash: [u8; 32]) -> String {
    hash.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").unwrap();
        hex
    })
}

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn terms(rate_per_second: f64, burst: u32) -> RateTerms {
    RateTerms::new(rate_per_second, burst).unwrap()
}

#[test]
fn a_quota_key_is_the_sha256_of_the_name_a_zero_byte_and_the_key() {
    assert_eq!(
        hex(quota_key_hash("tenant-rate", "acme")),
        "096dde7022cc866f23f37efeacb35be997b07ef54a858034f9f825ef9effa741"
    );
}

#[test]
fn the_name_and_the_key_cannot_trade_bytes() {
    assert_ne!(quota_key_hash("ab", "c"), quota_key_hash("a", "bc"));
    assert_ne!(quota_key_hash("a", ""), quota_key_hash("", "a"));
}

#[test]
fn the_emission_interval_is_the_reciprocal_of_the_rate_and_the_tolerance_the_burst_less_one_of_it()
{
    let terms = terms(10.0, 3);

    assert_eq!(terms.interval_micros(), 100_000);
    assert_eq!(terms.tolerance_micros(), 200_000);
}

#[test]
fn an_interval_that_is_not_a_whole_number_of_microseconds_is_rounded_up() {
    assert_eq!(terms(3.0, 1).interval_micros(), 333_334);
    assert_eq!(terms(3.0, 2).tolerance_micros(), 333_334);
}

#[test]
fn the_finest_rate_is_one_call_per_microsecond() {
    assert_eq!(terms(1_000_000.0, 1).interval_micros(), 1);
    assert_eq!(
        RateTerms::new(1_000_000.5, 1),
        Err(QuotaTermsError::RateTooFine)
    );
}

#[test]
fn a_rate_that_is_not_a_positive_number_is_refused() {
    for rate in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            RateTerms::new(rate, 1),
            Err(QuotaTermsError::RateNotPositive),
            "rate {rate}"
        );
    }
}

#[test]
fn a_burst_of_zero_is_refused() {
    assert_eq!(RateTerms::new(1.0, 0), Err(QuotaTermsError::ZeroBurst));
}

#[test]
fn a_rate_whose_burst_spans_more_than_a_year_is_refused() {
    assert_eq!(
        RateTerms::new(1e-12, 1),
        Err(QuotaTermsError::RateOutOfRange)
    );
    assert_eq!(
        RateTerms::new(1.0 / 86_400.0, 400),
        Err(QuotaTermsError::RateOutOfRange)
    );
    assert!(RateTerms::new(1.0 / 86_400.0, 365).is_ok());
}

#[test]
fn the_first_call_of_a_key_is_allowed_and_sets_the_arrival_time_one_interval_ahead() {
    let decision = terms(10.0, 1).decide(None, at(1_000_000));

    assert_eq!(
        decision,
        RateDecision::Allowed {
            tat_micros: 1_100_000
        }
    );
}

#[test]
fn a_call_is_allowed_while_the_arrival_time_is_within_the_tolerance_of_now() {
    let terms = terms(10.0, 3);

    assert_eq!(
        terms.decide(Some(1_200_000), at(1_000_000)),
        RateDecision::Allowed {
            tat_micros: 1_300_000
        },
        "the arrival time is exactly the tolerance ahead"
    );
}

#[test]
fn a_call_beyond_the_tolerance_is_denied_with_the_time_left_to_wait() {
    let terms = terms(10.0, 3);

    assert_eq!(
        terms.decide(Some(1_300_000), at(1_000_000)),
        RateDecision::Denied {
            retry_after: Duration::from_millis(100)
        }
    );
    assert_eq!(
        terms.decide(Some(1_300_000), at(1_099_999)),
        RateDecision::Denied {
            retry_after: Duration::from_micros(1)
        }
    );
    assert_eq!(
        terms.decide(Some(1_300_000), at(1_100_000)),
        RateDecision::Allowed {
            tat_micros: 1_400_000
        }
    );
}

#[test]
fn an_arrival_time_in_the_past_counts_as_now() {
    assert_eq!(
        terms(10.0, 3).decide(Some(5), at(1_000_000)),
        RateDecision::Allowed {
            tat_micros: 1_100_000
        }
    );
}

#[test]
fn every_error_says_what_is_wrong_with_the_quota() {
    for (error, message) in [
        (
            QuotaTermsError::RateNotPositive,
            "a rate must be a number above zero",
        ),
        (
            QuotaTermsError::RateTooFine,
            "a rate may not exceed one call per microsecond",
        ),
        (
            QuotaTermsError::RateOutOfRange,
            "a burst at this rate spans more than a year",
        ),
        (QuotaTermsError::ZeroBurst, "a burst must be at least one"),
        (
            QuotaTermsError::ZeroSlots,
            "a concurrency limit must be at least one",
        ),
    ] {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn quota_terms_name_their_quota_and_key() {
    let rate = QuotaTerms::of(&QuotaCheck::Rate {
        name: "tenant-rate".to_owned(),
        key_hash: [7; 32],
        rate_per_second: 1.0,
        burst: 1,
    })
    .unwrap();
    let slots = QuotaTerms::of(&QuotaCheck::Concurrency {
        name: "tenant-calls".to_owned(),
        key_hash: [8; 32],
        max_in_flight: 2,
    })
    .unwrap();

    assert_eq!(
        (rate.name(), rate.key_hash(), slots.name(), slots.key_hash()),
        ("tenant-rate", [7; 32], "tenant-calls", [8; 32])
    );
}

#[test]
fn a_check_names_its_quota() {
    let check = QuotaCheck::Concurrency {
        name: "tenant-calls".to_owned(),
        key_hash: [8; 32],
        max_in_flight: 2,
    };

    assert_eq!(check.name(), "tenant-calls");
}
