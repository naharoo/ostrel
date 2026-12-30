use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_auth::cel::{AttributeValue, CelCompiler};
use ostrel_backend::Clock;
use ostrel_backend::types::{
    Admission, AppendResult, CallRecord, CallState, DedupRecordState, DedupSpec, DispatchSpec,
    ExpiryId, ExpiryKind, ExpirySubject, GroupInfo, InstancePreference, Made, NewCall,
    RevisionNumber, StreamDirection, StreamItem, StreamRef, Target,
};
use ostrel_config::CelExpression;
use ostrel_config::{QuotaConfig, QuotaKind, QuotaMode};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, QuotaLimit, RejectReason, TraceContext,
};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_values::{NodeId, Ts};
use prost_reflect::{DynamicMessage, Value};

use super::*;
use crate::admission::request_hash::request_hash;
use crate::auth_failures::{AuthFailureReason, AuthSurface};
use crate::capabilities::StreamsCapability;
use crate::dispatch::{DispatchableCall, Dispatched, Dispatcher, GroupDraw};
use crate::metrics::{BuildInfo, Metrics};
use crate::node_clock::NodeClock;
use crate::span_id_draw::SpanIdDraw;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall, TransitionReply};
use crate::test_support::{
    BACKEND_AHEAD, KEYED_CONTRACT, LOCAL_START_MICROS, ORDERS_CONTRACT, access_token, asking_node,
    authz_defaults, backend_clock, cel_compiler, client_auth, config, create_order_payload,
    keyed_message, listener, op, orders_revision, synced_revisions, system_time, tenant_expression,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";

/// One admission step that refuses a call: what changes it, what the caller gets and what the Backend saw.
type RejectionCase = (
    &'static str,
    Box<dyn Fn(&mut Fixture)>,
    Outcome,
    Vec<FakeCall>,
);

fn spent_since(fixture: &Fixture, started: Ts) -> Duration {
    let spent = fixture.local.now().unix_micros() - started.unix_micros();
    Duration::from_micros(u64::try_from(spent).unwrap())
}

pub(super) struct Fixture {
    pub(super) backend: FakeBackend,
    pub(super) local: Arc<crate::test_support::AutoClock>,
    pub(super) latest: Arc<LatestRevisions>,
    pub(super) clock: NodeClock,
    pub(super) cel: CelCompiler,
    pub(super) request: AdmissionRequest,
    pub(super) user_auth: Arc<ostrel_auth::user_auth::UserAuth>,
}

pub(super) async fn fixture() -> Fixture {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let local = crate::test_support::auto_local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    let request = AdmissionRequest {
        op: CREATE.to_owned(),
        listener: listener("internal"),
        client_token: Some(access_token("orders-app", system_time(start()))),
        user_token: None,
        payload: Some(valid_payload()),
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id: NodeId::generate(),
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    };
    Fixture {
        backend,
        local,
        latest,
        clock,
        cel: cel_compiler(),
        request,
        user_auth: crate::test_support::no_user_auth(),
    }
}

pub(super) fn start() -> Ts {
    Ts::try_from(LOCAL_START_MICROS).unwrap()
}

fn valid_payload() -> Vec<u8> {
    create_order_payload(2)
}

pub(super) fn pipeline(fixture: &Fixture) -> AdmissionPipeline<'_> {
    pipeline_authenticating_by(
        fixture,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        )
        .with_user_auth(Arc::clone(&fixture.user_auth)),
    )
}

pub(super) fn pipeline_authenticating_by<'a>(
    fixture: &'a Fixture,
    auth: &CallerAuth,
) -> AdmissionPipeline<'a> {
    AdmissionPipeline::new(
        &fixture.backend,
        &fixture.latest,
        &fixture.clock,
        auth,
        &fixture.cel,
        &config().metadata,
        &housekeeping(),
        &cluster_quotas(),
        fixture.request.node_id,
    )
}

fn housekeeping() -> HousekeepingConfig {
    config().housekeeping
}

fn cluster_quotas() -> Vec<QuotaConfig> {
    Vec::new()
}

fn rejected(code: OutcomeCode, reason: RejectReason, detail: &str) -> Outcome {
    Outcome {
        code: code.into(),
        executed: Executed::No.into(),
        reject_reason: reason.into(),
        detail: detail.to_owned(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_call_is_admitted_with_its_deadline_from_backend_time() {
    let fixture = fixture().await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let expected_deadline =
        Ts::try_from(LOCAL_START_MICROS + i64::try_from(BACKEND_AHEAD.as_micros()).unwrap())
            .unwrap()
            .unix_micros()
            + 30_000_000;
    assert_eq!(admitted.deadline.unix_micros(), expected_deadline);
    assert_eq!(admitted.effective_timeout, Duration::from_secs(30));
    assert_eq!(admitted.revision, 1);
}

fn fractional(seconds: i64, nanos: i32) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos }
}

/// What the admitting node and the reaper of a `Dispatch` entry, which knows the call only through its record,
/// each take the end of the call's wait for a responder to be.
async fn wait_ends_by_each_reading(fixture: &Fixture) -> (DispatchableCall, DispatchableCall) {
    let admitted = pipeline(fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    let mut record = fixture
        .backend
        .call(&admitted.call_id)
        .await
        .unwrap()
        .expect("the admitted call has a record");
    record.state = CallState::Admitted;
    record.wait_until = None;
    (
        DispatchableCall::admitted(&admitted).unwrap(),
        DispatchableCall::of_record(admitted.call_id, &record).unwrap(),
    )
}

#[tokio::test]
async fn the_node_and_the_reaper_end_a_wait_at_one_instant_whatever_fraction_of_a_millisecond_the_caller_asked()
 {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Patient".to_owned();
    fixture.request.options.timeout = Some(fractional(10, 500_000));
    fixture.request.options.wait_for_responder = Some(fractional(2, 400_000));

    let (by_the_node, by_the_reaper) = wait_ends_by_each_reading(&fixture).await;

    assert_eq!(by_the_node.wait_until(), by_the_reaper.wait_until());
    assert_eq!(by_the_node.deadline(), by_the_reaper.deadline());
}

#[tokio::test]
async fn a_call_of_an_op_that_asks_for_progress_is_admitted() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Reporting".to_owned();

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("an op that asks for progress is served");

    assert_eq!(admitted.op.to_string(), "acme.orders.v1.Orders/Reporting");
}

#[tokio::test]
async fn the_deadline_is_the_whole_milliseconds_of_the_policy_snapshot_after_the_admission() {
    for (seconds, nanos) in [(10, 500_000), (10, 999_999), (0, 1_999_999)] {
        let mut fixture = fixture().await;
        fixture.request.options.timeout = Some(fractional(seconds, nanos));

        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .unwrap();

        let stored = fixture.backend.admitted();
        let timeout_ms = stored[0].0.record.policy.as_ref().unwrap().timeout_ms;
        assert_eq!(
            admitted.deadline.unix_micros() - admitted.admitted_at.unix_micros(),
            i64::try_from(timeout_ms).unwrap() * 1_000,
            "{seconds}s {nanos}ns"
        );
        assert_eq!(
            admitted.effective_timeout,
            Duration::from_millis(timeout_ms)
        );
    }
}

#[tokio::test]
async fn a_wait_shorter_than_a_millisecond_is_no_wait_for_the_node_as_for_the_reaper() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Patient".to_owned();
    fixture.request.options.wait_for_responder = Some(fractional(0, 400_000));

    let (by_the_node, by_the_reaper) = wait_ends_by_each_reading(&fixture).await;

    assert!(!by_the_reaper.waits());
    assert_eq!(by_the_node.waits(), by_the_reaper.waits());
    assert_eq!(by_the_node.wait_until(), by_the_reaper.wait_until());
}

#[tokio::test]
async fn the_admitted_call_is_the_one_the_backend_stored() {
    let fixture = fixture().await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1);
    let (call, _) = &stored[0];
    assert_eq!(call.call_id, admitted.call_id);
    assert_eq!(call.op, op(CREATE));
    assert_eq!(call.record.contract, "acme.orders.v1");
    assert_eq!(call.record.revision, 1);
    assert_eq!(call.record.tenant, "acme");
    assert_eq!(call.record.client_id, "orders-app");
    assert_eq!(call.record.scope, "tenant:acme");
    assert_eq!(
        call.record.exchange_pattern,
        i32::from(ExchangePattern::RequestResponse)
    );
    assert_eq!(
        call.record.policy.as_ref().map(|policy| policy.timeout_ms),
        Some(30_000)
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per admission step, each with its outcome and the calls it made"
)]
async fn every_step_rejects_with_its_own_outcome_and_writes_nothing_before_admit() {
    let cases: Vec<RejectionCase> = vec![
        (
            "an unauthenticated caller",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.client_token = None;
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::Unauthenticated,
                "the client access token is missing",
            ),
            Vec::new(),
        ),
        (
            "an op that does not exist",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Cancel".to_owned();
            }),
            rejected(OutcomeCode::Rejected, RejectReason::NotFound, "unknown op"),
            Vec::new(),
        ),
        (
            "an op the listener does not serve",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Lookup".to_owned();
            }),
            rejected(OutcomeCode::Rejected, RejectReason::NotFound, "unknown op"),
            Vec::new(),
        ),
        (
            "an op that is invalid under the current configuration",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Slow".to_owned();
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::PolicyInvalid,
                "the op is invalid under the current configuration",
            ),
            Vec::new(),
        ),
        (
            "an op that encrypts its payloads on a cluster with no key provider",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Encrypted".to_owned();
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::PolicyInvalid,
                "the op is invalid under the current configuration",
            ),
            Vec::new(),
        ),
        (
            "an exchange pattern the listener cannot carry",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Upload".to_owned();
                fixture.request.listener = listener("internal-http");
            }),
            Outcome {
                detail_code: "PATTERN_UNSUPPORTED".to_owned(),
                ..rejected(
                    OutcomeCode::Rejected,
                    RejectReason::Unsupported,
                    "the listener cannot carry the STREAM_REQUEST exchange pattern with UNICAST dispatch",
                )
            },
            Vec::new(),
        ),
        (
            "an exchange pattern the caller cannot be served without listing streams",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Watch".to_owned();
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::Unsupported,
                "the REQUEST_STREAM exchange pattern needs the caller to list the streams capability",
            ),
            Vec::new(),
        ),
        (
            "a payload over the op's limit",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Small".to_owned();
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::PayloadTooLarge,
                "payload is 7 bytes, over the limit of 4 bytes",
            ),
            Vec::new(),
        ),
        (
            "metadata that is not allowed",
            Box::new(|fixture: &mut Fixture| {
                fixture
                    .request
                    .metadata
                    .insert("x-other".to_owned(), "1".to_owned());
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                "metadata key `x-other` does not start with an allowed prefix",
            ),
            Vec::new(),
        ),
        (
            "a trace context over its bound",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.trace.baggage =
                    "b".repeat(ostrel_values::frame_bounds::MAX_BAGGAGE_BYTES + 1);
            }),
            Outcome {
                detail_code: "FIELD_TOO_LARGE".to_owned(),
                ..rejected(
                    OutcomeCode::Rejected,
                    RejectReason::InvalidArgument,
                    &format!(
                        "the baggage is {} bytes, over the limit of {} bytes",
                        ostrel_values::frame_bounds::MAX_BAGGAGE_BYTES + 1,
                        ostrel_values::frame_bounds::MAX_BAGGAGE_BYTES
                    ),
                )
            },
            Vec::new(),
        ),
        (
            "a caller the op's rule denies",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.op = "acme.orders.v1.Orders/Bulk".to_owned();
                fixture.request.payload = Some(create_order_payload(20));
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::PermissionDenied,
                "permission denied",
            ),
            Vec::new(),
        ),
        (
            "a timeout that is not positive",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.options.timeout = Some(prost_types::Duration::default());
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                "the caller's timeout is not positive",
            ),
            Vec::new(),
        ),
        (
            "a timeout under a millisecond",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.options.timeout = Some(fractional(0, 999_999));
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                "the caller's timeout is under a millisecond",
            ),
            Vec::new(),
        ),
        (
            "a target group the op does not select",
            Box::new(|fixture: &mut Fixture| {
                fixture.request.options.target_group = Some("tenant-acme".parse().unwrap());
            }),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                "the op does not select target groups",
            ),
            Vec::new(),
        ),
    ];

    for (what, change, expected, expected_calls) in cases {
        let mut fixture = fixture().await;
        change(&mut fixture);
        fixture.backend.take_calls();

        let outcome = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .map_err(|error| error.outcome())
            .unwrap_err();

        assert_eq!(outcome, expected, "{what}");
        assert_eq!(
            fixture.backend.take_calls(),
            expected_calls,
            "{what} writes nothing to the backend"
        );
        assert_eq!(
            fixture.backend.admitted(),
            Vec::new(),
            "{what} creates no call record"
        );
    }
}

#[tokio::test]
async fn the_admission_writes_the_call_and_then_dispatches_it() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    fixture.backend.take_calls();

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let calls = fixture.backend.take_calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(matches!(calls[0], FakeCall::Admit(_)));
    assert_eq!(
        calls[1],
        FakeCall::Members {
            op: op(CREATE),
            asker: fixture.request.node_id
        }
    );
    assert!(matches!(calls[2], FakeCall::Dispatch { .. }));
}

#[tokio::test]
async fn an_admitted_call_is_dispatched_and_claimed_for_a_seat_of_the_node_that_serves_its_group() {
    use ostrel_backend::types::{Registration, SessionId};
    use tokio::sync::mpsc;

    use crate::local_seats::{LocalSeats, SeatTerms, UnpromisedCredits};

    let fixture = fixture().await;
    let node = fixture.request.node_id;
    fixture.backend.set_members(
        &op(CREATE),
        vec![GroupInfo {
            local_registrations: 1,
            local_credits: 4,
            ..group("eu", 1, 4)
        }],
    );
    let reg_id = ostrel_gateway_proto::identifiers::RegId::generate();
    let session_id = SessionId::try_from("session-here").unwrap();
    fixture
        .backend
        .register(Registration {
            reg_id,
            client_id: "orders-app".to_owned(),
            session_id: session_id.clone(),
            node_id: node,
            group: "eu".parse().unwrap(),
            ops: vec![op(CREATE)],
            capacity: 4,
            labels: BTreeMap::new(),
            lease_ttl: Duration::from_secs(600),
            sdk: None,
        })
        .await
        .unwrap();
    let seats = LocalSeats::new();
    let (sender, mut deliveries) = mpsc::channel(4);
    let _enrolment = seats.enrol(
        SeatTerms {
            reg_id,
            session_id,
            group: "eu".parse().unwrap(),
            ops: vec![op(CREATE)],
            credits: UnpromisedCredits::granted(1),
        },
        sender,
    );
    let metrics = metrics_of(&fixture);
    fixture.backend.take_calls();

    let admitted = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .dispatching_locally(Arc::clone(&seats), Duration::from_secs(30))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let calls = fixture.backend.take_calls();
    assert!(matches!(calls[0], FakeCall::Admit(_)), "{calls:?}");
    assert!(matches!(calls[1], FakeCall::Members { .. }), "{calls:?}");
    assert!(
        matches!(calls[2], FakeCall::DispatchAndClaim { .. }),
        "{calls:?}"
    );
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Running)
    );
    let delivery = deliveries
        .try_recv()
        .expect("the claimed invocation reached the seat");
    assert_eq!(delivery.reg_id, reg_id);
    assert_eq!(delivery.invocation.attempt_ref.call_id, admitted.call_id);
    let exposition = metrics.render();
    assert_eq!(
        series_of_op(&exposition, "ostrel_dispatch_local_total", CREATE),
        Some(1.0)
    );
    assert_eq!(
        series_of_op(&exposition, "ostrel_dispatch_remote_total", CREATE),
        Some(0.0)
    );
}

#[tokio::test]
async fn an_admitted_call_of_a_pipeline_with_no_seats_is_queued_and_counted_remote() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    let metrics = metrics_of(&fixture);

    let admitted = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
    let exposition = metrics.render();
    assert_eq!(
        series_of_op(&exposition, "ostrel_dispatch_remote_total", CREATE),
        Some(1.0)
    );
    assert_eq!(
        series_of_op(&exposition, "ostrel_dispatch_local_total", CREATE),
        Some(0.0)
    );
}

#[tokio::test]
async fn two_admissions_of_the_same_request_are_two_calls() {
    let fixture = fixture().await;

    let first = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    let second = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_ne!(first.call_id, second.call_id);
    assert_eq!(fixture.backend.admitted().len(), 2);
}

#[tokio::test]
async fn the_call_id_is_generated_before_the_call_is_admitted_and_kept_across_retries() {
    let fixture = fixture().await;
    fixture.backend.script_admits(vec![
        crate::test_backend::AdmitReply::NotExecuted,
        crate::test_backend::AdmitReply::NotExecuted,
    ]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let calls = fixture.backend.take_calls();
    let mut call_ids = calls
        .iter()
        .filter_map(|call| match call {
            FakeCall::Admit(call) => Some(call.call_id),
            FakeCall::Now
            | FakeCall::Contracts { .. }
            | FakeCall::Revision { .. }
            | FakeCall::NodeHeartbeat { .. }
            | FakeCall::NodeLeave { .. }
            | FakeCall::Nodes
            | FakeCall::Members { .. }
            | FakeCall::Register(_)
            | FakeCall::Renew { .. }
            | FakeCall::Deregister { .. }
            | FakeCall::DedupRecord { .. }
            | FakeCall::Calls(_)
            | FakeCall::Wait { .. }
            | FakeCall::Dispatch { .. }
            | FakeCall::DispatchAndClaim { .. }
            | FakeCall::ClaimInvocations(_)
            | FakeCall::Complete { .. }
            | FakeCall::Progress(_)
            | FakeCall::Resolve(_)
            | FakeCall::Cancel { .. }
            | FakeCall::Call { .. }
            | FakeCall::CallStatus { .. }
            | FakeCall::Result { .. }
            | FakeCall::BranchResults { .. }
            | FakeCall::ClaimExpired { .. }
            | FakeCall::ReleaseExpired { .. }
            | FakeCall::AckExpired { .. }
            | FakeCall::Sweep { .. }
            | FakeCall::Subscribe(_)
            | FakeCall::Unsubscribe(_)
            | FakeCall::Notify { .. }
            | FakeCall::Grant { .. }
            | FakeCall::StreamState { .. }
            | FakeCall::Append { .. }
            | FakeCall::Read { .. }
            | FakeCall::StreamingCallsOf { .. }
            | FakeCall::AcquireSampler { .. }
            | FakeCall::ReleaseSampler { .. }
            | FakeCall::ClusterCounts
            | FakeCall::Refused(_) => None,
        })
        .collect::<Vec<_>>();
    let first = call_ids.remove(0);
    assert_eq!(call_ids, vec![first; 2]);
    assert_eq!(first, admitted.call_id);
}

#[tokio::test]
async fn a_backend_that_never_admits_ends_the_call_unavailable() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::NotExecuted; 3]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Unavailable.into(),
            executed: Executed::No.into(),
            detail: "the backend is unavailable".to_owned(),
            ..Outcome::default()
        }
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
}

#[tokio::test]
async fn an_op_closed_for_the_deletion_of_its_contract_ends_the_call_unavailable_naming_the_deletion()
 {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::ClosedByDeletion; 3]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Unavailable.into(),
            executed: Executed::No.into(),
            detail: "the contract of the op is being deleted; the call was not admitted".to_owned(),
            detail_code: "CONTRACT_BEING_DELETED".to_owned(),
            ..Outcome::default()
        }
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
}

#[tokio::test]
async fn an_op_whose_contract_was_deleted_ends_the_call_as_an_unknown_op_without_a_retry() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::ContractDeleted; 3]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        AdmissionError::Rejected(Rejection::UnknownOp).outcome()
    );
    assert_eq!(
        admit_calls(&fixture),
        1,
        "a deleted contract is not retried"
    );
}

#[tokio::test]
async fn a_backend_that_admits_without_its_reply_ends_the_call_internal_with_the_call_id() {
    let fixture = fixture().await;
    fixture.backend.script_admits(vec![
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
    ]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(outcome.code, i32::from(OutcomeCode::Internal));
    assert_eq!(outcome.executed, i32::from(Executed::Unknown));
    assert_eq!(outcome.detail_code, "BACKEND_AMBIGUOUS");
    assert!(outcome.call_id.starts_with("c_"));
}

#[tokio::test]
async fn an_admission_the_backend_contradicts_ends_the_call_internal() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::Answer(
            Admission::Admitted {
                call_id: CallId::generate(),
                made: Made::New,
                admitted_at: Ts::UNIX_EPOCH,
                deadline: Ts::UNIX_EPOCH,
            },
        )]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(outcome.code, i32::from(OutcomeCode::Internal));
    assert_eq!(outcome.executed, i32::from(Executed::Unknown));
    assert!(outcome.call_id.starts_with("c_"));
}

fn admit_calls(fixture: &Fixture) -> usize {
    fixture
        .backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Admit(_)))
        .count()
}

fn throttle(retry_after: Duration) -> crate::test_backend::AdmitReply {
    crate::test_backend::AdmitReply::Answer(Admission::Throttled {
        quota: "per-tenant".to_owned(),
        retry_after,
    })
}

#[tokio::test]
async fn a_throttled_admission_of_an_op_that_does_not_retry_it_ends_the_call_throttled() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([throttle(Duration::from_secs(1))]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            detail: "the quota per-tenant is used up".to_owned(),
            retry_after: Some(prost_types::Duration {
                seconds: 1,
                nanos: 0
            }),
            ..Outcome::default()
        }
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
    assert_eq!(admit_calls(&fixture), 1);
}

#[tokio::test(start_paused = true)]
async fn a_throttled_admission_of_an_op_that_retries_it_is_admitted_after_the_retry_after() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    fixture.backend.script_admits([
        throttle(Duration::from_secs(3)),
        throttle(Duration::from_secs(2)),
    ]);
    let started = fixture.local.now();

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(fixture.backend.admitted().len(), 1);
    assert_eq!(fixture.backend.admitted()[0].0.call_id, admitted.call_id);
    assert_eq!(
        spent_since(&fixture, started),
        Duration::from_secs(5),
        "each wait is the retry_after, the backoff being the shorter"
    );
}

#[tokio::test(start_paused = true)]
async fn an_op_that_retries_unavailable_is_admitted_after_more_than_three_unexecuted_tries() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::NotExecuted; 6]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(fixture.backend.admitted().len(), 1);
    assert_eq!(fixture.backend.admitted()[0].0.call_id, admitted.call_id);
    assert_eq!(admit_calls(&fixture), 7);
}

/// A clock that moves by `step` each time it is read, so that the time an admission spends before it first
/// asks the Backend is the time it read.
struct SteppingClock {
    micros: std::sync::atomic::AtomicI64,
    step: Duration,
}

impl Clock for SteppingClock {
    fn now(&self) -> Ts {
        let step = i64::try_from(self.step.as_micros()).unwrap();
        let read = self
            .micros
            .fetch_add(step, std::sync::atomic::Ordering::SeqCst);
        Ts::try_from(read).unwrap()
    }

    fn sleep_until(&self, _until: Ts) -> ostrel_backend::Sleep<'_> {
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test(start_paused = true)]
async fn the_time_an_admission_spent_before_its_first_try_is_not_given_back_to_its_retries() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    let step = Duration::from_secs(10);
    let local = Arc::new(SteppingClock {
        micros: std::sync::atomic::AtomicI64::new(LOCAL_START_MICROS),
        step,
    });
    fixture.clock = NodeClock::sync(local as Arc<dyn Clock>, &fixture.backend)
        .await
        .unwrap();
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::NotExecuted; 1000]);

    let refused = pipeline(&fixture).admit(fixture.request.clone()).await;

    assert!(
        matches!(refused, Err(AdmissionError::Unavailable)),
        "{refused:?}"
    );
    assert_eq!(
        admit_calls(&fixture),
        1,
        "the call's deadline is 30 s after the first read of the clock and each read spends 10 s of it, so the wait before a second try would leave no time for it"
    );
}

/// A fixture whose clock reads `wall` as the outside world's time and `floored` as the node's own.
async fn fixture_on_a_clock_stepped_back(floored: Ts, wall: Ts) -> Fixture {
    let mut fixture = fixture().await;
    let local = Arc::new(crate::test_support::SteppedBackClock { floored, wall });
    fixture.clock = NodeClock::sync(local as Arc<dyn Clock>, &fixture.backend)
        .await
        .unwrap();
    fixture
}

fn micros(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[tokio::test]
async fn a_token_the_wall_clock_has_not_expired_is_admitted_after_the_wall_clock_stepped_back() {
    let wall = micros(LOCAL_START_MICROS);
    let fixture =
        fixture_on_a_clock_stepped_back(micros(LOCAL_START_MICROS + 1_200_000_000), wall).await;
    let mut request = fixture.request.clone();
    request.client_token = Some(access_token("orders-app", system_time(wall)));

    let admitted = pipeline(&fixture).admit(request).await;

    assert!(admitted.is_ok(), "{admitted:?}");
}

#[tokio::test]
async fn a_token_the_wall_clock_has_expired_is_refused_whatever_the_floored_clock_reads() {
    let wall = micros(LOCAL_START_MICROS + 1_200_000_000);
    let fixture = fixture_on_a_clock_stepped_back(micros(LOCAL_START_MICROS), wall).await;
    let mut request = fixture.request.clone();
    request.client_token = Some(access_token(
        "orders-app",
        system_time(micros(LOCAL_START_MICROS)),
    ));

    let refused = pipeline(&fixture)
        .admit(request)
        .await
        .map_err(|error| error.outcome().reject_reason);

    assert_eq!(
        refused.unwrap_err(),
        i32::from(RejectReason::Unauthenticated)
    );
}

#[tokio::test]
async fn the_now_of_a_call_rule_is_the_wall_time_of_the_clock() {
    let wall = micros(LOCAL_START_MICROS);
    let fixture =
        fixture_on_a_clock_stepped_back(micros(LOCAL_START_MICROS + 60_000_000), wall).await;
    let mut authz = config().auth.authz;
    authz.default_call = CelExpression::new("now == timestamp('2027-01-15T08:00:00Z')");
    let defaults = ostrel_auth::authz::AuthzDefaultRules::compile(&cel_compiler(), &authz)
        .expect("the defaults compile");
    let pipeline = AdmissionPipeline::new(
        &fixture.backend,
        &fixture.latest,
        &fixture.clock,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            defaults,
            ostrel_auth::user_auth::RefusalLog::silent(),
        ),
        &fixture.cel,
        &config().metadata,
        &housekeeping(),
        &cluster_quotas(),
        fixture.request.node_id,
    );

    let admitted = pipeline.admit(fixture.request.clone()).await;

    assert!(admitted.is_ok(), "{admitted:?}");
}

#[tokio::test]
async fn a_call_rule_of_a_revision_is_compiled_once_by_a_pipeline_that_caches_its_programs() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Bulk".to_owned();
    let cache = Arc::new(CallRuleCache::default());
    let caching = pipeline(&fixture).caching_programs_in(Arc::clone(&cache));

    caching.admit(fixture.request.clone()).await.unwrap();
    let after_the_first = fixture.cel.compilations();
    caching.admit(fixture.request.clone()).await.unwrap();
    caching.admit(fixture.request.clone()).await.unwrap();

    assert_eq!(
        fixture.cel.compilations(),
        after_the_first,
        "the second and third call of the revision compile nothing"
    );
}

#[tokio::test]
async fn a_group_target_of_a_revision_is_compiled_once_by_a_pipeline_that_caches_its_targets() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Pinned".to_owned();
    let caching = pipeline(&fixture).caching_targets_in(Arc::new(GroupTargetCache::default()));
    let plain = pipeline(&fixture);

    caching.admit(fixture.request.clone()).await.unwrap();
    let after_the_first = fixture.cel.compilations();
    caching.admit(fixture.request.clone()).await.unwrap();
    let after_the_second = fixture.cel.compilations();
    plain.admit(fixture.request.clone()).await.unwrap();

    assert_eq!(
        (after_the_second, fixture.cel.compilations()),
        (after_the_first, after_the_second + 1),
        "the second call of the revision compiles nothing; a pipeline that does not cache compiles the target again"
    );
}

#[tokio::test]
async fn a_pipeline_that_does_not_cache_compiles_the_call_rule_of_every_call() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Bulk".to_owned();
    let plain = pipeline(&fixture);

    plain.admit(fixture.request.clone()).await.unwrap();
    let after_the_first = fixture.cel.compilations();
    plain.admit(fixture.request.clone()).await.unwrap();

    assert_eq!(fixture.cel.compilations(), after_the_first + 1);
}

#[tokio::test]
async fn a_targeted_op_pins_the_call_to_the_group_it_computes() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Pinned".to_owned();

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        admitted.selection,
        GroupSelection::Targeted("tenant-acme".parse().unwrap())
    );
}

#[tokio::test]
async fn the_record_of_a_targeted_call_names_the_group_it_is_pinned_to() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Pinned".to_owned();

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].0.record.pinned_group, "tenant-acme");
}

#[tokio::test]
async fn the_record_of_a_call_whose_op_selects_no_target_names_no_pinned_group() {
    let fixture = fixture().await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let stored = fixture.backend.admitted();
    assert_eq!(stored[0].0.record.pinned_group, "");
}

#[tokio::test]
async fn a_preferred_op_keeps_the_order_of_the_groups_it_prefers() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Ordered".to_owned();

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        admitted.selection,
        GroupSelection::Preferred(vec!["eu".parse().unwrap(), "us".parse().unwrap()])
    );
}

#[tokio::test]
async fn a_targeted_op_without_a_target_expression_takes_the_callers_group() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Routed".to_owned();
    fixture.request.options.target_group = Some("tenant-acme".to_owned());

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        admitted.selection,
        GroupSelection::Targeted("tenant-acme".parse().unwrap())
    );
}

#[tokio::test]
async fn a_targeted_op_without_a_target_expression_needs_the_callers_group() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Routed".to_owned();

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the op requires a target group"
        )
    );
}

#[tokio::test]
async fn a_target_group_that_is_not_the_computed_one_is_rejected() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Pinned".to_owned();
    fixture.request.options.target_group = Some("tenant-globex".to_owned());

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "target_group tenant-globex is not the op's target group"
        )
    );
}

#[tokio::test]
async fn a_backend_time_beyond_the_largest_time_is_rejected() {
    let local = Arc::new(ostrel_backend::ManualClock::new(
        Ts::try_from(LOCAL_START_MICROS).unwrap(),
    ));
    let backend = FakeBackend::new(Arc::new(ostrel_backend::ManualClock::new(
        Ts::try_from(i64::MAX - 1).unwrap(),
    )));
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    local.advance(Duration::from_micros(2)).unwrap();
    let request = AdmissionRequest {
        op: CREATE.to_owned(),
        listener: listener("internal"),
        client_token: Some(access_token(
            "orders-app",
            system_time(Ts::try_from(LOCAL_START_MICROS).unwrap()),
        )),
        user_token: None,
        payload: Some(valid_payload()),
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id: NodeId::generate(),
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    };
    let cel = cel_compiler();
    let pipeline = AdmissionPipeline::new(
        &backend,
        &latest,
        &clock,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        ),
        &cel,
        &config().metadata,
        &housekeeping(),
        &cluster_quotas(),
        request.node_id,
    );

    let outcome = pipeline
        .admit(request)
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the call's deadline is out of range"
        )
    );
}

#[tokio::test]
async fn a_deadline_beyond_the_largest_time_is_rejected() {
    let local = Arc::new(ostrel_backend::ManualClock::new(
        Ts::try_from(LOCAL_START_MICROS).unwrap(),
    ));
    let backend = FakeBackend::new(Arc::new(ostrel_backend::ManualClock::new(
        Ts::try_from(i64::MAX - 1).unwrap(),
    )));
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    let latest = synced_revisions(&backend).await;
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    local.advance(Duration::from_micros(1)).unwrap();
    let request = AdmissionRequest {
        op: CREATE.to_owned(),
        listener: listener("internal"),
        client_token: Some(access_token(
            "orders-app",
            system_time(Ts::try_from(LOCAL_START_MICROS).unwrap()),
        )),
        user_token: None,
        payload: Some(valid_payload()),
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id: NodeId::generate(),
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    };
    let cel = cel_compiler();
    let pipeline = AdmissionPipeline::new(
        &backend,
        &latest,
        &clock,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        ),
        &cel,
        &config().metadata,
        &housekeeping(),
        &cluster_quotas(),
        request.node_id,
    );

    let outcome = pipeline
        .admit(request)
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the call's deadline is out of range"
        )
    );
}

#[tokio::test]
async fn a_target_group_the_op_computes_that_is_not_a_group_name_is_rejected() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Unpinned".to_owned();

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(outcome.code, i32::from(OutcomeCode::Rejected));
    assert_eq!(
        outcome.reject_reason,
        i32::from(RejectReason::InvalidArgument)
    );
}

fn metrics_of(fixture: &Fixture) -> Arc<Metrics> {
    Arc::new(Metrics::new(
        fixture.request.node_id,
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ))
}

/// The value of the first series of `name` that is labelled with `op`.
fn series_of_op(exposition: &str, name: &str, op: &str) -> Option<f64> {
    exposition
        .lines()
        .find(|line| {
            line.starts_with(&format!("{name}{{")) && line.contains(&format!("op=\"{op}\""))
        })
        .map(|line| {
            line.rsplit_once(' ')
                .expect("a series ends in its value")
                .1
                .parse()
                .expect("the value is a number")
        })
}

#[tokio::test(start_paused = true)]
async fn an_admission_is_timed_from_its_start_to_the_admitted_call() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::NotExecuted]);
    let metrics = metrics_of(&fixture);

    let admitted = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let backoff = admit_retry::backoff(&admitted.call_id, 1);
    let exposition = metrics.render();
    assert_eq!(
        series_of_op(
            &exposition,
            "ostrel_admission_duration_seconds_count",
            CREATE
        ),
        Some(1.0)
    );
    assert_eq!(
        series_of_op(&exposition, "ostrel_admission_duration_seconds_sum", CREATE),
        Some(backoff.as_secs_f64()),
        "the only time the admission took is the wait before its retry, read on the node's clock"
    );
}

#[tokio::test]
async fn a_call_to_a_deprecated_op_is_counted() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Legacy".to_owned();
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        series_of_op(
            &metrics.render(),
            "ostrel_deprecated_calls_total",
            "acme.orders.v1.Orders/Legacy"
        ),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_call_to_a_current_op_is_not_counted_as_deprecated() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        series_of_op(&metrics.render(), "ostrel_deprecated_calls_total", CREATE),
        None
    );
}

/// The value of the series of `name` that carries every one of `labels`.
fn series(exposition: &str, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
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

async fn refused_with(fixture: &Fixture) -> Arc<Metrics> {
    let metrics = metrics_of(fixture);
    let refused = pipeline(fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await;
    assert!(refused.is_err(), "the call is refused: {refused:?}");
    metrics
}

fn refusals_of(metrics: &Metrics, outcome: &str) -> Option<f64> {
    refusals_of_op(metrics, CREATE, outcome)
}

fn refusals_of_op(metrics: &Metrics, op: &str, outcome: &str) -> Option<f64> {
    series(
        &metrics.render(),
        "ostrel_calls_total",
        &[
            ("op", op),
            ("exchange_pattern", "REQUEST_RESPONSE"),
            ("outcome", outcome),
        ],
    )
}

fn admissions_timed(metrics: &Metrics) -> Option<f64> {
    series(
        &metrics.render(),
        "ostrel_admission_duration_seconds_count",
        &[("op", CREATE)],
    )
}

#[tokio::test]
async fn a_call_the_pipeline_rejects_is_counted_rejected_and_its_admission_timed_once() {
    let mut fixture = fixture().await;
    fixture.request.client_token = None;

    let metrics = refused_with(&fixture).await;

    assert_eq!(refusals_of(&metrics, "REJECTED"), Some(1.0));
    assert_eq!(admissions_timed(&metrics), Some(1.0));
    assert_eq!(
        series(&metrics.render(), "ostrel_calls_total", &[]),
        Some(1.0),
        "one series, one count"
    );
    assert_eq!(
        series(&metrics.render(), "ostrel_call_duration_seconds_count", &[]),
        None,
        "a refusal is no call that ran: the duration of calls is theirs"
    );
}

#[tokio::test]
async fn a_throttled_admission_is_counted_throttled_and_timed_once() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([throttle(Duration::from_secs(1))]);

    let metrics = refused_with(&fixture).await;

    assert_eq!(refusals_of(&metrics, "THROTTLED"), Some(1.0));
    assert_eq!(admissions_timed(&metrics), Some(1.0));
}

#[tokio::test]
async fn a_key_held_for_another_request_is_counted_idempotency_conflict_whether_or_not_the_answer_is_a_replay()
 {
    for made in [Made::New, Made::Replay] {
        let mut fixture = keyed_fixture("Stamp", stamped()).await;
        header_key(&mut fixture, "stamp-1");
        script_admission(
            &fixture,
            Admission::Conflict {
                call_id: original(),
                made,
            },
        );

        let metrics = refused_with(&fixture).await;

        assert_eq!(
            refusals_of_op(&metrics, &fixture.request.op, "IDEMPOTENCY_CONFLICT"),
            Some(1.0),
            "{made:?}"
        );
        assert_eq!(
            series(
                &metrics.render(),
                "ostrel_admission_duration_seconds_count",
                &[("op", &fixture.request.op)]
            ),
            Some(1.0),
            "{made:?}"
        );
    }
}

#[tokio::test]
async fn an_admission_the_backend_did_not_confirm_is_timed_and_not_counted_as_a_call_because_the_call_may_exist()
 {
    let fixture = fixture().await;
    fixture.backend.script_admits(vec![
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
        crate::test_backend::AdmitReply::Ambiguous { executed: true },
    ]);

    let metrics = refused_with(&fixture).await;

    assert_eq!(admissions_timed(&metrics), Some(1.0));
    assert_eq!(series(&metrics.render(), "ostrel_calls_total", &[]), None);
}

/// Exactly the refusals `outcome` names were counted, once, and the admission was timed once.
fn counted_once_as_the_only_call(metrics: &Metrics, outcome: &str) {
    assert_eq!(refusals_of(metrics, outcome), Some(1.0));
    assert_eq!(
        series(&metrics.render(), "ostrel_calls_total", &[]),
        Some(1.0),
        "one series, one count"
    );
    assert_eq!(admissions_timed(metrics), Some(1.0));
}

#[tokio::test]
async fn an_admission_every_try_of_which_the_backend_proved_unexecuted_is_counted_unavailable() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits(vec![crate::test_backend::AdmitReply::NotExecuted; 3]);

    let metrics = refused_with(&fixture).await;

    counted_once_as_the_only_call(&metrics, "UNAVAILABLE");
}

#[tokio::test]
async fn an_admission_the_backend_found_invalid_is_counted_internal() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([crate::test_backend::AdmitReply::Invalid {
            detail: "the record contradicts itself".to_owned(),
        }]);

    let metrics = refused_with(&fixture).await;

    counted_once_as_the_only_call(&metrics, "INTERNAL");
}

#[tokio::test]
async fn an_answer_the_backend_gives_that_contradicts_the_request_is_timed_and_not_counted() {
    let fixture = fixture().await;
    script_admission(
        &fixture,
        Admission::Conflict {
            call_id: original(),
            made: Made::New,
        },
    );

    let metrics = refused_with(&fixture).await;

    assert_eq!(admissions_timed(&metrics), Some(1.0));
    assert_eq!(series(&metrics.render(), "ostrel_calls_total", &[]), None);
}

#[tokio::test]
async fn a_duplicate_whose_kept_result_is_gone_is_counted_result_expired_once_and_not_internal() {
    let (fixture, first) = keyed_duplicate_fixture().await;
    finished_call(
        &fixture,
        first,
        Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            call_id: first.to_string(),
            ..Outcome::default()
        },
    )
    .await;
    answer_kept_result_gone(&fixture, first);

    let metrics = refused_with(&fixture).await;

    assert_eq!(
        refusals_of_op(&metrics, &fixture.request.op, "RESULT_EXPIRED"),
        Some(1.0)
    );
    assert_eq!(
        series(&metrics.render(), "ostrel_calls_total", &[]),
        Some(1.0),
        "one series, one count"
    );
}

#[tokio::test]
async fn a_refusal_of_an_op_no_contract_registers_is_counted_under_no_op() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/NotThere".to_owned();

    let metrics = refused_with(&fixture).await;

    assert_eq!(series(&metrics.render(), "ostrel_calls_total", &[]), None);
    assert_eq!(
        series(
            &metrics.render(),
            "ostrel_admission_duration_seconds_count",
            &[]
        ),
        None,
        "an op nobody registered would be a label anyone could mint"
    );
}

#[tokio::test]
async fn an_admitted_call_is_not_counted_until_it_ends() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(admissions_timed(&metrics), Some(1.0));
    assert_eq!(series(&metrics.render(), "ostrel_calls_total", &[]), None);
}

pub(super) fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().unwrap(),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

fn dispatches_of(calls: Vec<FakeCall>) -> Vec<FakeCall> {
    calls
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Dispatch { .. }))
        .collect()
}

#[tokio::test]
async fn an_admitted_call_is_dispatched_at_once_to_the_group_that_has_responders() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    fixture.backend.take_calls();

    let next = std::sync::atomic::AtomicU64::new(40);
    let draw = SpanIdDraw {
        below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    };

    let admitted = pipeline(&fixture)
        .drawing_span_ids_by(draw)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let queue_expires_at = Ts::try_from(admitted.admitted_at.unix_micros() + 5_000_000).unwrap();
    let calls = fixture.backend.take_calls();
    assert!(
        matches!(calls.first(), Some(FakeCall::Admit(_))),
        "{calls:?}"
    );
    assert_eq!(
        calls.get(1..),
        Some(
            &[
                FakeCall::Members {
                    op: op(CREATE),
                    asker: fixture.request.node_id
                },
                FakeCall::Dispatch {
                    call_id: admitted.call_id,
                    spec: DispatchSpec {
                        prefer: None,
                        target: Target::Group {
                            span_id: SpanId::from_nonzero(std::num::NonZeroU64::new(42).unwrap()),
                            branch: Branch::Unicast,
                            group: "eu".parse().unwrap(),
                        },
                        attempt: AttemptNumber::FIRST,
                        queue_expires_at,
                        avoid_session: None,
                        collect: None,
                    },
                },
            ][..]
        )
    );
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn the_retry_of_a_call_the_pipeline_dispatched_is_drawn_by_the_pipelines_draw() {
    let contract = ORDERS_CONTRACT
        .replace(
            "wait_for_responder: \"5s\",\n      retry: {\n        max_attempts: 3, retry_on: [NO_RESPONDERS],\n        backoff: { initial: \"1s\", multiplier: 2.0, max: \"30s\", jitter: NONE }",
            "retry: {\n        max_attempts: 3, retry_on: [NO_RESPONDERS],\n        backoff: { initial: \"1s\", multiplier: 2.0, max: \"30s\", jitter: FULL }",
        );
    assert_ne!(contract, ORDERS_CONTRACT, "the op's policy was rewritten");
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(&contract, 1));
    let mut fixture = fixture().await;
    fixture.latest = synced_revisions(&backend).await;
    fixture.backend = backend;
    fixture.request.op = "acme.orders.v1.Orders/PatientRetrying".to_owned();

    let admitted = pipeline(&fixture)
        .backing_off_by(crate::test_support::A_QUARTER_SECOND)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let due_at = fixture
        .backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: admitted.call_id,
                branch: Branch::Unicast,
            },
        )
        .map(|(_, due_at)| due_at);
    assert_eq!(
        due_at,
        Some(crate::test_support::a_quarter_second_after(micros(
            fixture.backend.now_micros()
        )))
    );
}

#[tokio::test]
async fn an_admitted_call_without_a_responder_ends_no_responders_at_once() {
    let fixture = fixture().await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&admitted.call_id)
            .map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::NoResponders))
    );
    assert_eq!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(admitted.call_id)),
        None,
        "the dispatch took the call out of ADMITTED, which removes the watchdog entry"
    );
}

#[tokio::test]
async fn a_dispatch_that_fails_after_the_admission_leaves_the_call_to_the_watchdog_and_the_caller_accepted()
 {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    fixture.backend.fail(FailingMethod::Members, 1);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted whatever the dispatch did");

    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Admitted)
    );
    let (entry, _) = fixture
        .backend
        .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(admitted.call_id))
        .expect("the call keeps its watchdog entry");
    let reaper = Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping(),
        GroupDraw { below: &|_bound| 0 },
    );
    let dispatched = reaper
        .dispatch_due(&entry, &crate::test_backend::unclaimed(), admitted.call_id)
        .await
        .expect("the watchdog dispatches the call the admitting node could not");
    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_dispatch_the_backend_never_applied_leaves_the_admitted_call_to_the_watchdog() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    fixture
        .backend
        .script_dispatches([TransitionReply::NotExecuted]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted whatever the dispatch did");

    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Admitted)
    );
    assert!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(admitted.call_id))
            .is_some(),
        "the call keeps its watchdog entry"
    );
}

#[tokio::test]
async fn a_dispatch_the_backend_finds_stale_after_the_admission_is_not_tried_again() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    fixture.backend.script_dispatches([TransitionReply::Stale]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("a stale dispatch is not a failure");

    assert_eq!(
        dispatches_of(fixture.backend.take_calls()).len(),
        1,
        "{:?}",
        admitted.call_id
    );
}

#[tokio::test]
async fn a_reaper_that_dispatches_a_call_its_admitting_node_dispatched_starts_no_second_invocation()
{
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    fixture.backend.take_calls();
    let reaper = Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping(),
        GroupDraw { below: &|_bound| 0 },
    );

    let dispatched = reaper
        .dispatch(&DispatchableCall::admitted(&admitted).unwrap())
        .await
        .unwrap();

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn the_watchdog_finds_nothing_to_do_for_a_call_its_admitting_node_dispatched() {
    let fixture = fixture().await;
    fixture
        .backend
        .set_members(&op(CREATE), vec![group("eu", 2, 4)]);
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    fixture.backend.take_calls();
    let entry = ExpiryId::try_from("entry-1").unwrap();
    let reaper = Dispatcher::new(
        &fixture.backend,
        &fixture.clock,
        asking_node(),
        &housekeeping(),
        GroupDraw { below: &|_bound| 0 },
    );

    let dispatched = reaper
        .dispatch_due(&entry, &crate::test_backend::unclaimed(), admitted.call_id)
        .await
        .unwrap();

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: admitted.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Dispatch,
                ids: vec![entry],
            },
        ],
        "one read and the acknowledgement of its entry, and no second dispatch"
    );
}

const KEYED: &str = "acme.orders.v1.Keyed";

fn keyed_op(name: &str) -> String {
    format!("{KEYED}/{name}")
}

/// A fixture whose Backend holds the keyed contract, with a request for `name` that carries `payload`.
pub(super) async fn keyed_fixture(name: &str, payload: Vec<u8>) -> Fixture {
    keyed_fixture_of(KEYED_CONTRACT, name, payload).await
}

pub(super) async fn keyed_fixture_of(contract: &str, name: &str, payload: Vec<u8>) -> Fixture {
    keyed_fixture_under(crate::test_support::rules(), contract, name, payload).await
}

/// The keyed fixture of a cluster that has a payload encryption provider, a user the node verifies, and the
/// caller's trace sampled.
pub(super) async fn sealed_fixture(name: &str, payload: Vec<u8>) -> Fixture {
    let mut fixture = keyed_fixture_under(
        crate::test_support::rules_with_provider(),
        KEYED_CONTRACT,
        name,
        payload,
    )
    .await;
    fixture.user_auth = crate::test_support::user_auth();
    fixture.request.user_token = Some(access_token("orders-app", system_time(start())));
    fixture
}

async fn keyed_fixture_under(
    rules: Arc<ostrel_registry::ContractRules>,
    contract: &str,
    name: &str,
    payload: Vec<u8>,
) -> Fixture {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(contract, 1));
    let latest = crate::test_support::synced_revisions_under(&backend, rules).await;
    let local = crate::test_support::auto_local_clock();
    let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
        .await
        .unwrap();
    let request = AdmissionRequest {
        op: keyed_op(name),
        listener: listener("internal"),
        client_token: Some(access_token("orders-app", system_time(start()))),
        user_token: None,
        payload: Some(payload),
        payload_form: PayloadForm::Protobuf,
        type_name: None,
        metadata: BTreeMap::new(),
        options: CallOptions::default(),
        node_id: NodeId::generate(),
        trace: TraceContext::default(),
        streams: StreamsCapability::NotListed,
    };
    Fixture {
        backend,
        local,
        latest,
        clock,
        cel: cel_compiler(),
        request,
        user_auth: crate::test_support::no_user_auth(),
    }
}

pub(super) fn reservation_message(id: &str) -> DynamicMessage {
    let mut request = keyed_message("Reservation");
    request.set_field_by_name("reservation_id", Value::String(id.to_owned()));
    request.set_field_by_name("sku", Value::String("A-1".to_owned()));
    request
}

fn reservation(id: &str) -> Vec<u8> {
    prost::Message::encode_to_vec(&reservation_message(id))
}

pub(super) fn stamped() -> Vec<u8> {
    let mut request = keyed_message("Stamped");
    request.set_field_by_name("sku", Value::String("A-1".to_owned()));
    prost::Message::encode_to_vec(&request)
}

pub(super) fn header_key(fixture: &mut Fixture, key: &str) {
    fixture.request.options.idempotency_key = Some(key.to_owned());
}

/// The one call the Backend admitted.
fn stored_call(fixture: &Fixture) -> NewCall {
    let mut stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1, "one call was written");
    stored.remove(0).0
}

#[tokio::test]
async fn a_call_of_an_op_that_reads_its_key_from_a_field_claims_the_key_in_the_callers_scope() {
    let fixture = keyed_fixture("Reserve", reservation("res-1")).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let call = stored_call(&fixture);
    assert_eq!(
        call.dedup,
        Some(DedupSpec::of(
            "tenant:acme",
            "res-1",
            request_hash(&reservation_message("res-1"))
        ))
    );
    assert_eq!(call.record.idempotency_key, "res-1");
    assert_eq!(call.record.scope, "tenant:acme");
}

#[tokio::test]
async fn a_call_with_a_key_is_made_in_the_slot_of_its_key_so_that_it_and_its_dedup_record_share_a_shard()
 {
    let fixture = keyed_fixture("Reserve", reservation("res-1")).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&fixture).call_id.slot().get(), 317);
}

#[tokio::test]
async fn a_call_whose_key_is_in_the_header_is_made_in_the_slot_of_that_key() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&fixture).call_id.slot().get(), 112);
}

#[tokio::test]
async fn a_call_of_an_op_that_reads_its_key_from_the_header_claims_the_key_the_caller_sent() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let call = stored_call(&fixture);
    assert_eq!(
        call.dedup.map(|spec| spec.key_hash),
        Some(ostrel_backend::types::dedup_hash("stamp-1"))
    );
    assert_eq!(call.record.idempotency_key, "stamp-1");
}

#[tokio::test]
async fn a_backend_that_finds_the_admission_invalid_ends_the_call_internal_and_shows_the_caller_nothing()
 {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([crate::test_backend::AdmitReply::Invalid {
            detail: "the record of call 1 names revision 0".to_owned(),
        }]);

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::No.into(),
            detail: "internal error".to_owned(),
            ..Outcome::default()
        }
    );
    assert_eq!(admit_calls(&fixture), 1);
}

#[tokio::test]
async fn a_call_of_a_header_op_that_sends_no_key_claims_nothing_and_runs_as_any_call_does() {
    let fixture = keyed_fixture("Stamp", stamped()).await;
    fixture
        .backend
        .set_members(&op(&keyed_op("Stamp")), vec![group("eu", 2, 4)]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&fixture).dedup, None);
    assert!(!admitted.attached);
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_key_the_caller_sends_to_an_op_that_reads_a_field_is_ignored_and_the_field_is_the_key() {
    let mut fixture = keyed_fixture("Reserve", reservation("res-1")).await;
    header_key(&mut fixture, "something else");

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let call = stored_call(&fixture);
    assert_eq!(call.record.idempotency_key, "res-1");
    assert_eq!(
        call.dedup.map(|spec| spec.key_hash),
        Some(ostrel_backend::types::dedup_hash("res-1"))
    );
}

#[tokio::test]
async fn an_op_whose_scope_is_the_cluster_claims_its_keys_in_that_scope_for_every_client() {
    let mut fixture = keyed_fixture("Shared", stamped()).await;
    header_key(&mut fixture, "stamp-1");

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let call = stored_call(&fixture);
    assert_eq!(call.record.scope, "shared");
    assert_eq!(
        call.dedup.map(|spec| spec.scope_hash),
        Some(ostrel_backend::types::dedup_hash("shared"))
    );
}

/// One illegal shape of a key: what it is, the op, its request, the key the caller sent and what it is told.
type KeyCase = (
    &'static str,
    &'static str,
    Vec<u8>,
    Option<String>,
    &'static str,
);

#[tokio::test]
async fn every_illegal_shape_of_a_key_is_rejected_and_writes_nothing() {
    let too_long = "k".repeat(257);
    let cases: Vec<KeyCase> = vec![
        (
            "a key field that is empty",
            "Reserve",
            reservation(""),
            None,
            "the idempotency key field reservation_id is missing or empty",
        ),
        (
            "a key field that is too long",
            "Reserve",
            reservation(&too_long),
            None,
            "the idempotency key is 257 bytes, over the limit of 256 bytes",
        ),
        (
            "a key field with a control character",
            "Reserve",
            reservation("a\nb"),
            None,
            "the idempotency key holds a character that does not print",
        ),
        (
            "a header key that is too long",
            "Stamp",
            stamped(),
            Some(too_long.clone()),
            "the idempotency key is 257 bytes, over the limit of 256 bytes",
        ),
        (
            "a header key with a control character",
            "Stamp",
            stamped(),
            Some("a\u{7f}b".to_owned()),
            "the idempotency key holds a character that does not print",
        ),
    ];

    for (what, name, payload, header, detail) in cases {
        let mut fixture = keyed_fixture(name, payload).await;
        fixture.request.options.idempotency_key = header;

        let outcome = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .map_err(|error| error.outcome())
            .unwrap_err();

        assert_eq!(
            outcome,
            rejected(OutcomeCode::Rejected, RejectReason::InvalidArgument, detail),
            "{what}"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "{what}");
    }
}

#[tokio::test]
async fn a_call_that_claims_a_key_and_has_no_scope_is_rejected_and_one_that_claims_none_is_not() {
    let mut claiming = keyed_fixture("Anonymous", stamped()).await;
    header_key(&mut claiming, "stamp-1");
    let free = keyed_fixture("Anonymous", stamped()).await;

    let rejected_outcome = pipeline(&claiming)
        .admit(claiming.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();
    let admitted = pipeline(&free).admit(free.request.clone()).await;

    assert_eq!(
        rejected_outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the call claims an idempotency key and its caller has no identity to scope it by"
        )
    );
    assert_eq!(claiming.backend.admitted(), Vec::new());
    assert!(admitted.is_ok(), "{admitted:?}");
    assert_eq!(stored_call(&free).dedup, None);
}

#[tokio::test]
async fn a_key_sent_to_an_op_that_takes_none_is_still_rejected_by_name() {
    let mut fixture = keyed_fixture("Plain", stamped()).await;
    header_key(&mut fixture, "stamp-1");

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the op does not take an idempotency key"
        )
    );
}

#[tokio::test]
async fn the_snapshot_of_a_keyed_call_carries_the_window_the_scope_and_the_cached_result_limit() {
    let mut tight = keyed_fixture("Tight", stamped()).await;
    header_key(&mut tight, "stamp-1");
    let default = keyed_fixture("Reserve", reservation("res-1")).await;

    pipeline(&tight).admit(tight.request.clone()).await.unwrap();
    pipeline(&default)
        .admit(default.request.clone())
        .await
        .unwrap();

    let idempotency = |fixture: &Fixture| {
        stored_call(fixture)
            .record
            .policy
            .and_then(|policy| policy.idempotency)
            .map(|idempotency| (idempotency.window_ms, idempotency.max_cached_result_bytes))
    };
    assert_eq!(idempotency(&tight), Some((60_000, 8)));
    assert_eq!(idempotency(&default), Some((3_600_000, 262_144)));
}

/// A call the Backend admitted earlier, which `Attached` and `Conflict` name.
fn original() -> CallId {
    CallId::generate()
}

/// A call of the fixture's request the Backend admitted earlier, with a record a duplicate can join.
async fn original_call(fixture: &Fixture) -> CallId {
    let first = pipeline(fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    fixture.backend.take_calls();
    first.call_id
}

pub(super) fn script_admission(fixture: &Fixture, admission: Admission) {
    fixture
        .backend
        .script_admits([crate::test_backend::AdmitReply::Answer(admission)]);
}

fn nothing_else_was_done(fixture: &Fixture) {
    let calls = fixture.backend.take_calls();
    assert!(
        calls
            .iter()
            .all(|call| matches!(call, FakeCall::Admit(_) | FakeCall::Call { .. })),
        "an attach, a cached answer and a conflict dispatch nothing: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, FakeCall::Members { .. } | FakeCall::Dispatch { .. }))
    );
}

#[tokio::test]
async fn a_duplicate_of_a_call_in_flight_attaches_to_it_with_its_own_deadline_and_dispatches_nothing()
 {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original_call(&fixture).await;
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );
    fixture.backend.take_calls();

    let attached = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert!(attached.attached);
    assert_eq!(attached.call_id, first);
    assert_eq!(
        attached.deadline,
        Ts::try_from(attached.admitted_at.unix_micros() + 30_000_000).unwrap(),
        "the attachment waits as long as a call of the op would"
    );
    nothing_else_was_done(&fixture);
    assert_eq!(
        fixture.backend.admitted().len(),
        1,
        "only the original call was admitted, none for the duplicate"
    );
}

#[tokio::test]
async fn a_duplicate_of_a_completed_call_whose_result_was_cached_attaches_to_it() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original_call(&fixture).await;
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: true },
            made: Made::New,
        },
    );
    fixture.backend.take_calls();

    let attached = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert!(attached.attached);
    assert_eq!(attached.call_id, first);
    nothing_else_was_done(&fixture);
}

#[tokio::test]
async fn an_attach_the_backend_answers_again_after_a_lost_reply_is_the_same_attachment() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original_call(&fixture).await;
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::InFlight,
            made: Made::Replay,
        },
    );
    fixture.backend.take_calls();

    let attached = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert!(attached.attached);
    assert_eq!(attached.call_id, first);
    nothing_else_was_done(&fixture);
}

/// The `Stamp` op as the first revision of its contract has it: deprecated, with a policy of its own.
const STAMP_FIRST_REVISION: &str = r#"
message Stamped { string sku = 1; }
message Order { string id = 1; }
service Keyed {
  rpc Stamp(Stamped) returns (Order) {
    option deprecated = true;
    option (ostrel.op) = {
      idempotency: { key_header: true }, timeout: "10s", wait_for_responder: "3s",
      retry: {
        max_attempts: 4, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
}
"#;

/// The `Stamp` op after a push: no longer deprecated, and every value of its policy different.
const STAMP_SECOND_REVISION: &str = r#"
message Stamped { string sku = 1; }
message Order { string id = 1; }
service Keyed {
  rpc Stamp(Stamped) returns (Order) {
    option (ostrel.op) = {
      idempotency: { key_header: true }, timeout: "40s", wait_for_responder: "7s",
      retry: {
        max_attempts: 2, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };
  }
}
"#;

/// A call of `Stamp` admitted under the first revision of its contract, and the Backend answering the next
/// request for its key by attaching it to that call, after the second revision became the latest.
async fn stamp_call_and_a_push() -> (Fixture, AdmittedCall) {
    call_and_a_push("Stamp", STAMP_FIRST_REVISION, STAMP_SECOND_REVISION).await
}

async fn call_and_a_push(
    name: &str,
    first_revision: &str,
    second_revision: &str,
) -> (Fixture, AdmittedCall) {
    let mut fixture = keyed_fixture_of(first_revision, name, stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();
    fixture
        .backend
        .store_revision(orders_revision(second_revision, 2));
    fixture.latest.sync(&fixture.backend).await.unwrap();
    (fixture, first)
}

/// The Backend answers the next admission by attaching it to the call `original` while it runs.
pub(super) fn script_attach_to_running(fixture: &Fixture, original: CallId) {
    script_admission(
        fixture,
        Admission::Attached {
            call_id: original,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );
}

#[tokio::test]
async fn a_duplicate_is_told_the_revision_and_the_policy_of_the_call_it_joined_not_the_current_ones()
 {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    assert_eq!(
        (
            first.revision,
            first.deprecated,
            first.effective_timeout,
            first.effective_max_attempts,
            first.effective_wait_for_responder,
        ),
        (1, true, Duration::from_secs(10), 4, Duration::from_secs(3)),
        "the call was admitted under the first revision"
    );

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (
            joined.attached,
            joined.call_id,
            joined.revision,
            joined.deprecated,
            joined.effective_timeout,
            joined.effective_max_attempts,
            joined.effective_wait_for_responder,
            joined.effective_attempt_timeout,
        ),
        (
            true,
            first.call_id,
            1,
            true,
            Duration::from_secs(10),
            4,
            Duration::from_secs(3),
            None,
        )
    );
}

#[tokio::test]
async fn a_new_call_after_a_push_is_still_told_the_current_revision_and_policy() {
    let (mut fixture, _first) = stamp_call_and_a_push().await;
    header_key(&mut fixture, "stamp-2");

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (
            admitted.attached,
            admitted.revision,
            admitted.deprecated,
            admitted.effective_timeout,
            admitted.effective_max_attempts,
            admitted.effective_wait_for_responder,
        ),
        (
            false,
            2,
            false,
            Duration::from_secs(40),
            2,
            Duration::from_secs(7)
        )
    );
}

#[tokio::test]
async fn the_deadline_of_a_duplicate_is_its_own_where_the_call_outlasts_it() {
    let (mut fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    fixture.request.options.timeout = Some(prost_types::Duration {
        seconds: 5,
        nanos: 0,
    });

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let own = Ts::try_from(joined.admitted_at.unix_micros() + 5_000_000).unwrap();
    assert!(
        own < first.deadline,
        "the call has more time than the duplicate asks"
    );
    assert_eq!(joined.deadline, own);
}

#[tokio::test]
async fn the_deadline_of_a_duplicate_is_never_later_than_the_deadline_of_the_call_it_joined() {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let own = Ts::try_from(joined.admitted_at.unix_micros() + 40_000_000).unwrap();
    assert!(
        own > first.deadline,
        "the current policy gives the duplicate more time"
    );
    assert_eq!(joined.deadline, first.deadline);
}

#[tokio::test]
async fn a_duplicate_of_a_call_that_has_ended_is_told_the_values_of_that_call_too() {
    let (fixture, first) = stamp_call_and_a_push().await;
    let mut record = fixture
        .backend
        .call(&first.call_id)
        .await
        .unwrap()
        .expect("the call was admitted");
    record.state = CallState::Completed;
    fixture.backend.set_record(first.call_id, record);
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first.call_id,
            record_state: DedupRecordState::Completed { cached: true },
            made: Made::New,
        },
    );

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (
            joined.attached,
            joined.revision,
            joined.deprecated,
            joined.effective_timeout,
            joined.effective_max_attempts,
            joined.effective_wait_for_responder,
            joined.deadline,
        ),
        (
            true,
            1,
            true,
            Duration::from_secs(10),
            4,
            Duration::from_secs(3),
            first.deadline,
        )
    );
}

#[tokio::test]
async fn a_duplicate_whose_call_the_backend_cannot_read_is_refused_ambiguous_and_the_key_still_names_the_call()
 {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    fixture.backend.fail(FailingMethod::Call, 1);

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendAmbiguous {
            call_id: first.call_id
        }
    );
}

#[tokio::test]
async fn a_duplicate_whose_call_the_backend_has_no_record_of_is_refused_contradicted() {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    fixture.backend.lose_record(first.call_id);

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendContradicted {
            call_id: first.call_id
        }
    );
}

#[tokio::test]
async fn a_duplicate_of_a_call_whose_revision_the_node_cannot_read_is_not_told_it_is_deprecated() {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    fixture.backend.forget_revision(
        &"acme.orders.v1".parse().unwrap(),
        RevisionNumber::try_from(1).unwrap(),
    );

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (joined.call_id, joined.revision, joined.deprecated),
        (first.call_id, 1, false)
    );
}

#[tokio::test]
async fn a_duplicate_of_a_call_whose_revision_the_backend_fails_to_read_joins_it_and_is_not_told_it_is_deprecated()
 {
    let (fixture, first) = stamp_call_and_a_push().await;
    script_attach_to_running(&fixture, first.call_id);
    fixture.backend.fail(FailingMethod::Revision, 1);

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (
            joined.attached,
            joined.call_id,
            joined.revision,
            joined.deprecated
        ),
        (true, first.call_id, 1, false)
    );
}

/// A keyed request, and the call `first` that holds its key: its record as `edit` leaves it, and the Backend
/// answering the request by attaching it to that call while it runs.
async fn joined_call_recorded_as(edit: impl FnOnce(&mut CallRecord)) -> (Fixture, CallId) {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original_call(&fixture).await;
    let mut record = fixture
        .backend
        .call(&first)
        .await
        .unwrap()
        .expect("the call has a record");
    edit(&mut record);
    fixture.backend.set_record(first, record);
    script_attach_to_running(&fixture, first);
    (fixture, first)
}

/// The duplicate has no call of its own, so its caller's `INTERNAL` is its only count in `ostrel_calls_total`, once,
/// beside its count attached in `ostrel_dedup_total`.
async fn refused_and_counted_internal_once_beside_attached(
    fixture: &Fixture,
    expected: AdmissionError,
) {
    let metrics = metrics_of(fixture);

    let refused = pipeline(fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await;

    assert_eq!(refused.unwrap_err(), expected);
    assert_eq!(
        refusals_of_op(&metrics, &fixture.request.op, "INTERNAL"),
        Some(1.0)
    );
    assert_eq!(
        dedup_results(fixture, &metrics),
        counted_once_as("attached")
    );
}

#[tokio::test]
async fn a_duplicate_whose_joined_call_the_backend_cannot_read_is_counted_internal_once() {
    let (fixture, first) = keyed_duplicate_fixture().await;
    script_attach_to_running(&fixture, first);
    fixture.backend.fail(FailingMethod::Call, 1);

    refused_and_counted_internal_once_beside_attached(
        &fixture,
        AdmissionError::BackendAmbiguous { call_id: first },
    )
    .await;
}

#[tokio::test]
async fn a_duplicate_whose_joined_call_has_no_record_is_counted_internal_once() {
    let (fixture, first) = keyed_duplicate_fixture().await;
    script_attach_to_running(&fixture, first);

    refused_and_counted_internal_once_beside_attached(
        &fixture,
        AdmissionError::BackendContradicted { call_id: first },
    )
    .await;
}

#[tokio::test]
async fn a_duplicate_whose_joined_call_holds_no_policy_is_refused_contradicted_and_counted_internal_once()
 {
    let (fixture, first) = joined_call_recorded_as(|record| record.init.policy = None).await;

    refused_and_counted_internal_once_beside_attached(
        &fixture,
        AdmissionError::BackendContradicted { call_id: first },
    )
    .await;
}

#[tokio::test]
async fn a_duplicate_whose_joined_call_holds_no_retry_rule_is_refused_contradicted() {
    let (fixture, first) = joined_call_recorded_as(|record| {
        record
            .init
            .policy
            .as_mut()
            .expect("a call admitted by a node holds its policy")
            .retry = None;
    })
    .await;

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendContradicted { call_id: first }
    );
}

#[tokio::test]
async fn a_duplicate_whose_joined_call_names_revision_zero_is_refused_contradicted() {
    let (fixture, first) = joined_call_recorded_as(|record| record.init.revision = 0).await;

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendContradicted { call_id: first }
    );
}

#[tokio::test]
async fn a_duplicate_of_a_broadcast_is_told_the_values_of_the_call_it_joined_not_the_current_ones()
{
    let (fixture, first) = call_and_a_push(
        "Announce",
        &ANNOUNCE_REVISION.replace("ANNOUNCE_OPTIONS", ANNOUNCE_FIRST_OPTIONS),
        &ANNOUNCE_REVISION.replace("ANNOUNCE_OPTIONS", ANNOUNCE_SECOND_OPTIONS),
    )
    .await;
    script_attach_to_running(&fixture, first.call_id);

    let joined = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        (
            first.revision,
            first.deprecated,
            first.effective_timeout,
            first.effective_max_attempts,
        ),
        (1, true, Duration::from_secs(10), 4),
        "the call was admitted under the first revision"
    );
    assert_eq!(
        (
            joined.attached,
            joined.call_id,
            joined.revision,
            joined.deprecated,
            joined.effective_timeout,
            joined.effective_max_attempts,
            joined.effective_wait_for_responder,
            joined.deadline,
        ),
        (
            true,
            first.call_id,
            1,
            true,
            Duration::from_secs(10),
            4,
            Duration::from_secs(3),
            first.deadline,
        )
    );
}

/// The `Announce` op, a Broadcast, as a revision of its contract: `ANNOUNCE_OPTIONS` stands for its options.
const ANNOUNCE_REVISION: &str = r"
message Stamped { string sku = 1; }
message Order { string id = 1; }
service Keyed {
  rpc Announce(Stamped) returns (Order) {
    ANNOUNCE_OPTIONS
  }
}
";

const ANNOUNCE_FIRST_OPTIONS: &str = r#"option deprecated = true;
    option (ostrel.op) = {
      dispatch: BROADCAST, idempotency: { key_header: true }, timeout: "10s", wait_for_responder: "3s",
      retry: {
        max_attempts: 4, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };"#;

const ANNOUNCE_SECOND_OPTIONS: &str = r#"option (ostrel.op) = {
      dispatch: BROADCAST, idempotency: { key_header: true }, timeout: "40s", wait_for_responder: "7s",
      retry: {
        max_attempts: 2, retry_on: [NO_RESPONDERS],
        backoff: { initial: "1s", multiplier: 2.0, max: "30s", jitter: NONE }
      }
    };"#;

#[tokio::test]
async fn a_call_the_backend_admitted_anew_is_not_an_attachment() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert!(!admitted.attached);
}

#[tokio::test]
async fn another_request_under_the_same_key_is_an_idempotency_conflict_naming_the_first_call() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original();
    script_admission(
        &fixture,
        Admission::Conflict {
            call_id: first,
            made: Made::New,
        },
    );
    fixture.backend.take_calls();

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::IdempotencyConflict { call_id: first }
    );
    nothing_else_was_done(&fixture);
}

/// A request for the op `SharedOpen`, whose keys are the cluster's, from `client_id` with the key `stamp-1`.
pub(super) async fn shared_request(client_id: &str) -> (Fixture, AdmissionRequest) {
    let mut fixture = keyed_fixture("SharedOpen", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let request = AdmissionRequest {
        client_token: Some(access_token(client_id, system_time(start()))),
        ..fixture.request.clone()
    };
    (fixture, request)
}

#[tokio::test]
async fn two_clients_of_one_scope_claim_the_same_key_and_the_second_attaches_to_the_first_call() {
    let (fixture, first_request) = shared_request("orders-app").await;
    let second_request = AdmissionRequest {
        client_token: Some(access_token("billing-app", system_time(start()))),
        ..first_request.clone()
    };
    let first = pipeline(&fixture).admit(first_request).await.unwrap();
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first.call_id,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );

    let second = pipeline(&fixture).admit(second_request).await.unwrap();

    assert!(!first.attached);
    assert!(second.attached);
    assert_eq!(second.call_id, first.call_id);
    let offered: Vec<NewCall> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Admit(call) = call {
                Some(call)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(offered.len(), 2, "both were offered to the Backend");
    let claims: Vec<_> = offered
        .iter()
        .map(|call| {
            call.dedup.as_ref().map(|spec| {
                (
                    spec.scope_hash,
                    spec.key_hash,
                    spec.request_hash,
                    call.record.client_id.clone(),
                )
            })
        })
        .collect();
    let scope = ostrel_backend::types::dedup_hash("shared");
    let key = ostrel_backend::types::dedup_hash("stamp-1");
    let hash = offered[0]
        .dedup
        .as_ref()
        .map(|spec| spec.request_hash)
        .unwrap();
    assert_eq!(
        claims,
        vec![
            Some((scope, key, hash, "orders-app".to_owned())),
            Some((scope, key, hash, "billing-app".to_owned())),
        ],
        "the two clients name one key in one scope for one request"
    );
}

#[tokio::test]
async fn a_second_client_of_the_scope_with_another_request_conflicts_and_is_told_the_first_call() {
    let (fixture, first_request) = shared_request("orders-app").await;
    let first = pipeline(&fixture)
        .admit(first_request.clone())
        .await
        .unwrap();
    let mut other = keyed_message("Stamped");
    other.set_field_by_name("sku", Value::String("B-2".to_owned()));
    let second_request = AdmissionRequest {
        client_token: Some(access_token("billing-app", system_time(start()))),
        payload: Some(prost::Message::encode_to_vec(&other)),
        ..first_request
    };
    script_admission(
        &fixture,
        Admission::Conflict {
            call_id: first.call_id,
            made: Made::New,
        },
    );

    let error = pipeline(&fixture).admit(second_request).await.unwrap_err();

    assert_eq!(
        error,
        AdmissionError::IdempotencyConflict {
            call_id: first.call_id
        }
    );
    let stored = fixture.backend.admitted();
    let hashes: Vec<_> = stored
        .iter()
        .filter_map(|(call, _)| call.dedup.as_ref().map(|spec| spec.request_hash))
        .collect();
    assert_eq!(hashes.len(), 1, "the conflicting call was not written");
}

/// The record of the call `first`, finished with `outcome`, as the Backend keeps it.
async fn finished_call(fixture: &Fixture, first: CallId, outcome: Outcome) {
    let stored = pipeline(fixture)
        .admit(AdmissionRequest {
            options: CallOptions::default(),
            ..fixture.request.clone()
        })
        .await
        .unwrap();
    let mut record = fixture
        .backend
        .call(&stored.call_id)
        .await
        .unwrap()
        .expect("the call has a record");
    record.state = CallState::Completed;
    record.outcome = Some(outcome);
    fixture.backend.set_record(first, record);
}

#[tokio::test]
async fn a_duplicate_of_a_completed_call_whose_result_was_not_cached_is_result_expired() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original();
    finished_call(
        &fixture,
        first,
        Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            call_id: first.to_string(),
            ..Outcome::default()
        },
    )
    .await;
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: false },
            made: Made::New,
        },
    );
    fixture.backend.take_calls();

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::ResultExpired {
            call_id: first,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 1,
        }
    );
    nothing_else_was_done(&fixture);
}

#[tokio::test]
async fn a_result_that_was_not_cached_of_a_call_with_no_record_is_a_backend_contradiction() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original();
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: false },
            made: Made::New,
        },
    );

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendContradicted { call_id: first }
    );
}

#[tokio::test]
async fn a_result_that_was_not_cached_of_a_call_the_backend_cannot_read_is_ambiguous_and_names_it()
{
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original();
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: false },
            made: Made::New,
        },
    );
    fixture.backend.fail(FailingMethod::Call, 1);

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(error, AdmissionError::BackendAmbiguous { call_id: first });
}

#[tokio::test]
async fn a_result_that_was_not_cached_of_a_call_that_has_no_outcome_is_a_backend_contradiction() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let first = original();
    fixture
        .backend
        .set_members(&op(&keyed_op("Stamp")), vec![group("eu", 2, 4)]);
    let stored = pipeline(&fixture)
        .admit(AdmissionRequest {
            options: CallOptions::default(),
            ..fixture.request.clone()
        })
        .await
        .unwrap();
    let record = fixture
        .backend
        .call(&stored.call_id)
        .await
        .unwrap()
        .expect("the call has a record");
    assert_eq!(record.outcome, None);
    fixture.backend.set_record(first, record);
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: false },
            made: Made::New,
        },
    );

    let error = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap_err();

    assert_eq!(
        error,
        AdmissionError::BackendContradicted { call_id: first }
    );
}

#[tokio::test]
async fn a_call_of_an_at_least_once_header_op_that_sends_no_key_is_rejected_as_invalid() {
    let fixture = keyed_fixture("Durable", stamped()).await;
    fixture.backend.take_calls();

    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::InvalidArgument.into(),
            detail: "an AT_LEAST_ONCE op needs the idempotency key in the header of the call"
                .to_owned(),
            ..Outcome::default()
        }
    );
    assert!(
        fixture.backend.admitted().is_empty(),
        "no call is written for a rejected one"
    );
}

#[tokio::test]
async fn a_call_of_an_at_least_once_header_op_that_sends_a_key_is_admitted_with_it() {
    let mut fixture = keyed_fixture("Durable", stamped()).await;
    header_key(&mut fixture, "durable-1");
    fixture
        .backend
        .set_members(&op(&keyed_op("Durable")), vec![group("eu", 2, 4)]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&fixture).record.idempotency_key, "durable-1");
    assert_eq!(
        fixture.backend.state_of(&admitted.call_id),
        Some(CallState::Queued)
    );
}

fn pipeline_with<'a>(fixture: &'a Fixture, quotas: &[QuotaConfig]) -> AdmissionPipeline<'a> {
    AdmissionPipeline::new(
        &fixture.backend,
        &fixture.latest,
        &fixture.clock,
        &CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        )
        .with_user_auth(Arc::clone(&fixture.user_auth)),
        &fixture.cel,
        &config().metadata,
        &housekeeping(),
        quotas,
        fixture.request.node_id,
    )
}

fn cluster_quota(
    name: &str,
    kind: QuotaKind,
    key: &str,
    mode: QuotaMode,
    limit: u32,
) -> QuotaConfig {
    QuotaConfig {
        name: name.to_owned(),
        ops: vec!["acme.orders.v1.Orders/Create".parse().unwrap()],
        kind,
        key: CelExpression::new(key),
        rate_per_second: (kind == QuotaKind::Rate).then_some(10.0),
        burst: (kind == QuotaKind::Rate).then_some(limit),
        max_in_flight: (kind == QuotaKind::Concurrency).then_some(limit),
        mode,
    }
}

fn sent_quotas(fixture: &Fixture) -> Vec<Vec<ostrel_backend::types::QuotaCheck>> {
    fixture
        .backend
        .admitted()
        .into_iter()
        .map(|(call, _admitted_at)| call.quotas)
        .collect()
}

#[tokio::test]
async fn an_op_with_quotas_is_served_and_its_quotas_go_to_the_backend_keyed_by_the_call() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Metered".to_owned();

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        sent_quotas(&fixture),
        vec![vec![
            ostrel_backend::types::QuotaCheck::Rate {
                name: "per-sku".to_owned(),
                key_hash: ostrel_backend::types::quota_key_hash(
                    "o29:acme.orders.v1.Orders/Metered7:per-sku",
                    "A-1"
                ),
                rate_per_second: 2.0,
                burst: 2,
            },
            ostrel_backend::types::QuotaCheck::Concurrency {
                name: "per-client".to_owned(),
                key_hash: ostrel_backend::types::quota_key_hash(
                    "o29:acme.orders.v1.Orders/Metered10:per-client",
                    "orders-app"
                ),
                max_in_flight: 3,
            },
        ]]
    );
}

#[tokio::test]
async fn two_ops_with_an_own_quota_of_one_name_are_counted_apart_and_sent_with_their_own_limits() {
    let mut fixture = fixture().await;
    for op in ["Metered", "MeteredAlike"] {
        fixture.request.op = format!("acme.orders.v1.Orders/{op}");
        pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .unwrap();
    }

    let sent = sent_quotas(&fixture);

    let per_sku = |checks: &[ostrel_backend::types::QuotaCheck]| {
        let ostrel_backend::types::QuotaCheck::Rate {
            key_hash,
            rate_per_second,
            burst,
            ..
        } = &checks[0]
        else {
            panic!("the first quota is a rate: {:?}", checks[0]);
        };
        (*key_hash, *rate_per_second, *burst)
    };
    let (metered, alike) = (per_sku(&sent[0]), per_sku(&sent[1]));
    assert_eq!(
        ((metered.1, metered.2), (alike.1, alike.2)),
        ((2.0, 2), (50.0, 5))
    );
    assert_ne!(metered.0, alike.0, "one counter for two limits");
}

#[tokio::test]
async fn the_quotas_of_the_cluster_precede_those_of_the_op_and_a_cluster_quota_of_other_ops_is_not_sent()
 {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Metered".to_owned();
    let mut cluster = cluster_quota(
        "cluster-rate",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Exact,
        7,
    );
    cluster.ops = vec!["acme.orders.v1.Orders/Metered".parse().unwrap()];
    let mut elsewhere = cluster_quota(
        "elsewhere",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Exact,
        7,
    );
    elsewhere.ops = vec!["acme.billing.*".parse().unwrap()];

    pipeline_with(&fixture, &[elsewhere, cluster])
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let names: Vec<String> = sent_quotas(&fixture)[0]
        .iter()
        .map(|check| check.name().to_owned())
        .collect();
    assert_eq!(names, ["cluster-rate", "per-sku", "per-client"]);
}

#[tokio::test]
async fn a_quota_whose_key_is_empty_for_the_call_is_not_sent() {
    let fixture = fixture().await;
    let quotas = [
        cluster_quota("blank", QuotaKind::Rate, "\"\"", QuotaMode::Exact, 5),
        cluster_quota(
            "per-client",
            QuotaKind::Concurrency,
            "client.id",
            QuotaMode::Exact,
            5,
        ),
    ];

    pipeline_with(&fixture, &quotas)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let names: Vec<String> = sent_quotas(&fixture)[0]
        .iter()
        .map(|check| check.name().to_owned())
        .collect();
    assert_eq!(names, ["per-client"]);
}

#[tokio::test]
async fn a_throttled_call_ends_throttled_naming_the_quota_the_backend_named_and_nothing_is_dispatched()
 {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([crate::test_backend::AdmitReply::Answer(
            Admission::Throttled {
                quota: "per-client".to_owned(),
                retry_after: Duration::from_millis(1500),
            },
        )]);
    let quotas = [cluster_quota(
        "per-client",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Exact,
        1,
    )];

    let outcome = pipeline_with(&fixture, &quotas)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            detail: "the quota per-client is used up".to_owned(),
            retry_after: Some(prost_types::Duration {
                seconds: 1,
                nanos: 500_000_000
            }),
            quota_limit: Some(Box::new(QuotaLimit {
                quota: "per-client".to_owned(),
                limit: 1,
                window: Some(prost_types::Duration {
                    seconds: 0,
                    nanos: 100_000_000
                }),
            })),
            ..Outcome::default()
        }
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Members { .. } | FakeCall::Dispatch { .. })),
        "a throttled call is dispatched nowhere"
    );
}

#[tokio::test]
async fn a_local_quota_is_enforced_by_the_node_before_the_backend_and_is_not_sent_to_it() {
    let fixture = fixture().await;
    let quotas = [cluster_quota(
        "local-rate",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Local,
        2,
    )];
    let pipeline = pipeline_with(&fixture, &quotas);

    let first = pipeline.admit(fixture.request.clone()).await;
    let second = pipeline.admit(fixture.request.clone()).await;
    let third = pipeline
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert!(first.is_ok() && second.is_ok());
    assert_eq!(
        third,
        Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            detail: "the quota local-rate is used up".to_owned(),
            retry_after: Some(prost_types::Duration {
                seconds: 0,
                nanos: 100_000_000
            }),
            quota_limit: Some(Box::new(QuotaLimit {
                quota: "local-rate".to_owned(),
                limit: 2,
                window: Some(prost_types::Duration {
                    seconds: 0,
                    nanos: 200_000_000
                }),
            })),
            ..Outcome::default()
        }
    );
    assert_eq!(
        admit_calls(&fixture),
        2,
        "the third never reached the Backend"
    );
    assert_eq!(sent_quotas(&fixture), vec![Vec::new(), Vec::new()]);
}

#[tokio::test]
async fn an_op_that_sets_a_local_quota_of_its_own_is_limited_by_the_node() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/MeteredLocally".to_owned();
    let pipeline = pipeline(&fixture);

    let first = pipeline.admit(fixture.request.clone()).await;
    let second = pipeline
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome().code())
        .unwrap_err();

    assert!(first.is_ok());
    assert_eq!(second, OutcomeCode::Throttled);
}

#[tokio::test(start_paused = true)]
async fn a_local_throttle_of_an_op_that_retries_it_is_waited_out_for_exactly_its_retry_after() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    let mut quota = cluster_quota(
        "local-rate",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Local,
        1,
    );
    quota.ops = vec!["acme.orders.v1.Orders/Persistent".parse().unwrap()];
    quota.rate_per_second = Some(1.0);
    let pipeline = pipeline_with(&fixture, &[quota]);
    pipeline.admit(fixture.request.clone()).await.unwrap();
    fixture.backend.take_calls();
    let started = fixture.local.now();

    let admitted = pipeline.admit(fixture.request.clone()).await;

    admitted.unwrap();
    assert_eq!(spent_since(&fixture, started), Duration::from_secs(1));
    assert_eq!(
        admit_calls(&fixture),
        1,
        "only the retry reached the Backend"
    );
}

#[tokio::test(start_paused = true)]
async fn a_local_share_the_node_cannot_enforce_ends_the_call_policy_invalid_and_is_never_retried() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    for _node in 0..1000 {
        fixture
            .backend
            .node_heartbeat(
                &ostrel_backend::types::NodeInfo {
                    node_id: ostrel_values::NodeId::generate(),
                    version: "test".to_owned(),
                    started_at: fixture.clock.backend_now().unwrap(),
                    counts: None,
                    lease_ends_at: None,
                },
                Duration::from_hours(1),
            )
            .await
            .unwrap();
    }
    let mut quota = cluster_quota(
        "local-rate",
        QuotaKind::Rate,
        "client.id",
        QuotaMode::Local,
        1,
    );
    quota.ops = vec!["acme.orders.v1.Orders/Persistent".parse().unwrap()];
    quota.rate_per_second = Some(0.00002);
    fixture.backend.take_calls();

    let outcome = pipeline_with(&fixture, &[quota])
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::PolicyInvalid,
            "the share of quota `local-rate` cannot be enforced: a burst at this rate spans more than a year"
        )
    );
    assert_eq!(admit_calls(&fixture), 0);
}

#[tokio::test]
async fn a_quota_key_that_cannot_be_computed_rejects_the_call_before_the_backend_sees_it() {
    let fixture = fixture().await;
    let quotas = [cluster_quota(
        "per-team",
        QuotaKind::Rate,
        "client.labels['team']",
        QuotaMode::Exact,
        1,
    )];

    let outcome = pipeline_with(&fixture, &quotas)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "a quota's key could not be computed for the call"
        )
    );
    assert_eq!(admit_calls(&fixture), 0);
}

#[tokio::test]
async fn a_quota_the_cluster_and_the_op_both_name_makes_the_policy_invalid_and_writes_nothing() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Metered".to_owned();
    let mut clash = cluster_quota("per-sku", QuotaKind::Rate, "client.id", QuotaMode::Exact, 1);
    clash.ops = vec!["acme.orders.v1.Orders/Metered".parse().unwrap()];

    let outcome = pipeline_with(&fixture, &[clash])
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();

    assert_eq!(
        outcome,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::PolicyInvalid,
            "quota `per-sku` is named twice for one call"
        )
    );
    assert_eq!(admit_calls(&fixture), 0);
}

#[tokio::test]
async fn a_call_refused_before_its_quotas_are_checked_takes_no_local_rate_and_sends_no_quota() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Create".to_owned();
    let quotas = [
        cluster_quota(
            "local-rate",
            QuotaKind::Rate,
            "client.id",
            QuotaMode::Local,
            1,
        ),
        cluster_quota(
            "exact-rate",
            QuotaKind::Rate,
            "client.id",
            QuotaMode::Exact,
            5,
        ),
    ];
    let pipeline = pipeline_with(&fixture, &quotas);
    let valid = fixture.request.clone();
    let without_payload = AdmissionRequest {
        payload: None,
        payload_form: PayloadForm::Protobuf,
        ..valid.clone()
    };
    fixture.backend.take_calls();

    let refused = pipeline.admit(without_payload).await;
    let refused_calls = fixture.backend.take_calls();
    let admitted = pipeline.admit(valid).await;

    assert_eq!(
        refused.map_err(|error| error.outcome()).unwrap_err(),
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the call has no request payload"
        )
    );
    assert!(
        !refused_calls
            .iter()
            .any(|call| matches!(call, FakeCall::Admit(_))),
        "no quota was sent for a call that never reached them"
    );
    assert!(
        admitted.is_ok(),
        "the local burst of one was not spent by the refused call: {admitted:?}"
    );
}

#[tokio::test]
async fn a_keyed_call_the_backend_attaches_to_another_sent_its_exact_rate_and_holds_no_local_slot()
{
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    let on_stamp = |mut quota: QuotaConfig| {
        quota.ops = vec![keyed_op("Stamp").parse().unwrap()];
        quota
    };
    let quotas = [
        on_stamp(cluster_quota(
            "per-tenant",
            QuotaKind::Rate,
            "client.id",
            QuotaMode::Exact,
            5,
        )),
        on_stamp(cluster_quota(
            "per-client",
            QuotaKind::Concurrency,
            "client.id",
            QuotaMode::Local,
            1,
        )),
    ];
    let held = original_call(&fixture).await;
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: held,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );
    fixture.backend.take_calls();
    let pipeline = pipeline_with(&fixture, &quotas);

    let attached = pipeline.admit(fixture.request.clone()).await.unwrap();
    let next = pipeline.admit(fixture.request.clone()).await.unwrap();

    assert_eq!((attached.attached, next.attached), (true, false));
    let calls = fixture.backend.take_calls();
    let read: Vec<_> = calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::Call { call_id } = call {
                Some(*call_id)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        read,
        vec![held],
        "the attach read the call it joined and nothing else, and held no slot, so the next call found the \
         quota below its limit"
    );
    let sent: Vec<_> = calls
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Admit(sent) = call {
                Some(sent.quotas)
            } else {
                None
            }
        })
        .collect();
    let rate = ostrel_backend::types::QuotaCheck::Rate {
        name: "per-tenant".to_owned(),
        key_hash: ostrel_backend::types::quota_key_hash("c10:per-tenant", "orders-app"),
        rate_per_second: 10.0,
        burst: 5,
    };
    assert_eq!(sent, vec![vec![rate.clone()], vec![rate]]);
}

const BOUNDED: &str = "acme.orders.v1.Orders/Bounded";
const BOUNDED_THROTTLED: &str = "acme.orders.v1.Orders/BoundedThrottled";

fn throttled_outcome(retry_after: Duration) -> Outcome {
    Outcome {
        code: OutcomeCode::Throttled.into(),
        executed: Executed::No.into(),
        detail: "the quota per-tenant is used up".to_owned(),
        retry_after: Some(prost_types::Duration {
            seconds: i64::try_from(retry_after.as_secs()).unwrap(),
            nanos: i32::try_from(retry_after.subsec_nanos()).unwrap(),
        }),
        ..Outcome::default()
    }
}

/// Admits the fixture's call with the Backend answering every try as scripted, and answers what became of the
/// call, the Backend tries it took and how long it took.
async fn admission_that_ends(
    mut fixture: Fixture,
    op: &str,
    max_attempts: Option<u32>,
    timeout: Option<Duration>,
    replies: Vec<crate::test_backend::AdmitReply>,
) -> (Outcome, usize, Duration) {
    fixture.request.op = op.to_owned();
    fixture.request.options.max_attempts = max_attempts;
    fixture.request.options.timeout = timeout.map(|timeout| prost_types::Duration {
        seconds: i64::try_from(timeout.as_secs()).unwrap(),
        nanos: i32::try_from(timeout.subsec_nanos()).unwrap(),
    });
    fixture.backend.script_admits(replies);
    let started = fixture.local.now();
    let outcome = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap_err();
    (
        outcome,
        admit_calls(&fixture),
        spent_since(&fixture, started),
    )
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_allows_one_attempt_is_told_throttled_at_once_by_an_op_that_retries_it() {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED,
        Some(1),
        None,
        vec![throttle(Duration::ZERO); 5],
    )
    .await;

    assert_eq!(outcome, throttled_outcome(Duration::ZERO));
    assert_eq!((tries, waited), (1, Duration::ZERO));
}

#[tokio::test(start_paused = true)]
async fn an_op_that_allows_three_attempts_is_tried_three_times_with_its_own_backoff_and_ends_throttled()
 {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED_THROTTLED,
        None,
        None,
        vec![throttle(Duration::ZERO); 5],
    )
    .await;

    assert_eq!(outcome, throttled_outcome(Duration::ZERO));
    assert_eq!(
        (tries, waited),
        (3, Duration::from_secs(3)),
        "a second of backoff before the second try and two before the third"
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_allows_two_attempts_is_tried_twice() {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED_THROTTLED,
        Some(2),
        None,
        vec![throttle(Duration::ZERO); 5],
    )
    .await;

    assert_eq!(outcome, throttled_outcome(Duration::ZERO));
    assert_eq!((tries, waited), (2, Duration::from_secs(1)));
}

#[tokio::test(start_paused = true)]
async fn a_caller_cannot_allow_more_attempts_than_the_op_does() {
    let (_outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED_THROTTLED,
        Some(9),
        None,
        vec![throttle(Duration::ZERO); 9],
    )
    .await;

    assert_eq!((tries, waited), (3, Duration::from_secs(3)));
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_longer_than_the_backoff_is_waited_out() {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED_THROTTLED,
        Some(2),
        None,
        vec![throttle(Duration::from_secs(5)); 5],
    )
    .await;

    assert_eq!(outcome, throttled_outcome(Duration::from_secs(5)));
    assert_eq!((tries, waited), (2, Duration::from_secs(5)));
}

#[tokio::test(start_paused = true)]
async fn a_retry_that_could_not_finish_before_the_deadline_is_not_made() {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED_THROTTLED,
        None,
        Some(Duration::from_secs(10)),
        vec![throttle(Duration::from_millis(9_500)); 5],
    )
    .await;

    assert_eq!(outcome, throttled_outcome(Duration::from_millis(9_500)));
    assert_eq!(
        (tries, waited),
        (1, Duration::ZERO),
        "a tenth of the timeout must be left after the wait, and half a second is not"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unavailable_backend_is_tried_as_many_times_as_the_call_has_attempts_and_ends_unavailable()
 {
    let (outcome, tries, waited) = admission_that_ends(
        fixture().await,
        BOUNDED,
        None,
        None,
        vec![crate::test_backend::AdmitReply::NotExecuted; 6],
    )
    .await;

    assert_eq!(
        outcome,
        Outcome {
            code: OutcomeCode::Unavailable.into(),
            executed: Executed::No.into(),
            detail: "the backend is unavailable".to_owned(),
            ..Outcome::default()
        }
    );
    assert_eq!((tries, waited), (3, Duration::from_secs(3)));
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_allows_one_attempt_is_told_unavailable_after_the_tries_a_backend_call_gets()
{
    let (outcome, tries, _waited) = admission_that_ends(
        fixture().await,
        BOUNDED,
        Some(1),
        None,
        vec![crate::test_backend::AdmitReply::NotExecuted; 6],
    )
    .await;

    assert_eq!(outcome.code, i32::from(OutcomeCode::Unavailable));
    assert_eq!(
        tries, 3,
        "the three tries every Backend call gets are not retries of the call"
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_admitted_after_a_throttle_keeps_every_attempt_the_caller_allowed() {
    let mut fixture = fixture().await;
    fixture.request.op = BOUNDED_THROTTLED.to_owned();
    fixture.request.options.max_attempts = Some(2);
    fixture.backend.script_admits([throttle(Duration::ZERO)]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .unwrap();

    assert_eq!(admitted.effective_max_attempts, 2);
    let sent: Vec<NewCall> = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Admit(sent) = call {
                Some(sent)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(sent.len(), 2, "one throttled try and the admitted one");
    for call in &sent {
        assert_eq!(
            call.record
                .policy
                .as_ref()
                .and_then(|policy| policy.retry.as_ref())
                .map(|retry| retry.max_attempts),
            Some(2),
            "the record the Backend counts retries against is not reduced by the tries of the admission"
        );
    }
}

#[tokio::test]
async fn a_call_the_pipeline_makes_wait_gets_a_waiter_and_the_lease_of_its_place() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Patient".to_owned();
    fixture
        .backend
        .set_members(&op(fixture.request.op.as_str()), Vec::new());
    let waiters = Waiters::new(4);

    let admitted = pipeline(&fixture)
        .holding_waiters(&waiters)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let due = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(admitted.call_id))
        .expect("a waiting call has a Wait entry")
        .1;
    let now = Ts::try_from(fixture.backend.now_micros()).unwrap();
    let lease = housekeeping().wait_recheck_interval.as_duration() * 2;
    assert_eq!(
        (waiters.len(), due),
        (
            1,
            Ts::try_from(now.unix_micros() + i64::try_from(lease.as_micros()).unwrap()).unwrap()
        ),
        "the pipeline hands its waiters to the dispatcher, which holds the call and leases its entry"
    );
}

#[tokio::test]
async fn a_pipeline_without_waiters_leaves_the_wait_to_the_reaper() {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Patient".to_owned();
    fixture
        .backend
        .set_members(&op(fixture.request.op.as_str()), Vec::new());

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let due = fixture
        .backend
        .expiry_entry(ExpiryKind::Wait, &ExpirySubject::Call(admitted.call_id))
        .expect("a waiting call has a Wait entry")
        .1;
    let now = Ts::try_from(fixture.backend.now_micros()).unwrap();
    let interval = housekeeping().wait_recheck_interval.as_duration();
    assert_eq!(
        due,
        Ts::try_from(now.unix_micros() + i64::try_from(interval.as_micros()).unwrap()).unwrap()
    );
}

async fn keyed_admission_answered(answer: Option<Admission>) -> (Fixture, Arc<Metrics>) {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    if let Some(answer) = answer {
        script_admission(&fixture, answer);
    }
    let metrics = metrics_of(&fixture);
    let _answered = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await;
    (fixture, metrics)
}

fn dedup_results(fixture: &Fixture, metrics: &Metrics) -> Vec<(&'static str, Option<f64>)> {
    ["new", "attached", "conflict", "cached", "expired"]
        .into_iter()
        .map(|result| {
            (
                result,
                series(
                    &metrics.render(),
                    "ostrel_dedup_total",
                    &[("op", &fixture.request.op), ("result", result)],
                ),
            )
        })
        .collect()
}

fn counted_once_as(result: &str) -> Vec<(&'static str, Option<f64>)> {
    ["new", "attached", "conflict", "cached", "expired"]
        .into_iter()
        .map(|each| (each, (each == result).then_some(1.0)))
        .collect()
}

#[tokio::test]
async fn a_call_that_claims_a_key_and_creates_its_record_is_counted_new() {
    let (fixture, metrics) = keyed_admission_answered(None).await;

    assert_eq!(dedup_results(&fixture, &metrics), counted_once_as("new"));
}

#[tokio::test]
async fn a_call_that_claims_no_key_is_counted_by_no_dedup_result() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(series(&metrics.render(), "ostrel_dedup_total", &[]), None);
}

#[tokio::test]
async fn a_duplicate_of_a_call_in_flight_is_counted_attached_and_of_a_kept_result_cached() {
    for (state, result) in [
        (DedupRecordState::InFlight, "attached"),
        (DedupRecordState::Completed { cached: true }, "cached"),
    ] {
        let (fixture, metrics) = keyed_admission_answered(Some(Admission::Attached {
            call_id: original(),
            record_state: state,
            made: Made::New,
        }))
        .await;

        assert_eq!(
            dedup_results(&fixture, &metrics),
            counted_once_as(result),
            "{state:?}"
        );
    }
}

#[tokio::test]
async fn a_duplicate_whose_kept_result_is_gone_is_counted_expired() {
    let (fixture, metrics) = keyed_admission_answered(Some(Admission::Attached {
        call_id: original(),
        record_state: DedupRecordState::Completed { cached: false },
        made: Made::New,
    }))
    .await;

    assert_eq!(
        dedup_results(&fixture, &metrics),
        counted_once_as("expired")
    );
}

/// A keyed request, and the call that holds its key as `first`.
async fn keyed_duplicate_fixture() -> (Fixture, CallId) {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    (fixture, original())
}

/// The Backend answers the request with a duplicate of `first` whose kept result is gone.
fn answer_kept_result_gone(fixture: &Fixture, first: CallId) {
    script_admission(
        fixture,
        Admission::Attached {
            call_id: first,
            record_state: DedupRecordState::Completed { cached: false },
            made: Made::New,
        },
    );
}

/// The duplicate has no call of its own, so its caller's `INTERNAL` is its only count in `ostrel_calls_total`, once,
/// beside its count in `ostrel_dedup_total`.
async fn counted_internal_once_beside_expired(fixture: &Fixture) {
    let metrics = metrics_of(fixture);
    let refused = pipeline(fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await;
    assert!(refused.is_err(), "the duplicate is refused: {refused:?}");

    assert_eq!(
        refusals_of_op(&metrics, &fixture.request.op, "INTERNAL"),
        Some(1.0)
    );
    assert_eq!(dedup_results(fixture, &metrics), counted_once_as("expired"));
}

#[tokio::test]
async fn a_duplicate_whose_kept_result_is_gone_and_whose_call_the_backend_cannot_read_is_counted_internal()
 {
    let (fixture, first) = keyed_duplicate_fixture().await;
    answer_kept_result_gone(&fixture, first);
    fixture.backend.fail(FailingMethod::Call, 1);

    counted_internal_once_beside_expired(&fixture).await;
}

#[tokio::test]
async fn a_duplicate_whose_kept_result_is_gone_and_whose_call_has_no_record_is_counted_internal() {
    let (fixture, first) = keyed_duplicate_fixture().await;
    answer_kept_result_gone(&fixture, first);

    counted_internal_once_beside_expired(&fixture).await;
}

#[tokio::test]
async fn a_duplicate_whose_kept_result_is_gone_and_whose_call_has_no_outcome_is_counted_internal() {
    let (fixture, first) = keyed_duplicate_fixture().await;
    fixture
        .backend
        .set_members(&op(&keyed_op("Stamp")), vec![group("eu", 2, 4)]);
    let stored = pipeline(&fixture)
        .admit(AdmissionRequest {
            options: CallOptions::default(),
            ..fixture.request.clone()
        })
        .await
        .unwrap();
    let record = fixture
        .backend
        .call(&stored.call_id)
        .await
        .unwrap()
        .expect("the call has a record");
    assert_eq!(record.outcome, None);
    fixture.backend.set_record(first, record);
    answer_kept_result_gone(&fixture, first);

    counted_internal_once_beside_expired(&fixture).await;
}

#[tokio::test]
async fn a_key_held_for_another_request_is_counted_conflict_once_whether_or_not_the_answer_is_a_replay()
 {
    for made in [Made::New, Made::Replay] {
        let (fixture, metrics) = keyed_admission_answered(Some(Admission::Conflict {
            call_id: original(),
            made,
        }))
        .await;

        assert_eq!(
            dedup_results(&fixture, &metrics),
            counted_once_as("conflict"),
            "{made:?}"
        );
    }
}

#[tokio::test]
async fn an_admission_the_backend_throttled_claims_no_record_and_is_counted_by_no_dedup_result() {
    let mut fixture = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut fixture, "stamp-1");
    fixture
        .backend
        .script_admits([throttle(Duration::from_secs(1))]);
    let metrics = metrics_of(&fixture);

    let refused = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await;

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(series(&metrics.render(), "ostrel_dedup_total", &[]), None);
}

fn throttled_by(quota: &str) -> crate::test_backend::AdmitReply {
    crate::test_backend::AdmitReply::Answer(Admission::Throttled {
        quota: quota.to_owned(),
        retry_after: Duration::ZERO,
    })
}

fn throttles(metrics: &Metrics, op: &str, quota: &str) -> Option<f64> {
    series(
        &metrics.render(),
        "ostrel_throttled_total",
        &[("op", op), ("quota", quota)],
    )
}

#[tokio::test]
async fn a_throttled_admission_is_counted_under_the_quota_that_refused_it() {
    let fixture = fixture().await;
    fixture
        .backend
        .script_admits([throttle(Duration::from_secs(1))]);

    let metrics = refused_with(&fixture).await;

    assert_eq!(throttles(&metrics, CREATE, "per-tenant"), Some(1.0));
    assert_eq!(
        series(&metrics.render(), "ostrel_throttled_total", &[]),
        Some(1.0)
    );
}

#[tokio::test(start_paused = true)]
async fn every_try_a_quota_refuses_is_counted_under_its_own_quota_though_the_call_is_admitted_in_the_end()
 {
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/Persistent".to_owned();
    fixture.backend.script_admits([
        throttled_by("per-tenant"),
        throttled_by("per-client"),
        throttled_by("per-tenant"),
    ]);
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    let op = "acme.orders.v1.Orders/Persistent";
    assert_eq!(throttles(&metrics, op, "per-tenant"), Some(2.0));
    assert_eq!(throttles(&metrics, op, "per-client"), Some(1.0));
    assert_eq!(
        series(&metrics.render(), "ostrel_calls_total", &[]),
        None,
        "the call was admitted: a throttle that was retried is no refusal"
    );
}

#[tokio::test]
async fn an_admission_no_quota_refused_counts_no_throttle() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        series(&metrics.render(), "ostrel_throttled_total", &[]),
        None
    );
}

#[tokio::test]
async fn each_admission_gives_its_call_the_next_span_id_the_nodes_draw_answers() {
    let fixture = fixture().await;
    let next = std::sync::atomic::AtomicU64::new(40);
    let draw = SpanIdDraw {
        below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    };
    let admitting = pipeline(&fixture).drawing_span_ids_by(draw);

    let first = admitting.admit(fixture.request.clone()).await.unwrap();
    let second = admitting.admit(fixture.request.clone()).await.unwrap();

    let span_of = |call_id| {
        fixture
            .backend
            .admitted_call(&call_id)
            .map(|call| call.span_id)
    };
    assert_eq!(
        span_of(first.call_id),
        Some(SpanId::try_from(41_u64.to_be_bytes()).unwrap())
    );
    assert_eq!(
        span_of(second.call_id),
        Some(SpanId::try_from(42_u64.to_be_bytes()).unwrap())
    );
}

const STREAMING_CONTRACT: &str = r"
message Req { string id = 1; }
message Res { string id = 1; }
service Streams {
  rpc Watch(Req) returns (stream Res);
  rpc Upload(stream Req) returns (Res);
  rpc Chat(stream Req) returns (stream Res);
  rpc Create(Req) returns (Res);
}
";

/// A request for the op `name` of the streaming contract, from a caller that lists, or not, the `streams`
/// capability.
async fn streaming_fixture(name: &str, streams: StreamsCapability) -> Fixture {
    let mut fixture = keyed_fixture_of(STREAMING_CONTRACT, "Create", Vec::new()).await;
    fixture.request.op = format!("acme.orders.v1.Streams/{name}");
    fixture.request.streams = streams;
    fixture
}

async fn refusal_of(fixture: &Fixture) -> Outcome {
    pipeline(fixture)
        .admit(fixture.request.clone())
        .await
        .map_err(|error| error.outcome())
        .expect_err("the call is refused")
}

#[tokio::test]
async fn a_caller_that_does_not_list_streams_is_refused_every_streaming_exchange_pattern() {
    for (name, pattern) in [
        ("Watch", "REQUEST_STREAM"),
        ("Upload", "STREAM_REQUEST"),
        ("Chat", "CHANNEL"),
    ] {
        let fixture = streaming_fixture(name, StreamsCapability::NotListed).await;

        assert_eq!(
            refusal_of(&fixture).await,
            rejected(
                OutcomeCode::Rejected,
                RejectReason::Unsupported,
                &format!(
                    "the {pattern} exchange pattern needs the caller to list the streams capability"
                ),
            ),
            "op {name}"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "op {name}");
    }
}

#[tokio::test]
async fn an_http_listener_refuses_every_exchange_pattern_that_takes_items_from_its_caller() {
    for (name, pattern) in [("Upload", "STREAM_REQUEST"), ("Chat", "CHANNEL")] {
        let mut fixture = streaming_fixture(name, StreamsCapability::Listed).await;
        fixture.request.listener = listener("internal-http");

        assert_eq!(
            refusal_of(&fixture).await,
            Outcome {
                detail_code: "PATTERN_UNSUPPORTED".to_owned(),
                ..rejected(
                    OutcomeCode::Rejected,
                    RejectReason::Unsupported,
                    &format!(
                        "the listener cannot carry the {pattern} exchange pattern with UNICAST dispatch"
                    ),
                )
            },
            "op {name}"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "op {name}");
    }
}

#[tokio::test]
async fn a_caller_that_does_not_list_streams_is_told_an_unknown_op_before_anything_of_streams() {
    let mut fixture = streaming_fixture("Watch", StreamsCapability::NotListed).await;
    fixture.request.op = "acme.orders.v1.Streams/Missing".to_owned();

    assert_eq!(
        refusal_of(&fixture).await,
        rejected(OutcomeCode::Rejected, RejectReason::NotFound, "unknown op")
    );
}

#[tokio::test]
async fn a_unary_call_is_admitted_whatever_the_caller_lists() {
    for streams in [StreamsCapability::NotListed, StreamsCapability::Listed] {
        let mut fixture = fixture().await;
        fixture.request.streams = streams;

        let admitted = pipeline(&fixture).admit(fixture.request.clone()).await;

        assert!(admitted.is_ok(), "{streams:?}: {admitted:?}");
        assert_eq!(fixture.backend.admitted().len(), 1, "{streams:?}");
    }
}

const LIMITS_CONTRACT: &str = r#"
import "buf/validate/validate.proto";
message Req { string id = 1; }
message Named { string id = 1 [(buf.validate.field).string.min_len = 3]; }
message Res { string id = 1; }
service Limits {
  rpc Watch(Req) returns (stream Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20 } };
  }
  rpc Tiny(Req) returns (stream Res) {
    option (ostrel.op) = { max_request_bytes: 4, stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20 } };
  }
  rpc Upload(stream Req) returns (Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20 } };
  }
  rpc Chat(stream Req) returns (stream Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20 } };
  }
  rpc Narrow(stream Req) returns (Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 8, max_item_bytes: 20 } };
  }
  rpc Strict(stream Named) returns (Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20 } };
  }
  rpc Loose(stream Named) returns (Res) {
    option (ostrel.op) = { stream: { window_items: 4, window_bytes: 100, max_item_bytes: 20, validate_items: false } };
  }
  rpc Defaults(stream Req) returns (stream Res);
  rpc JudgedByRule(stream Req) returns (Res) {
    option (ostrel.op) = { authz: { call: "client.id == 'orders-app' && request.id != 'blocked'" } };
  }
  rpc JudgedByTarget(stream Req) returns (stream Res) {
    option (ostrel.op) = { group_selection: { mode: TARGETED, target: "'g-' + request.id" } };
  }
  rpc JudgedByQuota(stream Req) returns (stream Res) {
    option (ostrel.op) = { quotas: [{ name: "per-id", kind: RATE, key: "request.id", rate_per_second: 50.0, burst: 5 }] };
  }
  rpc JudgedByCaller(stream Req) returns (Res) {
    option (ostrel.op) = { authz: { call: "client.id == 'orders-app'" }, quotas: [{ name: "per-client", kind: RATE, key: "client.id", rate_per_second: 50.0, burst: 5 }] };
  }
  rpc Create(Req) returns (Res);
}
"#;

/// A request of the limits contract for `op` that carries `payload`, from a caller that lists `streams`.
pub(super) async fn limits_fixture(op: &str, payload: Option<Vec<u8>>) -> Fixture {
    let mut fixture = keyed_fixture_of(LIMITS_CONTRACT, "Create", Vec::new()).await;
    fixture.request.op = format!("acme.orders.v1.Limits/{op}");
    fixture.request.streams = StreamsCapability::Listed;
    fixture.request.payload = payload;
    fixture
}

/// An encoded `Req` of exactly `total` bytes.
pub(super) fn item_of(total: usize) -> Vec<u8> {
    let Some(id) = total.checked_sub(2).filter(|id| *id > 0) else {
        return Vec::new();
    };
    let mut encoded = vec![
        0x0a,
        u8::try_from(id).expect("an item of the tests is short"),
    ];
    encoded.extend(std::iter::repeat_n(b'x', id));
    encoded
}

fn stream_of(call_id: CallId, direction: StreamDirection) -> StreamRef {
    StreamRef { call_id, direction }
}

/// What the Backend was asked of the channels, in order.
fn stream_calls(backend: &FakeBackend) -> Vec<FakeCall> {
    backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Grant { .. } | FakeCall::Append { .. }))
        .collect()
}

fn grant_of(call_id: CallId, direction: StreamDirection, items: u64, bytes: u64) -> FakeCall {
    FakeCall::Grant {
        stream: stream_of(call_id, direction),
        granted_seq: items,
        granted_bytes: bytes,
    }
}

fn first_item_of(call_id: CallId, payload: Vec<u8>) -> FakeCall {
    FakeCall::Append {
        stream: stream_of(call_id, StreamDirection::Up),
        item: StreamItem::Item {
            seq: 1,
            charged: u64::try_from(payload.len()).expect("a test payload fits"),
            payload: payload.into(),
        },
    }
}

#[tokio::test]
async fn a_caller_that_lists_streams_is_admitted_every_streaming_exchange_pattern() {
    for (op, pattern) in [
        ("Watch", ExchangePattern::RequestStream),
        ("Upload", ExchangePattern::StreamRequest),
        ("Chat", ExchangePattern::Channel),
    ] {
        let fixture = limits_fixture(op, Some(item_of(5))).await;

        let admitted = pipeline(&fixture).admit(fixture.request.clone()).await;

        let admitted = admitted.unwrap_or_else(|refused| panic!("{op}: {refused:?}"));
        let stored = fixture.backend.admitted();
        assert_eq!(stored.len(), 1, "op {op}");
        assert_eq!(stored[0].0.call_id, admitted.call_id, "op {op}");
        assert_eq!(
            stored[0].0.record.exchange_pattern,
            i32::from(pattern),
            "op {op}"
        );
        assert!(!admitted.attached, "op {op}");
    }
}

#[tokio::test]
async fn a_streaming_call_is_dispatched_once_its_channels_are_open() {
    let fixture = limits_fixture("Chat", Some(item_of(5))).await;
    fixture
        .backend
        .set_members(&op("acme.orders.v1.Limits/Chat"), vec![group("eu", 2, 4)]);

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let kinds: Vec<&str> = fixture
        .backend
        .take_calls()
        .iter()
        .filter_map(|call| {
            if matches!(call, FakeCall::Admit(_)) {
                Some("admit")
            } else if matches!(call, FakeCall::Grant { .. }) {
                Some("grant")
            } else if matches!(call, FakeCall::Append { .. }) {
                Some("append")
            } else if matches!(call, FakeCall::Dispatch { call_id, .. } if *call_id == admitted.call_id)
            {
                Some("dispatch")
            } else {
                None
            }
        })
        .collect();
    assert_eq!(kinds, ["admit", "grant", "grant", "append", "dispatch"]);
}

#[tokio::test]
async fn a_request_stream_grants_the_window_of_down_and_opens_no_up_channel() {
    let fixture = limits_fixture("Watch", Some(item_of(5))).await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(
        stream_calls(&fixture.backend),
        [grant_of(admitted.call_id, StreamDirection::Down, 4, 100)]
    );
}

#[tokio::test]
async fn a_stream_request_grants_the_window_of_up_and_takes_the_header_payload_as_item_one() {
    let fixture = limits_fixture("Upload", Some(item_of(5))).await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(
        stream_calls(&fixture.backend),
        [
            grant_of(admitted.call_id, StreamDirection::Up, 4, 100),
            first_item_of(admitted.call_id, item_of(5)),
        ]
    );
    let state = fixture
        .backend
        .stream_state(&stream_of(admitted.call_id, StreamDirection::Up))
        .await
        .expect("up is readable");
    assert_eq!(
        (
            state.granted_seq,
            state.granted_bytes,
            state.last_seq,
            state.cum_bytes
        ),
        (4, 100, 1, 5)
    );
}

#[tokio::test]
async fn an_admitted_call_says_what_the_channel_the_caller_sends_on_was_granted() {
    let mut told = Vec::new();
    for op in ["Watch", "Upload", "Chat", "Create"] {
        let fixture = limits_fixture(op, Some(item_of(5))).await;
        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");
        told.push((op, admitted.up_window));
    }

    assert_eq!(
        told,
        [
            ("Watch", None),
            (
                "Upload",
                Some(Window {
                    items: 4,
                    bytes: 100
                })
            ),
            (
                "Chat",
                Some(Window {
                    items: 4,
                    bytes: 100
                })
            ),
            ("Create", None),
        ]
    );
}

#[tokio::test]
async fn a_channel_grants_both_directions_and_takes_the_header_payload_as_item_one() {
    let fixture = limits_fixture("Chat", Some(item_of(5))).await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(
        stream_calls(&fixture.backend),
        [
            grant_of(admitted.call_id, StreamDirection::Up, 4, 100),
            grant_of(admitted.call_id, StreamDirection::Down, 4, 100),
            first_item_of(admitted.call_id, item_of(5)),
        ]
    );
}

#[tokio::test]
async fn a_header_without_a_payload_leaves_item_one_to_the_first_item_frame() {
    for (op, expected) in [("Upload", 1_usize), ("Chat", 2)] {
        let fixture = limits_fixture(op, None).await;

        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let calls = stream_calls(&fixture.backend);
        assert_eq!(calls.len(), expected, "op {op}: {calls:?}");
        assert!(
            calls
                .iter()
                .all(|call| matches!(call, FakeCall::Grant { .. })),
            "op {op}: {calls:?}"
        );
        let state = fixture
            .backend
            .stream_state(&stream_of(admitted.call_id, StreamDirection::Up))
            .await
            .expect("up is readable");
        assert_eq!((state.last_seq, state.cum_bytes), (0, 0), "op {op}");
    }
}

#[tokio::test]
async fn a_request_stream_without_a_payload_is_refused_for_the_missing_request() {
    let fixture = limits_fixture("Watch", None).await;

    assert_eq!(
        refusal_of(&fixture).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the call has no request payload"
        )
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
    assert_eq!(stream_calls(&fixture.backend), Vec::new());
}

#[tokio::test]
async fn the_grant_of_down_is_what_the_caller_can_hold_lowered_to_the_window() {
    let cases: [(&str, u32, u64, u64, u64); 7] = [
        ("none stated", 0, 0, 4, 100),
        ("below the window", 2, 30, 2, 30),
        ("at the window", 4, 100, 4, 100),
        ("above the window", 9, 500, 4, 100),
        ("items below, bytes unstated", 2, 0, 2, 100),
        ("items unstated, bytes below", 0, 30, 4, 30),
        ("items above, bytes below", 9, 30, 4, 30),
    ];
    for op in ["Watch", "Chat"] {
        for (name, items, bytes, granted_items, granted_bytes) in cases {
            let mut fixture = limits_fixture(op, Some(item_of(5))).await;
            fixture.request.options.initial_credits = items;
            fixture.request.options.initial_credit_bytes = bytes;

            let admitted = pipeline(&fixture)
                .admit(fixture.request.clone())
                .await
                .expect("the call is admitted");

            let down = grant_of(
                admitted.call_id,
                StreamDirection::Down,
                granted_items,
                granted_bytes,
            );
            let calls = stream_calls(&fixture.backend);
            assert!(calls.contains(&down), "{op}, {name}: {calls:?}");
        }
    }
}

#[tokio::test]
async fn the_credits_of_a_caller_do_not_touch_the_grant_of_up() {
    let mut fixture = limits_fixture("Chat", Some(item_of(5))).await;
    fixture.request.options.initial_credits = 1;
    fixture.request.options.initial_credit_bytes = 1;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let calls = stream_calls(&fixture.backend);
    assert!(
        calls.contains(&grant_of(admitted.call_id, StreamDirection::Up, 4, 100)),
        "{calls:?}"
    );
}

#[tokio::test]
async fn an_op_that_sets_no_window_grants_the_default_window() {
    let fixture = limits_fixture("Defaults", None).await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(
        stream_calls(&fixture.backend),
        [
            grant_of(admitted.call_id, StreamDirection::Up, 64, 1_048_576),
            grant_of(admitted.call_id, StreamDirection::Down, 64, 1_048_576),
        ]
    );
}

/// `Narrow` has a window of bytes below its largest item, which the contract refuses (`STREAM_WINDOW_BYTES`), so the
/// op is invalid and a call to it, whatever its first item, is refused before the item is looked at.
#[tokio::test]
async fn a_call_of_an_op_whose_window_of_bytes_is_below_its_largest_item_is_refused_whatever_its_first_item()
 {
    for size in [8, 9] {
        let fixture = limits_fixture("Narrow", Some(item_of(size))).await;

        let answered = pipeline(&fixture).admit(fixture.request.clone()).await;

        assert_eq!(
            answered.expect_err("the op is invalid").outcome(),
            rejected(
                OutcomeCode::Rejected,
                RejectReason::PolicyInvalid,
                "the op is invalid under the current configuration"
            ),
            "{size} bytes"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "{size} bytes");
    }
}

#[tokio::test]
async fn the_first_item_is_limited_by_the_item_limit() {
    let cases: [(&str, &str, usize, Option<&str>); 4] = [
        ("Upload", "at the item limit", 20, None),
        (
            "Upload",
            "over the item limit",
            21,
            Some("payload is 21 bytes, over the limit of 20 bytes"),
        ),
        ("Watch", "a request over the item limit", 21, None),
        ("Chat", "an empty item", 0, None),
    ];
    for (op, name, size, refusal) in cases {
        let fixture = limits_fixture(op, Some(item_of(size))).await;

        let answered = pipeline(&fixture).admit(fixture.request.clone()).await;

        match refusal {
            None => {
                assert!(answered.is_ok(), "{op}, {name}: {answered:?}");
            }
            Some(detail) => {
                assert_eq!(
                    answered.expect_err("the call is refused").outcome(),
                    rejected(OutcomeCode::Rejected, RejectReason::PayloadTooLarge, detail),
                    "{op}, {name}"
                );
                assert_eq!(fixture.backend.admitted(), Vec::new(), "{op}, {name}");
                assert_eq!(stream_calls(&fixture.backend), Vec::new(), "{op}, {name}");
            }
        }
    }
}

#[tokio::test]
async fn the_request_of_a_request_stream_is_limited_by_the_request_limit() {
    let fixture = limits_fixture("Tiny", Some(item_of(7))).await;

    assert_eq!(
        refusal_of(&fixture).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::PayloadTooLarge,
            "payload is 7 bytes, over the limit of 4 bytes"
        )
    );
}

#[tokio::test]
async fn the_rules_of_the_first_item_are_checked_only_where_the_op_validates_its_items() {
    let breaking = vec![0x0a, 0x01, b'a'];
    let strict = limits_fixture("Strict", Some(breaking.clone())).await;

    assert_eq!(
        refusal_of(&strict).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "payload breaks its validation rules: id: value length must be at least 3 characters (string.min_len)"
        )
    );
    assert_eq!(strict.backend.admitted(), Vec::new());

    let loose = limits_fixture("Loose", Some(breaking.clone())).await;
    let admitted = pipeline(&loose)
        .admit(loose.request.clone())
        .await
        .expect("the call is admitted");
    assert_eq!(
        stream_calls(&loose.backend),
        [
            grant_of(admitted.call_id, StreamDirection::Up, 4, 100),
            first_item_of(admitted.call_id, breaking),
        ]
    );
}

#[tokio::test]
async fn the_first_item_is_refused_when_it_does_not_decode_whatever_the_op_says_of_validation() {
    for op in ["Upload", "Strict", "Loose"] {
        let fixture = limits_fixture(op, Some(vec![0xff, 0xff, 0xff])).await;

        assert_eq!(
            refusal_of(&fixture).await,
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                "payload does not decode: failed to decode Protobuf message: invalid varint"
            ),
            "op {op}"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "op {op}");
    }
}

#[tokio::test]
async fn a_grant_the_backend_fails_ends_the_admission_before_the_call_is_dispatched() {
    let fixture = limits_fixture("Chat", Some(item_of(5))).await;
    fixture
        .backend
        .set_members(&op("acme.orders.v1.Limits/Chat"), vec![group("eu", 2, 4)]);
    fixture.backend.fail(FailingMethod::Grant, 1);

    let refused = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect_err("the admission ends");

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        refused,
        AdmissionError::BackendAmbiguous {
            call_id: stored[0].0.call_id
        }
    );
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Members { .. } | FakeCall::Dispatch { .. }))
    );
}

#[tokio::test]
async fn a_first_item_the_backend_fails_to_take_ends_the_admission_before_the_call_is_dispatched() {
    let fixture = limits_fixture("Chat", Some(item_of(5))).await;
    fixture
        .backend
        .set_members(&op("acme.orders.v1.Limits/Chat"), vec![group("eu", 2, 4)]);
    fixture.backend.fail(FailingMethod::Append, 1);

    let refused = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect_err("the admission ends");

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        refused,
        AdmissionError::BackendAmbiguous {
            call_id: stored[0].0.call_id
        }
    );
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Members { .. } | FakeCall::Dispatch { .. }))
    );
}

#[tokio::test]
async fn a_unary_call_opens_no_channel() {
    let mut fixture = limits_fixture("Create", Some(item_of(5))).await;
    fixture.request.options.initial_credits = 3;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stream_calls(&fixture.backend), Vec::new());
}

#[test]
fn the_first_item_is_validated_when_the_op_validates_its_items_and_only_decoded_when_it_does_not() {
    let mut stream = ostrel_registry::op_policy::builtin_policy().stream;

    assert_eq!(item_checks(&stream), ItemChecks::Validated);

    stream.validate_items.value = false;
    assert_eq!(item_checks(&stream), ItemChecks::Decodes);
}

#[tokio::test]
async fn the_header_of_a_stream_request_or_channel_whose_call_rules_read_the_request_must_carry_the_first_item()
 {
    let cases = [
        ("JudgedByRule", "authz.call"),
        ("JudgedByTarget", "group_selection.target"),
        ("JudgedByQuota", "quota `per-id`"),
    ];
    for (op, read_by) in cases {
        let fixture = limits_fixture(op, None).await;

        assert_eq!(
            refusal_of(&fixture).await,
            rejected(
                OutcomeCode::Rejected,
                RejectReason::InvalidArgument,
                &format!(
                    "the header carries no first item, which the op's {read_by} reads: send the first item as the header payload"
                )
            ),
            "op {op}"
        );
        assert_eq!(fixture.backend.admitted(), Vec::new(), "op {op}");
    }
}

#[tokio::test]
async fn an_op_whose_call_rules_read_the_request_is_admitted_with_the_first_item_in_the_header() {
    for op in ["JudgedByRule", "JudgedByQuota"] {
        let fixture = limits_fixture(op, Some(item_of(5))).await;

        let admitted = pipeline(&fixture).admit(fixture.request.clone()).await;

        assert!(admitted.is_ok(), "{op}: {admitted:?}");
    }
}

#[tokio::test]
async fn an_op_whose_call_rules_read_only_the_caller_may_leave_the_header_without_a_first_item() {
    let fixture = limits_fixture("JudgedByCaller", None).await;

    let admitted = pipeline(&fixture).admit(fixture.request.clone()).await;

    assert!(admitted.is_ok(), "{admitted:?}");
}

#[tokio::test]
async fn the_call_rules_read_the_first_item_the_header_carries() {
    let blocked = vec![0x0a, 0x07, b'b', b'l', b'o', b'c', b'k', b'e', b'd'];
    let fixture = limits_fixture("JudgedByRule", Some(blocked)).await;

    let refusal = refusal_of(&fixture).await;

    assert_eq!(
        (refusal.code(), refusal.reject_reason()),
        (OutcomeCode::Rejected, RejectReason::PermissionDenied)
    );
}

#[tokio::test]
async fn the_record_of_a_call_says_whether_its_header_carried_the_first_item_of_up() {
    let cases: [(&str, Option<Vec<u8>>, bool); 6] = [
        ("Upload", Some(item_of(5)), true),
        ("Chat", Some(item_of(5)), true),
        ("Chat", Some(Vec::new()), true),
        ("Upload", None, false),
        ("Watch", Some(item_of(5)), false),
        ("Create", Some(item_of(5)), false),
    ];
    for (op, payload, carried) in cases {
        let fixture = limits_fixture(op, payload.clone()).await;

        pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let stored = fixture.backend.admitted();
        assert_eq!(
            stored[0].0.record.first_item_carried, carried,
            "op {op} with {payload:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_first_item_of_the_opening_is_the_backend_contradicting_itself_and_a_repeat_is_taken()
 {
    let fixture = limits_fixture("Upload", Some(item_of(5))).await;
    fixture
        .backend
        .set_members(&op("acme.orders.v1.Limits/Upload"), vec![group("eu", 2, 4)]);
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");
    let stream = StreamOpening::of(
        ExchangePattern::StreamRequest,
        &ostrel_registry::op_policy::builtin_policy().stream,
        &CallOptions::default(),
        Some(&item_of(5)),
    )
    .expect("a streaming call has an opening");

    let repeated = stream.open(&fixture.backend, admitted.call_id).await;
    let conflicting = StreamOpening::of(
        ExchangePattern::StreamRequest,
        &ostrel_registry::op_policy::builtin_policy().stream,
        &CallOptions::default(),
        Some(&item_of(6)),
    )
    .expect("a streaming call has an opening")
    .open(&fixture.backend, admitted.call_id)
    .await;

    assert!(
        repeated.is_ok(),
        "an identical item 1 is a duplicate: {repeated:?}"
    );
    assert!(
        matches!(
            conflicting,
            Err(OpeningFailed::FirstItemRefused(AppendResult::SeqConflict))
        ),
        "{conflicting:?}"
    );
}

#[tokio::test]
async fn the_first_item_a_header_carried_is_counted_as_an_item_appended_to_up() {
    for (op, payload, counted) in [
        ("Upload", Some(item_of(5)), Some(1.0)),
        ("Chat", Some(item_of(5)), Some(1.0)),
        ("Upload", None, None),
        ("Watch", Some(item_of(5)), None),
    ] {
        let fixture = limits_fixture(op, payload).await;
        let metrics = metrics_of(&fixture);

        let admitted = pipeline(&fixture)
            .measured_by(Arc::clone(&metrics))
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let exposition = metrics.render();
        let series = exposition
            .lines()
            .find(|line| {
                line.starts_with("ostrel_stream_items_total{")
                    && line.contains(&format!("op=\"{}\"", admitted.op))
                    && line.contains("direction=\"up\"")
            })
            .map(|line| line.rsplit_once(' ').expect("a value").1.parse::<f64>());
        assert_eq!(
            series.map(|value| value.expect("a number")),
            counted,
            "op {op}"
        );
    }
}

#[tokio::test]
async fn an_admitted_call_tells_its_caller_how_to_judge_the_items_it_sends() {
    use crate::stream_items::{ItemJudge, ItemRules, Sender};
    for (op, payload, taken, validate) in [
        ("Upload", Some(item_of(5)), 1, true),
        ("Chat", None, 0, true),
        ("Loose", Some(item_of(5)), 1, false),
    ] {
        let fixture = limits_fixture(op, payload).await;

        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let judge = admitted.up_judge.expect("the caller sends items");
        let schema = if op == "Loose" { "Named" } else { "Req" };
        assert_eq!(
            judge,
            ItemJudge::new(
                ItemRules {
                    max_item_bytes: 20,
                    max_items: None,
                    validate,
                    schema: judge_schema(&fixture, schema),
                },
                Sender::Caller,
                taken
            ),
            "op {op}"
        );
    }
}

#[tokio::test]
async fn a_call_whose_caller_sends_no_items_has_no_judge_of_items() {
    let watch = limits_fixture("Watch", Some(item_of(5))).await;
    let admitted = pipeline(&watch)
        .admit(watch.request.clone())
        .await
        .expect("the call is admitted");
    assert_eq!(
        admitted.up_judge, None,
        "a request-stream's caller sends no item"
    );
}

/// The schema of a message of the limits contract.
fn judge_schema(
    _fixture: &Fixture,
    name: &str,
) -> ostrel_registry::schema_validation::PayloadSchema {
    let revision = orders_revision(LIMITS_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("the descriptor set decodes");
    ostrel_registry::schema_validation::PayloadSchema::new(
        pool.get_message_by_name(&format!("acme.orders.v1.{name}"))
            .expect("the message is declared"),
    )
    .expect("the schema is built")
}

// User tokens at admission.

pub(super) async fn user_fixture(user_token: &str) -> Fixture {
    let mut fixture = fixture().await;
    fixture.user_auth = crate::test_support::user_auth();
    fixture.request.user_token = Some(user_token.to_owned());
    fixture
}

fn unauthenticated(detail: &str, detail_code: &str) -> Outcome {
    Outcome {
        detail_code: detail_code.to_owned(),
        ..rejected(OutcomeCode::Rejected, RejectReason::Unauthenticated, detail)
    }
}

#[tokio::test]
async fn a_call_made_on_behalf_of_a_verified_user_is_admitted() {
    let fixture = user_fixture(&access_token("billing-app", system_time(start()))).await;

    let admitted = pipeline(&fixture).admit(fixture.request.clone()).await;

    assert!(admitted.is_ok(), "{admitted:?}");
}

/// One refusal of a user token: what the token is, what changes the node, and the outcome.
type UserTokenCase = (&'static str, String, Box<dyn Fn(&mut Fixture)>, Outcome);

#[tokio::test]
async fn every_refusal_of_a_user_token_is_unauthenticated_and_writes_nothing() {
    let issued = |client_id: &str, at: Ts| access_token(client_id, system_time(at));
    let an_hour_ago = Ts::try_from(LOCAL_START_MICROS - 3_600_000_000).unwrap();
    let in_an_hour = Ts::try_from(LOCAL_START_MICROS + 3_600_000_000).unwrap();
    let genuine = issued("billing-app", start());
    let forged = format!("{}.{}", genuine.rsplit_once('.').unwrap().0, "A".repeat(86));
    let cases: Vec<UserTokenCase> = vec![
        (
            "an expired token",
            issued("billing-app", an_hour_ago),
            Box::new(|_| {}),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token that is not valid yet",
            issued("billing-app", in_an_hour),
            Box::new(|_| {}),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token of an issuer nobody trusts",
            genuine.clone(),
            Box::new(|fixture: &mut Fixture| {
                fixture.user_auth = crate::test_support::no_user_auth();
            }),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token whose signature does not verify",
            forged,
            Box::new(|_| {}),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token that is not a jwt",
            "not-a-jwt".to_owned(),
            Box::new(|_| {}),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token missing a required attribute",
            genuine.clone(),
            Box::new(|fixture: &mut Fixture| {
                let mut needs_tenant = crate::test_support::user_issuer();
                needs_tenant.required_attributes.push("tenant".to_owned());
                fixture.user_auth = crate::test_support::user_auth_of(vec![(
                    needs_tenant,
                    crate::test_support::fetching(
                        Ok(crate::test_support::test_key_set()),
                        Arc::default(),
                    ),
                )]);
            }),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token whose issuer's keys cannot be fetched",
            genuine.clone(),
            Box::new(|fixture: &mut Fixture| {
                fixture.user_auth = crate::test_support::user_auth_of(vec![(
                    crate::test_support::user_issuer(),
                    crate::test_support::fetching(
                        Err(crate::test_support::unreachable_keys()),
                        Arc::default(),
                    ),
                )]);
            }),
            unauthenticated("the user token is not valid", ""),
        ),
        (
            "a token on a listener that accepts no user auth",
            genuine,
            Box::new(|fixture: &mut Fixture| {
                fixture.request.listener.accept_user_auth = false;
            }),
            unauthenticated(
                "the listener does not accept user tokens",
                "USER_AUTH_NOT_ACCEPTED",
            ),
        ),
    ];

    for (what, user_token, change, expected) in cases {
        let mut fixture = user_fixture(&user_token).await;
        change(&mut fixture);
        fixture.backend.take_calls();

        let outcome = refusal_of(&fixture).await;

        assert_eq!(outcome, expected, "{what}");
        assert_eq!(
            fixture.backend.take_calls(),
            Vec::new(),
            "{what} writes nothing to the backend"
        );
        assert_eq!(
            fixture.backend.admitted(),
            Vec::new(),
            "{what} creates no call record"
        );
    }
}

/// One refusal of a user token: what the token is, what changes the node, and the reason it is counted under.
type CountedUserTokenCase = (
    &'static str,
    String,
    Box<dyn Fn(&mut Fixture)>,
    AuthFailureReason,
);

fn auth_failures_counted(metrics: &Metrics) -> Vec<(AuthSurface, AuthFailureReason, u64)> {
    let failures = metrics.auth_failures();
    let mut counted = Vec::new();
    for surface in AuthSurface::ALL {
        for reason in AuthFailureReason::ALL {
            let total = failures.total(surface, reason);
            if total > 0 {
                counted.push((surface, reason, total));
            }
        }
    }
    counted
}

#[tokio::test]
async fn a_user_token_the_admission_refuses_is_counted_once_under_the_surface_of_its_listener() {
    use ostrel_config::ListenerKind;
    let an_hour_ago = Ts::try_from(LOCAL_START_MICROS - 3_600_000_000).unwrap();
    let genuine = access_token("billing-app", system_time(start()));
    let forged = format!("{}.{}", genuine.rsplit_once('.').unwrap().0, "A".repeat(86));
    let cases: Vec<CountedUserTokenCase> = vec![
        (
            "an expired token",
            access_token("billing-app", system_time(an_hour_ago)),
            Box::new(|_| {}),
            AuthFailureReason::Expired,
        ),
        (
            "a token of an issuer nobody trusts",
            genuine.clone(),
            Box::new(|fixture: &mut Fixture| {
                fixture.user_auth = crate::test_support::no_user_auth();
            }),
            AuthFailureReason::UnknownIssuer,
        ),
        (
            "a token that is not a jwt",
            "not-a-jwt".to_owned(),
            Box::new(|_| {}),
            AuthFailureReason::Malformed,
        ),
        (
            "a token whose signature does not verify",
            forged,
            Box::new(|_| {}),
            AuthFailureReason::Invalid,
        ),
        (
            "a token on a listener that accepts no user auth",
            genuine,
            Box::new(|fixture: &mut Fixture| {
                fixture.request.listener.accept_user_auth = false;
            }),
            AuthFailureReason::NotAccepted,
        ),
    ];

    for (kind, surface) in [
        (ListenerKind::Grpc, AuthSurface::Grpc),
        (ListenerKind::Http, AuthSurface::Http),
    ] {
        for (what, user_token, change, reason) in &cases {
            let mut fixture = user_fixture(user_token).await;
            change(&mut fixture);
            fixture.request.listener.kind = kind;
            let metrics = metrics_of(&fixture);

            pipeline(&fixture)
                .measured_by(Arc::clone(&metrics))
                .admit(fixture.request.clone())
                .await
                .expect_err("the call is refused");

            assert_eq!(
                auth_failures_counted(&metrics),
                vec![(surface, *reason, 1)],
                "{what} on {kind:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_call_whose_user_token_is_verified_counts_no_refusal() {
    let fixture = user_fixture(&access_token("billing-app", system_time(start()))).await;
    let metrics = metrics_of(&fixture);

    pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(auth_failures_counted(&metrics), Vec::new());
}

#[tokio::test]
async fn a_user_token_is_judged_before_the_op_is_looked_up() {
    let mut fixture = user_fixture("not-a-jwt").await;
    fixture.request.op = "acme.orders.v1.Orders/Teleport".to_owned();

    assert_eq!(
        refusal_of(&fixture).await,
        unauthenticated("the user token is not valid", "")
    );
}

#[tokio::test]
async fn a_public_listener_takes_a_caller_with_a_user_token_alone_to_authorization_and_refuses_one_with_none()
 {
    let mut with = user_fixture(&access_token("orders-app", system_time(start()))).await;
    with.request.listener = listener("anonymous");
    with.request.client_token = None;
    let mut without = fixture().await;
    without.user_auth = crate::test_support::user_auth();
    without.request.listener = listener("anonymous");
    without.request.client_token = None;
    without.backend.take_calls();

    let reached_authorization = refusal_of(&with).await;
    let refused = refusal_of(&without).await;

    assert_eq!(
        reached_authorization,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::PermissionDenied,
            "permission denied"
        ),
        "the default rule of the test cluster allows only the client orders-app, which a user token alone is not"
    );
    assert_eq!(refused, unauthenticated("a user token is required", ""));
    assert_eq!(without.backend.take_calls(), Vec::new());
}

// The user on the call record and in its dedup scope.

const USER_ISSUER: &str = "https://ostrel.internal.acme.com";

fn forwarded(call: &NewCall) -> ForwardBlob {
    <ForwardBlob as prost::Message>::decode(call.record.forward.as_slice())
        .expect("the call record carries an encoded forward blob")
}

#[tokio::test]
async fn a_call_made_on_behalf_of_a_user_records_who_the_user_is() {
    let fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let call = stored_call(&fixture);
    assert_eq!(call.record.user_subject, "orders-app");
    assert_eq!(call.record.user_issuer, USER_ISSUER);
    assert_eq!(call.record.tenant, "acme");
    let user = forwarded(&call)
        .user
        .expect("the user reaches the invocation");
    assert_eq!(user.id, "orders-app");
    assert_eq!(
        forwarded(&call).client.expect("the client").id,
        "orders-app"
    );
}

#[tokio::test]
async fn the_caller_admit_identified_returns_is_the_one_the_admission_judged_the_users_attributes_included()
 {
    for subject in ["orders-app", "billing-app"] {
        let fixture = user_fixture(&access_token(subject, system_time(start()))).await;

        let (caller, admitted) = pipeline(&fixture)
            .admit_identified(fixture.request.clone())
            .await
            .expect("the call is admitted");

        assert_eq!(
            caller.client.id, "orders-app",
            "the client of the client token"
        );
        assert_eq!(
            caller.user.get("subject"),
            Some(&AttributeValue::String(subject.to_owned())),
            "the user the token names, not an empty one"
        );
        assert_eq!(
            caller.user.get("issuer"),
            Some(&AttributeValue::String(USER_ISSUER.to_owned()))
        );
        assert_eq!(caller.tenant, "acme");
        assert!(!caller.anonymous);
        let call = stored_call(&fixture);
        assert_eq!(
            (
                call.record.user_subject.as_str(),
                call.record.client_id.as_str()
            ),
            (subject, "orders-app"),
            "the stored call names the party the returned caller is"
        );
        assert_eq!(call.call_id, admitted.call_id);
    }
}

#[tokio::test]
async fn a_call_made_by_a_client_alone_records_no_user() {
    let fixture = fixture().await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let call = stored_call(&fixture);
    assert_eq!(call.record.user_subject, "");
    assert_eq!(call.record.user_issuer, "");
    assert_eq!(forwarded(&call).user, None);
}

#[tokio::test]
async fn two_users_with_one_subject_at_two_issuers_do_not_share_a_dedup_record() {
    let other_issuer = "https://idp.other.example";
    let mut fixture = keyed_fixture("Reserve", reservation("res-1")).await;
    fixture.user_auth = crate::test_support::user_auth_of(vec![
        (
            crate::test_support::user_issuer(),
            crate::test_support::fetching(Ok(crate::test_support::test_key_set()), Arc::default()),
        ),
        (
            crate::test_support::user_issuer_named(other_issuer),
            crate::test_support::fetching(Ok(crate::test_support::test_key_set()), Arc::default()),
        ),
    ]);
    fixture.request.user_token = Some(access_token("orders-app", system_time(start())));
    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the first issuer's user's call is admitted");
    fixture.request.user_token = Some(crate::test_support::access_token_of_issuer(
        other_issuer,
        "orders-app",
        system_time(start()),
    ));
    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the second issuer's user's call is admitted");

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 2, "each issuer's call is written");
    let scopes: Vec<&str> = stored
        .iter()
        .map(|(call, _)| call.record.scope.as_str())
        .collect();
    assert_eq!(
        scopes,
        vec![
            "user:https://ostrel.internal.acme.com|orders-app",
            "user:https://idp.other.example|orders-app"
        ]
    );
    let hashes: Vec<_> = stored
        .iter()
        .map(|(call, _)| call.dedup.as_ref().map(|spec| spec.scope_hash))
        .collect();
    assert_ne!(hashes[0], hashes[1], "the dedup scopes differ");
}

#[tokio::test]
async fn two_users_of_one_client_claiming_one_key_do_not_share_a_dedup_record() {
    let mut fixture = keyed_fixture("Reserve", reservation("res-1")).await;
    fixture.user_auth = crate::test_support::user_auth();
    fixture.request.user_token = Some(access_token("orders-app", system_time(start())));
    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the first user's call is admitted");
    fixture.request.user_token = Some(access_token("billing-app", system_time(start())));
    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the second user's call is admitted");

    let stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 2, "each user's call is written");
    let scopes: Vec<&str> = stored
        .iter()
        .map(|(call, _)| call.record.scope.as_str())
        .collect();
    assert_eq!(
        scopes,
        vec![
            "user:https://ostrel.internal.acme.com|orders-app",
            "user:https://ostrel.internal.acme.com|billing-app"
        ]
    );
    let hashes: Vec<_> = stored
        .iter()
        .map(|(call, _)| call.dedup.as_ref().map(|spec| spec.scope_hash))
        .collect();
    assert_ne!(hashes[0], hashes[1], "the dedup scopes differ");
    assert!(hashes.iter().all(Option::is_some), "each call claims a key");
}

// The user token an op forwards.

fn forwarding_fixture(op: &str, user_token: Option<&str>) -> impl Future<Output = Fixture> {
    let user_token = user_token.map(str::to_owned);
    async move {
        let mut fixture = keyed_fixture(op, stamped()).await;
        fixture.user_auth = crate::test_support::user_auth();
        fixture.request.user_token = user_token;
        fixture
    }
}

#[tokio::test]
async fn an_op_that_forwards_the_token_stores_the_callers_user_token_beside_the_record_and_not_in_it()
 {
    let token = access_token("orders-app", system_time(start()));
    let fixture = forwarding_fixture("Forwarding", Some(&token)).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let call = stored_call(&fixture);
    assert_eq!(
        call.forwarded_token,
        Some(ForwardedToken::new(Bytes::from(token.clone().into_bytes()))),
        "the raw token the caller presented"
    );
    let record = prost::Message::encode_to_vec(&call.record);
    assert!(
        !record
            .windows(token.len())
            .any(|window| window == token.as_bytes()),
        "no part of the call record holds the token"
    );
    assert!(
        call.record
            .policy
            .as_ref()
            .is_some_and(|policy| policy.forward_token),
        "the snapshot says the op forwards it"
    );
}

#[tokio::test]
async fn an_op_that_does_not_forward_the_token_stores_none() {
    let token = access_token("orders-app", system_time(start()));
    let fixture = forwarding_fixture("Plain", Some(&token)).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_call(&fixture).forwarded_token, None);
}

#[tokio::test]
async fn an_op_that_forwards_the_token_of_a_call_with_no_user_stores_none() {
    let fixture = forwarding_fixture("Forwarding", None).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_call(&fixture).forwarded_token, None);
}

#[tokio::test]
async fn two_users_of_one_client_are_counted_apart_by_a_quota_keyed_by_the_subject() {
    let mut fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
    let quotas = [cluster_quota(
        "per-user",
        QuotaKind::Rate,
        "user.subject",
        QuotaMode::Exact,
        5,
    )];
    pipeline_with(&fixture, &quotas)
        .admit(fixture.request.clone())
        .await
        .expect("the first user's call is admitted");
    fixture.request.user_token = Some(access_token("billing-app", system_time(start())));
    pipeline_with(&fixture, &quotas)
        .admit(fixture.request.clone())
        .await
        .expect("the second user's call is admitted");

    let sent = sent_quotas(&fixture);

    let held_under: Vec<_> = sent
        .iter()
        .map(|checks| match checks.as_slice() {
            [ostrel_backend::types::QuotaCheck::Rate { key_hash, .. }] => *key_hash,
            other => panic!("one rate quota is sent per call: {other:?}"),
        })
        .collect();
    assert_eq!(
        held_under,
        [
            ostrel_backend::types::quota_key_hash("c8:per-user", "orders-app"),
            ostrel_backend::types::quota_key_hash("c8:per-user", "billing-app"),
        ]
    );
}

fn user_auth_whose_users_have_the_uid(uid: &str) -> Arc<ostrel_auth::user_auth::UserAuth> {
    let mut issuer = crate::test_support::user_issuer();
    issuer
        .attributes
        .insert("uid".to_owned(), CelExpression::new(uid));
    crate::test_support::user_auth_of(vec![(
        issuer,
        crate::test_support::fetching(Ok(crate::test_support::test_key_set()), Arc::default()),
    )])
}

#[tokio::test]
async fn a_user_attribute_above_the_integers_a_double_holds_is_admitted_and_delivered_exactly() {
    for (uid, expected) in [
        ("9007199254740992", 9_007_199_254_740_992_i64),
        ("9007199254740993", 9_007_199_254_740_993),
        ("9223372036854775807", i64::MAX),
    ] {
        let mut fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
        fixture.user_auth = user_auth_whose_users_have_the_uid(uid);

        pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let user = forwarded(&stored_call(&fixture))
            .user
            .expect("the user reaches the invocation");
        assert_eq!(
            user.attributes
                .get("uid")
                .and_then(|value| value.kind.clone()),
            Some(
                ostrel_gateway_proto::ostrel::gateway::v1::attribute_value::Kind::IntValue(
                    expected
                )
            ),
            "{uid}"
        );
    }
}

fn json_request(fixture: &mut Fixture, body: &str) {
    fixture.request.payload = Some(body.as_bytes().to_vec());
    fixture.request.payload_form = PayloadForm::Json;
}

fn orders_contract_with(old: &str, new: &str) -> String {
    assert!(ORDERS_CONTRACT.contains(old), "the contract has {old}");
    ORDERS_CONTRACT.replacen(old, new, 1)
}

const CREATE_ORDER_MESSAGE: &str = "message CreateOrder { string sku = 1; uint32 quantity = 2; }";

#[tokio::test]
async fn a_json_request_is_stored_as_the_protobuf_of_the_same_request() {
    let mut fixture = fixture().await;
    json_request(&mut fixture, r#"{"sku":"A-1","quantity":2}"#);

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&fixture).record.request, valid_payload());
}

#[tokio::test]
async fn the_json_form_and_the_protobuf_form_of_one_request_claim_one_request_hash() {
    let mut json = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut json, "stamp-1");
    json_request(&mut json, r#"{"sku":"A-1"}"#);
    let mut protobuf = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut protobuf, "stamp-1");
    let mut other = keyed_fixture("Stamp", stamped()).await;
    header_key(&mut other, "stamp-1");
    json_request(&mut other, r#"{"sku":"B-2"}"#);

    let mut hashes = Vec::new();
    for fixture in [&json, &protobuf, &other] {
        pipeline(fixture)
            .admit(fixture.request.clone())
            .await
            .unwrap();
        hashes.push(stored_call(fixture).dedup.unwrap().request_hash);
    }

    assert_eq!(hashes[0], hashes[1]);
    assert_ne!(hashes[0], hashes[2]);
}

#[tokio::test]
async fn an_empty_body_is_the_same_request_whether_it_came_as_json_or_as_protobuf() {
    let mut json = keyed_fixture("Stamp", Vec::new()).await;
    header_key(&mut json, "stamp-1");
    json_request(&mut json, "");
    let mut protobuf = keyed_fixture("Stamp", Vec::new()).await;
    header_key(&mut protobuf, "stamp-1");

    let mut stored = Vec::new();
    for fixture in [&json, &protobuf] {
        pipeline(fixture)
            .admit(fixture.request.clone())
            .await
            .unwrap();
        stored.push(stored_call(fixture));
    }

    assert_eq!(stored[0].record.request, Vec::<u8>::new());
    assert_eq!(stored[0].record.request, stored[1].record.request);
    assert_eq!(
        stored[0].dedup.as_ref().unwrap().request_hash,
        stored[1].dedup.as_ref().unwrap().request_hash
    );
}

#[tokio::test]
async fn a_json_request_is_read_by_the_revision_the_admission_resolves() {
    let mut fixture = fixture().await;
    json_request(&mut fixture, r#"{"sku":"A-1","note":"gift"}"#);

    assert_eq!(
        refusal_of(&fixture).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the JSON names fields the message does not have: note"
        )
    );

    let newer = orders_contract_with(
        CREATE_ORDER_MESSAGE,
        "message CreateOrder { string sku = 1; uint32 quantity = 2; string note = 3; }",
    );
    fixture.backend.store_revision(orders_revision(&newer, 2));
    fixture.latest.sync(&fixture.backend).await.unwrap();
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(admitted.revision, 2);
    let stored = stored_call(&fixture);
    assert_eq!(stored.record.revision, 2);
    assert_eq!(
        stored.record.request,
        [&b"\x0a\x03A-1"[..], b"\x1a\x04gift"].concat()
    );
}

#[tokio::test]
async fn an_op_that_ignores_unknown_json_keys_drops_them_and_every_other_op_rejects_them() {
    let ignoring = orders_contract_with(
        "rpc Create(CreateOrder) returns (Order);",
        "rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { json_unknown_fields: IGNORE }; }",
    );
    let fixture = keyed_fixture_of(&ignoring, "Create", Vec::new()).await;
    let mut ignoring_fixture = fixture;
    ignoring_fixture.request.op = CREATE.to_owned();
    json_request(
        &mut ignoring_fixture,
        r#"{"sku":"A-1","quantity":2,"extra":true}"#,
    );
    let mut rejecting = self::fixture().await;
    json_request(&mut rejecting, r#"{"sku":"A-1","quantity":2,"extra":true}"#);

    pipeline(&ignoring_fixture)
        .admit(ignoring_fixture.request.clone())
        .await
        .unwrap();

    assert_eq!(
        stored_call(&ignoring_fixture).record.request,
        valid_payload()
    );
    assert_eq!(
        refusal_of(&rejecting).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "the JSON names fields the message does not have: extra"
        )
    );
}

#[tokio::test]
async fn the_limit_of_the_op_is_measured_on_the_protobuf_the_json_becomes() {
    let mut at_limit = fixture().await;
    at_limit.request.op = "acme.orders.v1.Orders/Small".to_owned();
    json_request(&mut at_limit, r#"{"sku":"AB"}"#);
    let mut over = fixture().await;
    over.request.op = "acme.orders.v1.Orders/Small".to_owned();
    json_request(&mut over, r#"{"sku":"AB","quantity":1}"#);

    pipeline(&at_limit)
        .admit(at_limit.request.clone())
        .await
        .unwrap();

    assert_eq!(stored_call(&at_limit).record.request, b"\x0a\x02AB");
    assert_eq!(
        refusal_of(&over).await,
        rejected(
            OutcomeCode::Rejected,
            RejectReason::PayloadTooLarge,
            "payload is 6 bytes, over the limit of 4 bytes"
        )
    );
}

#[tokio::test]
async fn a_body_that_is_not_the_json_of_the_request_is_refused_before_anything_is_written() {
    let deep = "[".repeat(65);
    for (body, detail) in [
        (deep.as_str(), "the JSON nests deeper than 64 levels"),
        (r#"{"sku":"A-1","quantity":"many"}"#, ""),
    ] {
        let mut fixture = fixture().await;
        json_request(&mut fixture, body);

        let outcome = refusal_of(&fixture).await;

        assert_eq!(outcome.code, i32::from(OutcomeCode::Rejected));
        assert_eq!(
            outcome.reject_reason,
            i32::from(RejectReason::InvalidArgument)
        );
        assert!(
            outcome.detail.starts_with(if detail.is_empty() {
                "the body is not the JSON of the message: "
            } else {
                detail
            }),
            "{}",
            outcome.detail
        );
        assert_eq!(fixture.backend.admitted().len(), 0);
    }
}

#[tokio::test]
async fn an_admitted_call_carries_the_instance_preference_of_its_op_and_one_of_an_op_without_it_carries_none()
 {
    let preferring = orders_contract_with(
        "rpc Create(CreateOrder) returns (Order);",
        "rpc Create(CreateOrder) returns (Order) { option (ostrel.op) = { group_selection: { prefer_instance_labels: { key: \"zone\" value: \"b\" } prefer_instance_wait: \"3s\" } }; }",
    );
    let mut with = keyed_fixture_of(&preferring, "Create", Vec::new()).await;
    with.request.op = CREATE.to_owned();
    let without = fixture().await;

    let preferred = pipeline(&with).admit(with.request.clone()).await.unwrap();
    let plain = pipeline(&without)
        .admit(without.request.clone())
        .await
        .unwrap();

    assert_eq!(
        preferred.prefer,
        Some(InstancePreference {
            labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
            wait: Duration::from_secs(3),
        })
    );
    assert_eq!(plain.prefer, None);
}
