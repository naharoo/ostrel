//! Which progress report a party waiting on a call is sent next, and when.

use std::time::Duration;

use ostrel_proto::ostrel::gateway::v1::Progress;

use super::Reported;

/// How long a stream waits after a progress frame before it sends the next.
pub const PROGRESS_WINDOW: Duration = Duration::from_secs(1);

/// What a wake that found `reported` owes the party.
#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    Nothing,
    Send(Progress),
    Hold { opens_in: Duration },
}

/// The progress frames one stream has sent.
#[derive(Debug, Default)]
pub struct ProgressFeed {
    sent: Option<Reported>,
}

impl ProgressFeed {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn offer(&self, _reported: Option<&Reported>) -> Offer {
        Offer::Nothing
    }

    pub fn sent(&mut self, reported: &Reported) {
        self.sent = Some(reported.clone());
    }
}

#[cfg(test)]
#[path = "progress_feed_test.rs"]
mod progress_feed_test;
