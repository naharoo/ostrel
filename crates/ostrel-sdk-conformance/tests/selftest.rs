//! The runner and the scripted node proven end to end, with a driver that has no SDK behind it: the scenarios
//! under `sdks/conformance/selftest` must pass against it, must fail against one that does nothing, and the
//! ones under `failing` must fail in the way their names say.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ostrel_sdk_conformance::runner::{Options, run};
use ostrel_sdk_conformance::scenario::Scenario;

const DRIVER: &str = env!("CARGO_BIN_EXE_ostrel-sdk-conformance-selftest-driver");

/// The bound after which a step fails, saying what it waited for.
const GRACE: Duration = Duration::from_secs(60);

/// A bound for a run that is meant to fail because nothing happens: it decides how soon the failure is reported.
const BOUND_OF_AN_IDLE_RUN: Duration = Duration::from_secs(3);

fn selftest_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdks/conformance/selftest")
}

fn scenario(directory: &Path, name: &str) -> Result<Scenario, String> {
    let path = directory.join(format!("{name}.yaml"));
    let yaml = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    Scenario::from_yaml(name, &yaml).map_err(|error| error.to_string())
}

async fn passes_against_the_driver(name: &str) -> Result<(), String> {
    let scenario = scenario(&selftest_directory(), name)?;
    let options = Options {
        driver_command: DRIVER.to_owned(),
        bound: GRACE,
    };
    run(&scenario, &options)
        .await
        .map_err(|failure| failure.to_string())
}

async fn fails_against_a_driver_that_does_nothing(name: &str) -> Result<String, String> {
    let scenario = scenario(&selftest_directory(), name)?;
    let options = Options {
        driver_command: format!("{DRIVER} --idle"),
        bound: BOUND_OF_AN_IDLE_RUN,
    };
    match run(&scenario, &options).await {
        Ok(()) => Err("the scenario passed against a driver that does nothing".to_owned()),
        Err(failure) => Ok(failure.message),
    }
}

macro_rules! selftest {
    ($($name:ident),* $(,)?) => {
        const SELFTESTS: &[&str] = &[$(stringify!($name)),*];

        mod passes {
            $(
                #[tokio::test]
                async fn $name() {
                    super::passes_against_the_driver(stringify!($name)).await.unwrap();
                }
            )*
        }

        mod fails_when_the_driver_does_nothing {
            $(
                #[tokio::test]
                async fn $name() {
                    let failure = super::fails_against_a_driver_that_does_nothing(stringify!($name))
                        .await
                        .unwrap();
                    assert!(
                        failure.starts_with("step "),
                        "a run against a driver that does nothing fails at a step, not elsewhere: {failure}"
                    );
                }
            )*
        }
    };
}

selftest!(
    selftest_echo,
    selftest_invoke_conversation,
    selftest_unary_reply,
    selftest_token,
    selftest_reset,
    selftest_connections,
    selftest_absence,
    selftest_driver_identity,
    selftest_closed_listener,
    selftest_forbidden_frames,
);

#[test]
fn every_selftest_scenario_on_disk_has_its_tests_and_none_is_missing_on_disk() {
    let mut on_disk: Vec<String> = std::fs::read_dir(selftest_directory())
        .unwrap()
        .filter_map(|entry| entry.ok()?.path().file_stem()?.to_str().map(str::to_owned))
        .filter(|name| name.starts_with("selftest_"))
        .collect();
    on_disk.sort();
    let mut listed: Vec<String> = SELFTESTS.iter().map(|name| (*name).to_owned()).collect();
    listed.sort();
    assert_eq!(on_disk, listed);
}

async fn failure_of(name: &str) -> Result<String, String> {
    let scenario = scenario(&selftest_directory().join("failing"), name)?;
    let options = Options {
        driver_command: DRIVER.to_owned(),
        bound: BOUND_OF_AN_IDLE_RUN,
    };
    match run(&scenario, &options).await {
        Ok(()) => Err(format!("the scenario {name} passed")),
        Err(failure) => Ok(failure.message),
    }
}

#[tokio::test]
async fn a_rpc_nobody_opens_fails_the_step_that_waits_for_it_and_says_what_the_node_saw() {
    assert_eq!(
        failure_of("never_sent").await.unwrap(),
        "step 1 (accept Invoke as s1): nothing came within 3s; the node has seen 0 connections, 0 refused, 0 exchanges; the driver said nothing"
    );
}

#[tokio::test]
async fn a_frame_that_is_not_the_one_expected_fails_with_where_it_differs() {
    assert_eq!(
        failure_of("wrong_frame").await.unwrap(),
        "step 3 (expect from s1): at `header.op`: expected \"b\", got \"a\""
    );
}

#[tokio::test]
async fn a_frame_nobody_read_fails_the_run_after_its_last_step() {
    assert_eq!(
        failure_of("unread_frame").await.unwrap(),
        "after the last step: the client sent what no step read: s1 (Invoke, connection 1) sent {\"cancel\":{\"reason\":\"r\"}}"
    );
}

/// The end is recorded before the frame it arrived with can be read, so the step that read the frame has it
/// behind it and the run reaches its end with the half-close recorded, whatever the scheduling.
#[tokio::test]
async fn an_end_nobody_read_fails_the_run_after_its_last_step() {
    assert_eq!(
        failure_of("unread_end").await.unwrap(),
        "after the last step: the client ended what no step read: s1 (Invoke, connection 1) half-closed"
    );
}

#[tokio::test]
async fn an_rpc_nobody_accepted_fails_the_run_after_its_last_step() {
    assert_eq!(
        failure_of("unclaimed_rpc").await.unwrap(),
        "after the last step: the client opened what no step accepted: Invoke on connection 1"
    );
}

#[tokio::test]
async fn an_absence_that_is_not_one_fails_naming_what_was_there() {
    assert_eq!(
        failure_of("absence_broken").await.unwrap(),
        "step 6 (expect_none Invoke after first): an Invoke the client opened was not accepted: Invoke on connection 2"
    );
}

#[tokio::test]
async fn an_error_of_the_driver_nobody_expected_fails_with_what_it_said() {
    assert_eq!(
        failure_of("driver_error").await.unwrap(),
        "step 1 (command fail): the driver answered with an error: {\"kind\":\"selftest\",\"message\":\"boom\"}"
    );
}

#[tokio::test]
async fn a_driver_that_exits_while_a_step_waits_for_it_fails_with_how_it_ended() {
    assert_eq!(
        failure_of("driver_dies").await.unwrap(),
        "step 2 (completes c1): the driver exited (exit status: 3) before it answered"
    );
}

#[tokio::test]
async fn a_header_that_is_not_the_identity_the_driver_announced_fails_the_step() {
    assert_eq!(
        failure_of("other_identity").await.unwrap(),
        "step 2 (accept Invoke as s1): the headers: at `ostrel-sdk`: expected the value of $driver_sdk_header (\"ostrel-selftest/1.0.0\"), got \"ostrel-other/9.9.9\""
    );
}

#[tokio::test]
async fn a_driver_that_announces_no_sdk_is_refused_before_a_step_runs() {
    let scenario = scenario(&selftest_directory(), "selftest_echo").unwrap();
    let options = Options {
        driver_command: format!("{DRIVER} --anonymous"),
        bound: GRACE,
    };
    let failure = run(&scenario, &options).await.unwrap_err();
    assert_eq!(
        failure.message,
        "the driver said it was ready without naming its SDK as `<name>/<version>`"
    );
}

#[tokio::test]
async fn a_counter_beyond_its_bound_fails_the_step_naming_the_bound_and_the_count() {
    assert_eq!(
        failure_of("counted_beyond_its_bound").await.unwrap(),
        "step 4 (counted): the counters: at `refused`: expected a value <= 0, got 1"
    );
}
