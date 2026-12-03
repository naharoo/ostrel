use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_proto::identifiers::{ContractPackage, GroupName, NodeId, OpId, RegId, Ts};

use super::conformance_start;
use crate::types::{Cursor, NodeInfo, Page, Registration, RevisionWrite, SessionId};

/// The lease every sample registration asks for.
pub(crate) const LEASE_TTL: Duration = Duration::from_secs(30);

/// The capacity every sample registration declares.
pub(crate) const CAPACITY: u32 = 4;

pub(crate) fn package(text: &str) -> ContractPackage {
    parse(text)
}

pub(crate) fn op(text: &str) -> OpId {
    parse(text)
}

pub(crate) fn group(text: &str) -> GroupName {
    parse(text)
}

pub(crate) fn session(text: &str) -> SessionId {
    parse(text)
}

pub(crate) fn cursor(text: &str) -> Cursor {
    parse(text)
}

/// A revision of `package` whose descriptor set is `content`. Its content hash names the content instead of
/// hashing it: equal contents have equal hashes, which is all a Backend compares.
pub(crate) fn revision_write(package: &ContractPackage, content: &str) -> RevisionWrite {
    RevisionWrite {
        package: package.clone(),
        content_hash: format!("sha256:{content}"),
        descriptor_set: Bytes::copy_from_slice(content.as_bytes()),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: format!("pushed {content}"),
    }
}

pub(crate) fn node(version: &str) -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: version.to_owned(),
        started_at: conformance_start(),
    }
}

/// A new registration of `ops` in `group` for a Session on `node_id`.
pub(crate) fn registration(
    session_id: &SessionId,
    node_id: NodeId,
    group: &GroupName,
    ops: &[OpId],
) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        session_id: session_id.clone(),
        node_id,
        group: group.clone(),
        ops: ops.to_vec(),
        capacity: CAPACITY,
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        lease_ttl: LEASE_TTL,
    }
}

pub(crate) fn first_page(limit: NonZeroU32) -> Page {
    Page { after: None, limit }
}

/// `at` moved forward by `by`.
#[expect(
    clippy::expect_used,
    reason = "conformance tests move time by seconds from 2026, far within the backend time range"
)]
pub(crate) fn later(at: Ts, by: Duration) -> Ts {
    let by_micros =
        i64::try_from(by.as_micros()).expect("a test duration fits in i64 microseconds");
    Ts::try_from(at.unix_micros() + by_micros).expect("a test time is a valid backend time")
}

#[expect(
    clippy::expect_used,
    reason = "every sample literal is a valid identifier, so parsing cannot fail"
)]
fn parse<'a, T>(text: &'a str) -> T
where
    T: TryFrom<&'a str>,
    T::Error: std::fmt::Debug,
{
    T::try_from(text).expect("a sample literal is a valid identifier")
}

#[cfg(test)]
#[path = "samples_test.rs"]
mod samples_test;
