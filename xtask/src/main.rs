//! Repository automation, run as `cargo xtask <task>`.

mod check;
mod crate_name;
mod glob;
mod rules;
mod workspace;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::process::{Command, ExitCode};

use anyhow::{Context, bail};

use crate::check::check;
use crate::rules::{RULES_FILE, Rules};
use crate::workspace::Workspace;

const USAGE: &str = "usage: cargo xtask arch";

#[expect(
    clippy::print_stderr,
    reason = "the command-line error report is this tool's interface"
)]
fn main() -> ExitCode {
    match run(env::args().skip(1)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: impl Iterator<Item = String>) -> anyhow::Result<ExitCode> {
    match (args.next().as_deref(), args.next()) {
        (Some("arch"), None) => arch(),
        _ => bail!(USAGE),
    }
}

fn arch() -> anyhow::Result<ExitCode> {
    let workspace = Workspace::from_metadata_json(&cargo_metadata()?)?;
    let rules_path = workspace.root().join(RULES_FILE);
    let text = fs::read_to_string(&rules_path)
        .with_context(|| format!("cannot read {}", rules_path.display()))?;
    let rules = Rules::parse(&text).with_context(|| format!("in {}", rules_path.display()))?;

    let report = check(&rules, &workspace);
    if report.is_ok() {
        writeln!(io::stdout().lock(), "{report}")?;
        Ok(ExitCode::SUCCESS)
    } else {
        writeln!(io::stderr().lock(), "{report}")?;
        Ok(ExitCode::FAILURE)
    }
}

fn cargo_metadata() -> anyhow::Result<String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .context("cannot run cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    String::from_utf8(output.stdout).context("cargo metadata printed invalid UTF-8")
}
