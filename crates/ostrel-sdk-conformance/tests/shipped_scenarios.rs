//! The scenarios the repository ships under `sdks/conformance/scenarios`, held to what makes a suite an oracle:
//! every file loads and is listed in the index, every scenario passes against the Rust SDK, and none of them
//! passes against a driver that does nothing, which would be a scenario that cannot fail.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ostrel_sdk_conformance::runner::{Options, run};
use ostrel_sdk_conformance::scenario::{Action, Scenario};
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

#[expect(
    clippy::panic,
    reason = "a helper of the tests below: a suite that does not load fails them"
)]
fn shipped() -> Vec<Scenario> {
    Scenario::load_directory(&conformance_directory().join("scenarios"))
        .unwrap_or_else(|error| panic!("the shipped scenarios do not load: {error}"))
}

/// Plays every shipped scenario against `driver` and says how each ended.
#[expect(
    clippy::panic,
    reason = "a helper of the tests below: a run that is lost fails them"
)]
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

/// The commands the vocabulary and the line protocol document, each with the arguments its row lists (the
/// arguments of "a call" included for the commands that take one).
#[expect(
    clippy::unwrap_used,
    reason = "a helper of the tests below: a document that cannot be read fails them"
)]
fn documented_commands() -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let vocabulary =
        std::fs::read_to_string(conformance_directory().join("vocabulary.md")).unwrap();
    let protocol = std::fs::read_to_string(conformance_directory().join("PROTOCOL.md")).unwrap();
    let identifier = |cell: &str| -> Option<String> {
        let inner = cell.trim().strip_prefix('`')?.strip_suffix('`')?;
        let inner = inner.strip_suffix('?').unwrap_or(inner);
        inner
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '_')
            .then(|| inner.to_owned())
    };
    let backticked = |cell: &str| -> BTreeSet<String> {
        cell.split('`')
            .skip(1)
            .step_by(2)
            .map(|word| word.trim_end_matches('?').to_owned())
            .filter(|word| {
                !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            })
            .collect()
    };
    let mut call_arguments = BTreeSet::new();
    let mut in_arguments = false;
    for line in vocabulary.lines() {
        let cells: Vec<&str> = line.trim().trim_matches('|').split('|').collect();
        if cells.first().is_some_and(|cell| cell.trim() == "Argument") {
            in_arguments = true;
        } else if in_arguments
            && cells
                .first()
                .is_some_and(|cell| cell.trim().starts_with("---"))
        {
        } else if in_arguments {
            match cells.first().and_then(|cell| identifier(cell)) {
                Some(name) if line.starts_with('|') => {
                    call_arguments.insert(name);
                }
                _ => in_arguments = false,
            }
        }
    }
    let mut commands = std::collections::BTreeMap::new();
    for text in [&vocabulary, &protocol] {
        let mut in_commands = false;
        for line in text.lines() {
            let cells: Vec<&str> = line.trim().trim_matches('|').split('|').collect();
            if cells.first().is_some_and(|cell| cell.trim() == "Command") {
                in_commands = true;
                continue;
            }
            if !line.starts_with('|') {
                in_commands = false;
                continue;
            }
            if !in_commands || cells.len() < 3 {
                continue;
            }
            if let Some(name) = cells.first().and_then(|cell| identifier(cell)) {
                let mut arguments = cells
                    .get(1)
                    .map_or_else(BTreeSet::new, |cell| backticked(cell));
                if cells.get(1).is_some_and(|cell| cell.contains("a call")) {
                    arguments.extend(call_arguments.iter().cloned());
                }
                commands.insert(name, arguments);
            }
        }
    }
    commands
}

#[test]
fn the_vocabulary_documents_what_the_scenarios_use_and_the_scenarios_use_what_it_documents() {
    let documented = documented_commands();
    let mut used: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut undocumented = Vec::new();
    for scenario in shipped() {
        for step in &scenario.steps {
            let Action::Command(command) = &step.action else {
                continue;
            };
            let arguments = used.entry(command.cmd.clone()).or_default();
            let Some(allowed) = documented.get(&command.cmd) else {
                undocumented.push(format!("{}: the command `{}`", scenario.name, command.cmd));
                continue;
            };
            let keys = command
                .with
                .as_ref()
                .and_then(|with| with.as_object())
                .map_or_else(Vec::new, |with| with.keys().cloned().collect::<Vec<_>>());
            for key in keys {
                if key != "trace" && !allowed.contains(&key) {
                    undocumented.push(format!(
                        "{}: the argument `{key}` of `{}`",
                        scenario.name, command.cmd
                    ));
                }
                arguments.insert(key);
            }
        }
    }
    assert!(
        undocumented.is_empty(),
        "not in the vocabulary: {undocumented:#?}"
    );

    let mut untested = Vec::new();
    for (command, arguments) in &documented {
        let Some(seen) = used.get(command) else {
            untested.push(format!("the command `{command}`"));
            continue;
        };
        for argument in arguments {
            let by_any_call_command = ["call", "start", "open_stream", "start_broadcast"]
                .iter()
                .any(|name| used.get(*name).is_some_and(|keys| keys.contains(argument)));
            let is_call_argument = documented
                .get("call")
                .is_some_and(|keys| keys.contains(argument));
            if !(seen.contains(argument) || is_call_argument && by_any_call_command) {
                untested.push(format!("the argument `{argument}` of `{command}`"));
            }
        }
    }
    assert!(
        untested.is_empty(),
        "documented and played by no scenario: {untested:#?}"
    );
}

/// A driver may run the commands on streams, senders and broadcasts one at a time: no scenario runs one of them while
/// another still waits.
#[test]
fn no_scenario_runs_a_stream_command_while_another_one_waits() {
    const ON_STREAMS: [&str; 11] = [
        "open_stream",
        "send_item",
        "close_sender",
        "drop_sender",
        "next_item",
        "stream_response",
        "cancel_stream",
        "next_branch",
        "collect_broadcast",
        "start_broadcast",
        "attach_broadcast",
    ];
    let mut overlapping = Vec::new();
    for scenario in shipped() {
        let mut waiting: Vec<String> = Vec::new();
        for step in &scenario.steps {
            match &step.action {
                Action::Command(command) if ON_STREAMS.contains(&command.cmd.as_str()) => {
                    if !waiting.is_empty() {
                        overlapping.push(format!("{}: {}", scenario.name, command.cmd));
                    }
                    if !command.wait {
                        waiting.extend(command.id.clone());
                    }
                }
                Action::Completes(completes) => waiting.retain(|id| *id != completes.command),
                Action::Accept(_)
                | Action::Expect(_)
                | Action::Send(_)
                | Action::Reply(_)
                | Action::Finish(_)
                | Action::Reset(_)
                | Action::GoAway(_)
                | Action::Hangup(_)
                | Action::Connections(_)
                | Action::Until(_)
                | Action::Counted(_)
                | Action::ExpectNone(_)
                | Action::Command(_) => {}
            }
        }
    }
    assert!(overlapping.is_empty(), "{overlapping:#?}");
}
