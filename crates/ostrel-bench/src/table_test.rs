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
