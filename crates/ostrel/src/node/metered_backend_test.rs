use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::conformance::{FaultyBackend, call_every_method, conformance_start};
use ostrel_backend::types::{
    AppErrorBlob, ClaimId, ClaimRequest, CollectRule, DispatchSpec, Registration, ResolveReason,
    SweepKind, Target,
};
use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::BuildInfo;
use ostrel_core::spans::{
    EndedSpans, FinishedSpan, PendingEnds, SpanDetail, SpanEvent, SpanEventKind, SpanKind, SpanSink,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, GroupName, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, ExchangePattern, Outcome, OutcomeCode};
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use prost::Message;

use super::*;

const OP: &str = "acme.orders.v1.Orders/Create";
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const DISPATCH_GRACE: Duration = Duration::from_secs(5);

/// A node's Backend: a memory Backend with fault injection under the wrapper, and the clocks of both.
struct World {
    metered: MeteredBackend,
    faulty: &'static FaultyBackend<MemoryBackend>,
    backend_clock: Arc<ManualClock>,
    node_clock: Arc<ManualClock>,
    metrics: Arc<Metrics>,
    node: NodeId,
    spans: Arc<Described>,
    pending: PendingEnds,
    clock: &'static NodeClock,
}

/// The spans the node described, in the order it described them, and how many it lost.
#[derive(Default)]
struct Described(
    std::sync::Mutex<Vec<FinishedSpan>>,
    std::sync::atomic::AtomicUsize,
);

impl SpanSink for Described {
    fn finished(&self, span: FinishedSpan) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(span);
    }

    fn lost(&self) {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How many ends the node may be describing at once, in a world that is not testing the limit.
const ROOM: usize = 64;

/// A world whose backend is `ahead` ahead of the node's own clock when the node syncs with it.
async fn world_ahead_by(ahead: Duration) -> World {
    built_world(ahead, Some(ROOM), SpanDetail::default()).await
}

/// A world whose node lists `names` as the attributes of a user its spans show.
async fn world_listing(names: &[&str]) -> World {
    built_world(
        Duration::ZERO,
        Some(ROOM),
        SpanDetail {
            include_tenant: false,
            user_attributes: names.iter().map(|name| (*name).to_owned()).collect(),
        },
    )
    .await
}

/// A world whose node describes at most `room` ends at once.
async fn world_with_room_for(room: usize) -> World {
    built_world(Duration::ZERO, Some(room), SpanDetail::default()).await
}

/// A world whose node describes no span, as a node does that has no OTLP endpoint.
async fn world_without_spans() -> World {
    built_world(Duration::ZERO, None, SpanDetail::default()).await
}

async fn built_world(ahead: Duration, room: Option<usize>, detail: SpanDetail) -> World {
    let start = conformance_start();
    let backend_clock = Arc::new(ManualClock::new(start));
    let node_clock = Arc::new(ManualClock::new(start));
    backend_clock.advance(ahead).expect("the clock advances");
    let faulty: &'static FaultyBackend<MemoryBackend> = Box::leak(Box::new(FaultyBackend::new(
        MemoryBackend::new(Arc::clone(&backend_clock) as Arc<dyn Clock>),
    )));
    let synced: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&node_clock) as Arc<dyn Clock>, faulty)
            .await
            .expect("the node syncs with the backend"),
    ));
    let node = NodeId::generate();
    let metrics = Arc::new(Metrics::new(
        node,
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ));
    let spans = Arc::new(Described::default());
    let measured = MeteredBackend::new(faulty, synced, Arc::clone(&metrics));
    let pending = PendingEnds::new(room.unwrap_or(ROOM));
    World {
        metered: if room.is_some() {
            measured.describing_ends_by(EndedSpans::new(
                Arc::clone(&spans) as Arc<dyn SpanSink>,
                detail,
                pending.clone(),
            ))
        } else {
            measured
        },
        pending,
        clock: synced,
        spans,
        faulty,
        backend_clock,
        node_clock,
        metrics,
        node,
    }
}

async fn world() -> World {
    world_ahead_by(Duration::ZERO).await
}

impl World {
    /// Moves backend time and the node's own clock together.
    fn advance(&self, by: Duration) {
        self.backend_clock.advance(by).expect("the clock advances");
        self.node_clock.advance(by).expect("the clock advances");
    }

    /// The spans the node described, once it has described every end it was describing.
    async fn described(&self) -> Vec<FinishedSpan> {
        self.pending.idle().await;
        std::mem::take(
            &mut *self
                .spans
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn exposition(&self) -> String {
        self.metrics.render()
    }

    /// What a series of `name` with every one of `labels` adds up to, or none where there is no such series.
    fn total(&self, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
        let exposition = self.exposition();
        let matching: Vec<f64> = exposition
            .lines()
            .filter(|line| line.starts_with(&format!("{name}{{")))
            .filter(|line| {
                labels
                    .iter()
                    .all(|(key, value)| line.contains(&format!("{key}=\"{value}\"")))
            })
            .map(|line| {
                line.rsplit_once(' ')
                    .expect("a series ends in its value")
                    .1
                    .parse()
                    .expect("the value is a number")
            })
            .collect();
        (!matching.is_empty()).then(|| matching.iter().sum())
    }

    fn backend_time(&self) -> Ts {
        self.backend_clock.now()
    }
}

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn group() -> GroupName {
    GroupName::try_from("payments").expect("a group name")
}

fn later(at: Ts, by: Duration) -> Ts {
    Ts::try_from(at.unix_micros() + i64::try_from(by.as_micros()).expect("a small duration"))
        .expect("a valid time")
}

/// A unicast, at-most-once request-response call of the op, admitted at `admitted_at`.
fn new_call(admitted_at: Ts) -> NewCall {
    new_call_of(
        admitted_at,
        ExchangePattern::RequestResponse,
        Dispatch::Unicast,
    )
}

fn new_call_of(admitted_at: Ts, pattern: ExchangePattern, dispatch: Dispatch) -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        forwarded_token: None,
        call_id,
        op: op(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: OP.to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 1,
            content_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000001"
                .to_owned(),
            exchange_pattern: pattern.into(),
            policy: Some(PolicySnapshot {
                dispatch: dispatch.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 60_000,
                result_retention_ms: 86_400_000,
                ..PolicySnapshot::default()
            }),
            tenant: "tenant-a".to_owned(),
            scope: "client-a".to_owned(),
            client_id: "client-a".to_owned(),
            request: b"the request".to_vec(),
            forward: b"the forward".to_vec(),
            metadata: b"the metadata".to_vec(),
            caller_node: "caller-node".to_owned(),
            trace: Some(ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
                traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
                ..Default::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: later(admitted_at, CALL_TIMEOUT),
        dispatch_grace: DISPATCH_GRACE,
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

const SAMPLED: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

async fn admitted(world: &World) -> CallId {
    admitted_with_trace(world, SAMPLED).await
}

async fn admitted_with_trace(world: &World, traceparent: &str) -> CallId {
    let mut call = new_call(world.backend_time());
    if let Some(trace) = call.record.trace.as_mut() {
        traceparent.clone_into(&mut trace.traceparent);
    }
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    call_id
}

fn registration(world: &World) -> Registration {
    registration_in(world, group(), "session-1")
}

fn registration_in(world: &World, group: GroupName, session: &str) -> Registration {
    Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from(session).expect("a session id"),
        node_id: world.node,
        group,
        ops: vec![op()],
        capacity: 4,
        labels: BTreeMap::new(),
        lease_ttl: Duration::from_secs(30),
        sdk: None,
    }
}

/// A call a responder claimed: dispatched to the group, and claimed by its registration.
async fn running(world: &World) -> AttemptRef {
    running_with_trace(world, SAMPLED).await
}

/// [`running`] for a call admitted with the trace context `traceparent`.
async fn running_with_trace(world: &World, traceparent: &str) -> AttemptRef {
    let registration = registration(world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted_with_trace(world, traceparent).await;
    world
        .metered
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Unicast,
                    group: group(),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
                avoid_session: None,
                collect: None,
            },
        )
        .await
        .expect("the call is dispatched");
    let claimed = world
        .metered
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from("claim-1").expect("a claim id"),
            reg_id: registration.reg_id,
            session_id: registration.session_id,
            node_id: registration.node_id,
            max: 1,
            lease_ttl: Duration::from_secs(30),
            continuation: None,
        })
        .await
        .expect("the invocation is claimed");
    claimed
        .invocations
        .into_iter()
        .next()
        .expect("one invocation is claimed")
        .attempt_ref
}

fn ok_result() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"the response"),
    }
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

fn node_label(world: &World) -> String {
    world.node.to_string()
}

#[tokio::test]
async fn every_method_is_forwarded_and_timed_under_its_own_name() {
    let world = world().await;

    let called = call_every_method(&world.metered).await;

    assert_eq!(called.len(), 50, "the port has 50 async methods");
    for call in &called {
        assert_eq!(
            world.total(
                "ostrel_backend_requests_seconds_count",
                &[("method", call.method)]
            ),
            Some(1.0),
            "{} is timed once",
            call.method
        );
    }
}

#[tokio::test]
async fn every_method_answers_what_the_backend_it_wraps_answers() {
    let world = world().await;
    let bare = world_ahead_by(Duration::ZERO).await;

    let through_the_wrapper = call_every_method(&world.metered).await;
    let directly = call_every_method(bare.faulty).await;

    let answers = |calls: &[ostrel_backend::conformance::MethodCall]| {
        calls
            .iter()
            .map(|call| (call.method, call.result.is_ok()))
            .collect::<Vec<_>>()
    };
    assert_eq!(answers(&through_the_wrapper), answers(&directly));
}

#[tokio::test]
async fn every_failed_method_is_counted_once_under_its_name() {
    let world = world().await;

    let called = call_every_method(&world.metered).await;

    for call in called.iter().filter(|call| call.result.is_err()) {
        assert_eq!(
            world.total("ostrel_backend_errors_total", &[("method", call.method)]),
            Some(1.0),
            "{} failed once",
            call.method
        );
    }
    for call in called.iter().filter(|call| call.result.is_ok()) {
        assert_eq!(
            world.total("ostrel_backend_errors_total", &[("method", call.method)]),
            None,
            "{} did not fail",
            call.method
        );
    }
}

#[tokio::test]
async fn the_capabilities_of_the_wrapped_backend_are_its_own() {
    let world = world().await;

    assert_eq!(
        format!("{:?}", world.metered.capabilities()),
        format!("{:?}", world.faulty.capabilities())
    );
}

#[tokio::test]
async fn the_capabilities_a_wrapped_backend_reports_are_exactly_what_the_metered_one_reports() {
    let reported = Capabilities {
        native_expiry: true,
        notifications: false,
        durable: true,
        multi_node: true,
        max_value_bytes: 4242,
    };
    let clock = Arc::new(ManualClock::new(conformance_start()));
    let inner: &'static crate::test_support::with_capabilities::WithCapabilities<MemoryBackend> =
        Box::leak(Box::new(
            crate::test_support::with_capabilities::WithCapabilities::new(
                MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>),
                reported,
            ),
        ));
    let synced: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, inner)
            .await
            .expect("the node syncs with the backend"),
    ));
    let metrics = Arc::new(Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ));

    let metered = MeteredBackend::new(inner, synced, metrics);

    assert_eq!(*metered.capabilities(), reported);
}

#[tokio::test]
async fn a_method_that_failed_is_counted_by_the_kind_of_its_failure() {
    let world = world().await;
    world.faulty.faults().make_unavailable(1);

    let answered = world.metered.now().await;

    assert_eq!(
        answered.map_err(|error| error.proves_not_executed()),
        Err(true),
        "the failure of the Backend is the caller's too"
    );
    assert_eq!(
        world.total(
            "ostrel_backend_errors_total",
            &[("method", "now"), ("kind", "not_executed")]
        ),
        Some(1.0)
    );
    assert_eq!(
        world.total(
            "ostrel_backend_requests_seconds_count",
            &[("method", "now")]
        ),
        Some(1.0),
        "a failed call is timed too"
    );
}

#[tokio::test]
async fn a_call_cancelled_before_a_claim_is_counted_cancelled_with_the_time_it_lived() {
    let world = world().await;
    let call_id = admitted(&world).await;
    world.advance(Duration::from_secs(2));

    let cancelled = world
        .metered
        .cancel(CallSelector::CallId(call_id), cancel_request())
        .await
        .expect("the cancel is answered");

    let CancelResult::Finished {
        call_id: finished,
        outcome,
        ..
    } = cancelled
    else {
        panic!("a call nobody claimed finishes at once, got {cancelled:?}");
    };
    assert_eq!(finished, call_id);
    assert_eq!(outcome.code(), OutcomeCode::Cancelled);
    let node = node_label(&world);
    let labels = [
        ("op", OP),
        ("outcome", "CANCELLED"),
        ("node", node.as_str()),
    ];
    assert_eq!(
        world.total(
            "ostrel_calls_total",
            &[
                ("op", OP),
                ("exchange_pattern", "REQUEST_RESPONSE"),
                ("outcome", "CANCELLED")
            ]
        ),
        Some(1.0)
    );
    assert_eq!(
        world.total("ostrel_call_duration_seconds_sum", &labels),
        Some(2.0)
    );
    assert_eq!(
        world.total("ostrel_attempts_total", &[]),
        None,
        "no attempt ran"
    );
}

#[tokio::test]
async fn a_cancel_that_only_stops_a_running_attempt_does_not_finish_the_call() {
    let world = world().await;
    let attempt = running(&world).await;

    let cancelled = world
        .metered
        .cancel(CallSelector::CallId(attempt.call_id), cancel_request())
        .await
        .expect("the cancel is answered");

    assert!(
        matches!(cancelled, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == attempt.call_id)
    );
    assert_eq!(world.total("ostrel_calls_total", &[]), None);
    assert_eq!(world.total("ostrel_attempts_total", &[]), None);
}

#[tokio::test]
async fn a_deadline_that_applied_counts_the_call_deadline_exceeded() {
    let world = world().await;
    let call_id = admitted(&world).await;
    world.advance(CALL_TIMEOUT + Duration::from_secs(1));

    let transition = world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(call_id),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(
        world.total(
            "ostrel_calls_total",
            &[("op", OP), ("outcome", "DEADLINE_EXCEEDED")]
        ),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_resolution_that_did_not_apply_measures_nothing() {
    let world = world().await;
    let call_id = admitted(&world).await;

    let transition = world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(call_id),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    assert_eq!(transition, Transition::Stale, "the deadline is not due");
    assert_eq!(world.total("ostrel_calls_total", &[]), None);
}

#[tokio::test]
async fn a_transition_that_failed_measures_nothing() {
    let world = world().await;
    let call_id = admitted(&world).await;
    world.faulty.faults().make_unavailable(1);

    let cancelled = world
        .metered
        .cancel(CallSelector::CallId(call_id), cancel_request())
        .await;

    assert!(cancelled.is_err(), "the Backend was unavailable");
    assert_eq!(world.total("ostrel_calls_total", &[]), None);
}

#[tokio::test]
async fn a_result_the_backend_accepted_ends_the_attempt_and_the_call() {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_millis(250));

    let completion = world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        world.total(
            "ostrel_attempts_total",
            &[("op", OP), ("group", "payments"), ("outcome", "OK")]
        ),
        Some(1.0)
    );
    assert_eq!(
        world.total("ostrel_calls_total", &[("op", OP), ("outcome", "OK")]),
        Some(1.0)
    );
    assert_eq!(
        world.total(
            "ostrel_call_duration_seconds_sum",
            &[("op", OP), ("outcome", "OK")]
        ),
        Some(0.25)
    );
}

#[tokio::test]
async fn a_result_that_arrives_after_the_final_one_is_not_measured_again() {
    let world = world().await;
    let attempt = running(&world).await;
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the first result is answered");

    let second = world
        .metered
        .complete(
            &attempt,
            AttemptResult::Failed {
                detail: "a different result".to_owned(),
                detail_code: "HANDLER_FAILED".to_owned(),
            },
            Next::Final,
        )
        .await
        .expect("the second result is answered");

    assert_eq!(second, Completion::AlreadyCompleted);
    assert_eq!(world.total("ostrel_calls_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_attempts_total", &[]), Some(1.0));
}

#[tokio::test]
async fn an_attempt_whose_lease_was_lost_ends_with_no_result_and_so_does_its_call() {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_secs(31));

    let transition = world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(
        world.total(
            "ostrel_attempts_total",
            &[("group", "payments"), ("outcome", "RESPONDER_LOST")]
        ),
        Some(1.0)
    );
    assert_eq!(
        world.total("ostrel_calls_total", &[("outcome", "RESPONDER_LOST")]),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_finish_the_nodes_clock_cannot_date_is_not_counted_but_the_attempt_that_ended_is() {
    let world = world_ahead_by(Duration::from_secs(1)).await;
    let attempt = running(&world).await;
    world
        .node_clock
        .set(Ts::try_from(i64::MAX).expect("the largest backend time"))
        .expect("the clock moves forward");

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    assert_eq!(world.total("ostrel_attempts_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_calls_total", &[]), None);
}

#[tokio::test]
async fn the_entries_a_reaper_claimed_are_counted_by_their_kind() {
    let world = world().await;
    admitted(&world).await;
    world.advance(DISPATCH_GRACE + Duration::from_secs(1));

    let claimed = world
        .metered
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .expect("the entries are claimed");

    assert_eq!(claimed.len(), 1, "the call's dispatch watchdog is due");
    assert_eq!(
        world.total("ostrel_reaper_claims_total", &[("kind", "dispatch")]),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_claim_the_backend_answered_or_refused_counts_no_reaper_pass() {
    let world = world().await;
    world.faulty.faults().make_unavailable(1);

    let failed = world
        .metered
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await;
    world
        .metered
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .expect("the entries are claimed");

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(
        world.total("ostrel_reaper_passes_total", &[("kind", "dispatch")]),
        None,
        "the reaper counts a pass once its entries are handled, which the claim does not know"
    );
}

#[tokio::test]
async fn a_sweep_that_failed_is_not_counted() {
    let world = world().await;
    world.faulty.faults().make_unavailable(1);

    let failed = world.metered.sweep(SweepKind::Quotas, 10).await;

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(
        world.total("ostrel_sweeper_passes_total", &[("kind", "quotas")]),
        None
    );
}

#[tokio::test]
async fn a_sweep_is_counted_once_it_is_answered_under_the_name_of_its_kind() {
    let world = world().await;
    for _pass in 0..2 {
        world
            .metered
            .sweep(SweepKind::Quotas, 10)
            .await
            .expect("the sweep runs");
    }
    world
        .metered
        .sweep(SweepKind::Dedup, 10)
        .await
        .expect("the sweep runs");

    assert_eq!(
        [
            world.total("ostrel_sweeper_passes_total", &[("kind", "quotas")]),
            world.total("ostrel_sweeper_passes_total", &[("kind", "dedup")]),
            world.total("ostrel_sweeper_passes_total", &[("kind", "calls")]),
        ],
        [Some(2.0), Some(1.0), None]
    );
}

#[tokio::test]
async fn a_pass_that_found_nothing_due_counts_nothing() {
    let world = world().await;

    let claimed = world
        .metered
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            10,
            Duration::from_secs(30),
        )
        .await
        .expect("the entries are claimed");

    assert_eq!(claimed.len(), 0);
    assert_eq!(world.total("ostrel_reaper_claims_total", &[]), None);
}

#[tokio::test]
async fn a_replayed_result_counts_nothing_because_the_answer_says_it_is_a_replay() {
    let world = world().await;
    let attempt = running(&world).await;
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the first result is answered");

    let replay = world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the replay is answered");

    assert!(
        matches!(replay, Completion::Accepted { is_final: true, .. }),
        "an exact replay is answered with the original completion"
    );
    assert_eq!(world.total("ostrel_calls_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_attempts_total", &[]), Some(1.0));
}

#[tokio::test]
async fn a_cancel_of_a_call_that_had_already_ended_counts_nothing() {
    let world = world().await;
    let attempt = running(&world).await;
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    let cancelled = world
        .metered
        .cancel(CallSelector::CallId(attempt.call_id), cancel_request())
        .await
        .expect("the cancel is answered");

    assert!(
        matches!(cancelled, CancelResult::Finished { .. }),
        "the call is finished already: {cancelled:?}"
    );
    assert_eq!(
        world.total("ostrel_calls_total", &[("op", OP), ("outcome", "OK")]),
        Some(1.0),
        "the call was counted once, when its result ended it"
    );
    assert_eq!(
        world.total("ostrel_calls_total", &[("outcome", "CANCELLED")]),
        None
    );
}

#[tokio::test]
async fn an_end_is_counted_from_the_answer_without_reading_the_call_back() {
    let world = world().await;
    let attempt = running(&world).await;
    let reads = || {
        world.total(
            "ostrel_backend_requests_seconds_count",
            &[("method", "call")],
        )
    };
    let before = reads();

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    assert_eq!(reads(), before, "the call was not read after the result");
    assert_eq!(world.total("ostrel_calls_total", &[]), Some(1.0));
}

/// Registers a responder of `group` and has it claim the one invocation waiting for it.
async fn claimed_in(world: &World, group: GroupName, session: &str) -> AttemptRef {
    let registration = registration_in(world, group, session);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let claimed = world
        .metered
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from(format!("claim-{session}").as_str()).expect("a claim id"),
            reg_id: registration.reg_id,
            session_id: registration.session_id,
            node_id: registration.node_id,
            max: 1,
            lease_ttl: Duration::from_secs(30),
            continuation: None,
        })
        .await
        .expect("the invocation is claimed");
    claimed
        .invocations
        .into_iter()
        .next()
        .expect("one invocation is claimed")
        .attempt_ref
}

#[tokio::test]
async fn a_resolution_is_counted_under_the_pattern_and_the_group_its_move_names() {
    let world = world().await;
    let billing = GroupName::try_from("billing-eu").expect("a group name");
    let registration = registration_in(&world, billing.clone(), "billing-session");
    world
        .metered
        .register(registration)
        .await
        .expect("the registration is written");
    let call = new_call_of(
        world.backend_time(),
        ExchangePattern::RequestStream,
        Dispatch::Unicast,
    );
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    world
        .metered
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    branch: Branch::Unicast,
                    group: billing.clone(),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
                avoid_session: None,
                collect: None,
            },
        )
        .await
        .expect("the call is dispatched");
    let attempt = claimed_in(&world, billing, "billing-session").await;
    world.advance(Duration::from_secs(31));

    let transition = world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    assert!(matches!(transition, Transition::Applied(_)));
    assert_eq!(
        world.total(
            "ostrel_calls_total",
            &[
                ("op", OP),
                ("exchange_pattern", "REQUEST_STREAM"),
                ("outcome", "RESPONDER_LOST")
            ]
        ),
        Some(1.0)
    );
    assert_eq!(
        world.total(
            "ostrel_attempts_total",
            &[
                ("op", OP),
                ("group", "billing-eu"),
                ("outcome", "RESPONDER_LOST")
            ]
        ),
        Some(1.0)
    );
    assert_eq!(world.total("ostrel_calls_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_attempts_total", &[]), Some(1.0));
}

#[tokio::test]
async fn each_branch_of_a_broadcast_is_counted_under_its_own_group() {
    let world = world().await;
    let eu = GroupName::try_from("eu").expect("a group name");
    let us = GroupName::try_from("us").expect("a group name");
    let call = new_call_of(
        world.backend_time(),
        ExchangePattern::StreamRequest,
        Dispatch::Broadcast,
    );
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    world
        .metered
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Broadcast {
                    branches: [eu.clone(), us.clone()]
                        .into_iter()
                        .map(|group| ostrel_backend::types::BranchTarget {
                            group,
                            span_id: ostrel_backend::types::SpanId::from_nonzero(
                                std::num::NonZeroU64::MIN,
                            ),
                        })
                        .collect(),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
                avoid_session: None,
                collect: Some(CollectRule::FirstOk),
            },
        )
        .await
        .expect("the Broadcast is dispatched");
    let eu_attempt = claimed_in(&world, eu, "eu-session").await;
    let us_attempt = claimed_in(&world, us, "us-session").await;

    world
        .metered
        .complete(&eu_attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    world
        .metered
        .complete(&us_attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    for group in ["eu", "us"] {
        assert_eq!(
            world.total("ostrel_attempts_total", &[("op", OP), ("group", group)]),
            Some(1.0),
            "{group} is counted once"
        );
    }
    assert_eq!(world.total("ostrel_attempts_total", &[]), Some(2.0));
    assert_eq!(
        world.total(
            "ostrel_calls_total",
            &[("op", OP), ("exchange_pattern", "STREAM_REQUEST")]
        ),
        Some(1.0)
    );
}

fn retryable_error() -> AttemptResult {
    let declared = AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: Vec::new(),
        retryable: true,
        message: String::new(),
    };
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(declared.encode_to_vec())),
        retryable: true,
    }
}

#[tokio::test]
async fn a_result_the_backend_scheduled_a_retry_for_counts_one_retry_and_its_replay_counts_none() {
    let world = world().await;
    let attempt = running(&world).await;
    let retry_at = later(world.backend_time(), Duration::from_secs(5));

    for _ in 0..2 {
        world
            .metered
            .complete(&attempt, retryable_error(), Next::RetryAt(retry_at))
            .await
            .expect("the result is answered");
    }

    assert_eq!(
        world.total(
            "ostrel_retries_total",
            &[("op", OP), ("outcome", "APP_ERROR")]
        ),
        Some(1.0)
    );
    assert_eq!(world.total("ostrel_retries_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_redeliveries_total", &[]), None);
}

#[tokio::test]
async fn a_result_the_backend_queued_again_counts_one_redelivery_in_the_group_of_its_attempt() {
    let world = world().await;
    let attempt = running(&world).await;
    let queue_expires_at = later(world.backend_time(), Duration::from_secs(5));

    for _ in 0..2 {
        world
            .metered
            .complete(
                &attempt,
                retryable_error(),
                Next::Redeliver {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    queue_expires_at,
                },
            )
            .await
            .expect("the result is answered");
    }

    assert_eq!(
        world.total(
            "ostrel_redeliveries_total",
            &[("op", OP), ("group", "payments")]
        ),
        Some(1.0)
    );
    assert_eq!(world.total("ostrel_redeliveries_total", &[]), Some(1.0));
    assert_eq!(world.total("ostrel_retries_total", &[]), None);
}

#[tokio::test]
async fn an_attempt_lost_with_a_retry_counts_a_retry_after_the_outcome_responder_lost() {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_secs(31));
    let retry_at = later(world.backend_time(), Duration::from_secs(5));

    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::RetryAt(retry_at),
        })
        .await
        .expect("the resolution is answered");

    assert_eq!(
        world.total(
            "ostrel_retries_total",
            &[("op", OP), ("outcome", "RESPONDER_LOST")]
        ),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_final_result_counts_neither_a_retry_nor_a_redelivery() {
    let world = world().await;
    let attempt = running(&world).await;

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");

    assert_eq!(world.total("ostrel_retries_total", &[]), None);
    assert_eq!(world.total("ostrel_redeliveries_total", &[]), None);
}

#[tokio::test]
async fn the_ends_a_node_answered_are_described_once_with_the_spans_the_record_names() {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_secs(3));

    let completion = world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the handler answers");
    let again = world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the same answer is replayed");

    assert!(matches!(completion, Completion::Accepted { .. }));
    assert!(matches!(again, Completion::Accepted { .. }));
    let described = world
        .described()
        .await
        .iter()
        .map(|span| (span.name.clone(), span.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        described,
        vec![
            (format!("ostrel.attempt {OP}"), SpanKind::Producer),
            (format!("ostrel.call {OP}"), SpanKind::Internal),
        ],
        "the replay described nothing"
    );
}

/// How many Backend methods one result that ends a call reaches, which is every call the node makes for it.
async fn backend_calls_to_end_a_call(world: &World) -> usize {
    backend_calls_to_end_a_call_traced(world, SAMPLED).await
}

/// [`backend_calls_to_end_a_call`] for a call admitted with the trace context `traceparent`.
async fn backend_calls_to_end_a_call_traced(world: &World, traceparent: &str) -> usize {
    let attempt = running_with_trace(world, traceparent).await;
    let hold = world.faulty.faults().hold_calls();
    hold.release();
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    world.pending.idle().await;
    hold.calls()
}

#[tokio::test]
async fn a_node_that_describes_no_span_reads_no_record_when_a_call_ends() {
    assert_eq!(
        backend_calls_to_end_a_call(&world_without_spans().await).await,
        1,
        "only the completion itself"
    );
}

#[tokio::test]
async fn a_node_that_describes_spans_reads_the_record_of_the_call_once_when_it_ends() {
    assert_eq!(
        backend_calls_to_end_a_call(&world().await).await,
        2,
        "the completion and one read of the record"
    );
}

#[tokio::test]
async fn a_call_whose_trace_is_not_sampled_is_not_read_when_it_ends() {
    for traceparent in [
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-00",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-02",
        "not a traceparent",
    ] {
        let world = world().await;
        assert_eq!(
            backend_calls_to_end_a_call_traced(&world, traceparent).await,
            1,
            "only the completion itself, for {traceparent:?}"
        );
        assert_eq!(
            world.described().await.len(),
            0,
            "no span for {traceparent:?}"
        );
        assert_eq!(
            [
                "ostrel_calls_total",
                "ostrel_attempts_total",
                "ostrel_call_duration_seconds_count",
            ]
            .map(|name| world.total(name, &[])),
            [Some(1.0); 3],
            "the end is still counted for {traceparent:?}"
        );
    }
}

#[tokio::test]
async fn a_call_whose_trace_is_sampled_with_other_flags_set_is_read_once_when_it_ends() {
    assert_eq!(
        backend_calls_to_end_a_call_traced(
            &world().await,
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-03"
        )
        .await,
        2,
        "the completion and one read of the record"
    );
}

/// Waits until `calls` reads reached the gate, and fails if they do not within a bound.
async fn reached(hold: &ostrel_backend::conformance::Hold, calls: usize) {
    tokio::time::timeout(Duration::from_secs(20), hold.until_calls(calls))
        .await
        .unwrap_or_else(|_stalled| {
            panic!("{calls} reads never reached the gate, {} did", hold.calls())
        });
}

#[tokio::test]
async fn a_read_of_the_record_held_after_the_answer_does_not_lengthen_the_call_the_metric_and_the_span_date()
 {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_secs(3));
    let answered_at = world.backend_time();
    let hold = world.faulty.faults().hold_record_reads();

    let completing = world.metered.complete(&attempt, ok_result(), Next::Final);
    let holding = async {
        reached(&hold, 1).await;
        world.advance(Duration::from_secs(10));
        hold.release();
    };
    let (completion, ()) = tokio::join!(completing, holding);
    let described = world.described().await;

    assert!(matches!(
        completion.expect("the result is answered"),
        Completion::Accepted { is_final: true, .. }
    ));
    let admitted_at = described
        .iter()
        .find(|span| span.kind == SpanKind::Internal)
        .map(|span| (span.start, span.end))
        .expect("the call span is described");
    assert_eq!(admitted_at.1, answered_at, "the span dates the answer");
    let duration = Duration::from_micros(
        u64::try_from(answered_at.unix_micros() - admitted_at.0.unix_micros())
            .expect("after admission"),
    )
    .as_secs_f64();
    assert_eq!(
        world.total(
            "ostrel_call_duration_seconds_sum",
            &[("op", OP), ("outcome", "OK")]
        ),
        Some(duration),
        "the metric dates the answer, not the end of the read"
    );
}

#[tokio::test]
async fn the_answer_of_a_result_does_not_wait_for_the_read_of_the_record_that_describes_its_end() {
    let world = world().await;
    let attempt = running(&world).await;
    let hold = world.faulty.faults().hold_record_reads();

    let completion = tokio::time::timeout(
        Duration::from_secs(20),
        world.metered.complete(&attempt, ok_result(), Next::Final),
    )
    .await
    .expect("the answer does not wait for the record read")
    .expect("the result is answered");

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    reached(&hold, 1).await;
    assert_eq!(
        world
            .spans
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        0,
        "the spans wait for the read"
    );
    hold.release();
    let described = world.described().await;
    assert_eq!(
        described
            .iter()
            .map(|span| span.name.as_str())
            .collect::<Vec<_>>(),
        vec![
            format!("ostrel.attempt {OP}").as_str(),
            format!("ostrel.call {OP}").as_str()
        ]
    );
}

#[tokio::test]
async fn a_read_the_drain_gave_up_on_describes_nothing_when_it_finishes_late() {
    let world = world().await;
    let attempt = running(&world).await;
    let hold = world.faulty.faults().hold_record_reads();
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    reached(&hold, 1).await;

    let given_up = world.pending.abandon();
    hold.release();
    world.pending.idle().await;

    assert_eq!(given_up, 1, "the held description is the drain's to count");
    assert_eq!(
        world
            .spans
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        0,
        "a description counted lost is not also exported"
    );
}

#[tokio::test]
async fn the_read_that_describes_an_end_is_counted_among_the_backend_requests_like_any_other() {
    let world = world().await;
    let attempt = running(&world).await;
    let reads = |world: &World| {
        world.total(
            "ostrel_backend_requests_seconds_count",
            &[("method", "call")],
        )
    };
    assert_eq!(reads(&world), None);

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    world.pending.idle().await;

    assert_eq!(reads(&world), Some(1.0));
}

#[tokio::test]
async fn an_end_that_finds_the_limit_of_descriptions_reached_is_not_described_and_is_counted_lost()
{
    let world = world_with_room_for(1).await;
    let attempt = running(&world).await;
    let hold = world.faulty.faults().hold_record_reads();
    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    reached(&hold, 1).await;
    let other = admitted(&world).await;

    world
        .metered
        .cancel(CallSelector::CallId(other), cancel_request())
        .await
        .expect("the cancel is answered");

    assert_eq!(world.spans.1.load(std::sync::atomic::Ordering::SeqCst), 1);
    hold.release();
    let described = world.described().await;
    assert_eq!(
        described.len(),
        2,
        "the attempt and the call of the first end; the second end described nothing"
    );
    assert_eq!(
        world.total(
            "ostrel_backend_requests_seconds_count",
            &[("method", "call")]
        ),
        Some(1.0),
        "the end that was lost read nothing"
    );
}

fn span_of(byte: u8) -> ostrel_backend::types::SpanId {
    ostrel_backend::types::SpanId::try_from([byte; 8]).expect("a span id")
}

/// The call span id `new_call` stores.
fn call_span() -> ostrel_backend::types::SpanId {
    span_of(1)
}

/// Dispatches `call_id` to `group` as attempt `attempt`, whose span is `span`.
async fn dispatched_to(
    world: &World,
    call_id: &CallId,
    group: &GroupName,
    attempt: AttemptNumber,
    span: u8,
) {
    world
        .metered
        .dispatch(
            call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    span_id: span_of(span),
                    branch: Branch::Unicast,
                    group: group.clone(),
                },
                attempt,
                queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
                avoid_session: None,
                collect: None,
            },
        )
        .await
        .expect("the call is dispatched");
}

/// The invocation the registration claims next.
async fn claimed_next(world: &World, registration: &Registration, claim: &str) -> AttemptRef {
    world
        .metered
        .claim_invocations(ClaimRequest {
            claim_id: ClaimId::try_from(claim).expect("a claim id"),
            reg_id: registration.reg_id,
            session_id: registration.session_id.clone(),
            node_id: registration.node_id,
            max: 1,
            lease_ttl: Duration::from_secs(30),
            continuation: None,
        })
        .await
        .expect("the invocation is claimed")
        .invocations
        .into_iter()
        .next()
        .expect("one invocation is claimed")
        .attempt_ref
}

fn attempt_number(span: &FinishedSpan) -> Option<u32> {
    span.attributes.iter().find_map(|attribute| {
        if let ostrel_core::spans::SpanAttribute::Attempt(number) = attribute {
            Some(*number)
        } else {
            None
        }
    })
}

fn group_of(span: &FinishedSpan) -> Option<String> {
    span.attributes.iter().find_map(|attribute| {
        if let ostrel_core::spans::SpanAttribute::Group(group) = attribute {
            Some(group.to_string())
        } else {
            None
        }
    })
}

#[tokio::test]
async fn a_broadcast_has_an_attempt_span_per_branch_under_the_one_call_span_that_ends_after_the_last()
 {
    let world = world().await;
    let eu = GroupName::try_from("eu").expect("a group name");
    let us = GroupName::try_from("us").expect("a group name");
    let call = new_call_of(
        world.backend_time(),
        ExchangePattern::StreamRequest,
        Dispatch::Broadcast,
    );
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    world
        .metered
        .dispatch(
            &call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Broadcast {
                    branches: [(&eu, 0x21), (&us, 0x22)]
                        .into_iter()
                        .map(|(group, span)| ostrel_backend::types::BranchTarget {
                            group: group.clone(),
                            span_id: span_of(span),
                        })
                        .collect(),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: later(world.backend_time(), Duration::from_secs(30)),
                avoid_session: None,
                collect: Some(CollectRule::All),
            },
        )
        .await
        .expect("the Broadcast is dispatched");
    let eu_attempt = claimed_in(&world, eu, "eu-session").await;
    let us_attempt = claimed_in(&world, us, "us-session").await;

    world
        .metered
        .complete(&eu_attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let first = world.described().await;
    world
        .metered
        .complete(&us_attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let second = world.described().await;

    assert_eq!(first.len(), 1, "the first branch alone: no call span yet");
    assert_eq!(second.len(), 2, "the last branch and the call");
    assert_eq!(
        (first[0].span_id, group_of(&first[0])),
        (span_of(0x21), Some("eu".to_owned()))
    );
    assert_eq!(
        (second[0].span_id, group_of(&second[0])),
        (span_of(0x22), Some("us".to_owned()))
    );
    for attempt in [&first[0], &second[0]] {
        assert_eq!(attempt.parent_span_id, Some(call_span()), "{attempt:?}");
        assert_eq!(attempt.kind, SpanKind::Producer);
    }
    assert_eq!(second[1].kind, SpanKind::Internal);
    assert_eq!(second[1].span_id, call_span());
}

#[tokio::test]
async fn a_result_that_wins_describes_the_live_attempt_it_superseded_with_its_own_span() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let mut call = new_call(world.backend_time());
    call.record
        .policy
        .as_mut()
        .expect("a policy snapshot")
        .attempt_timeout_ms = Some(10_000);
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let first = claimed_next(&world, &registration, "claim-1").await;
    world.advance(Duration::from_secs(10));
    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::AttemptTimedOut,
            target: ResolveTarget::Attempt(first.clone()),
            next: Next::StopAndRetryAt(later(world.backend_time(), Duration::from_secs(2))),
        })
        .await
        .expect("the attempt timeout is answered");
    assert_eq!(
        world.described().await,
        Vec::new(),
        "the attempt only stops"
    );
    world.advance(Duration::from_secs(2));
    dispatched_to(
        &world,
        &call_id,
        &group(),
        AttemptNumber::try_from(2).expect("a second attempt"),
        0x12,
    )
    .await;
    claimed_next(&world, &registration, "claim-2").await;

    world
        .metered
        .complete(&first, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let described = world.described().await;

    assert_eq!(
        described
            .iter()
            .map(|span| (span.span_id, outcome_of(span)))
            .collect::<Vec<_>>(),
        vec![
            (span_of(0x11), Some(OutcomeCode::Ok)),
            (span_of(0x12), Some(OutcomeCode::Cancelled)),
            (call_span(), Some(OutcomeCode::Ok)),
        ]
    );
    assert_eq!(
        (
            world.total("ostrel_attempts_total", &[("outcome", "OK")]),
            world.total("ostrel_attempts_total", &[("outcome", "CANCELLED")])
        ),
        (Some(1.0), Some(1.0)),
        "the superseded attempt is counted like the one that won"
    );
}

/// The shape of an attempt span the tests compare: its id, start, end, attempt number, outcome and parent.
type Attempted = (
    ostrel_backend::types::SpanId,
    Ts,
    Ts,
    Option<u32>,
    Option<OutcomeCode>,
    Option<ostrel_backend::types::SpanId>,
);

fn attempted(span: &FinishedSpan) -> Attempted {
    (
        span.span_id,
        span.start,
        span.end,
        attempt_number(span),
        outcome_of(span),
        span.parent_span_id,
    )
}

#[tokio::test]
async fn an_attempt_that_ended_unclaimed_has_its_span_between_its_queueing_and_its_end_when_the_call_ends()
 {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    let queued_at = world.backend_time();
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    world.advance(Duration::from_secs(31));
    let expired_at = world.backend_time();
    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Attempt(AttemptRef {
                call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::FIRST,
            }),
            next: Next::RetryAt(later(expired_at, Duration::from_secs(2))),
        })
        .await
        .expect("the queue expiry is answered");
    assert_eq!(
        world.described().await,
        Vec::new(),
        "the call goes on: nothing ended it"
    );
    world.advance(Duration::from_secs(2));
    let second_number = AttemptNumber::try_from(2).expect("a second attempt");
    dispatched_to(&world, &call_id, &group(), second_number, 0x12).await;
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is renewed");
    let second = claimed_next(&world, &registration, "claim-2").await;
    let claimed_at = world.backend_time();
    world.advance(Duration::from_secs(1));

    world
        .metered
        .complete(&second, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let described = world.described().await;

    assert_eq!(
        described.iter().map(attempted).collect::<Vec<_>>(),
        vec![
            (
                span_of(0x11),
                queued_at,
                expired_at,
                Some(1),
                Some(OutcomeCode::NoResponders),
                Some(call_span())
            ),
            (
                span_of(0x12),
                claimed_at,
                world.backend_time(),
                Some(2),
                Some(OutcomeCode::Ok),
                Some(call_span())
            ),
            (
                call_span(),
                described[2].start,
                described[2].end,
                None,
                Some(OutcomeCode::Ok),
                described[2].parent_span_id
            ),
        ]
    );
    assert_eq!(
        group_of(&described[0]),
        Some(group().to_string()),
        "a unicast invocation that left its queue names the group of that queue"
    );
    assert_eq!(described[0].kind, SpanKind::Producer);
    assert_eq!(described[0].status, ostrel_core::spans::SpanStatus::Error);
}

#[tokio::test]
async fn a_cancel_of_a_call_whose_invocation_nobody_claimed_describes_the_attempt_it_ended_with_the_call()
 {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration)
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    let queued_at = world.backend_time();
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    world.advance(Duration::from_secs(3));
    let cancelled_at = world.backend_time();

    world
        .metered
        .cancel(CallSelector::CallId(call_id), cancel_request())
        .await
        .expect("the cancel is answered");
    let described = world.described().await;

    assert_eq!(
        described.iter().take(1).map(attempted).collect::<Vec<_>>(),
        vec![(
            span_of(0x11),
            queued_at,
            cancelled_at,
            Some(1),
            Some(OutcomeCode::Cancelled),
            Some(call_span())
        )]
    );
    assert_eq!(described.len(), 2, "{described:?}");
    assert_eq!(described[1].span_id, call_span());
}

fn user_attributes_of(span: &FinishedSpan) -> Vec<(String, ostrel_core::spans::UserValue)> {
    span.attributes
        .iter()
        .filter_map(|attribute| {
            if let ostrel_core::spans::SpanAttribute::User(user) = attribute {
                Some((user.name().to_owned(), user.value().clone()))
            } else {
                None
            }
        })
        .collect()
}

fn stored_attribute(
    name: &str,
    value: ostrel_proto::ostrel::internal::v1::trace_user_attribute::Value,
) -> ostrel_proto::ostrel::internal::v1::TraceUserAttribute {
    ostrel_proto::ostrel::internal::v1::TraceUserAttribute {
        name: name.to_owned(),
        value: Some(value),
    }
}

#[tokio::test]
async fn the_call_and_attempt_spans_show_the_stored_attributes_of_the_user_that_the_node_still_lists()
 {
    use ostrel_core::spans::UserValue;
    use ostrel_proto::ostrel::internal::v1::{TraceUserAttributes, trace_user_attribute::Value};
    let world = world_listing(&["tags", "plan"]).await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let mut call = new_call(world.backend_time());
    call.record.trace_user_attributes = Some(TraceUserAttributes {
        entries: vec![
            stored_attribute("plan", Value::Text("gold".to_owned())),
            stored_attribute("region", Value::Text("eu".to_owned())),
            stored_attribute(
                "tags",
                Value::Texts(
                    ostrel_proto::ostrel::internal::v1::trace_user_attribute::Texts {
                        items: vec!["a".to_owned(), "b".to_owned()],
                    },
                ),
            ),
        ],
    });
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let attempt = claimed_next(&world, &registration, "claim-1").await;

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let described = world.described().await;

    let shown = vec![
        ("plan".to_owned(), UserValue::Text("gold".to_owned())),
        (
            "tags".to_owned(),
            UserValue::Texts(vec!["a".to_owned(), "b".to_owned()]),
        ),
    ];
    assert_eq!(described.len(), 2, "{described:?}");
    assert_eq!(
        described.iter().map(user_attributes_of).collect::<Vec<_>>(),
        vec![shown.clone(), shown],
        "the attempt span and the call span, without the attribute the node no longer lists"
    );
}

#[tokio::test]
async fn a_call_that_stored_no_attribute_of_its_user_has_spans_that_show_none() {
    let world = world_listing(&["plan"]).await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let attempt = claimed_next(&world, &registration, "claim-1").await;

    world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let described = world.described().await;

    assert_eq!(described.len(), 2, "{described:?}");
    assert_eq!(
        described.iter().map(user_attributes_of).collect::<Vec<_>>(),
        vec![Vec::new(), Vec::new()]
    );
}

#[tokio::test]
async fn a_retry_is_a_sibling_attempt_span_with_its_own_stored_span_id_under_the_one_call_span() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let first = claimed_next(&world, &registration, "claim-1").await;
    let retry_at = later(world.backend_time(), Duration::from_secs(5));
    world
        .metered
        .complete(&first, retryable_error(), Next::RetryAt(retry_at))
        .await
        .expect("the result is answered");
    let ended_first = world.described().await;
    world.advance(Duration::from_secs(6));
    let second_number = AttemptNumber::try_from(2).expect("a second attempt");
    dispatched_to(&world, &call_id, &group(), second_number, 0x12).await;
    let second = claimed_next(&world, &registration, "claim-2").await;
    world
        .metered
        .complete(&second, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let ended_second = world.described().await;

    assert_eq!(ended_first.len(), 1, "no call span while the call retries");
    assert_eq!(ended_second.len(), 2);
    let (retried, retry, call) = (&ended_first[0], &ended_second[0], &ended_second[1]);
    assert_eq!(
        (retried.span_id, attempt_number(retried)),
        (span_of(0x11), Some(1))
    );
    assert_eq!(
        (retry.span_id, attempt_number(retry)),
        (span_of(0x12), Some(2))
    );
    assert_eq!(retried.parent_span_id, Some(call_span()));
    assert_eq!(retry.parent_span_id, Some(call_span()));
    assert_eq!(call.span_id, call_span());
}

#[tokio::test]
async fn the_call_span_carries_a_retry_scheduled_event_with_its_delay_for_each_retry() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let first = claimed_next(&world, &registration, "claim-1").await;
    world
        .backend_clock
        .advance(Duration::from_secs(1))
        .expect("the clock advances");
    let first_scheduled_at = world.backend_time();
    world
        .metered
        .complete(
            &first,
            retryable_error(),
            Next::RetryAt(later(first_scheduled_at, Duration::from_secs(5))),
        )
        .await
        .expect("the result is answered");
    world.described().await;
    world.advance(Duration::from_secs(6));
    let second_number = AttemptNumber::try_from(2).expect("a second attempt");
    dispatched_to(&world, &call_id, &group(), second_number, 0x12).await;
    let second = claimed_next(&world, &registration, "claim-2").await;
    world
        .backend_clock
        .advance(Duration::from_secs(1))
        .expect("the clock advances");
    let second_scheduled_at = world.backend_time();
    world
        .metered
        .complete(
            &second,
            retryable_error(),
            Next::RetryAt(later(second_scheduled_at, Duration::from_millis(2_500))),
        )
        .await
        .expect("the result is answered");
    world.described().await;
    world.advance(Duration::from_secs(3));
    let third_number = AttemptNumber::try_from(3).expect("a third attempt");
    dispatched_to(&world, &call_id, &group(), third_number, 0x13).await;
    let third = claimed_next(&world, &registration, "claim-3").await;
    world
        .metered
        .complete(&third, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let ended = world.described().await;

    let call = ended
        .iter()
        .find(|span| span.kind == SpanKind::Internal)
        .expect("the call span");
    assert_eq!(
        call.events,
        vec![
            SpanEvent {
                at: first_scheduled_at,
                kind: SpanEventKind::RetryScheduled {
                    delay: Duration::from_secs(5),
                },
            },
            SpanEvent {
                at: second_scheduled_at,
                kind: SpanEventKind::RetryScheduled {
                    delay: Duration::from_millis(2_500),
                },
            },
        ]
    );
}

#[tokio::test]
async fn a_redelivery_is_a_sibling_attempt_span_with_the_span_id_the_backend_stored_for_it() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let first = claimed_next(&world, &registration, "claim-1").await;
    world
        .metered
        .complete(
            &first,
            retryable_error(),
            Next::Redeliver {
                span_id: span_of(0x13),
                queue_expires_at: later(world.backend_time(), Duration::from_secs(5)),
            },
        )
        .await
        .expect("the result is answered");
    let ended_first = world.described().await;
    let redelivered = claimed_next(&world, &registration, "claim-2").await;
    world
        .metered
        .complete(&redelivered, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let ended_second = world.described().await;

    assert_eq!(ended_first.len(), 1);
    assert_eq!(ended_second.len(), 2);
    assert_eq!(ended_first[0].span_id, span_of(0x11));
    assert_eq!(
        ended_second[0].span_id,
        span_of(0x13),
        "the attempt the redelivery made"
    );
    assert_ne!(
        attempt_number(&ended_first[0]),
        attempt_number(&ended_second[0])
    );
    assert_eq!(ended_second[0].parent_span_id, Some(call_span()));
}

#[tokio::test]
async fn the_call_span_dates_a_redelivered_event_at_the_end_of_the_attempt_that_led_to_one() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let call_id = admitted(&world).await;
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let first = claimed_next(&world, &registration, "claim-1").await;
    world
        .backend_clock
        .advance(Duration::from_secs(1))
        .expect("the clock advances");
    world
        .metered
        .complete(
            &first,
            retryable_error(),
            Next::Redeliver {
                span_id: span_of(0x13),
                queue_expires_at: later(world.backend_time(), Duration::from_secs(5)),
            },
        )
        .await
        .expect("the result is answered");
    let ended_first = world.described().await;
    let redelivered_at = ended_first[0].end;
    let second = claimed_next(&world, &registration, "claim-2").await;
    world
        .backend_clock
        .advance(Duration::from_secs(2))
        .expect("the clock advances");
    world
        .metered
        .complete(&second, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let ended_second = world.described().await;

    let call_span = ended_second
        .iter()
        .find(|span| span.kind == SpanKind::Internal)
        .expect("the call span");
    assert_eq!(
        call_span.events,
        vec![SpanEvent {
            at: redelivered_at,
            kind: SpanEventKind::Redelivered,
        }],
        "one event, at the end of the first attempt"
    );
    assert!(
        ended_first[0].events.is_empty(),
        "the attempt span carries none"
    );
}

/// An exporter that takes every batch.
#[derive(Debug)]
struct Accepting;

impl opentelemetry_sdk::trace::SpanExporter for Accepting {
    fn export(
        &self,
        _batch: Vec<opentelemetry_sdk::trace::SpanData>,
    ) -> impl Future<Output = opentelemetry_sdk::error::OTelSdkResult> + Send {
        std::future::ready(Ok(()))
    }
}

/// How many Backend methods ending a call reaches through the wiring the node uses for its spans, `spans`.
async fn backend_calls_to_end_a_call_through(spans: &NodeSpans) -> usize {
    let world = world_without_spans().await;
    let attempt = running(&world).await;
    let node = MeteredBackend::new(world.faulty, world.clock, Arc::clone(&world.metrics))
        .describing_ends_of(spans, SpanDetail::default());
    let hold = world.faulty.faults().hold_calls();
    hold.release();
    node.complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    let _flushed = spans.flush(Duration::from_secs(30)).await;
    hold.calls()
}

#[tokio::test]
async fn a_node_with_no_exporter_reads_no_record_through_the_wiring_the_node_uses() {
    let spans = NodeSpans::none();
    let world = world_without_spans().await;
    let node = MeteredBackend::new(world.faulty, world.clock, Arc::clone(&world.metrics))
        .describing_ends_of(&spans, SpanDetail::default());
    assert!(!node.describes_ends());
}

#[tokio::test]
async fn a_node_with_an_exporter_reads_the_record_once_through_the_wiring_the_node_uses() {
    let spans = NodeSpans::exporting(
        Accepting,
        NodeId::generate(),
        ostrel_core::spans::SampleRatio::NEVER,
    );
    assert_eq!(backend_calls_to_end_a_call_through(&spans).await, 2);
}

/// A second node over the Backend of `world`: its own sink and its own limit.
fn second_node(world: &World) -> (MeteredBackend, Arc<Described>, PendingEnds) {
    let spans = Arc::new(Described::default());
    let pending = PendingEnds::new(ROOM);
    let node = MeteredBackend::new(world.faulty, world.clock, Arc::clone(&world.metrics))
        .describing_ends_by(EndedSpans::new(
            Arc::clone(&spans) as Arc<dyn SpanSink>,
            SpanDetail::default(),
            pending.clone(),
        ));
    (node, spans, pending)
}

fn call_spans_of(spans: &[FinishedSpan]) -> usize {
    spans
        .iter()
        .filter(|span| span.kind == SpanKind::Internal)
        .count()
}

#[tokio::test]
async fn two_nodes_racing_to_end_a_call_describe_one_call_span_whichever_lands_first() {
    for completes_first in [true, false] {
        let world = world().await;
        let (other, others_spans, others_pending) = second_node(&world);
        let attempt = running(&world).await;
        world.advance(CALL_TIMEOUT + Duration::from_secs(1));
        let complete = || world.metered.complete(&attempt, ok_result(), Next::Final);
        let deadline = || {
            other.resolve(Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Call(attempt.call_id),
                next: Next::Final,
            })
        };

        if completes_first {
            complete().await.expect("the node answers");
            deadline().await.expect("the other node answers");
        } else {
            deadline().await.expect("the other node answers");
            complete().await.expect("the node answers");
        }

        others_pending.idle().await;
        let ours = world.described().await;
        let theirs = std::mem::take(
            &mut *others_spans
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        assert_eq!(
            call_spans_of(&ours) + call_spans_of(&theirs),
            1,
            "completes_first: {completes_first}"
        );
    }
}

#[tokio::test]
async fn a_cancel_racing_a_result_describes_one_call_span_whichever_lands_first() {
    for cancels_first in [true, false] {
        let world = world().await;
        let (other, others_spans, others_pending) = second_node(&world);
        let attempt = running(&world).await;
        let cancel = || other.cancel(CallSelector::CallId(attempt.call_id), cancel_request());
        let complete = || world.metered.complete(&attempt, ok_result(), Next::Final);

        if cancels_first {
            cancel().await.expect("the cancel is answered");
            complete().await.expect("the result is answered");
        } else {
            complete().await.expect("the result is answered");
            cancel().await.expect("the cancel is answered");
        }

        others_pending.idle().await;
        let ours = world.described().await;
        let theirs = std::mem::take(
            &mut *others_spans
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        assert_eq!(
            call_spans_of(&ours) + call_spans_of(&theirs),
            1,
            "cancels_first: {cancels_first}"
        );
    }
}

fn of_kind(spans: &[FinishedSpan], kind: SpanKind) -> Vec<&FinishedSpan> {
    spans.iter().filter(|span| span.kind == kind).collect()
}

fn outcome_of(span: &FinishedSpan) -> Option<OutcomeCode> {
    span.attributes.iter().find_map(|attribute| {
        if let ostrel_core::spans::SpanAttribute::Outcome(code) = attribute {
            Some(*code)
        } else {
            None
        }
    })
}

#[tokio::test]
async fn a_deadline_that_ends_a_call_nobody_claimed_describes_the_call_with_the_deadline_event() {
    let world = world().await;
    let call_id = admitted(&world).await;
    world.advance(CALL_TIMEOUT + Duration::from_secs(1));

    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(call_id),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    let described = world.described().await;
    assert_eq!(described.len(), 1, "{described:?}");
    assert_eq!(described[0].kind, SpanKind::Internal);
    assert_eq!(
        outcome_of(&described[0]),
        Some(OutcomeCode::DeadlineExceeded)
    );
    assert_eq!(
        described[0]
            .events
            .iter()
            .map(|event| event.kind.clone())
            .collect::<Vec<_>>(),
        vec![SpanEventKind::DeadlineReached]
    );
}

#[tokio::test]
async fn a_lost_lease_that_redelivers_describes_the_attempt_that_ended_and_not_the_call() {
    let world = world().await;
    let attempt = running(&world).await;
    world.advance(Duration::from_secs(31));

    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::AttemptLost,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Redeliver {
                span_id: span_of(0x31),
                queue_expires_at: later(world.backend_time(), Duration::from_secs(5)),
            },
        })
        .await
        .expect("the resolution is answered");

    let described = world.described().await;
    assert_eq!(described.len(), 1, "{described:?}");
    assert_eq!(described[0].kind, SpanKind::Producer);
    assert_eq!(outcome_of(&described[0]), Some(OutcomeCode::ResponderLost));
}

#[tokio::test]
async fn a_stop_grace_that_expired_describes_the_stopping_attempt_and_the_call_it_ended() {
    let world = world().await;
    let registration = registration(&world);
    world
        .metered
        .register(registration.clone())
        .await
        .expect("the registration is written");
    let mut call = new_call(world.backend_time());
    call.record.stop_grace_ms = 5_000;
    let call_id = call.call_id;
    world
        .metered
        .admit(call)
        .await
        .expect("the call is admitted");
    dispatched_to(&world, &call_id, &group(), AttemptNumber::FIRST, 0x11).await;
    let attempt = claimed_next(&world, &registration, "claim-1").await;
    world
        .metered
        .cancel(CallSelector::CallId(call_id), cancel_request())
        .await
        .expect("the cancel is answered");
    assert_eq!(
        world.described().await,
        Vec::new(),
        "the attempt only stops"
    );
    world.advance(Duration::from_secs(6));

    world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::StopGraceExpired,
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    let described = world.described().await;
    assert_eq!(
        (
            of_kind(&described, SpanKind::Producer).len(),
            of_kind(&described, SpanKind::Internal).len()
        ),
        (1, 1),
        "{described:?}"
    );
    assert_eq!(described[0].span_id, span_of(0x11));
}

#[tokio::test]
async fn an_invocation_nobody_claimed_describes_the_call_and_no_attempt() {
    let world = world().await;
    let call_id = admitted(&world).await;
    world.advance(Duration::from_secs(31));

    let transition = world
        .metered
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Unclaimed {
                call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::Final,
        })
        .await
        .expect("the resolution is answered");

    let described = world.described().await;
    assert_eq!(described.len(), 1, "{described:?} after {transition:?}");
    assert_eq!(described[0].kind, SpanKind::Internal);
    assert_eq!(outcome_of(&described[0]), Some(OutcomeCode::NoResponders));
}

#[tokio::test]
async fn a_cancel_of_a_call_nobody_claimed_describes_the_call_with_the_reason_cut_to_its_bound() {
    let world = world().await;
    let call_id = admitted(&world).await;
    let long = "r".repeat(ostrel_backend::types::CancelReason::MAX_CHARACTERS);

    world
        .metered
        .cancel(
            CallSelector::CallId(call_id),
            CancelRequest {
                reason: long.clone(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .expect("the cancel is answered");

    let described = world.described().await;
    assert_eq!(described.len(), 1, "{described:?}");
    let [event] = described[0].events.as_slice() else {
        panic!("{:?}", described[0].events);
    };
    let SpanEventKind::CancelRequested { reason } = &event.kind else {
        panic!("{event:?}");
    };
    assert_eq!(
        reason.chars().count(),
        ostrel_auth::untrusted::MAX_SHOWN_CHARACTERS + 1,
        "cut to the length a log line shows, with its mark"
    );
    assert!(long.starts_with(reason.trim_end_matches(ostrel_core::call_log::CUT_MARK)));
    assert!(reason.ends_with(ostrel_core::call_log::CUT_MARK));
}

#[tokio::test]
async fn a_record_that_cannot_be_read_after_the_answer_describes_nothing_and_the_failed_read_is_counted()
 {
    let world = world().await;
    let attempt = running(&world).await;
    let hold = world.faulty.faults().hold_record_reads();
    let completion = world
        .metered
        .complete(&attempt, ok_result(), Next::Final)
        .await
        .expect("the result is answered");
    reached(&hold, 1).await;
    world.faulty.faults().make_unavailable(1);

    hold.release();
    let described = world.described().await;

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(described, Vec::new());
    assert_eq!(
        world.total("ostrel_backend_errors_total", &[("method", "call")]),
        Some(1.0)
    );
}
