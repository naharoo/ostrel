//! Which benchmarks a run measures.

/// Every benchmark, in the order a run measures them.
pub const BENCHMARKS: [&str; 17] = [
    "unary",
    "storm",
    "http",
    "watch",
    "retry",
    "claim",
    "claim-cost",
    "members-share",
    "revision-sweep",
    "branches",
    "waiters",
    "herd",
    "connections",
    "decomposition",
    "streams",
    "stream-window",
    "slow-backend",
];

/// The benchmarks that call the Backend port in process against a Backend of their own, and no node.
pub const IN_PROCESS: [&str; 7] = [
    "claim",
    "claim-cost",
    "members-share",
    "revision-sweep",
    "branches",
    "waiters",
    "herd",
];

/// Whether `name` is a benchmark that calls the Backend port in process.
#[must_use]
pub fn runs_in_process(name: &str) -> bool {
    IN_PROCESS.contains(&name)
}

/// A name `--only` gave that is no benchmark.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{name}` is not a benchmark: {}", BENCHMARKS.join(", "))]
pub struct UnknownBenchmark {
    pub name: String,
}

/// Whether every name asked for is a benchmark.
///
/// # Errors
///
/// The first name that is none.
pub fn check(only: &[String]) -> Result<(), UnknownBenchmark> {
    match only
        .iter()
        .find(|name| !BENCHMARKS.contains(&name.as_str()))
    {
        Some(name) => Err(UnknownBenchmark { name: name.clone() }),
        None => Ok(()),
    }
}

/// The benchmarks that run only when `--only` names them: `storm` is the second half of `unary`, alone, so that a
/// profile of its node is a profile of the calls in flight and not of the serial ones too; `http` is the same calls
/// over an HTTP listener, which a dev node has none of; `slow-backend` is meant to run with `--backend-latency-ms`.
fn opt_in(name: &str) -> bool {
    matches!(name, "storm" | "http" | "revision-sweep" | "slow-backend")
}

/// The benchmarks a run measures when `only` names the ones asked for: all but the opt-in ones when it names none.
#[must_use]
pub fn to_run(only: &[String]) -> Vec<&'static str> {
    BENCHMARKS
        .into_iter()
        .filter(|name| {
            if only.is_empty() {
                !opt_in(name)
            } else {
                only.iter().any(|asked| asked == name)
            }
        })
        .collect()
}

/// Whether a benchmark measures a capacity or a cost and not a latency, so that it runs once whatever `--runs` says.
#[must_use]
pub fn runs_once(name: &str) -> bool {
    matches!(name, "connections" | "decomposition" | "stream-window")
}

#[cfg(test)]
#[path = "selection_test.rs"]
mod selection_test;
