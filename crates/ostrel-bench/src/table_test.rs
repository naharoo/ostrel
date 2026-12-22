use std::time::Duration;

use crate::samples::{Aggregate, Spread};
use crate::table::{per_node_lines, progress_line, render_runs, run_notes};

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
            spread_over_nodes: false,
        },
        Aggregate {
            name: "waiter pass".to_owned(),
            runs: 1,
            n: 1,
            p50: us(90_000, 90_000, 90_000),
            p99: us(90_000, 90_000, 90_000),
            max: us(90_000, 90_000, 90_000),
            rate: None,
            spread_over_nodes: false,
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

#[test]
fn the_notes_give_the_cpus_the_runs_and_say_the_connections_benchmark_runs_once() {
    assert_eq!(
        run_notes("cpu affinity: node 0 on 0-1", 5),
        [
            "cpu affinity: node 0 on 0-1",
            "runs: 5 of each benchmark, each on a rig of its own; every number is median [min-max] over them",
            "connections: measured once on each Backend whatever the runs, as a capacity and not a latency",
        ]
    );
}

#[test]
fn the_progress_line_of_a_benchmark_that_ran_five_times_counts_to_five() {
    assert_eq!(
        progress_line("redis", "unary", 2, 5),
        "[redis] unary, run 2 of 5 ..."
    );
}

#[test]
fn the_progress_line_of_a_benchmark_that_runs_once_counts_to_one() {
    assert_eq!(
        progress_line("memory", "connections", 1, 1),
        "[memory] connections, run 1 of 1 ..."
    );
}

fn row(name: &str, rate: Option<Spread<f64>>) -> Aggregate {
    Aggregate {
        name: name.to_owned(),
        runs: 2,
        n: 100,
        p50: us(1, 1, 1),
        p99: us(1, 1, 1),
        max: us(1, 1, 1),
        rate,
        spread_over_nodes: false,
    }
}

fn spread_row(name: &str, rate: Option<Spread<f64>>) -> Aggregate {
    Aggregate {
        spread_over_nodes: true,
        ..row(name, rate)
    }
}

#[test]
fn a_row_with_a_rate_is_told_in_all_and_for_each_node() {
    let rows = [
        spread_row(
            "[redis] unary call, 64 in flight",
            Some(Spread {
                median: 9000.0,
                min: 6000.0,
                max: 12_000.0,
            }),
        ),
        row("[redis] call watch open, 1 parties", None),
    ];
    assert_eq!(
        per_node_lines(&rows, 3),
        [
            "per node, over 3 nodes: [redis] unary call, 64 in flight: 9000.0 /s entered in all [6000.0-12000.0], 3000.0 /s entered at each [2000.0-4000.0]"
        ]
    );
}

#[test]
fn a_rig_of_no_node_has_no_per_node_figure() {
    let rows = [row(
        "x",
        Some(Spread {
            median: 1.0,
            min: 1.0,
            max: 1.0,
        }),
    )];
    assert_eq!(per_node_lines(&rows, 0), Vec::<String>::new());
}

#[test]
fn only_a_row_whose_load_is_spread_over_the_nodes_is_divided_among_them() {
    let rate = Some(Spread {
        median: 600.0,
        min: 600.0,
        max: 600.0,
    });
    let rows = [
        row("[redis] unary call, 64 in flight", rate),
        spread_row("[redis] a row whatever its name", rate),
        row("[redis] request-stream: time between two items read", rate),
    ];
    assert_eq!(
        per_node_lines(&rows, 3),
        [
            "per node, over 3 nodes: [redis] a row whatever its name: 600.0 /s entered in all [600.0-600.0], 200.0 /s entered at each [200.0-200.0]"
        ]
    );
}
