//! The node the end-to-end tests start: the gateway binary's own entry point, built beside the tests so that
//! they find it without a build step of their own.
//!
//! Unlike the `ostrel` binary, it reads a clock a scenario moves when its environment names the file of one: the
//! Backend takes its time from that clock instead of Redis, so a scenario advances the time of the whole cluster.
//! Where the file was made for a clock that stands still, the node's own time is that clock too and stands still
//! between the moves of the scenario; otherwise the node's own time flows and moves before the time its scripts
//! hand the Backend does, so that its own timestamps are never behind.

use std::sync::Arc;

use ostrel_backend::Clock;

use ostrel_e2e::shared_clock::{CLOCK_FILE_VAR, FileClock, follow_advances};

fn main() -> std::process::ExitCode {
    if let Some(path) = std::env::var_os(CLOCK_FILE_VAR) {
        let path = std::path::PathBuf::from(path);
        let clock = Arc::new(FileClock::new(path.clone()));
        ostrel_backend_redis::install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        if clock.stands_still() {
            ostrel_core::node_clock::forced_refresh::install_local_clock(
                Arc::clone(&clock) as Arc<dyn Clock>
            );
        }
        follow_advances(path, clock);
    }
    ostrel::entry::start()
}
