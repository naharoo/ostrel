use std::time::Duration;

use crate::samples::{Row, SummaryError, summarize};

fn millis(values: impl IntoIterator<Item = u64>) -> Vec<Duration> {
    values.into_iter().map(Duration::from_millis).collect()
}

#[test]
fn the_percentiles_of_a_hundred_samples_are_the_fiftieth_and_the_ninety_ninth_in_order() {
    let mut shuffled: Vec<u64> = (1..=100).rev().collect();
    shuffled.swap(3, 77);

    let row = summarize("unary", &millis(shuffled), None).unwrap();

    assert_eq!(
        row,
        Row {
            name: "unary".to_owned(),
            n: 100,
            p50: Duration::from_millis(50),
            p99: Duration::from_millis(99),
            max: Duration::from_millis(100),
            rate: None,
        }
    );
}

#[test]
fn a_percentile_is_the_smallest_sample_that_covers_that_share_of_them() {
    let row = summarize("two hundred", &millis(1..=200), None).unwrap();

    assert_eq!(
        (row.p50, row.p99, row.max),
        (
            Duration::from_millis(100),
            Duration::from_millis(198),
            Duration::from_millis(200)
        )
    );
}

#[test]
fn one_sample_is_every_percentile_and_the_maximum() {
    let row = summarize("one", &millis([7]), None).unwrap();

    assert_eq!(
        (row.n, row.p50, row.p99, row.max),
        (
            1,
            Duration::from_millis(7),
            Duration::from_millis(7),
            Duration::from_millis(7)
        )
    );
}

#[test]
fn the_rate_is_the_samples_over_the_time_they_took() {
    let row = summarize("rate", &millis(1..=50), Some(Duration::from_millis(500))).unwrap();

    assert_eq!(row.rate, Some(100.0));
}

#[test]
fn no_samples_are_refused() {
    assert_eq!(summarize("none", &[], None), Err(SummaryError::NoSamples));
}

#[test]
fn a_rate_over_no_time_is_refused() {
    assert_eq!(
        summarize("instant", &millis([1]), Some(Duration::ZERO)),
        Err(SummaryError::NoTime)
    );
}
