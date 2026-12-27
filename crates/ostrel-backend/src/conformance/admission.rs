use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::Ts;

use super::events::next_event;
use super::samples::{
    CALL_TIMEOUT, DISPATCH_GRACE, RESULT_RETENTION, dispatch_to, earlier, group, later, new_call,
    op, subjects,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    Admission, BranchRecord, CallRecord, CallState, Channel, ClaimId, Event, ExpiryKind,
    ExpirySubject, Made, NewCall, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use crate::{Backend, BackendError};

const CLAIM_TTL: Duration = Duration::from_secs(30);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

/// The one unicast branch of a call as `admit` stores it, not dispatched yet.
fn admitted_branch() -> BranchRecord {
    BranchRecord {
        scheduled_retries: Vec::new(),
        dispatched: Vec::new(),
        branch: Branch::Unicast,
        state: CallState::Admitted,
        current_attempt: AttemptNumber::FIRST,
        retries: 0,
        redeliveries: 0,
        pending_outcome: None,
        outcome: None,
        attempts: Vec::new(),
        queued_group: None,
        passed_over: Vec::new(),
    }
}

/// A call as `admit` stores it: `ADMITTED`, with its one unicast branch not dispatched yet.
fn admitted_record(call: &NewCall, admitted_at: Ts) -> CallRecord {
    CallRecord {
        init: call.record.clone(),
        forwarded_token: call.forwarded_token.clone(),
        dedup: None,
        admitted_at,
        deadline: call.deadline,
        wait_until: None,
        state: CallState::Admitted,
        cancel: None,
        collect: None,
        branches: vec![admitted_branch()],
        decided_outcome: None,
        progress: None,
        outcome: None,
        expires_at: None,
        span_id: call.span_id,
    }
}

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

pub async fn f17_admit_creates_an_admitted_call_with_its_dispatch_and_call_deadline_entries<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());

    let admission = backend.admit(call.clone()).await?;

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
        },
        "a new call is admitted"
    );
    assert_eq!(
        backend.call(&call.call_id).await?,
        Some(admitted_record(&call, conformance_start())),
        "the call is stored ADMITTED at Backend time with its one unicast branch"
    );
    assert_eq!(
        backend.call(&CallId::generate()).await?,
        None,
        "a call never admitted is absent"
    );

    fixture.clock().set(earlier(
        later(conformance_start(), DISPATCH_GRACE),
        ONE_MICROSECOND,
    ))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "the Dispatch watchdog is not due before the dispatch grace has passed"
    );
    fixture.clock().advance(ONE_MICROSECOND)?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::Dispatch, ExpirySubject::Call(call.call_id))],
        "the Dispatch watchdog is due at admission plus the dispatch grace"
    );

    fixture
        .clock()
        .set(earlier(call.deadline, ONE_MICROSECOND))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "the CallDeadline entry is not due before the deadline"
    );
    fixture.clock().set(call.deadline)?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::CallDeadline, ExpirySubject::Call(call.call_id))],
        "the CallDeadline entry is due at the deadline"
    );
    Ok(())
}

pub async fn f72_admit_replayed_by_call_id_returns_the_same_admission<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let default = group("default");
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let admitted = Admission::Admitted {
        call_id: call.call_id,
        made: Made::Replay,
    };
    assert_eq!(
        backend.admit(call.clone()).await?,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
        },
        "the first admission made the call"
    );

    let replayed_at = fixture.clock().advance(Duration::from_secs(1))?;
    let replay = backend.admit(call.clone()).await?;

    assert_eq!(
        replay, admitted,
        "a replay returns the original admission and says it is a replay"
    );
    assert_eq!(
        backend.call(&call.call_id).await?,
        Some(admitted_record(&call, conformance_start())),
        "a replay changes nothing, not even the admission time"
    );

    backend
        .dispatch(&call.call_id, dispatch_to(&default, call.deadline))
        .await?;
    let replay_after_dispatch = backend.admit(call.clone()).await?;

    assert_eq!(
        replay_after_dispatch, admitted,
        "a replay after the call moved on still returns the original admission, as a replay"
    );
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Queued),
        "a replay does not take a dispatched call back to ADMITTED"
    );

    let duplicated = new_call(&op("acme.orders.v1.Orders/Create"), replayed_at);
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.admit(duplicated.clone()).await?,
        Admission::Admitted {
            call_id: duplicated.call_id,
            made: Made::Replay,
        },
        "an admit executed twice, as after a lost reply, reports the replay"
    );
    fixture.clock().set(later(replayed_at, DISPATCH_GRACE))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        vec![(
            ExpiryKind::Dispatch,
            ExpirySubject::Call(duplicated.call_id)
        )],
        "the duplicated admit created one Dispatch watchdog; the dispatched call has none left"
    );
    Ok(())
}

pub async fn f74_call_deadline_completes_an_admitted_call_with_deadline_exceeded<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    backend.admit(call.clone()).await?;
    let mut call_events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    fixture
        .clock()
        .set(earlier(call.deadline, ONE_MICROSECOND))?;
    assert_eq!(
        backend.resolve(deadline_of(call.call_id)).await?,
        Transition::Stale,
        "the deadline transition is stale while Backend time is before the deadline"
    );
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Admitted),
        "a stale deadline transition changes nothing"
    );

    fixture.clock().set(call.deadline)?;
    let resolved = backend.resolve(deadline_of(call.call_id)).await?;

    let deadline_exceeded = Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::No.into(),
        attempts: 0,
        call_id: call.call_id.to_string(),
        ..Outcome::default()
    };
    assert!(
        matches!(resolved, Transition::Applied(_)),
        "the deadline has passed"
    );
    assert_eq!(
        backend.call(&call.call_id).await?,
        Some(CallRecord {
            state: CallState::Completed,
            outcome: Some(deadline_exceeded.clone()),
            branches: vec![BranchRecord {
                scheduled_retries: Vec::new(),
                state: CallState::Completed,
                outcome: Some(deadline_exceeded),
                ..admitted_branch()
            }],
            expires_at: Some(later(call.deadline, RESULT_RETENTION)),
            ..admitted_record(&call, conformance_start())
        }),
        "an admitted call completes DEADLINE_EXCEEDED, executed NO, after no attempt"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        },
        "completing the call is published on its channel"
    );
    assert_eq!(
        backend.resolve(deadline_of(call.call_id)).await?,
        Transition::Stale,
        "a completed call's deadline transition is stale"
    );
    assert_eq!(
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group("default"), later(call.deadline, CALL_TIMEOUT))
            )
            .await?,
        Transition::Stale,
        "a completed call is never dispatched"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "completing the call removed its Dispatch watchdog"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "completing the call removed its CallDeadline entry"
    );
    Ok(())
}

/// Every way a call's record can contradict the call it is admitted as.
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
fn contradicting_calls(op: &OpId) -> Vec<(&'static str, NewCall)> {
    let with_record = |change: fn(&mut CallRecordInit)| {
        let mut call = new_call(op, conformance_start());
        change(&mut call.record);
        call
    };
    let with_policy = |change: fn(&mut PolicySnapshot)| {
        let mut call = new_call(op, conformance_start());
        change(
            call.record
                .policy
                .as_mut()
                .expect("a sample call always has a policy snapshot"),
        );
        call
    };
    vec![
        (
            "a record naming another call",
            with_record(|record| record.call_id = CallId::generate().to_string()),
        ),
        (
            "a record naming another op",
            with_record(|record| "acme.orders.v1.Orders/Ship".clone_into(&mut record.op_id)),
        ),
        (
            "a record of revision 0",
            with_record(|record| record.revision = 0),
        ),
        (
            "a record without an exchange pattern",
            with_record(|record| record.exchange_pattern = 0),
        ),
        (
            "a record without a policy snapshot",
            with_record(|record| record.policy = None),
        ),
        (
            "a policy snapshot without a dispatch",
            with_policy(|policy| policy.dispatch = 0),
        ),
        (
            "a policy snapshot with a zero attempt timeout",
            with_policy(|policy| policy.attempt_timeout_ms = Some(0)),
        ),
        (
            "a policy snapshot with a zero progress interval",
            with_policy(|policy| policy.progress_interval_ms = Some(0)),
        ),
        (
            "a record whose pinned group is not a group name",
            with_record(|record| "Not A Group".clone_into(&mut record.pinned_group)),
        ),
        (
            "a zero dispatch grace",
            NewCall {
                dispatch_grace: Duration::ZERO,
                ..new_call(op, conformance_start())
            },
        ),
        (
            "a dispatch grace finer than a microsecond",
            NewCall {
                dispatch_grace: Duration::from_nanos(1),
                ..new_call(op, conformance_start())
            },
        ),
    ]
}

pub async fn f115_admit_rejects_a_call_its_record_contradicts_or_a_reused_call_id<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");

    for (what, call) in contradicting_calls(&create) {
        let rejected = backend.admit(call.clone()).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
        assert_eq!(
            backend.call(&call.call_id).await?,
            None,
            "{what} stores nothing"
        );
    }

    let call = new_call(&create, conformance_start());
    backend.admit(call.clone()).await?;
    let reused = backend
        .admit(NewCall {
            deadline: later(call.deadline, Duration::from_secs(1)),
            ..call.clone()
        })
        .await;

    assert!(
        matches!(reused, Err(BackendError::Conflict { .. })),
        "a call id admitted for another call is a conflict: {reused:?}"
    );
    assert_eq!(
        backend.call(&call.call_id).await?,
        Some(admitted_record(&call, conformance_start())),
        "the conflicting admit leaves the admitted call as it was"
    );
    Ok(())
}

pub async fn f494_admit_answers_the_times_it_stamped_from_the_clock_of_its_own_step<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());

    assert_eq!(
        backend.admit(first.clone()).await?,
        Admission::Admitted {
            call_id: first.call_id,
            made: Made::New,
            admitted_at: conformance_start(),
            deadline: later(conformance_start(), CALL_TIMEOUT),
        },
        "a new call answers the time its admission was stamped at and the deadline that is its timeout later"
    );

    let second_at = fixture.clock().advance(Duration::from_secs(5))?;
    assert_eq!(
        backend.admit(first.clone()).await?,
        Admission::Admitted {
            call_id: first.call_id,
            made: Made::Replay,
            admitted_at: conformance_start(),
            deadline: later(conformance_start(), CALL_TIMEOUT),
        },
        "a replay answers the times the first send was stamped with, not the time of the replay"
    );

    let second = new_call(&op("acme.orders.v1.Orders/Create"), second_at);
    assert_eq!(
        backend.admit(second.clone()).await?,
        Admission::Admitted {
            call_id: second.call_id,
            made: Made::New,
            admitted_at: second_at,
            deadline: later(second_at, CALL_TIMEOUT),
        },
        "a call admitted later is stamped with the time of its own admission"
    );
    assert_eq!(
        backend
            .call(&second.call_id)
            .await?
            .map(|record| (record.admitted_at, record.deadline)),
        Some((second_at, later(second_at, CALL_TIMEOUT))),
        "the record holds the times the admission answered"
    );
    Ok(())
}
