//! The node the end-to-end tests start: the gateway binary's own entry point, built beside the tests so that
//! they find it without a build step of their own.
//!
//! Unlike the `ostrel` binary, it reads a clock a scenario moves when its environment names the file of one: the
//! Backend takes its time from that clock instead of Redis, so a scenario advances the time of the whole cluster.

use std::sync::Arc;

use ostrel_e2e::shared_clock::{CLOCK_FILE_VAR, FileClock};

fn main() -> std::process::ExitCode {
    if let Some(path) = std::env::var_os(CLOCK_FILE_VAR) {
        ostrel_backend_redis::install_process_clock(Arc::new(FileClock::new(path.into())));
    }
    ostrel::entry::start()
}
