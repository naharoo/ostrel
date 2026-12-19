//! The scenarios the repository ships under `sdks/conformance/scenarios`, held to what makes a suite an oracle:
//! every file loads and is listed in the index, every scenario passes against the Rust SDK, and none of them
//! passes against a driver that does nothing, which would be a scenario that cannot fail.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ostrel_sdk_conformance::runner::{Options, run};
use ostrel_sdk_conformance::scenario::Scenario;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const RUST_DRIVER: &str = env!("CARGO_BIN_EXE_ostrel-sdk-conformance-rust-driver");
const IDLE_DRIVER: &str = env!("CARGO_BIN_EXE_ostrel-sdk-conformance-selftest-driver");

/// The bound after which a step of a scenario that should pass fails, saying what it waited for.
const GRACE: Duration = Duration::from_secs(60);

/// The bound of a run that is meant to fail because nothing happens: it decides how soon the failure is reported.
const BOUND_OF_AN_IDLE_RUN: Duration = Duration::from_secs(1);

/// How many scenarios are played at once; each has a scripted node and a driver of its own.
const PLAYED_AT_ONCE: usize = 6;

fn conformance_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdks/conformance")
}

fn shipped() -> Vec<Scenario> {
    Scenario::load_directory(&conformance_directory().join("scenarios"))
        .unwrap_or_else(|error| panic!("the shipped scenarios do not load: {error}"))
}

/// Plays every shipped scenario against `driver` and says how each ended.
async fn played_against(driver: &str, bound: Duration) -> Vec<(String, Result<(), String>)> {
    let permits = Arc::new(Semaphore::new(PLAYED_AT_ONCE));
    let mut running = JoinSet::new();
    for scenario in shipped() {
        let options = Options {
            driver_command: driver.to_owned(),
            bound,
        };
        let permits = Arc::clone(&permits);
        running.spawn(async move {
            let _permit = permits.acquire_owned().await;
            let result = run(&scenario, &options)
                .await
                .map_err(|failure| failure.message);
            (scenario.name, result)
        });
    }
    let mut played = Vec::new();
    while let Some(ended) = running.join_next().await {
        played.push(ended.unwrap_or_else(|error| panic!("a scenario run was lost: {error}")));
    }
    played.sort_by(|left, right| left.0.cmp(&right.0));
    played
}

#[test]
fn the_shipped_scenarios_load_and_there_are_some_of_each_side() {
    let names: Vec<String> = shipped()
        .into_iter()
        .map(|scenario| scenario.name)
        .collect();
    assert_ne!(names.len(), 0);
    let directory = conformance_directory().join("scenarios");
    for side in ["caller", "responder"] {
        let files = std::fs::read_dir(directory.join(side))
            .unwrap_or_else(|error| panic!("{side}: {error}"))
            .count();
        assert_ne!(files, 0, "no scenario under {side}");
    }
}

#[test]
fn every_shipped_scenario_is_listed_in_the_index_and_the_index_lists_no_other() {
    let readme = std::fs::read_to_string(conformance_directory().join("README.md")).unwrap();
    let listed: BTreeSet<String> = readme
        .lines()
        .filter_map(|line| line.strip_prefix("- `"))
        .filter_map(|rest| rest.split_once("`: "))
        .map(|(name, _what)| name.to_owned())
        .collect();
    let on_disk: BTreeSet<String> = shipped()
        .into_iter()
        .map(|scenario| scenario.name)
        .collect();
    let missing: Vec<&String> = on_disk.difference(&listed).collect();
    let stale: Vec<&String> = listed.difference(&on_disk).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "not in README.md: {missing:?}; in README.md and not on disk: {stale:?}"
    );
}

#[tokio::test]
async fn every_shipped_scenario_passes_against_the_rust_sdk() {
    let played = played_against(RUST_DRIVER, GRACE).await;
    let failed: Vec<String> = played
        .iter()
        .filter_map(|(name, result)| {
            result
                .as_ref()
                .err()
                .map(|reason| format!("{name}: {reason}"))
        })
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {} scenarios failed:\n{}",
        failed.len(),
        played.len(),
        failed.join("\n")
    );
}

#[tokio::test]
async fn no_shipped_scenario_passes_against_a_driver_that_does_nothing() {
    let idle = format!("{IDLE_DRIVER} --idle");
    let played = played_against(&idle, BOUND_OF_AN_IDLE_RUN).await;
    let vacuous: Vec<&str> = played
        .iter()
        .filter(|(_name, result)| {
            !result
                .as_ref()
                .is_err_and(|reason| reason.starts_with("step "))
        })
        .map(|(name, _result)| name.as_str())
        .collect();
    assert!(
        vacuous.is_empty(),
        "these scenarios did not fail at a step against a driver that does nothing: {vacuous:?}"
    );
}
