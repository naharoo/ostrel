use std::cell::RefCell;
use std::path::PathBuf;

use anyhow::anyhow;
use serde_json::json;

use super::*;

const RULES: &str = r#"
[layers.domain]
description = "Gateway logic"

[crates.ostrel-backend]
layer = "domain"

[crates.ostrel-core]
layer = "domain"
"#;

const RULES_PATH: &str = "/repo/docs/architecture/dependency-rules.toml";

fn metadata(core_dependencies: &[&str]) -> String {
    let dependencies: Vec<_> = core_dependencies
        .iter()
        .map(|name| json!({ "name": name, "kind": null }))
        .collect();
    json!({
        "workspace_root": "/repo",
        "packages": [
            { "name": "ostrel-core", "dependencies": dependencies },
            { "name": "ostrel-backend", "dependencies": [] }
        ]
    })
    .to_string()
}

fn clean_report() -> Report {
    arch(&metadata(&[]), |_| Ok(RULES.to_owned())).unwrap()
}

fn report_with_violation() -> Report {
    arch(&metadata(&["ostrel-backend"]), |_| Ok(RULES.to_owned())).unwrap()
}

fn args(words: &[&str]) -> impl Iterator<Item = String> {
    words
        .iter()
        .map(|word| (*word).to_owned())
        .collect::<Vec<_>>()
        .into_iter()
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
    }
}

struct Finished {
    code: ExitCode,
    stdout: String,
    stderr: String,
}

fn finish_into_buffers(outcome: anyhow::Result<Report>) -> Finished {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = finish(outcome, &mut stdout, &mut stderr);
    Finished {
        code,
        stdout: String::from_utf8(stdout).unwrap(),
        stderr: String::from_utf8(stderr).unwrap(),
    }
}

#[test]
fn arch_is_the_only_task() {
    assert_eq!(Task::parse(args(&["arch"])), Ok(Task::Arch));
}

#[test]
fn no_task_is_a_usage_error() {
    assert_eq!(Task::parse(args(&[])), Err(UsageError));
}

#[test]
fn unknown_task_is_a_usage_error() {
    assert_eq!(Task::parse(args(&["lint"])), Err(UsageError));
}

#[test]
fn arguments_after_the_task_are_a_usage_error() {
    assert_eq!(Task::parse(args(&["arch", "--fix"])), Err(UsageError));
}

#[test]
fn usage_error_shows_the_usage() {
    assert_eq!(UsageError.to_string(), "usage: cargo xtask arch");
}

#[test]
fn arch_reads_the_rules_file_at_the_workspace_root() {
    let requested = RefCell::new(None);

    arch(&metadata(&[]), |path| {
        requested.replace(Some(path.to_owned()));
        Ok(RULES.to_owned())
    })
    .unwrap();

    assert_eq!(requested.into_inner(), Some(PathBuf::from(RULES_PATH)));
}

#[test]
fn arch_reports_a_workspace_that_follows_the_rules_as_clean() {
    assert_eq!(
        clean_report().to_string(),
        "architecture: OK (2 crates checked)"
    );
}

#[test]
fn arch_reports_each_violation() {
    assert_eq!(
        report_with_violation().to_string(),
        "ostrel-core → ostrel-backend (normal): not in may_depend_on\narchitecture: 1 violation"
    );
}

#[test]
fn arch_rejects_malformed_metadata() {
    let error = arch("", |_| Ok(RULES.to_owned())).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cannot read cargo metadata output: EOF while parsing a value at line 1 column 0"
    );
}

#[test]
fn arch_names_the_rules_file_it_cannot_read() {
    let error = arch(&metadata(&[]), |_| {
        Err(io::Error::new(io::ErrorKind::NotFound, "no such file"))
    })
    .unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!("cannot read {RULES_PATH}: no such file")
    );
}

#[test]
fn arch_names_the_rules_file_that_is_not_toml() {
    let error = arch(&metadata(&[]), |_| Ok("[crates.ostrel-core\n".to_owned())).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!(
            "in {RULES_PATH}: malformed dependency rules: TOML parse error at line 1, column 20\n  |\n1 | [crates.ostrel-core\n  |                    ^\nunclosed table, expected `]`\n"
        )
    );
}

#[test]
fn arch_names_the_rules_file_that_is_invalid() {
    let error = arch(&metadata(&[]), |_| {
        Ok("[layers.domain]\ndescription = \" \"\n[crates]\n".to_owned())
    })
    .unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        format!("in {RULES_PATH}: layer domain needs a non-empty description")
    );
}

#[test]
fn cargo_metadata_command_asks_for_workspace_members_only() {
    let command = cargo_metadata_command(OsString::from("/toolchain/bin/cargo"));

    assert_eq!(command.get_program(), "/toolchain/bin/cargo");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["metadata", "--format-version", "1", "--no-deps"]
    );
}

#[test]
fn cargo_metadata_returns_what_cargo_prints() {
    assert_eq!(run_cargo_metadata(shell("printf '{}'")).unwrap(), "{}");
}

#[test]
fn cargo_metadata_that_cannot_start_fails() {
    let error = run_cargo_metadata(Command::new("/nonexistent/cargo")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cannot run cargo metadata: No such file or directory (os error 2)"
    );
}

#[test]
fn cargo_metadata_that_exits_unsuccessfully_fails_with_its_trimmed_stderr() {
    let error =
        run_cargo_metadata(shell("echo '  no workspace here  ' >&2; exit 101")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cargo metadata failed: no workspace here"
    );
}

#[test]
fn cargo_metadata_that_prints_invalid_utf8_fails() {
    let error = run_cargo_metadata(shell("printf '\\377'")).unwrap_err();

    assert_eq!(
        format!("{error:#}"),
        "cargo metadata printed invalid UTF-8: invalid utf-8 sequence of 1 bytes from index 0"
    );
}

#[test]
fn finish_prints_a_clean_report_to_stdout_and_succeeds() {
    let finished = finish_into_buffers(Ok(clean_report()));

    assert_eq!(finished.code, ExitCode::SUCCESS);
    assert_eq!(finished.stdout, "architecture: OK (2 crates checked)\n");
    assert_eq!(finished.stderr, "");
}

#[test]
fn finish_prints_violations_to_stderr_and_fails() {
    let finished = finish_into_buffers(Ok(report_with_violation()));

    assert_eq!(finished.code, ExitCode::FAILURE);
    assert_eq!(finished.stdout, "");
    assert_eq!(
        finished.stderr,
        "ostrel-core → ostrel-backend (normal): not in may_depend_on\narchitecture: 1 violation\n"
    );
}

#[test]
fn finish_prints_an_error_with_its_causes_to_stderr_and_fails() {
    let finished = finish_into_buffers(Err(anyhow!("root cause").context("outer")));

    assert_eq!(finished.code, ExitCode::FAILURE);
    assert_eq!(finished.stdout, "");
    assert_eq!(finished.stderr, "error: outer: root cause\n");
}

#[test]
fn finish_fails_when_the_clean_report_cannot_be_printed() {
    let mut stderr = Vec::new();

    let code = finish(Ok(clean_report()), &mut Closed, &mut stderr);

    assert_eq!(code, ExitCode::FAILURE);
    assert_eq!(String::from_utf8(stderr).unwrap(), "error: pipe closed\n");
}

#[test]
fn finish_fails_when_the_failure_cannot_be_printed() {
    let code = finish(Err(anyhow!("root cause")), &mut Vec::new(), &mut Closed);

    assert_eq!(code, ExitCode::FAILURE);
}
