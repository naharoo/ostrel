//! What a heartbeat reports of an attempt in flight: the attempt, and the progress its handler reported.

use ostrel_backend::types::{ReportId, ReportedProgress};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;

/// The most characters a progress message holds.
const MAX_MESSAGE_CHARS: usize = 256;
const MAX_PERCENT: u32 = 100;

/// An attempt a heartbeat reports in flight, with the progress its handler reported since the last
/// heartbeat. Only a report re-arms the attempt's progress expiry; an entry without one renews the lease
/// and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptHeartbeat {
    pub attempt: AttemptRef,
    pub progress: Option<ProgressReport>,
}

/// A progress report within the bounds a handler may report, with the id the node drew for it when it received it
/// from the responder. Every send of the report to the Backend carries that id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressReport {
    percent: Option<u32>,
    message: String,
    id: ReportId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidProgressReport {
    #[error("a progress percent is 0 to 100, not {percent}")]
    PercentOutOfRange { percent: u32 },
    #[error("a progress message is at most 256 characters, not {chars}")]
    MessageTooLong { chars: usize },
}

impl ProgressReport {
    pub fn new(
        percent: Option<u32>,
        message: String,
        id: ReportId,
    ) -> Result<Self, InvalidProgressReport> {
        if let Some(percent) = percent.filter(|percent| *percent > MAX_PERCENT) {
            return Err(InvalidProgressReport::PercentOutOfRange { percent });
        }
        let chars = message.chars().count();
        if chars > MAX_MESSAGE_CHARS {
            return Err(InvalidProgressReport::MessageTooLong { chars });
        }
        Ok(Self {
            percent,
            message,
            id,
        })
    }

    pub(crate) fn reported(&self) -> ReportedProgress {
        ReportedProgress {
            id: self.id,
            progress: Progress::from(self.clone()),
        }
    }
}

impl From<ProgressReport> for Progress {
    fn from(report: ProgressReport) -> Self {
        Self {
            percent: report.percent,
            message: report.message,
            at: None,
        }
    }
}

#[cfg(test)]
#[path = "heartbeat_test.rs"]
mod heartbeat_test;
