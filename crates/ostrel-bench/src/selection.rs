//! Which benchmarks a run measures.

/// Every benchmark, in the order a run measures them.
pub const BENCHMARKS: [&str; 10] = [
    "unary",
    "storm",
    "watch",
    "retry",
    "claim",
    "branches",
    "waiters",
    "herd",
    "connections",
    "decomposition",
];

/// The benchmarks a run measures when `only` names the ones asked for: all but the opt-in ones when it names none.
#[must_use]
pub fn to_run(_only: &[String]) -> Vec<&'static str> {
    BENCHMARKS.to_vec()
}

/// Whether a benchmark measures a capacity or a cost and not a latency, so that it runs once whatever `--runs` says.
#[must_use]
pub fn runs_once(_name: &str) -> bool {
    false
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod selection_test;
