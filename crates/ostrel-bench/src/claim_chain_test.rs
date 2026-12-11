use std::time::Duration;

use crate::claim_chain::{ClaimChain, Step};

const MS: Duration = Duration::from_millis(1);

#[test]
fn a_chain_without_claims_has_none_and_took_no_time() {
    let chain = ClaimChain::new();

    assert_eq!(chain.claims(), 0);
    assert_eq!(chain.time(), Duration::ZERO);
}

#[test]
fn a_claim_that_took_nothing_and_answered_a_continuation_goes_on() {
    assert_eq!(
        ClaimChain::new().record(MS, 0, true),
        Step::Continue
    );
}

#[test]
fn a_claim_that_took_the_invocation_ends_the_chain_taken() {
    assert_eq!(ClaimChain::new().record(MS, 1, false), Step::Taken);
}

#[test]
fn a_claim_that_took_the_invocation_and_still_answers_a_continuation_is_taken() {
    assert_eq!(ClaimChain::new().record(MS, 1, true), Step::Taken);
}

#[test]
fn a_claim_that_took_more_than_one_is_told_how_many() {
    assert_eq!(ClaimChain::new().record(MS, 3, false), Step::TookMore(3));
}

#[test]
fn a_claim_that_took_nothing_and_has_no_continuation_found_nothing_to_reach() {
    assert_eq!(ClaimChain::new().record(MS, 0, false), Step::Nothing);
}

#[test]
fn every_claim_is_counted_and_its_time_summed() {
    let mut chain = ClaimChain::new();

    chain.record(2 * MS, 0, true);
    chain.record(3 * MS, 0, true);
    chain.record(5 * MS, 1, false);

    assert_eq!(chain.claims(), 3);
    assert_eq!(chain.time(), 10 * MS);
}
