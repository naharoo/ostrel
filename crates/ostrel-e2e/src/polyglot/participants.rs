//! Starting the fixtures of a cell: what each is given on its command line, and what a caller printed.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::process::Command;

use crate::node::{ExitError, Logs};
use crate::polyglot::exchange::Exchange;
use crate::polyglot::expectations::Transcript;
use crate::wait::{GRACE, bounded};

/// How long a caller fixture has to perform its exchange and exit. It is a failure bound only: it outlasts
/// the start of the slowest runtime of the matrix, and the calls themselves are bounded by the cluster.
const ANSWERED_WITHIN: Duration = Duration::from_secs(120);

/// The command line of a responder fixture serving `group`.
pub fn responder_arguments(
    endpoint: &str,
    client_id: &str,
    secret: &str,
    group: &str,
) -> Vec<String> {
    vec![
        "--endpoint".to_owned(),
        endpoint.to_owned(),
        "--client-id".to_owned(),
        client_id.to_owned(),
        "--secret".to_owned(),
        secret.to_owned(),
        "--group".to_owned(),
        group.to_owned(),
    ]
}

/// The command line of a caller fixture performing `exchange`.
pub fn caller_arguments(
    endpoint: &str,
    client_id: &str,
    secret: &str,
    exchange: Exchange,
) -> Vec<String> {
    vec![
        "--endpoint".to_owned(),
        endpoint.to_owned(),
        "--client-id".to_owned(),
        client_id.to_owned(),
        "--secret".to_owned(),
        secret.to_owned(),
        "--exchange".to_owned(),
        exchange.slug().to_owned(),
    ]
}

/// Why a fixture gave no transcript.
#[derive(Debug, thiserror::Error)]
pub enum FixtureFailed {
    #[error("the fixture {} could not be started: {source}", fixture.display())]
    NotStarted {
        fixture: PathBuf,
        source: std::io::Error,
    },
    #[error("the fixture {} did not end: {source}", fixture.display())]
    Stalled { fixture: PathBuf, source: ExitError },
    #[error("the fixture {} exited with {status} and said: {said}", fixture.display())]
    Ended {
        fixture: PathBuf,
        status: ExitStatus,
        said: String,
    },
}

/// What the caller fixture `fixture` printed on its standard output, read once it has exited and its output
/// has ended. A fixture that fails is reported with everything it printed on either stream.
pub async fn transcript_of(
    fixture: &Path,
    arguments: &[String],
) -> Result<Transcript, FixtureFailed> {
    let failed = |source: std::io::Error| FixtureFailed::NotStarted {
        fixture: fixture.to_path_buf(),
        source,
    };
    let mut child = Command::new(fixture)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(failed)?;
    let printed = Logs::default();
    let complained = Logs::default();
    if let Some(stdout) = child.stdout.take() {
        printed.collect_from(stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        complained.collect_from(stderr);
    }
    let stalled = |source: ExitError| FixtureFailed::Stalled {
        fixture: fixture.to_path_buf(),
        source,
    };
    let status = bounded("the fixture exiting", ANSWERED_WITHIN, child.wait())
        .await
        .map_err(|stall| stalled(ExitError::Exit(stall)))?
        .map_err(failed)?;
    printed
        .completed_after_exit(status, GRACE)
        .await
        .map_err(|stall| stalled(ExitError::Output(stall)))?;
    complained
        .completed_after_exit(status, GRACE)
        .await
        .map_err(|stall| stalled(ExitError::Output(stall)))?;
    if !status.success() {
        let mut said = printed.lines();
        said.extend(complained.lines());
        return Err(FixtureFailed::Ended {
            fixture: fixture.to_path_buf(),
            status,
            said: said.join("\n"),
        });
    }
    Ok(Transcript::of(printed.lines()))
}

#[cfg(test)]
#[path = "participants_test.rs"]
mod participants_test;
