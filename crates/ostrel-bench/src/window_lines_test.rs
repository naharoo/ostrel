use crate::postgres_reading::Reading as PostgresReading;
use crate::valkey_reading::Reading;

use super::{NodeCpu, window_lines};

fn report(user: &str, system: &str, evalsha: (u64, u64)) -> String {
    format!(
        "# CPU\r\nused_cpu_sys:{system}\r\nused_cpu_user:{user}\r\n\r\n# Commandstats\r\ncmdstat_evalsha:calls={},usec={},usec_per_call=1.00,rejected_calls=0,failed_calls=0\r\ncmdstat_get:calls=5,usec=10,usec_per_call=2.00,rejected_calls=0,failed_calls=0\r\n",
        evalsha.0, evalsha.1
    )
}

fn valkey() -> (Reading, Reading) {
    (
        Reading::parse(&report("10.000000", "4.000000", (100, 1_000))).expect("readable"),
        Reading::parse(&report("12.500000", "4.250000", (160, 1_900))).expect("readable"),
    )
}

fn postgres() -> (PostgresReading, PostgresReading) {
    (
        PostgresReading::parse("0|0|0|0|0|0|0|0|1000\n", 0).expect("readable"),
        PostgresReading::parse("0|0|0|0|0|0|0|4|3500000\n", 0).expect("readable"),
    )
}

const NODE: NodeCpu = NodeCpu {
    ticks: 7,
    per_second: 100,
};

#[test]
fn a_row_of_calls_is_told_the_window_the_server_wide_per_call_figures_and_the_nodes_cpu_in_that_order()
 {
    let told = window_lines(
        "unary call, 64 in flight",
        Some(30),
        Some(&valkey()),
        None,
        Some(NODE),
    )
    .expect("told");

    assert_eq!(
        told,
        [
            "valkey over unary call, 64 in flight: CPU 2500 ms user, 250 ms system; 60 commands in 900 us".to_owned(),
            "valkey per call over unary call, 64 in flight (server-wide, the nodes' background loops included): 91666.6 us engine CPU, 0.0 commands, 2.0 scripts, 30.0 us of script time (30 calls)".to_owned(),
            "node CPU per call over unary call, 64 in flight: 2333.3 us (7 ticks of 100 a second over 30 calls)".to_owned(),
        ]
    );
}

#[test]
fn a_row_of_no_calls_has_only_the_window_of_each_backend_it_read() {
    let told = window_lines(
        "streams",
        None,
        Some(&valkey()),
        Some(&postgres()),
        Some(NODE),
    )
    .expect("told");

    assert_eq!(told.len(), 2);
    assert!(told[0].starts_with("valkey over streams: "), "{told:?}");
    assert!(told[1].starts_with("postgres over streams: "), "{told:?}");
}

#[test]
fn a_backend_the_rig_did_not_read_has_no_line_and_a_node_it_did_not_read_has_no_cpu_line() {
    assert_eq!(
        window_lines("row", Some(5), None, None, None).expect("told"),
        Vec::<String>::new()
    );
    let told = window_lines("row", Some(5), Some(&valkey()), None, None).expect("told");
    assert_eq!(told.len(), 2);
    assert!(
        told[1].starts_with("valkey per call over row (server-wide"),
        "{told:?}"
    );
}

#[test]
fn a_window_of_no_calls_is_refused_and_never_told_as_a_figure_per_call() {
    let refused = window_lines("row", Some(0), Some(&valkey()), None, None).expect_err("no calls");

    assert_eq!(
        refused.to_string(),
        "a figure per call was asked of a window of no calls"
    );
}

const POSTGRES_BEFORE: &str = "100|2|30|40|5|600|7000|80|9000\n";
const POSTGRES_AFTER: &str = "110|3|33|44|6|650|7900|95|9600\n";

#[test]
fn a_postgres_window_is_told_beside_its_row() {
    let before = PostgresReading::parse(POSTGRES_BEFORE, 12_000).unwrap();
    let after = PostgresReading::parse(POSTGRES_AFTER, 17_000).unwrap();

    let told = window_lines(
        "unary call, 1 in flight",
        None,
        None,
        Some(&(before, after)),
        None,
    )
    .unwrap();

    assert_eq!(
        told,
        [
            "postgres over unary call, 1 in flight: CPU 5 ms; 10 commits, 1 rollbacks; rows 3 inserted, 4 updated, 1 deleted; blocks 900 hit, 50 read (pg_stat_database); 15 statements in 0 ms (pg_stat_statements)"
        ]
    );
}

#[test]
fn a_postgres_reading_that_went_back_fails_the_row() {
    let later = PostgresReading::parse(POSTGRES_AFTER, 17_000).unwrap();
    let earlier = PostgresReading::parse(POSTGRES_BEFORE, 12_000).unwrap();

    assert!(window_lines("row", None, None, Some(&(later, earlier)), None).is_err());
}
