use super::*;

fn asked(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_run_that_names_nothing_measures_every_benchmark_but_storm_and_http_in_order() {
    assert_eq!(
        to_run(&[]),
        [
            "unary",
            "watch",
            "retry",
            "claim",
            "claim-cost",
            "members-share",
            "branches",
            "waiters",
            "herd",
            "connections",
            "decomposition",
            "streams",
            "stream-window"
        ]
    );
}

#[test]
fn naming_http_measures_http_alone() {
    assert_eq!(to_run(&asked(&["http"])), ["http"]);
}

#[test]
fn naming_revision_sweep_measures_it_alone_and_a_run_that_names_nothing_leaves_it_out() {
    assert_eq!(to_run(&asked(&["revision-sweep"])), ["revision-sweep"]);
    assert!(!to_run(&[]).contains(&"revision-sweep"));
}

#[test]
fn naming_slow_backend_measures_it_alone_and_a_run_that_names_nothing_leaves_it_out() {
    assert_eq!(to_run(&asked(&["slow-backend"])), ["slow-backend"]);
    assert!(!to_run(&[]).contains(&"slow-backend"));
}

#[test]
fn naming_storm_measures_storm_alone() {
    assert_eq!(to_run(&asked(&["storm"])), ["storm"]);
}

#[test]
fn naming_unary_measures_unary_and_not_storm() {
    assert_eq!(to_run(&asked(&["unary"])), ["unary"]);
}

#[test]
fn several_names_measure_those_benchmarks_in_the_order_of_the_run_not_of_the_names() {
    assert_eq!(
        to_run(&asked(&["retry", "storm", "unary"])),
        ["unary", "storm", "retry"]
    );
}

#[test]
fn a_name_that_is_no_benchmark_is_refused_naming_it_and_the_ones_there_are() {
    let refused = check(&asked(&["unary", "stormy"])).unwrap_err();

    assert_eq!(
        refused,
        UnknownBenchmark {
            name: "stormy".to_owned()
        }
    );
    assert_eq!(
        refused.to_string(),
        "`stormy` is not a benchmark: unary, storm, http, watch, retry, claim, claim-cost, members-share, revision-sweep, branches, waiters, herd, connections, decomposition, streams, stream-window, slow-backend"
    );
}

#[test]
fn every_benchmark_name_is_accepted() {
    assert_eq!(check(&asked(&BENCHMARKS)), Ok(()));
    assert_eq!(check(&[]), Ok(()));
}

#[test]
fn only_the_capacity_and_cost_benchmarks_run_once() {
    let once: Vec<&str> = BENCHMARKS
        .into_iter()
        .filter(|name| runs_once(name))
        .collect();

    assert_eq!(once, ["connections", "decomposition", "stream-window"]);
}

#[test]
fn the_benchmarks_that_call_the_backend_port_in_process_are_seven_and_no_node_serves_them() {
    let in_process: Vec<&str> = BENCHMARKS
        .into_iter()
        .filter(|name| runs_in_process(name))
        .collect();

    assert_eq!(
        in_process,
        [
            "claim",
            "claim-cost",
            "members-share",
            "revision-sweep",
            "branches",
            "waiters",
            "herd"
        ]
    );
}
