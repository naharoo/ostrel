use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;

use super::opaque_id::Cursor;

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
