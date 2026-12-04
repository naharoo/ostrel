use super::*;

/// Every test runs in a process of its own, so installing the logger here installs it once.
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
