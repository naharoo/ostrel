//! Repository automation, run as `cargo xtask <task>`.

mod account_guard;
mod check;
mod crate_name;
mod glob;
mod links;
mod rules;
mod skills;
mod workspace;

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, bail};

use crate::check::{Report, check};
use crate::rules::{RULES_FILE, Rules};
use crate::workspace::Workspace;

fn main() -> ExitCode {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let outcome = Task::parse(env::args().skip(1))
        .map_err(anyhow::Error::from)
        .and_then(|task| {
            let metadata_json = run_cargo_metadata(cargo_metadata_command(cargo))?;
            match task {
                Task::Arch => arch(&metadata_json, |path| fs::read_to_string(path))
                    .map(|report| Box::new(report) as Box<dyn Outcome>),
                Task::Links => {
                    let workspace = Workspace::from_metadata_json(&metadata_json)?;
                    links_task(workspace.root()).map(|report| Box::new(report) as Box<dyn Outcome>)
                }
                Task::Skills => {
                    let workspace = Workspace::from_metadata_json(&metadata_json)?;
                    skills::run(workspace.root()).map(|report| Box::new(report) as Box<dyn Outcome>)
                }
                Task::AccountGuard => {
                    let workspace = Workspace::from_metadata_json(&metadata_json)?;
                    let in_ci = env::var_os("CI").is_some_and(|value| !value.is_empty());
                    account_guard_task(workspace.root(), git_ls_files, git_index_edits, in_ci)
                        .map(|report| Box::new(report) as Box<dyn Outcome>)
                }
            }
        });
    finish(outcome, &mut io::stdout().lock(), &mut io::stderr().lock())
}

/// What a task reports: printed to stdout when clean, to stderr otherwise.
trait Outcome: fmt::Display {
    fn is_ok(&self) -> bool;
}

impl Outcome for Report {
    fn is_ok(&self) -> bool {
        Self::is_ok(self)
    }
}

impl Outcome for links::Report {
    fn is_ok(&self) -> bool {
        Self::is_ok(self)
    }
}

impl Outcome for skills::Report {
    fn is_ok(&self) -> bool {
        Self::is_ok(self)
    }
}

impl Outcome for account_guard::Report {
    fn is_ok(&self) -> bool {
        Self::is_ok(self)
    }
}

impl<T: Outcome + ?Sized> Outcome for Box<T> {
    fn is_ok(&self) -> bool {
        (**self).is_ok()
    }
}

/// Resolves every intra-repository link of the Markdown files under `root`.
fn links_task(root: &Path) -> anyhow::Result<links::Report> {
    let carried = links::collect(root)
        .with_context(|| format!("cannot read the Markdown files under {}", root.display()))?;
    Ok(links::check(&carried.docs, &carried.entries))
}

/// Scans the files git lists under `root`, staged or not and never ignored (the tree itself where git cannot be asked,
/// unless `require_git`), for anything that identifies an AWS account.
fn account_guard_task(
    root: &Path,
    ls_files: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
    index_edits: impl FnOnce(&Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>>,
    require_git: bool,
) -> anyhow::Result<account_guard::Report> {
    let scanned = account_guard::collect(root, ls_files, index_edits, require_git)
        .with_context(|| format!("cannot list the files under {}", root.display()))?;
    let mut report = account_guard::check(&scanned.files, &scanned.staged);
    report.source = Some(scanned.source);
    Ok(report)
}

/// A `git` run in `root` that reads no configuration of the machine it runs on: not the user's, whose ignore file
/// would hide a file from the listing, and not the system's. The repository is trusted explicitly, since without the
/// user's configuration its owner is otherwise not.
fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .arg("-c")
        .arg(format!("safe.directory={}", root.display()))
        .args(["-c", "core.excludesFile=/dev/null"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    command
}

fn git_output(mut command: Command, what: &str) -> io::Result<Vec<u8>> {
    let output = command.output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// The paths whose staged content differs from the file on disk, each with the staged bytes: what a commit would
/// hold that the working copy no longer does.
fn git_index_edits(root: &Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut differing = git_command(root);
    differing.args(["diff", "--name-only", "-z", "--ignore-submodules=all"]);
    let names = git_output(differing, "git diff")?;
    names
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let name = String::from_utf8_lossy(name).into_owned();
            let mut show = git_command(root);
            show.args(["show", &format!(":0:{name}")]);
            Ok((
                PathBuf::from(&name),
                git_output(show, &format!("git show {name}"))?,
            ))
        })
        .collect()
}

fn ls_files_command(root: &Path) -> Command {
    let mut command = git_command(root);
    command.args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]);
    command
}

fn git_ls_files(root: &Path) -> io::Result<Vec<u8>> {
    git_output(ls_files_command(root), "git ls-files")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    Arch,
    Links,
    AccountGuard,
    Skills,
}

impl Task {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, UsageError> {
        match (args.next().as_deref(), args.next()) {
            (Some("arch"), None) => Ok(Self::Arch),
            (Some("links"), None) => Ok(Self::Links),
            (Some("account-guard"), None) => Ok(Self::AccountGuard),
            (Some("skills"), None) => Ok(Self::Skills),
            _ => Err(UsageError),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UsageError;

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("usage: cargo xtask <arch|links|account-guard|skills>")
    }
}

impl std::error::Error for UsageError {}

/// Checks the workspace described by `metadata_json` against the rules file at its root, read with `read_to_string`.
fn arch(
    metadata_json: &str,
    read_to_string: impl FnOnce(&Path) -> io::Result<String>,
) -> anyhow::Result<Report> {
    let workspace = Workspace::from_metadata_json(metadata_json)?;
    let rules_path = workspace.root().join(RULES_FILE);
    let text = read_to_string(&rules_path)
        .with_context(|| format!("cannot read {}", rules_path.display()))?;
    let rules = Rules::parse(&text).with_context(|| format!("in {}", rules_path.display()))?;
    Ok(check(&rules, &workspace))
}

fn cargo_metadata_command(cargo: OsString) -> Command {
    let mut command = Command::new(cargo);
    command.args(["metadata", "--format-version", "1", "--no-deps"]);
    command
}

fn run_cargo_metadata(mut command: Command) -> anyhow::Result<String> {
    let output = command.output().context("cannot run cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    String::from_utf8(output.stdout).context("cargo metadata printed invalid UTF-8")
}

/// Prints a clean report to `stdout` and everything else to `stderr`; the task succeeds only when the report is
/// clean and was printed.
fn finish(
    outcome: anyhow::Result<impl Outcome>,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    match outcome {
        Ok(report) if report.is_ok() => match writeln!(stdout, "{report}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(stderr, format_args!("error: {error}")),
        },
        Ok(report) => fail(stderr, format_args!("{report}")),
        Err(error) => fail(stderr, format_args!("error: {error:#}")),
    }
}

/// A failure that cannot even be printed still fails the task.
fn fail(stderr: &mut impl Write, message: fmt::Arguments<'_>) -> ExitCode {
    match writeln!(stderr, "{message}") {
        Ok(()) | Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
#[path = "main_test.rs"]
mod main_test;
