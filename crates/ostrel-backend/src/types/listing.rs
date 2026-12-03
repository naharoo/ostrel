use std::num::NonZeroU32;

use ostrel_proto::identifiers::Ts;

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

/// Narrows an audit listing; an absent field matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// e.g. `contract.pushed`.
    pub action: Option<String>,
    pub since: Option<Ts>,
}
