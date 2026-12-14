use std::num::NonZeroU32;
use std::time::Duration;

/// How long and how many of what the Backend keeps, given to an adapter when the node builds it because
/// `sweep` takes neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    /// How long an audit record is kept after the time it carries.
    pub audit: Duration,
    /// How many revisions of a contract a revision sweep keeps.
    pub revisions: NonZeroU32,
}

impl Default for Retention {
    /// The defaults of `audit.retention` and `registry.retained_revisions`.
    fn default() -> Self {
        Self {
            audit: Duration::from_secs(7 * 24 * 60 * 60),
            revisions: NonZeroU32::MIN.saturating_add(19),
        }
    }
}

#[cfg(test)]
#[path = "retention_test.rs"]
mod retention_test;
