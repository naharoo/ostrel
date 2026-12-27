use std::time::Duration;

use crate::samples::Row;

use super::{Loaded, unary_rows};

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn served(calls: &[(&str, u64)]) -> Vec<(String, Duration)> {
    calls
        .iter()
        .map(|(order, took)| ((*order).to_owned(), ms(*took)))
        .collect()
}

fn handled(order: &str, millis: u64) -> String {
    format!("handled {order} {}", millis * 1_000_000)
}

fn row(name: &str, p50: u64) -> Row {
    Row {
        name: name.to_owned(),
        n: 3,
        p50: ms(p50),
        p99: ms(p50),
        max: ms(p50),
        rate: Some(1.0),
        spread_over_nodes: true,
    }
}

fn reported() -> Vec<String> {
    vec![
        handled("s0", 1),
        handled("s1", 2),
        handled("s2", 3),
        handled("a0", 10),
        handled("a1", 10),
        handled("a2", 10),
        handled("b0", 20),
        handled("b1", 20),
        handled("b2", 20),
    ]
}

fn loaded() -> Vec<Loaded> {
    vec![
        Loaded {
            in_flight: 64,
            row: row("unary call, 64 in flight", 200),
            served: served(&[("a0", 100), ("a1", 200), ("a2", 300)]),
        },
        Loaded {
            in_flight: 256,
            row: row("unary call, 256 in flight", 700),
            served: served(&[("b0", 500), ("b1", 700), ("b2", 900)]),
        },
    ]
}

#[test]
fn every_row_of_calls_is_followed_by_the_added_latency_of_those_calls_and_no_others() {
    let rows = unary_rows(
        &served(&[("s0", 10), ("s1", 20), ("s2", 30)]),
        Duration::from_secs(1),
        loaded(),
        &reported(),
    )
    .expect("the rows are made");

    let summary: Vec<(&str, usize, Duration, Duration)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.n, row.p50, row.max))
        .collect();
    assert_eq!(
        summary,
        [
            ("unary call, 1 in flight", 3, ms(20), ms(30)),
            ("unary added latency, 1 in flight", 3, ms(18), ms(27)),
            ("unary call, 64 in flight", 3, ms(200), ms(200)),
            ("unary added latency, 64 in flight", 3, ms(190), ms(290)),
            ("unary call, 256 in flight", 3, ms(700), ms(700)),
            ("unary added latency, 256 in flight", 3, ms(680), ms(880)),
        ]
    );
    assert_eq!(rows[0].rate, Some(3.0));
    assert!(rows[0].spread_over_nodes);
    assert_eq!(rows[2], row("unary call, 64 in flight", 200));
    assert_eq!(rows[1].rate, None);
}

#[test]
fn a_call_whose_handler_reported_no_time_fails_the_rows_naming_its_order() {
    let mut lines = reported();
    lines.retain(|line| !line.starts_with("handled b1 "));

    let failed = unary_rows(
        &served(&[("s0", 10), ("s1", 20), ("s2", 30)]),
        Duration::from_secs(1),
        loaded(),
        &lines,
    )
    .expect_err("b1 has no handler time");

    assert_eq!(
        failed.to_string(),
        "the Responder reported no handler time for `b1`"
    );
}
