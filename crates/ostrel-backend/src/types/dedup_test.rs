use std::fmt::Write as _;

use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Outcome, OutcomeCode};

use super::*;

const TERMS: DedupTerms = DedupTerms {
    window: Duration::from_secs(3600),
    max_cached_result_bytes: 8,
};

fn hex(hash: [u8; 32]) -> String {
    hash.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").unwrap();
        hex
    })
}

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn declared_error(retryable: bool) -> Outcome {
    Outcome {
        app_error: Some(AppError {
            r#type: "acme.orders.v1.OutOfStock".to_owned(),
            retryable,
            ..AppError::default()
        }),
        ..outcome(OutcomeCode::AppError)
    }
}

#[test]
fn the_hash_of_empty_text_is_the_sha256_of_nothing() {
    assert_eq!(
        hex(dedup_hash("")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn the_hash_of_text_is_the_sha256_of_its_utf8_bytes() {
    assert_eq!(
        hex(dedup_hash("abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn a_dedup_spec_hashes_its_scope_and_its_key_and_keeps_the_request_hash() {
    let spec = DedupSpec::of("tenant:acme", "order-17", [7; 32]);

    assert_eq!(
        spec,
        DedupSpec {
            scope_hash: dedup_hash("tenant:acme"),
            key_hash: dedup_hash("order-17"),
            request_hash: [7; 32],
        }
    );
}

#[test]
fn a_scope_and_a_key_that_differ_hash_differently_even_when_swapped() {
    let spec = DedupSpec::of("a", "b", [0; 32]);
    let swapped = DedupSpec::of("b", "a", [0; 32]);

    assert_ne!(spec.scope_hash, swapped.scope_hash);
    assert_ne!(spec.key_hash, swapped.key_hash);
}

#[test]
fn an_ok_within_the_limit_completes_the_record_cached() {
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Ok), 8, &TERMS),
        RecordEffect::Complete { cached: true }
    );
}

#[test]
fn an_empty_ok_completes_the_record_cached() {
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Ok), 0, &TERMS),
        RecordEffect::Complete { cached: true }
    );
}

#[test]
fn an_ok_one_byte_over_the_limit_completes_the_record_not_cached() {
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Ok), 9, &TERMS),
        RecordEffect::Complete { cached: false }
    );
}

#[test]
fn a_non_retryable_declared_error_completes_the_record_by_its_size() {
    assert_eq!(
        RecordEffect::of(&declared_error(false), 8, &TERMS),
        RecordEffect::Complete { cached: true }
    );
    assert_eq!(
        RecordEffect::of(&declared_error(false), 9, &TERMS),
        RecordEffect::Complete { cached: false }
    );
}

#[test]
fn a_retryable_declared_error_releases_the_record() {
    assert_eq!(
        RecordEffect::of(&declared_error(true), 1, &TERMS),
        RecordEffect::Release
    );
}

#[test]
fn a_declared_error_that_carries_no_error_releases_the_record() {
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::AppError), 1, &TERMS),
        RecordEffect::Release
    );
}

#[test]
fn an_incomplete_broadcast_completes_the_record_by_the_size_of_its_branch_results() {
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Incomplete), 8, &TERMS),
        RecordEffect::Complete { cached: true }
    );
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Incomplete), 9, &TERMS),
        RecordEffect::Complete { cached: false }
    );
}

#[test]
fn every_other_final_outcome_releases_the_record() {
    for code in [
        OutcomeCode::Unspecified,
        OutcomeCode::Rejected,
        OutcomeCode::Throttled,
        OutcomeCode::Overloaded,
        OutcomeCode::NoResponders,
        OutcomeCode::Unavailable,
        OutcomeCode::ResponderLost,
        OutcomeCode::ResponderFailed,
        OutcomeCode::DeadlineExceeded,
        OutcomeCode::Cancelled,
        OutcomeCode::StreamInterrupted,
        OutcomeCode::IdempotencyConflict,
        OutcomeCode::ResultExpired,
        OutcomeCode::Internal,
    ] {
        assert_eq!(
            RecordEffect::of(&outcome(code), 0, &TERMS),
            RecordEffect::Release,
            "{code:?}"
        );
    }
}

#[test]
fn a_result_exactly_at_the_limit_of_zero_bytes_is_cached_only_when_empty() {
    let none = DedupTerms {
        max_cached_result_bytes: 0,
        ..TERMS
    };

    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Ok), 0, &none),
        RecordEffect::Complete { cached: true }
    );
    assert_eq!(
        RecordEffect::of(&outcome(OutcomeCode::Ok), 1, &none),
        RecordEffect::Complete { cached: false }
    );
}

#[test]
fn the_expiry_of_a_completed_record_is_the_later_of_its_window_and_its_completion() {
    let admitted_at = Ts::try_from(1_000_000).unwrap();
    let window_ends = Ts::try_from(1_000_000 + 3_600_000_000).unwrap();

    assert_eq!(
        TERMS.expiry(admitted_at, Ts::try_from(2_000_000).unwrap()),
        Ok(window_ends),
        "a call that completes within its window"
    );
    let late = Ts::try_from(1_000_000 + 7_200_000_000).unwrap();
    assert_eq!(
        TERMS.expiry(admitted_at, late),
        Ok(late),
        "a call that completes after its window"
    );
}

#[test]
fn a_window_that_ends_beyond_the_backend_time_range_is_an_error() {
    let endless = DedupTerms {
        window: Duration::from_secs(u64::MAX / 2),
        ..TERMS
    };

    assert!(matches!(
        endless.expiry(Ts::try_from(1).unwrap(), Ts::try_from(2).unwrap()),
        Err(TtlError::OutOfRange { .. })
    ));
}

#[test]
fn the_slot_of_a_claim_is_the_slot_of_its_key_whatever_its_scope_and_request() {
    let first = DedupSpec::of("scope-a", "order-1", [1; 32]);
    let second = DedupSpec::of("scope-b", "order-1", [2; 32]);

    assert_eq!(first.slot().get(), 943);
    assert_eq!(second.slot(), first.slot());
}
