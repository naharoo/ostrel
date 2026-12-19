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

fn scenario(directory: &Path, name: &str) -> Scenario {
    let path = directory.join(format!("{name}.yaml"));
    let yaml = std::fs::read_to_string(&path).unwrap();
    Scenario::from_yaml(name, &yaml).unwrap()
}

async fn passes_against_the_driver(name: &str) {
    let scenario = scenario(&selftest_directory(), name);
    let options = Options {
        driver_command: DRIVER.to_owned(),
        bound: GRACE,
    };
    if let Err(failure) = run(&scenario, &options).await {
        panic!("{failure}");
    }
}

async fn fails_against_a_driver_that_does_nothing(name: &str) {
    let scenario = scenario(&selftest_directory(), name);
    let options = Options {
        driver_command: format!("{DRIVER} --idle"),
        bound: BOUND_OF_AN_IDLE_RUN,
    };
    let failure = run(&scenario, &options).await.unwrap_err();
    assert!(
        failure.message.starts_with("step "),
        "a run against a driver that does nothing fails at a step, not elsewhere: {failure}"
    );
}

macro_rules! selftest {
    ($($name:ident),* $(,)?) => {
        const SELFTESTS: &[&str] = &[$(stringify!($name)),*];

        mod passes {
            $(
                #[tokio::test]
                async fn $name() {
                    super::passes_against_the_driver(stringify!($name)).await;
                }
            )*
        }

        mod fails_when_the_driver_does_nothing {
            $(
                #[tokio::test]
                async fn $name() {
                    super::fails_against_a_driver_that_does_nothing(stringify!($name)).await;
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

async fn failure_of(name: &str) -> String {
    let scenario = scenario(&selftest_directory().join("failing"), name);
    let options = Options {
        driver_command: DRIVER.to_owned(),
        bound: BOUND_OF_AN_IDLE_RUN,
    };
    run(&scenario, &options).await.unwrap_err().message
}

#[tokio::test]
async fn a_rpc_nobody_opens_fails_the_step_that_waits_for_it_and_says_what_the_node_saw() {
    assert_eq!(
        failure_of("never_sent").await,
        "step 1 (accept Invoke as s1): nothing came within 3s; the node has seen 0 connections, 0 refused, 0 exchanges"
    );
}

#[tokio::test]
async fn a_frame_that_is_not_the_one_expected_fails_with_where_it_differs() {
    assert_eq!(
        failure_of("wrong_frame").await,
        "step 3 (expect from s1): at `header.op`: expected \"b\", got \"a\""
    );
}

#[tokio::test]
async fn a_frame_nobody_read_fails_the_run_after_its_last_step() {
    assert_eq!(
        failure_of("unread_frame").await,
        "after the last step: the client sent what no step read: s1 (Invoke, connection 1) sent {\"cancel\":{\"reason\":\"r\"}}"
    );
}

#[tokio::test]
async fn an_rpc_nobody_accepted_fails_the_run_after_its_last_step() {
    assert_eq!(
        failure_of("unclaimed_rpc").await,
        "after the last step: the client opened what no step accepted: Invoke on connection 1"
    );
}

#[tokio::test]
async fn an_absence_that_is_not_one_fails_naming_what_was_there() {
    assert_eq!(
        failure_of("absence_broken").await,
        "step 5 (expect_none Invoke after first): an Invoke the client opened was not accepted: Invoke on connection 2"
    );
}

#[tokio::test]
async fn an_error_of_the_driver_nobody_expected_fails_with_what_it_said() {
    assert_eq!(
        failure_of("driver_error").await,
        "step 1 (command fail): the driver answered with an error: {\"kind\":\"selftest\",\"message\":\"boom\"}"
    );
}

#[tokio::test]
async fn a_driver_that_exits_while_a_step_waits_for_it_fails_with_how_it_ended() {
    assert_eq!(
        failure_of("driver_dies").await,
        "step 2 (completes c1): the driver exited (exit status: 3) before it answered"
    );
}
