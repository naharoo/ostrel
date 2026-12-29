//! Builders the state modules' unit tests share.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    AppErrorBlob, AttemptResult, ClaimId, ClaimRequest, DedupSpec, DispatchSpec, Event,
    EventStream, ExpiryKind, ExpirySubject, NewCall, QuotaCheck, QuotaTerms, Registration,
    SessionId, Target, quota_key_hash,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, ExchangePattern, TraceContext};
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot, policy_snapshot};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;

use super::State;
use super::outcomes::ReportedResult;
use super::queues::{Positions, QueuedInvocation, QueuesState, Sweep, Taker};

pub(crate) const DISPATCH_GRACE: Duration = Duration::from_micros(50);
pub(crate) const LEASE_TTL: Duration = Duration::from_micros(100);

/// How long every test call keeps its result once completed: far longer than any unit test runs.
pub(crate) const RESULT_RETENTION_MS: u64 = 1_000_000;

/// A time at which no test call has expired yet, for reading records whatever happened to them.
pub(crate) const BEFORE_EXPIRY: Ts = Ts::UNIX_EPOCH;

/// When the invocation of a call queued directly on its [`super::stored_call::StoredCall`] expires.
pub(crate) const QUEUE_EXPIRES_AT: i64 = 5_000;

pub(crate) fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

pub(crate) fn op(text: &str) -> OpId {
    text.parse().unwrap()
}

pub(crate) fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

pub(crate) fn group(text: &str) -> GroupName {
    text.parse().unwrap()
}

pub(crate) fn session(text: &str) -> SessionId {
    SessionId::try_from(text).unwrap()
}

/// A valid unicast, at-most-once request-response call of `op` due at `deadline`, keeping its result for
/// [`RESULT_RETENTION_MS`].
pub(crate) fn new_call(op: &OpId, deadline: Ts) -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        forwarded_token: None,
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            contract: op.package().to_string(),
            revision: 3,
            content_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000001"
                .to_owned(),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 1,
                result_retention_ms: RESULT_RETENTION_MS,
                ..PolicySnapshot::default()
            }),
            request: b"request".to_vec(),
            forward: b"forward".to_vec(),
            metadata: b"metadata".to_vec(),
            trace: Some(TraceContext {
                traceparent: "traceparent".to_owned(),
                tracestate: "tracestate".to_owned(),
                baggage: "baggage".to_owned(),
            }),
            ..CallRecordInit::default()
        },
        timeout: Duration::from_micros(deadline.unix_micros().unsigned_abs()),
        dispatch_grace: DISPATCH_GRACE,
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

/// The window of every idempotent test call: a thousand milliseconds, that is a million microseconds of test time.
pub(crate) const DEDUP_WINDOW_MS: u64 = 1_000;

/// The most bytes of result an idempotent test call caches.
pub(crate) const MAX_CACHED_RESULT_BYTES: u64 = 8;

pub(crate) const DEDUP_SCOPE: &str = "tenant:acme";
pub(crate) const DEDUP_KEY: &str = "order-17";

/// A call of `op` under [`DEDUP_KEY`] in [`DEDUP_SCOPE`] asking for the request `request`, with the policy of an
/// op whose results are cached up to [`MAX_CACHED_RESULT_BYTES`] for [`DEDUP_WINDOW_MS`].
pub(crate) fn idempotent_call(op: &OpId, deadline: Ts, request: u8) -> NewCall {
    let mut call = new_call(op, deadline);
    DEDUP_KEY.clone_into(&mut call.record.idempotency_key);
    DEDUP_SCOPE.clone_into(&mut call.record.scope);
    call.record.policy.as_mut().unwrap().idempotency = Some(policy_snapshot::Idempotency {
        source: Some(policy_snapshot::idempotency::Source::KeyHeader(true)),
        window_ms: DEDUP_WINDOW_MS,
        scope: String::new(),
        max_cached_result_bytes: MAX_CACHED_RESULT_BYTES,
    });
    call.dedup = Some(DedupSpec::of(DEDUP_SCOPE, DEDUP_KEY, [request; 32]));
    call
}

pub(crate) fn dispatch_to(group_name: &str, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: group(group_name),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: None,
    }
}

pub(crate) fn attempt(call_id: CallId, number: u32) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(number).unwrap(),
    }
}

pub(crate) fn registration(session_text: &str, group_name: &str, ops: &[OpId]) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: session(session_text),
        node_id: NodeId::generate(),
        group: group(group_name),
        ops: ops.to_vec(),
        capacity: 3,
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        lease_ttl: LEASE_TTL,
        sdk: None,
    }
}

pub(crate) fn claim_request(r: &Registration, claim_id: &str, max: u32) -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::try_from(claim_id).unwrap(),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id: r.node_id,
        max,
        lease_ttl: LEASE_TTL,
        continuation: None,
    }
}

/// The events published to `events` so far, in order.
pub(crate) fn drain(events: &mut EventStream) -> Vec<Event> {
    let mut context = Context::from_waker(Waker::noop());
    let mut drained = Vec::new();
    while let Poll::Ready(Some(event)) = events.as_mut().poll_next(&mut context) {
        drained.push(event);
    }
    drained
}

/// The subjects of the entries of `kind` due at `at`, claimed for one microsecond.
pub(crate) fn due(state: &mut State, kind: ExpiryKind, at: Ts) -> Vec<ExpirySubject> {
    state
        .expiry
        .claim(
            ClaimId::generate(),
            kind,
            at,
            NonZeroU32::MAX,
            Duration::from_micros(1),
            ts(at.unix_micros() + 1),
        )
        .expect("a new id is never reused")
        .iter()
        .map(|entry| entry.subject().clone())
        .collect()
}

/// When [`run`] claims a call.
pub(crate) const CLAIMED_AT: i64 = 10;

/// When the attempt [`run`] claims loses its lease: [`LEASE_TTL`] after [`CLAIMED_AT`].
pub(crate) const LEASE_ENDS: i64 = 110;

/// Registers a responder of `call`'s op in `default`, admits `call` at 0, queues it until its deadline and has
/// the responder claim it at [`CLAIMED_AT`].
pub(crate) fn run(state: &mut State, call: &NewCall) -> Registration {
    let responder = registration("s1", "default", std::slice::from_ref(&call.op));
    state.membership.register(responder.clone(), ts(0)).unwrap();
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(
            &call.call_id,
            &dispatch_to("default", deadline_after(call, ts(0))),
            ts(0),
        )
        .unwrap();
    let claimed = state
        .claim(
            claim_request(&responder, &format!("claim-of-{}", call.call_id), 1),
            ts(CLAIMED_AT),
        )
        .unwrap();
    assert_eq!(
        claimed.invocations.len(),
        1,
        "the responder claims the call"
    );
    responder
}

/// The declared error the unit tests' handlers return; its payload stands for an enveloped one.
pub(crate) fn declared_error(retryable: bool) -> AppError {
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: b"enveloped details".to_vec(),
        retryable,
        message: "out of stock".to_owned(),
    }
}

/// A result with [`declared_error`], encoded as the node passes it.
pub(crate) fn app_error_result(retryable: bool) -> AttemptResult {
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(declared_error(retryable).encode_to_vec())),
        retryable,
    }
}

/// A result whose app error blob is no encoded `AppError`.
pub(crate) fn malformed_app_error_result() -> AttemptResult {
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from_static(&[0x0a, 0x05, b'a'])),
        retryable: false,
    }
}

/// `result` parsed, as the Backend parses every result before applying it.
pub(crate) fn reported(result: AttemptResult) -> ReportedResult {
    ReportedResult::parse(result).unwrap()
}

/// A rate quota of `name` for `key`.
pub(crate) fn rate_check(name: &str, key: &str, rate_per_second: f64, burst: u32) -> QuotaCheck {
    QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, key),
        rate_per_second,
        burst,
    }
}

/// A concurrency quota of `name` for `key`.
pub(crate) fn slots_check(name: &str, key: &str, max_in_flight: u32) -> QuotaCheck {
    QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, key),
        max_in_flight,
    }
}

pub(crate) fn terms(check: &QuotaCheck) -> QuotaTerms {
    QuotaTerms::of(check).unwrap()
}

/// A call of `op` under `quotas`.
pub(crate) fn quoted_call(op: &OpId, deadline: Ts, quotas: Vec<QuotaCheck>) -> NewCall {
    NewCall {
        quotas,
        ..new_call(op, deadline)
    }
}

impl QueuesState {
    /// What a claim of up to `max` invocations by `session`'s registration in `group` takes: rounds of one
    /// invocation per op, until `max` or until nothing more is claimable, with no group limit.
    pub(crate) fn take(
        &mut self,
        ops: &[OpId],
        group: &GroupName,
        session: &SessionId,
        max: NonZeroU32,
        now: Ts,
    ) -> Vec<QueuedInvocation> {
        let taker = Taker {
            ops,
            group,
            session,
            labels: &BTreeMap::new(),
            now,
        };
        let room = usize::try_from(max.get()).unwrap_or(usize::MAX);
        let mut claimed = Vec::new();
        while claimed.len() < room {
            let round = self.take_round(
                &mut Sweep::begin(Positions::default()),
                &taker,
                room - claimed.len(),
                |_, _| true,
            );
            if round.is_empty() {
                break;
            }
            claimed.extend(round);
        }
        claimed
    }
}

pub(crate) fn span() -> ostrel_backend::types::SpanId {
    ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN)
}

/// `call` with a group limit of `limit` for every group.
pub(crate) fn with_group_limit(mut call: NewCall, limit: u32) -> NewCall {
    call.record.policy.as_mut().unwrap().group_max_in_flight = Some(policy_snapshot::GroupLimits {
        default_limit: Some(limit),
        per_group: std::collections::HashMap::new(),
    });
    call
}

/// A registration of `ops` in `group_name` that can claim as many attempts as the tests run.
pub(crate) fn roomy_registration(group_name: &str, ops: &[OpId]) -> Registration {
    Registration {
        capacity: 100,
        ..registration("s1", group_name, ops)
    }
}

/// Registers `r` at 0, then admits and queues `count` calls of `op` for its group, without a group limit, and has
/// `r` claim them all at [`CLAIMED_AT`]: the attempts that run.
pub(crate) fn run_many(
    state: &mut State,
    r: &Registration,
    op: &OpId,
    count: u32,
) -> Vec<AttemptRef> {
    for _ in 0..count {
        let call = new_call(op, ts(5_000));
        state.admit(call.clone(), ts(0)).unwrap();
        state
            .dispatch(
                &call.call_id,
                &dispatch_to(&r.group.to_string(), ts(3_000)),
                ts(0),
            )
            .unwrap();
    }
    let claimed = state
        .claim(
            claim_request(r, &format!("claim-of-{}", CallId::generate()), count),
            ts(CLAIMED_AT),
        )
        .unwrap();
    claimed
        .invocations
        .iter()
        .filter(|invocation| invocation.op == *op)
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

/// The deadline `call` has when it is admitted at `now`.
pub(crate) fn deadline_after(call: &NewCall, now: Ts) -> Ts {
    ostrel_backend::instant_after(now, call.timeout).expect("the test deadline stays in range")
}

/// Admits `call` to `calls` at `now`, stamping the deadline its timeout gives.
pub(crate) fn admit_in(
    calls: &mut super::calls::CallsState,
    call: NewCall,
    now: Ts,
) -> Result<super::calls::Admitted, super::calls::AdmitCallError> {
    let deadline = deadline_after(&call, now);
    calls.admit(call, deadline, now)
}
