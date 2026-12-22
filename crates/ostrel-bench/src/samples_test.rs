use std::time::Duration;

use crate::samples::{Row, SummaryError, by_name, summarize};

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
            spread_over_nodes: false,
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

mod spread {
    use std::time::Duration;

    use crate::samples::{
        Aggregate, Row, Spread, SummaryError, aggregate, spread_of_durations, spread_of_rates,
    };

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn row(name: &str, n: usize, p50: u64, p99: u64, max: u64, rate: Option<f64>) -> Row {
        Row {
            name: name.to_owned(),
            n,
            p50: ms(p50),
            p99: ms(p99),
            max: ms(max),
            rate,
            spread_over_nodes: false,
        }
    }

    #[test]
    fn the_median_of_an_odd_count_is_the_middle_value_whatever_the_order() {
        assert_eq!(
            spread_of_durations(&[ms(9), ms(1), ms(5)]).unwrap(),
            Spread {
                median: ms(5),
                min: ms(1),
                max: ms(9)
            }
        );
    }

    #[test]
    fn the_median_of_an_even_count_is_the_mean_of_the_two_middle_values() {
        assert_eq!(
            spread_of_durations(&[ms(8), ms(2), ms(4), ms(100)]).unwrap(),
            Spread {
                median: ms(6),
                min: ms(2),
                max: ms(100)
            }
        );
    }

    #[test]
    fn one_run_is_its_own_median_and_extremes() {
        assert_eq!(
            spread_of_durations(&[ms(7)]).unwrap(),
            Spread {
                median: ms(7),
                min: ms(7),
                max: ms(7)
            }
        );
    }

    #[test]
    fn equal_runs_have_no_spread() {
        assert_eq!(
            spread_of_durations(&[ms(3), ms(3), ms(3), ms(3)]).unwrap(),
            Spread {
                median: ms(3),
                min: ms(3),
                max: ms(3)
            }
        );
    }

    #[test]
    fn no_runs_are_refused() {
        assert_eq!(spread_of_durations(&[]), Err(SummaryError::NoSamples));
        assert_eq!(spread_of_rates(&[]), Err(SummaryError::NoSamples));
    }

    #[test]
    fn rates_have_a_median_and_extremes_too() {
        assert_eq!(
            spread_of_rates(&[300.0, 100.0, 200.0]).unwrap(),
            Spread {
                median: 200.0,
                min: 100.0,
                max: 300.0
            }
        );
        assert_eq!(
            spread_of_rates(&[100.0, 400.0, 200.0, 300.0]).unwrap(),
            Spread {
                median: 250.0,
                min: 100.0,
                max: 400.0
            }
        );
    }

    #[test]
    fn the_runs_of_a_benchmark_are_one_row_of_spreads() {
        let rows = [
            row("unary", 100, 2, 9, 20, Some(500.0)),
            row("unary", 100, 1, 7, 30, Some(700.0)),
            row("unary", 100, 3, 8, 10, Some(600.0)),
        ];

        assert_eq!(
            aggregate(&rows).unwrap(),
            Aggregate {
                name: "unary".to_owned(),
                runs: 3,
                n: 100,
                p50: Spread {
                    median: ms(2),
                    min: ms(1),
                    max: ms(3)
                },
                p99: Spread {
                    median: ms(8),
                    min: ms(7),
                    max: ms(9)
                },
                max: Spread {
                    median: ms(20),
                    min: ms(10),
                    max: ms(30)
                },
                rate: Some(Spread {
                    median: 600.0,
                    min: 500.0,
                    max: 700.0
                }),
                spread_over_nodes: false,
            }
        );
    }

    #[test]
    fn a_benchmark_with_no_rate_has_none_over_its_runs() {
        let rows = [row("pass", 1, 2, 2, 2, None), row("pass", 1, 4, 4, 4, None)];

        assert_eq!(aggregate(&rows).unwrap().rate, None);
    }

    #[test]
    fn no_rows_are_refused() {
        assert_eq!(aggregate(&[]), Err(SummaryError::NoSamples));
    }

    #[test]
    fn rows_of_two_benchmarks_are_refused_by_name() {
        let error =
            aggregate(&[row("a", 1, 1, 1, 1, None), row("b", 1, 1, 1, 1, None)]).unwrap_err();

        assert_eq!(
            error,
            SummaryError::DifferentBenchmarks {
                first: "a".to_owned(),
                other: "b".to_owned()
            }
        );
        assert_eq!(
            error.to_string(),
            "`a` and `b` are not runs of one benchmark"
        );
    }

    #[test]
    fn runs_of_different_sample_counts_are_refused() {
        let error =
            aggregate(&[row("a", 10, 1, 1, 1, None), row("a", 9, 1, 1, 1, None)]).unwrap_err();

        assert_eq!(
            error,
            SummaryError::DifferentSamples {
                name: "a".to_owned(),
                first: 10,
                other: 9
            }
        );
        assert_eq!(error.to_string(), "runs of `a` took 10 and 9 samples");
    }

    #[test]
    fn a_rate_in_only_some_runs_is_refused() {
        let error =
            aggregate(&[row("a", 1, 1, 1, 1, Some(1.0)), row("a", 1, 1, 1, 1, None)]).unwrap_err();

        assert_eq!(
            error,
            SummaryError::RateInSomeRuns {
                name: "a".to_owned()
            }
        );
        assert_eq!(error.to_string(), "only some runs of `a` have a rate");
    }
}

fn named(name: &str) -> Row {
    Row {
        name: name.to_owned(),
        n: 1,
        p50: Duration::ZERO,
        p99: Duration::ZERO,
        max: Duration::ZERO,
        rate: None,
        spread_over_nodes: false,
    }
}

#[test]
fn the_rows_of_the_runs_are_grouped_by_name_in_the_order_they_first_appeared() {
    let runs = [vec![named("b"), named("a")], vec![named("a"), named("b")]];

    let grouped = by_name(&runs);

    assert_eq!(
        grouped
            .iter()
            .map(|(name, rows)| (name.as_str(), rows.len()))
            .collect::<Vec<_>>(),
        [("b", 2), ("a", 2)]
    );
}

#[test]
fn a_row_only_a_later_run_has_is_grouped_with_that_run_alone() {
    let runs = [vec![named("a")], vec![named("a"), named("late")]];

    let grouped = by_name(&runs);

    assert_eq!(
        grouped
            .iter()
            .map(|(name, rows)| (name.as_str(), rows.len()))
            .collect::<Vec<_>>(),
        [("a", 2), ("late", 1)]
    );
}

#[test]
fn no_run_has_no_group() {
    assert_eq!(by_name(&[]), Vec::new());
}

#[test]
fn a_row_is_spread_over_the_nodes_only_when_the_calls_of_every_run_were() {
    let plain = summarize(
        "unary",
        &[Duration::from_millis(1)],
        Some(Duration::from_secs(1)),
    )
    .unwrap();
    assert!(!plain.spread_over_nodes);
    let spread = plain.clone().spread_over_nodes();
    assert!(spread.spread_over_nodes);
    assert!(
        super::aggregate(&[spread.clone(), spread.clone()])
            .unwrap()
            .spread_over_nodes
    );
    assert!(
        !super::aggregate(&[spread, plain])
            .unwrap()
            .spread_over_nodes
    );
}
