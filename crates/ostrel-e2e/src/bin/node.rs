//! The node the end-to-end tests start: the gateway binary's own entry point, built beside the tests so that
//! they find it without a build step of their own.
//!
//! Unlike the `ostrel` binary, it reads a clock a scenario moves when its environment names the file of one: the
//! Backend takes its time from that clock instead of Redis, so a scenario advances the time of the whole cluster.
//! The node's own time is that clock too and stands still between the moves of the scenario.
//!
//! It also lets a scenario drop the notifications it is told of and hold its dispatches, through the files of the
//! directory its environment names, by decorating the Backend the node opens; the `ostrel` binary decorates
//! nothing.

use std::sync::Arc;

use ostrel_backend::Clock;

use ostrel_e2e::interference::{decorator_from_environment, pauses_ended};
use ostrel_e2e::probe::Served;
use ostrel_e2e::shared_clock::{CLOCK_FILE_VAR, CLOCK_TOKEN_VAR, FileClock, serve_probe};

fn main() -> std::process::ExitCode {
    // Leaked, not dropped: the probe answers until the process is gone, so a refusal means the process is ending.
    let _probe: Option<&'static Served> = match probe_of_the_clock() {
        Ok(probe) => probe.map(|probe| &*Box::leak(Box::new(probe))),
        Err(error) => return failed(&error),
    };
    match decorator_from_environment() {
        Ok(decorator) => ostrel::entry::start_decorated(decorator),
        Err(error) => failed(&error),
    }
}

/// The probe of the clock the environment names, which serves while the node runs; none where it names none.
fn probe_of_the_clock() -> Result<Option<Served>, Box<dyn std::error::Error>> {
    let Some(path) = std::env::var_os(CLOCK_FILE_VAR) else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(path);
    let token = std::env::var(CLOCK_TOKEN_VAR)
        .ok()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("{CLOCK_TOKEN_VAR} names no launch"))?;
    let clock = Arc::new(FileClock::new(path.clone())?);
    ostrel_backend_postgres::install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    ostrel_backend_redis::install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    ostrel_core::node_clock::forced_refresh::install_local_clock(
        Arc::clone(&clock) as Arc<dyn Clock>
    );
    let until_refreshed: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {
        ostrel_core::node_clock::forced_refresh::wait_refreshed(
            ostrel_core::node_clock::forced_refresh::request(),
        );
    });
    let release: Arc<dyn Fn() + Send + Sync> = Arc::new(|| pauses_ended().notify_waiters());
    Ok(Some(serve_probe(
        path,
        &token,
        clock,
        until_refreshed,
        release,
    )?))
}

#[expect(
    clippy::print_stderr,
    reason = "the process says why it ended on the one stream a test collects for that"
)]
fn failed(why: &dyn std::fmt::Display) -> std::process::ExitCode {
    eprintln!("the clock of the cluster cannot be used: {why}");
    std::process::ExitCode::FAILURE
}
