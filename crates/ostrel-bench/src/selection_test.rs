use super::*;

fn asked(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_run_that_names_nothing_measures_every_benchmark_but_storm_in_order() {
    assert_eq!(
        to_run(&[]),
        [
            "unary",
            "watch",
            "retry",
            "claim",
            "branches",
            "waiters",
            "herd",
            "connections",
            "decomposition"
        ]
    );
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
fn a_name_that_is_no_benchmark_measures_nothing() {
    assert_eq!(to_run(&asked(&["stormy"])), Vec::<&str>::new());
}

#[test]
fn only_the_capacity_and_cost_benchmarks_run_once() {
    for name in BENCHMARKS {
        assert_eq!(
            runs_once(name),
            matches!(name, "connections" | "decomposition"),
            "{name}"
        );
    }
}
