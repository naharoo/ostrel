//! `ostrel-sdk-conformance run --driver "<command>"` plays the conformance scenarios against the driver of an
//! SDK and says which of them it passes.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use ostrel_sdk_conformance::junit::{self, Case};
use ostrel_sdk_conformance::runner::{Options, run};
use ostrel_sdk_conformance::scenario::Scenario;
use ostrel_sdk_conformance::selection::chosen;

const USAGE: &str = "usage: ostrel-sdk-conformance run --driver <command> [--scenarios <directory>] [--scenario <name-with-stars>]... [--junit <file>] [--bound-seconds <n>]";

struct Arguments {
    driver: String,
    scenarios: PathBuf,
    selected: Vec<String>,
    junit: Option<PathBuf>,
    bound: Duration,
}

fn arguments(mut given: impl Iterator<Item = String>) -> Result<Arguments, String> {
    if given.next().as_deref() != Some("run") {
        return Err(USAGE.to_owned());
    }
    let mut driver = None;
    let mut scenarios = PathBuf::from("sdks/conformance/scenarios");
    let mut selected = Vec::new();
    let mut junit = None;
    let mut bound = Duration::from_secs(30);
    while let Some(flag) = given.next() {
        let mut value = || given.next().ok_or_else(|| format!("{flag} takes a value"));
        match flag.as_str() {
            "--driver" => driver = Some(value()?),
            "--scenarios" => scenarios = PathBuf::from(value()?),
            "--scenario" => selected.push(value()?),
            "--junit" => junit = Some(PathBuf::from(value()?)),
            "--bound-seconds" => {
                let text = value()?;
                bound = Duration::from_secs(
                    text.parse()
                        .map_err(|_not_a_number| format!("`{text}` is no number of seconds"))?,
                );
            }
            other => return Err(format!("`{other}` is no option\n{USAGE}")),
        }
    }
    Ok(Arguments {
        driver: driver.ok_or_else(|| format!("--driver is required\n{USAGE}"))?,
        scenarios,
        selected,
        junit,
        bound,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    match play(std::env::args().skip(1)).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            report(&message);
            ExitCode::from(2)
        }
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the command line tool says what it did on its standard streams"
)]
fn report(message: &str) {
    eprintln!("{message}");
}

#[expect(
    clippy::print_stdout,
    reason = "the command line tool says what it did on its standard streams"
)]
fn say(line: &str) {
    println!("{line}");
}

async fn play(given: impl Iterator<Item = String>) -> Result<bool, String> {
    let arguments = arguments(given)?;
    let all = Scenario::load_directory(&arguments.scenarios).map_err(|error| error.to_string())?;
    let played: Vec<&Scenario> = all
        .iter()
        .filter(|scenario| {
            arguments.selected.is_empty()
                || arguments
                    .selected
                    .iter()
                    .any(|pattern| chosen(pattern, &scenario.name))
        })
        .collect();
    if played.is_empty() {
        return Err("no scenario is chosen".to_owned());
    }
    let options = Options {
        driver_command: arguments.driver,
        bound: arguments.bound,
    };
    let mut cases = Vec::new();
    for scenario in played {
        let failure = run(scenario, &options).await.err().map(|f| f.message);
        say(&match &failure {
            None => format!("PASS {}", scenario.name),
            Some(reason) => format!("FAIL {}: {reason}", scenario.name),
        });
        cases.push(Case {
            name: scenario.name.clone(),
            failure,
        });
    }
    let failed = cases.iter().filter(|case| case.failure.is_some()).count();
    say(&format!("{} played, {failed} failed", cases.len()));
    if let Some(path) = arguments.junit {
        std::fs::write(&path, junit::render("ostrel-sdk-conformance", &cases))
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(failed == 0)
}
