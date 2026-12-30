use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::{NodeId, Ts};
use sha2::{Digest as _, Sha256};

use super::conformance_start;
use crate::types::{
    BranchTarget, ClaimId, ClaimRequest, Cursor, DispatchSpec, Expired, ExpiryKind, ExpirySubject,
    LocalClaim, NewCall, Next, NodeInfo, Page, Registration, ReportId, ReportedProgress,
    RevisionNumber, RevisionWrite, Seq, SessionId, SpanId, Target,
};

/// The lease every sample registration asks for.
pub(crate) const LEASE_TTL: Duration = Duration::from_secs(30);

/// The client that owns every sample registration.
pub(crate) const OWNING_CLIENT: &str = "client-a";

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
        counts: None,
        lease_ends_at: None,
    }
}

/// A node that registered nothing: asking `members` as it reads the totals and an empty slice.
pub(crate) fn nobody() -> NodeId {
    NodeId::generate()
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
        client_id: OWNING_CLIENT.to_owned(),
        session_id: session_id.clone(),
        node_id,
        group: group.clone(),
        ops: ops.to_vec(),
        capacity: CAPACITY,
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        lease_ttl: LEASE_TTL,
        sdk: None,
    }
}

/// How long after admission every sample call's `Dispatch` watchdog is due.
pub(crate) const DISPATCH_GRACE: Duration = Duration::from_secs(5);

/// How long every sample call may take from its admission.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_millis(CALL_TIMEOUT_MS);

const CALL_TIMEOUT_MS: u64 = 60_000;

/// How long every sample call keeps its result once completed: a day, longer than any test runs past a deadline.
pub(crate) const RESULT_RETENTION: Duration = Duration::from_millis(RESULT_RETENTION_MS);

const RESULT_RETENTION_MS: u64 = 86_400_000;

/// The attempt lease every sample claim asks for.
pub(crate) const ATTEMPT_LEASE_TTL: Duration = Duration::from_secs(30);

/// A new unicast, at-most-once request-response call of `op`, admitted at `admitted_at`: its deadline is
/// [`CALL_TIMEOUT`] later, it keeps its result for [`RESULT_RETENTION`], it has no attempt timeout, progress
/// interval or idempotency key, and its request,
/// metadata, forward blob and trace name the call, so every call's are its own.
pub(crate) fn new_call(op: &OpId, admitted_at: Ts) -> NewCall {
    let call_id = CallId::generate_in(sample_slot());
    intended_admissions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(call_id, Admission::made_for(admitted_at));
    NewCall {
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: op.package().to_string(),
            revision: 1,
            content_hash: SAMPLE_CONTENT_HASH.to_owned(),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: CALL_TIMEOUT_MS,
                result_retention_ms: RESULT_RETENTION_MS,
                ..PolicySnapshot::default()
            }),
            tenant: "tenant-a".to_owned(),
            scope: "client-a".to_owned(),
            client_id: "client-a".to_owned(),
            request: format!("request of {call_id}").into_bytes(),
            forward: format!("forward of {call_id}").into_bytes(),
            metadata: format!("metadata of {call_id}").into_bytes(),
            trace: Some(TraceContext {
                traceparent: format!("traceparent of {call_id}"),
                tracestate: String::new(),
                baggage: String::new(),
            }),
            caller_node: "caller-node".to_owned(),
            ..CallRecordInit::default()
        },
        forwarded_token: None,
        timeout: CALL_TIMEOUT,
        dispatch_grace: DISPATCH_GRACE,
        dedup: None,
        quotas: Vec::new(),
        span_id: span_id(&format!("span of call {call_id}")),
    }
}

const SAMPLE_CONTENT_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000001";

/// The first dispatch of a unicast call into `group`'s queue.
pub(crate) fn dispatch_to(group: &GroupName, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            branch: Branch::Unicast,
            group: group.clone(),
            span_id: attempt_span_id(),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: None,
    }
}

/// A claim of up to `max` invocations for `registration` by its own Session and node.
pub(crate) fn claim_request(registration: &Registration, claim_id: &str, max: u32) -> ClaimRequest {
    ClaimRequest {
        claim_id: parse::<ClaimId>(claim_id),
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        max,
        lease_ttl: ATTEMPT_LEASE_TTL,
        continuation: None,
    }
}

/// The claim `dispatch_and_claim` makes for `registration` by its own Session and node.
pub(crate) fn local_claim(registration: &Registration, claim_id: &str) -> LocalClaim {
    LocalClaim {
        claim_id: parse::<ClaimId>(claim_id),
        reg_id: registration.reg_id,
        session_id: registration.session_id.clone(),
        node_id: registration.node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
    }
}

/// The report id whose number is `number`, which is not zero.
#[expect(
    clippy::expect_used,
    reason = "a sample report id number is a non-zero literal"
)]
pub(crate) fn report_id(number: u64) -> ReportId {
    ReportId::from_nonzero(
        std::num::NonZeroU64::new(number).expect("a sample report id number is not zero"),
    )
}

/// The report as the call's record holds it once the Backend recorded it at `at`: its own time, whatever
/// time the entry carried.
pub(crate) fn stamped(
    report: &ReportedProgress,
    at: Ts,
) -> ostrel_gateway_proto::ostrel::gateway::v1::Progress {
    ostrel_gateway_proto::ostrel::gateway::v1::Progress {
        at: Some(at.into()),
        ..report.progress.clone()
    }
}

/// The id of the span of an attempt a sample dispatch creates.
pub(crate) fn attempt_span_id() -> SpanId {
    span_id("the span of a sample attempt")
}

/// A redelivery until `queue_expires_at` whose attempt has the sample span id.
pub(crate) fn redelivery_until(queue_expires_at: Ts) -> Next {
    Next::Redeliver {
        queue_expires_at,
        span_id: attempt_span_id(),
    }
}

/// The groups of a Broadcast with a span id for the first attempt of each branch, as the group's name tells them
/// apart.
pub(crate) fn branches_to(groups: Vec<GroupName>) -> Vec<BranchTarget> {
    groups
        .into_iter()
        .map(|group| BranchTarget {
            span_id: first_branch_span_id(&group),
            group,
        })
        .collect()
}

/// The id `branches_to` gives the first attempt of the branch of `group`.
pub(crate) fn first_branch_span_id(group: &GroupName) -> SpanId {
    span_id(&format!(
        "the span of the first attempt of the branch of {group}"
    ))
}

/// A span id that is the same for the same `seed` and differs, as far as a test can tell, for another.
#[expect(
    clippy::expect_used,
    reason = "eight bytes of a digest are all zero for no seed a conformance test uses"
)]
pub(crate) fn span_id(seed: &str) -> SpanId {
    let digest = Sha256::digest(seed.as_bytes());
    let bytes: [u8; 8] = digest
        .first_chunk::<8>()
        .copied()
        .expect("a digest has at least eight bytes");
    SpanId::try_from(bytes).expect("the digest of a sample seed is not all zero")
}

/// Attempt `attempt` of a unicast call.
#[expect(
    clippy::expect_used,
    reason = "conformance tests name attempt numbers as positive literals"
)]
pub(crate) fn unicast_attempt(call_id: CallId, attempt: u32) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(attempt).expect("a sample attempt number is positive"),
    }
}

/// The kind and subject of each claimed expiry entry, in order: what a conformance test compares, as entry ids
/// are the adapter's own.
pub(crate) fn subjects(claimed: &[Expired]) -> Vec<(ExpiryKind, ExpirySubject)> {
    claimed
        .iter()
        .map(|expired| (expired.kind(), expired.subject().clone()))
        .collect()
}

/// `at` moved back by `by`.
#[expect(
    clippy::expect_used,
    reason = "conformance tests move time back by seconds from 2026, far within the backend time range"
)]
pub(crate) fn earlier(at: Ts, by: Duration) -> Ts {
    let by_micros =
        i64::try_from(by.as_micros()).expect("a test duration fits in i64 microseconds");
    Ts::try_from(at.unix_micros() - by_micros).expect("a test time is a valid backend time")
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
pub(crate) fn parse<'a, T>(text: &'a str) -> T
where
    T: TryFrom<&'a str>,
    T::Error: std::fmt::Debug,
{
    T::try_from(text).expect("a sample literal is a valid identifier")
}

#[cfg(test)]
#[path = "samples_test.rs"]
mod samples_test;

/// The time a sample call was made for, which its test sets the test clock to before it admits the call, and the
/// time its admission answered, which is the shard's own and equals the first on a shard that reads the test clock.
#[derive(Clone, Copy)]
struct Admission {
    made_for: Ts,
    admitted_at: Ts,
}

impl Admission {
    fn made_for(at: Ts) -> Self {
        Self {
            made_for: at,
            admitted_at: at,
        }
    }

    /// How far the shard that stamped the admission reads ahead of the test clock, in microseconds.
    fn shard_offset_micros(self) -> i64 {
        self.admitted_at.unix_micros() - self.made_for.unix_micros()
    }
}

/// The time each sample call is meant to be admitted at, which its test sets the clock to before it admits the
/// call. Entries are only ever added, under the lock, for a call id `new_call` has just generated, so tests running
/// in parallel never write or read an entry of another's call; the map is as long as the calls the process makes.
fn intended_admissions() -> &'static std::sync::Mutex<std::collections::HashMap<CallId, Admission>>
{
    static INTENDED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<CallId, Admission>>,
    > = std::sync::OnceLock::new();
    INTENDED.get_or_init(Default::default)
}

/// Sets the time a sample call is admitted at to the one its admission answered, for a call a shard whose
/// clock is not the test's admitted. A call no sample made is left alone.
pub(crate) fn admitted_at_stamp(call_id: CallId, admitted_at: Ts) {
    if let Some(known) = intended_admissions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_mut(&call_id)
    {
        known.admitted_at = admitted_at;
    }
}

/// How far the shard that holds `call_id` reads ahead of the test clock, in microseconds; zero before its admission
/// was answered.
#[expect(
    clippy::panic,
    reason = "a call no sample made has no shard offset, and a silent default would hide the misuse"
)]
fn shard_offset_micros(call_id: &CallId) -> i64 {
    intended_admissions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(call_id)
        .map_or_else(
            || panic!("call {call_id} was not made by new_call"),
            |known| known.shard_offset_micros(),
        )
}

/// What a test expects of a sample call from the time it was made for.
pub(crate) trait SampleDeadline {
    /// The time the call is admitted at: the one its test made it for. A call that `new_call` did not make has none, and
    /// asking for it panics.
    fn admitted_at(&self) -> Ts;

    /// The deadline the call has when it is admitted at [`Self::admitted_at`].
    fn deadline(&self) -> Ts;

    /// The time the test clock reads when the shard that holds this call reads `shard_time`: the shard's clock is
    /// the test clock shifted by the offset the admission showed, so a test that wants the call's shard at a
    /// time derived from the call's own times sets the test clock to this.
    /// Before the admission was answered the offset is zero.
    fn test_time_at(&self, shard_time: Ts) -> Ts;

    /// The time the shard that holds this call reads when the test clock reads `test_time`: the inverse of
    /// [`Self::test_time_at`].
    fn shard_time_at(&self, test_time: Ts) -> Ts;
}

impl SampleDeadline for NewCall {
    #[expect(
        clippy::panic,
        reason = "a call no sample made has no time it was meant for, and a silent default would hide the misuse"
    )]
    fn admitted_at(&self) -> Ts {
        intended_admissions()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&self.call_id)
            .map_or_else(
                || panic!("call {} was not made by new_call", self.call_id),
                |known| known.admitted_at,
            )
    }

    #[expect(
        clippy::expect_used,
        reason = "a test time shifted by a shard offset stays a valid backend time"
    )]
    fn test_time_at(&self, shard_time: Ts) -> Ts {
        Ts::try_from(shard_time.unix_micros() - shard_offset_micros(&self.call_id))
            .expect("a test time is a valid backend time")
    }

    #[expect(
        clippy::expect_used,
        reason = "a test time shifted by a shard offset stays a valid backend time"
    )]
    fn shard_time_at(&self, test_time: Ts) -> Ts {
        Ts::try_from(test_time.unix_micros() + shard_offset_micros(&self.call_id))
            .expect("a test time is a valid backend time")
    }

    fn deadline(&self) -> Ts {
        later(self.admitted_at(), self.timeout)
    }
}

/// The slot every sample call is made in, so that the calls of one test share one shard and a Backend of
/// several shards answers the single queue, the group limits and the quotas that tests read as one. It is the
/// last slot: the shard of a Backend of several that the home shard, which holds what belongs to no call, is not.
pub(crate) fn sample_slot() -> ostrel_gateway_proto::identifiers::Slot {
    ostrel_gateway_proto::identifiers::Slot::new(ostrel_gateway_proto::identifiers::SLOT_COUNT - 1)
        .unwrap_or(ostrel_gateway_proto::identifiers::Slot::HOME)
}

/// `call` made in `slot`: the same call with a call id of that slot, admitted when it was meant to be.
pub(crate) fn remade_in(
    mut call: NewCall,
    slot: ostrel_gateway_proto::identifiers::Slot,
) -> NewCall {
    let known = intended_admissions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&call.call_id)
        .copied()
        .unwrap_or_else(|| Admission::made_for(call.admitted_at()));
    call.call_id = call.call_id.with_slot(slot);
    call.record.call_id = call.call_id.to_string();
    intended_admissions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(call.call_id, known);
    call
}

/// What `admit` answers for `call` made at `admitted_at`, the time of the step that admitted it.
pub(crate) fn admission_of(
    call: &NewCall,
    made: crate::types::Made,
    admitted_at: Ts,
) -> crate::types::Admission {
    crate::types::Admission::Admitted {
        call_id: call.call_id,
        made,
        admitted_at,
        deadline: later(admitted_at, call.timeout),
    }
}

/// The timeout that puts the deadline of a call admitted at the start of a conformance run at `deadline`.
pub(crate) fn timeout_from_start_to(deadline: Ts) -> Duration {
    Duration::from_micros(
        deadline
            .unix_micros()
            .saturating_sub(conformance_start().unix_micros())
            .unsigned_abs(),
    )
}
