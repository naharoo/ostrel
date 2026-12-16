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
    /// How long after a revision stopped being the latest a revision sweep may delete it.
    pub revision_age: Duration,
}

impl Default for Retention {
    /// The defaults of `audit.retention` and `registry.retained_revisions`, and the age the default caps add up
    /// to: four hours, seven days and one day.
    fn default() -> Self {
        Self {
            audit: Duration::from_hours(168),
            revisions: NonZeroU32::MIN.saturating_add(19),
            revision_age: Duration::from_hours(196),
        }
    }
}

#[cfg(test)]
#[path = "retention_test.rs"]
mod retention_test;
