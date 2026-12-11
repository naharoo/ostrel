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

use ostrel_e2e::interference::decorator_from_environment;
use ostrel_e2e::shared_clock::{CLOCK_FILE_VAR, CLOCK_TOKEN_VAR, FileClock, serve_probe};

fn main() -> std::process::ExitCode {
    if let Some(path) = std::env::var_os(CLOCK_FILE_VAR) {
        let path = std::path::PathBuf::from(path);
        let Some(token) = std::env::var(CLOCK_TOKEN_VAR)
            .ok()
            .filter(|t| !t.is_empty())
        else {
            return failed(&format_args!("{CLOCK_TOKEN_VAR} names no launch"));
        };
        let clock = match FileClock::new(path.clone()) {
            Ok(clock) => Arc::new(clock),
            Err(error) => return failed(&error),
        };
        ostrel_backend_redis::install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        ostrel_core::node_clock::forced_refresh::install_local_clock(
            Arc::clone(&clock) as Arc<dyn Clock>
        );
        match serve_probe(path, token, clock) {
            Ok(probe) => std::mem::forget(probe),
            Err(error) => return failed(&error),
        }
    }
    match decorator_from_environment() {
        Ok(decorator) => ostrel::entry::start_decorated(decorator),
        Err(error) => failed(&error),
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the process says why it ended on the one stream a test collects for that"
)]
fn failed(why: &dyn std::fmt::Display) -> std::process::ExitCode {
    eprintln!("the clock of the cluster cannot be used: {why}");
    std::process::ExitCode::FAILURE
}
