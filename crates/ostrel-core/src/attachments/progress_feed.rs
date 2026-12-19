//! Which progress report a party waiting on a call is sent next, and when.
//!
//! The call's record holds one latest report, whichever attempt or branch sent it, and a party is sent that
//! report: a retry's first report after an older attempt's, whose percent may be lower, is sent as the record
//! holds it. A report is the same as the one last sent when its percent, its message and its time are, and
//! then nothing is owed; the Backend stamps each report it records with its own time, so two reports of equal
//! content differ in it.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;

use super::Reported;

/// How long a stream waits after a progress frame before it sends the next, in Backend time.
pub const PROGRESS_WINDOW: Duration = Duration::from_secs(1);

/// What a wake that found a report owes the party.
#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    /// No report, or the one the party was last sent.
    Nothing,
    /// A report not sent yet, whose window is open.
    Send(Progress),
    /// A report not sent yet that the window of the last frame holds back for this long: the stream is to
    /// read the call again then, which finds the latest report.
    Hold { opens_in: Duration },
}

/// The progress frames one stream has sent, which decides what its next wake sends.
#[derive(Debug, Default)]
pub struct ProgressFeed {
    sent: Option<Reported>,
    /// When the window of the last frame started: the read that sent it, or the first read dated before it,
    /// which a clock that moved back makes.
    window_from: Option<Ts>,
}

impl ProgressFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// What a wake that read `reported` owes the party. A frame that could not be sent leaves the report owed.
    /// A report read at a time before the window started makes that read the start of the window, so a clock
    /// that moved back holds a report for one window at most.
    pub fn offer(&mut self, reported: Option<&Reported>) -> Offer {
        let Some(found) = reported else {
            return Offer::Nothing;
        };
        let Some(last) = &self.sent else {
            return Offer::Send(found.report.clone());
        };
        if last.report == found.report {
            return Offer::Nothing;
        }
        let window_from = self
            .window_from
            .map_or(last.read_at, |from| from.min(found.read_at));
        self.window_from = Some(window_from);
        match until_window_opens(window_from, found.read_at) {
            Some(opens_in) => Offer::Hold { opens_in },
            None => Offer::Send(found.report.clone()),
        }
    }

    /// Records that the frame for `reported` was sent, which starts a window at the time of its read.
    pub fn sent(&mut self, reported: &Reported) {
        self.sent = Some(reported.clone());
        self.window_from = Some(reported.read_at);
    }
}

/// How much of the window that started at `from` is left at the read at `at`; `None` once it is open.
fn until_window_opens(from: Ts, at: Ts) -> Option<Duration> {
    let elapsed = u64::try_from(at.unix_micros() - from.unix_micros()).unwrap_or(0);
    PROGRESS_WINDOW
        .checked_sub(Duration::from_micros(elapsed))
        .filter(|left| !left.is_zero())
}

#[cfg(test)]
#[path = "progress_feed_test.rs"]
mod progress_feed_test;
