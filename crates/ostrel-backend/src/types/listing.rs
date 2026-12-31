use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_values::Ts;

use super::CallSummary;
use super::opaque_id::Cursor;
use crate::ShardIndex;

/// Which page of a listing to read: up to `limit` items after `after`, or from the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub after: Option<Cursor>,
    pub limit: NonZeroU32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paged<T> {
    pub items: Vec<T>,
    /// Absent on the last page.
    pub next: Option<Cursor>,
}

/// A page of calls read to be looked at, never to decide on: the calls found, and whether a shard that did not
/// answer left some out. A listing that is acted on reads [`Backend::calls`](crate::Backend::calls), which
/// returns every shard's calls or fails.
#[derive(Debug, Clone, PartialEq)]
#[must_use = "a partial listing must be said to be partial"]
pub enum CallsShown {
    /// Every shard answered.
    Complete(Paged<CallSummary>),
    /// The shards in `unanswered`, never empty, did not answer, so calls of theirs are missing from `shown`.
    Partial {
        shown: Paged<CallSummary>,
        unanswered: Vec<ShardIndex>,
    },
}

impl CallsShown {
    pub fn shown(&self) -> &Paged<CallSummary> {
        match self {
            Self::Complete(shown) | Self::Partial { shown, .. } => shown,
        }
    }

    /// The shards that did not answer: none when the listing is complete.
    pub fn unanswered(&self) -> &[ShardIndex] {
        match self {
            Self::Complete(_) => &[],
            Self::Partial { unanswered, .. } => unanswered,
        }
    }
}

/// How many audit entries one listing call examines, newest first, before it returns the page it has with a
/// cursor to go on from; it bounds the work a call does however few entries match.
pub const AUDIT_SCAN_BUDGET: usize = 100;

/// How far past the Backend's time an audit event may be dated; an event dated further is invalid.
pub const AUDIT_FUTURE_BOUND: Duration = Duration::from_secs(60);

/// Narrows an audit listing; an absent field matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// e.g. `contract.pushed`.
    pub action: Option<String>,
    pub since: Option<Ts>,
}
