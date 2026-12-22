use std::time::Duration;

use super::{QuietError, in_flight_of, until_quiet};

const NO_PACE: Duration = Duration::ZERO;

#[test]
fn the_calls_in_flight_of_every_node_are_summed() {
    let texts = [
        "ostrel_calls_in_flight{op=\"acme.billing.v1.Invoices/Issue\"} 2\nostrel_calls_in_flight{op=\"other/Op\"} 1\n"
            .to_owned(),
        "ostrel_calls_in_flight{op=\"acme.billing.v1.Invoices/Issue\"} 4\n".to_owned(),
    ];
    assert_eq!(in_flight_of(&texts), 7);
}

#[test]
fn a_gauge_no_node_exposes_counts_none() {
    assert_eq!(
        in_flight_of(&["ostrel_up 1\n".to_owned(), String::new()]),
        0
    );
    assert_eq!(in_flight_of(&[]), 0);
}

#[tokio::test]
async fn a_gauge_that_falls_to_zero_ends_the_wait_at_the_read_that_says_so() {
    let mut reads = vec![3_u64, 2, 0, 9];
    reads.reverse();
    let mut taken = 0_usize;
    let waited = until_quiet(10, NO_PACE, async || {
        taken += 1;
        reads.pop().ok_or_else(|| "read too often".to_owned())
    })
    .await;
    assert_eq!(waited, Ok(()));
    assert_eq!(taken, 3);
}

#[tokio::test]
async fn a_gauge_that_is_zero_at_once_is_read_once() {
    let mut taken = 0_usize;
    let waited = until_quiet(10, NO_PACE, async || {
        taken += 1;
        Ok(0)
    })
    .await;
    assert_eq!(waited, Ok(()));
    assert_eq!(taken, 1);
}

#[tokio::test]
async fn a_gauge_that_never_falls_fails_after_exactly_the_reads_allowed_with_the_last_it_saw() {
    let mut taken = 0_usize;
    let waited = until_quiet(4, NO_PACE, async || {
        taken += 1;
        Ok(u64::try_from(10 - taken).map_err(|error| error.to_string())?)
    })
    .await;
    assert_eq!(waited, Err(QuietError::NeverQuiet { polls: 4, last: 6 }));
    assert_eq!(taken, 4);
    assert_eq!(
        QuietError::NeverQuiet { polls: 4, last: 6 }.to_string(),
        "6 calls were still in flight after 4 reads of the nodes"
    );
}

#[tokio::test]
async fn a_read_that_fails_ends_the_wait_with_its_reason_at_once() {
    let mut taken = 0_usize;
    let waited = until_quiet(4, NO_PACE, async || {
        taken += 1;
        Err("node b did not answer /metrics".to_owned())
    })
    .await;
    assert_eq!(
        waited,
        Err(QuietError::Unreadable(
            "node b did not answer /metrics".to_owned()
        ))
    );
    assert_eq!(taken, 1);
}
