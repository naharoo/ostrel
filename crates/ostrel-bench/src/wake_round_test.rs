use std::time::{Duration, Instant};

use crate::wake_round::WakeRound;

const MS: Duration = Duration::from_millis(1);

#[test]
fn a_round_without_claims_has_none_and_is_not_settled() {
    let round = WakeRound::new();

    assert_eq!(round.claims(), 0);
    assert_eq!(round.taken(), 0);
    assert_eq!(round.time(), Duration::ZERO);
    assert_eq!(round.first_taken(), None);
    assert!(!round.is_settled());
}

#[test]
fn claims_are_counted_and_their_times_and_takings_summed() {
    let start = Instant::now();
    let mut round = WakeRound::new();

    round.record(start, 3 * MS, 1);
    round.record(start + MS, 4 * MS, 0);

    assert_eq!(round.claims(), 2);
    assert_eq!(round.taken(), 1);
    assert_eq!(round.time(), 7 * MS);
}

#[test]
fn the_first_taking_is_the_earliest_end_of_a_claim_that_took_something() {
    let start = Instant::now();
    let mut round = WakeRound::new();

    round.record(start + 5 * MS, MS, 1);
    round.record(start + 2 * MS, MS, 1);
    round.record(start, MS, 0);

    assert_eq!(round.first_taken(), Some(start + 2 * MS));
}

#[test]
fn a_round_counts_the_chains_it_began_and_the_ones_still_running() {
    let mut round = WakeRound::new();

    round.chain_began();
    round.chain_began();
    round.chain_ended();

    assert_eq!(round.chains(), 2);
    assert_eq!(round.open_chains(), 1);
}

#[test]
fn a_taking_with_every_chain_ended_settles_a_round() {
    let start = Instant::now();
    let mut round = WakeRound::new();

    round.chain_began();
    round.record(start, MS, 1);
    round.chain_ended();

    assert!(round.is_settled());
}

#[test]
fn a_chain_still_running_keeps_a_round_unsettled_even_when_a_claim_found_nothing() {
    let start = Instant::now();
    let mut round = WakeRound::new();

    round.chain_began();
    round.chain_began();
    round.record(start, MS, 1);
    round.record(start + MS, MS, 0);
    round.chain_ended();

    assert!(!round.is_settled());
}

#[test]
fn the_last_chain_to_end_settles_the_round() {
    let start = Instant::now();
    let mut round = WakeRound::new();

    round.chain_began();
    round.chain_began();
    round.record(start, MS, 1);
    round.chain_ended();
    round.record(start + MS, MS, 0);
    round.chain_ended();

    assert!(round.is_settled());
}

#[test]
fn chains_that_ended_without_a_taking_do_not_settle_a_round() {
    let mut round = WakeRound::new();

    round.chain_began();
    round.record(Instant::now(), MS, 0);
    round.chain_ended();

    assert!(!round.is_settled());
}

#[test]
fn a_taking_before_any_chain_began_does_not_settle_a_round() {
    let mut round = WakeRound::new();

    round.record(Instant::now(), MS, 1);

    assert!(!round.is_settled());
}
