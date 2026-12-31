//! The script steps of a benchmark node, one line each, for the timeline of a call.

use std::io::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();

/// The line of one step: the shard, the script, the microseconds since the Unix epoch the step began at, the
/// microseconds it waited for a connection, the microseconds the script took on it, and the call and claim ids the
/// step is for, comma-separated, or `-` for a step that is for none.
pub(crate) fn line(
    shard: &str,
    script: &str,
    began: Duration,
    waited: Duration,
    ran: Duration,
    ids: &[String],
) -> String {
    let ids = if ids.is_empty() {
        "-".to_owned()
    } else {
        ids.join(",")
    };
    format!(
        "{shard} {script} {} {} {} {ids}\n",
        began.as_micros(),
        waited.as_micros(),
        ran.as_micros()
    )
}

pub(crate) fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

pub(crate) fn record(
    shard: &str,
    script: &str,
    began: Duration,
    waited: Duration,
    ran: Duration,
    ids: &[String],
) {
    let log = LOG.get_or_init(|| {
        let path = std::env::var_os("OSTREL_STEP_LOG")?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        Some(Mutex::new(file))
    });
    if let Some(file) = log
        && let Ok(mut file) = file.lock()
    {
        let _written = file.write_all(line(shard, script, began, waited, ran, ids).as_bytes());
    }
}

#[cfg(test)]
#[path = "step_log_test.rs"]
mod step_log_test;
