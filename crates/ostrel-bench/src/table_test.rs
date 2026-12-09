use std::time::Duration;

use crate::samples::Row;
use crate::table::render;

fn row(name: &str, n: usize, p50: u64, p99: u64, max: u64, rate: Option<f64>) -> Row {
    Row {
        name: name.to_owned(),
        n,
        p50: Duration::from_micros(p50),
        p99: Duration::from_micros(p99),
        max: Duration::from_micros(max),
        rate,
    }
}

#[test]
fn a_table_has_a_header_a_rule_and_a_row_each_aligned_to_the_widest_cell() {
    let rows = [
        row("unary call", 1000, 1250, 4800, 12_000, Some(5123.46)),
        row("waiter pass", 1, 90_000, 90_000, 90_000, None),
    ];

    let table = render(&rows);

    assert_eq!(
        table,
        "\
name        |    n | p50 ms | p99 ms | max ms | rate /s
------------+------+--------+--------+--------+--------
unary call  | 1000 |  1.250 |  4.800 | 12.000 |  5123.5
waiter pass |    1 | 90.000 | 90.000 | 90.000 |       -
"
    );
}

#[test]
fn a_table_of_no_rows_is_the_header_and_the_rule() {
    assert_eq!(
        render(&[]),
        "\
name | n | p50 ms | p99 ms | max ms | rate /s
-----+---+--------+--------+--------+--------
"
    );
}

mod runs {
    use std::time::Duration;

    use crate::samples::{Aggregate, Spread};
    use crate::table::render_runs;

    fn us(median: u64, min: u64, max: u64) -> Spread<Duration> {
        Spread {
            median: Duration::from_micros(median),
            min: Duration::from_micros(min),
            max: Duration::from_micros(max),
        }
    }

    #[test]
    fn a_table_of_runs_shows_each_number_as_its_median_and_its_extremes() {
        let rows = [
            Aggregate {
                name: "unary call".to_owned(),
                runs: 5,
                n: 1000,
                p50: us(1250, 1100, 1400),
                p99: us(4800, 4000, 9000),
                max: us(12_000, 10_000, 31_000),
                rate: Some(Spread {
                    median: 5123.46,
                    min: 4900.0,
                    max: 5200.04,
                }),
            },
            Aggregate {
                name: "waiter pass".to_owned(),
                runs: 1,
                n: 1,
                p50: us(90_000, 90_000, 90_000),
                p99: us(90_000, 90_000, 90_000),
                max: us(90_000, 90_000, 90_000),
                rate: None,
            },
        ];

        let table = render_runs(
            &[
                "cpu affinity: node 0 on 0-1".to_owned(),
                "runs: 5".to_owned(),
            ],
            &rows,
        );

        assert_eq!(
            table,
            "\
cpu affinity: node 0 on 0-1
runs: 5
name        | runs |    n |                 p50 ms |                 p99 ms |                 max ms |                rate /s
------------+------+------+------------------------+------------------------+------------------------+-----------------------
unary call  |    5 | 1000 |    1.250 [1.100-1.400] |    4.800 [4.000-9.000] | 12.000 [10.000-31.000] | 5123.5 [4900.0-5200.0]
waiter pass |    1 |    1 | 90.000 [90.000-90.000] | 90.000 [90.000-90.000] | 90.000 [90.000-90.000] |                      -
"
        );
    }

    #[test]
    fn a_table_of_no_benchmark_is_its_notes_the_header_and_the_rule() {
        let table = render_runs(&[], &[]);

        assert!(table.starts_with("name | runs | n | p50 ms | p99 ms | max ms | rate /s\n"));
        assert_eq!(table.lines().count(), 2);
    }
}
