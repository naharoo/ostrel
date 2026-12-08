//! Installing the process's logger is process-wide state, so the test of it is the only test of this file, which
//! a test binary runs in a process of its own however the tests of the workspace are run.

use ostrel::cli::{LogFormat, LogLevel};
use ostrel::telemetry::install;

#[test]
fn the_logger_is_installed_in_the_format_the_command_line_asks_for() {
    assert!(
        install(LogFormat::Text, LogLevel::Debug).is_ok(),
        "the text logger installs"
    );
    assert!(
        install(LogFormat::Json, LogLevel::Info).is_err(),
        "a process installs one logger"
    );
}
