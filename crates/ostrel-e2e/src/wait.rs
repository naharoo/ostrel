//! Bounded, named waits: a test never sleeps for a duration, it waits for a condition and says which.

use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

/// How often a condition is looked at again.
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The time every wait on a thing the cluster does is given on top of the spec quantity it is bounded by, so
/// that a loaded two-core runner does not turn a correct run into a failure.
pub const GRACE: Duration = Duration::from_secs(10);

/// A call deadline that no scenario, whatever its load, reaches on real time: ten times the longest failure bound
/// of any scenario. A scenario whose subject is the deadline moves a manual clock instead.
pub const CALL_TIMEOUT_NO_DELAY_REACHES: Duration = Duration::from_mins(10);

/// What did not happen, and how long it was given.
#[derive(Clone, PartialEq, Eq)]
pub struct Stalled {
    pub what: &'static str,
    pub within: Duration,
}

impl Stalled {
    /// The message of the stall, followed by the warnings and errors the nodes logged, which are what usually
    /// names the entry or call a stalled scenario waited for.
    pub fn describe(&self, alarms: &Alarms) -> String {
        let message = format!("{} did not happen within {:?}", self.what, self.within);
        format!("{message}{}", alarm_report(alarms))
    }

    /// The `Debug` form of the stall, followed by the same report. A scenario returns its failure as a
    /// `Box<dyn Error>`, which the test harness prints with `Debug`.
    pub fn debug_with(&self, alarms: &Alarms) -> String {
        let shown = format!("{:?}", FieldsOf(self));
        format!("{shown}{}", alarm_report(alarms))
    }
}

/// The derived `Debug` of [`Stalled`], so that the report is added to it and not to a second spelling of it.
struct FieldsOf<'a>(&'a Stalled);

impl std::fmt::Debug for FieldsOf<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Stalled")
            .field("what", &self.0.what)
            .field("within", &self.0.within)
            .finish()
    }
}

/// What follows a stall: nothing where no node warned, else the latest [`SHOWN_ALARMS`] lines, oldest first.
fn alarm_report(alarms: &Alarms) -> String {
    let lines = alarms.lines();
    if lines.is_empty() {
        return String::new();
    }
    let left_out = lines.len().saturating_sub(SHOWN_ALARMS);
    let mut shown = Vec::new();
    if left_out > 0 {
        shown.push(format!("({left_out} earlier lines left out)"));
    }
    shown.extend(lines.into_iter().skip(left_out));
    format!(
        "; the nodes warned or failed while the scenario ran:\n  {}",
        shown.join("\n  ")
    )
}

impl std::fmt::Debug for Stalled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.debug_with(Alarms::global()))
    }
}

impl std::fmt::Display for Stalled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.describe(Alarms::global()))
    }
}

impl std::error::Error for Stalled {}

/// How many of the latest alarms a stall shows.
pub const SHOWN_ALARMS: usize = 10;

/// The warnings and errors that nodes logged, which a stall reports. The nodes of a scenario feed the one of the
/// process; the runner starts a process for each test, so it holds what that scenario's nodes logged.
#[derive(Debug, Default)]
pub struct Alarms {
    lines: Mutex<Vec<String>>,
}

impl Alarms {
    pub const fn new() -> Self {
        Self {
            lines: Mutex::new(Vec::new()),
        }
    }

    /// The alarms of every node of this process.
    pub fn global() -> &'static Arc<Self> {
        static GLOBAL: LazyLock<Arc<Alarms>> = LazyLock::new(Arc::default);
        &GLOBAL
    }

    /// Keeps `line`, a line of a node's output, when it is a JSON log line of level warn or error.
    pub fn note(&self, line: &str) {
        let is_alarm = serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .and_then(|logged| logged.get("level")?.as_str().map(str::to_ascii_uppercase))
            .is_some_and(|level| level == "WARN" || level == "ERROR");
        if is_alarm {
            self.lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(line.to_owned());
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The first answer of `probe` that is `Some`, asked again every [`POLL_INTERVAL`], or the stall naming `what`.
pub async fn until<T, Probe, Probing>(
    what: &'static str,
    within: Duration,
    mut probe: Probe,
) -> Result<T, Stalled>
where
    Probe: FnMut() -> Probing,
    Probing: Future<Output = Option<T>>,
{
    let looking = async {
        loop {
            if let Some(found) = probe().await {
                return found;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    };
    bounded(what, within, looking).await
}

/// The answer of `future`, or the stall naming `what`.
pub async fn bounded<T>(
    what: &'static str,
    within: Duration,
    future: impl Future<Output = T>,
) -> Result<T, Stalled> {
    tokio::time::timeout(within, future)
        .await
        .map_err(|_elapsed| Stalled { what, within })
}

/// The answer of a read that loops over the frames of a stream, such as one that skips keepalives: the loop as a
/// whole is bounded by `within`, so frames that keep coming cannot hold back the one that never does.
pub async fn read_within<T, E: Into<Box<dyn std::error::Error>>>(
    what: &'static str,
    within: Duration,
    reading: impl Future<Output = Result<T, E>>,
) -> Result<T, Box<dyn std::error::Error>> {
    match bounded(what, within, reading).await {
        Ok(read) => read.map_err(Into::into),
        Err(stalled) => Err(stalled.into()),
    }
}

#[cfg(test)]
#[path = "wait_test.rs"]
mod wait_test;
