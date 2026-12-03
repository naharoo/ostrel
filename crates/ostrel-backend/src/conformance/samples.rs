use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_proto::canonical_descriptor_set::ContentHash;
use ostrel_proto::identifiers::{ContractPackage, GroupName, NodeId, OpId, RegId, Ts};

use super::conformance_start;
use crate::types::{
    Cursor, NodeInfo, Page, Registration, RevisionNumber, RevisionWrite, Seq, SessionId,
};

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

/// A revision of `package` whose descriptor set is `content`, at most 32 bytes. Its content hash encodes the
/// content instead of hashing it: equal contents have equal hashes and different ones differ, which is all a
/// Backend compares.
pub(crate) fn revision_write(package: &ContractPackage, content: &str) -> RevisionWrite {
    RevisionWrite {
        package: package.clone(),
        content_hash: content_hash(content),
        descriptor_set: Bytes::copy_from_slice(content.as_bytes()),
        pushed_by: "admin".to_owned(),
        forced: false,
        change_summary: format!("pushed {content}"),
    }
}

pub(crate) fn seq(number: u64) -> Seq {
    Seq::from(number)
}

#[expect(
    clippy::expect_used,
    reason = "conformance tests name revision numbers as positive literals"
)]
pub(crate) fn rev(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).expect("a sample revision number is positive")
}

/// `sha256:` and the content's bytes in lowercase hex, padded with zeros to a digest's 64 digits.
#[expect(
    clippy::expect_used,
    reason = "sample contents are short literals, and their padded hex is a well-formed content hash"
)]
fn content_hash(content: &str) -> ContentHash {
    assert!(
        content.len() <= DIGEST_BYTES,
        "sample content {content:?} is longer than a digest"
    );
    let digits = content.bytes().fold(String::new(), |mut digits, byte| {
        write!(digits, "{byte:02x}").expect("writing to a String cannot fail");
        digits
    });
    format!("sha256:{digits:0<64}")
        .parse()
        .expect("padded lowercase hex is a well-formed content hash")
}

const DIGEST_BYTES: usize = 32;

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
