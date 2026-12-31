use std::collections::BTreeMap;
use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_backend::types::MAX_BACKEND_TIME_MICROS;
use ostrel_backend::types::{
    BranchRecord, CallFilter, CancelMark, CollectRule, Cursor, Page, StateFilter,
};
use ostrel_gateway_proto::identifiers::RegId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};
use ostrel_values::NodeId;

use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

use ostrel_gateway_proto::identifiers::AttemptNumber;

use super::*;
use crate::state::test_support::{
    BEFORE_EXPIRY, admit_in, attempt, create, dispatch_to, group, idempotent_call, new_call, op,
    session, ts,
};

fn admitted(calls: &mut CallsState, deadline: Ts) -> NewCall {
    let call = new_call(&create(), deadline);
    admit_in(calls, call.clone(), ts(0)).unwrap();
    call
}

fn queued(calls: &mut CallsState, deadline: Ts) -> NewCall {
    let call = admitted(calls, deadline);
    calls
        .queue(&call.call_id, &dispatch_to("default", deadline), ts(0))
        .unwrap();
    call
}

fn assignment(number: u32, claimed_at: Ts) -> impl FnOnce(SpanId) -> AttemptRecord {
    move |span_id| assigned(number, claimed_at, span_id)
}

fn assigned(number: u32, claimed_at: Ts, span_id: SpanId) -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: AttemptNumber::try_from(number).unwrap(),
        group: group("default"),
        reg_id: RegId::generate(),
        session_id: session("s1"),
        node_id: NodeId::generate(),
        labels: BTreeMap::from([("zone".to_owned(), "a".to_owned())]),
        claimed_at,
        lease_expires_at: ts(claimed_at.unix_micros() + 100),
        stopping: None,
        outcome: None,
        ended_at: None,
        span_id,
    }
}

fn state_of(calls: &CallsState, call_id: &CallId) -> Option<(CallState, Vec<CallState>)> {
    calls.record(call_id, BEFORE_EXPIRY).map(|record| {
        (
            record.state,
            record.branches.iter().map(|branch| branch.state).collect(),
        )
    })
}

#[test]
fn an_admitted_call_is_stored_admitted_with_one_undispatched_unicast_branch() {
    let mut calls = CallsState::default();
    let call = new_call(&create(), ts(500));

    let admitted = admit_in(&mut calls, call.clone(), ts(10)).unwrap();

    assert_eq!(admitted, Admitted::New);
    assert_eq!(
        calls.record(&call.call_id, BEFORE_EXPIRY),
        Some(CallRecord {
            forwarded_token: None,
            init: call.record.clone(),
            dedup: None,
            admitted_at: ts(10),
            deadline: ts(510),
            wait_until: None,
            state: CallState::Admitted,
            cancel: None,
            collect: None,
            branches: vec![BranchRecord {
                scheduled_retries: Vec::new(),
                dispatched: Vec::new(),
                queued_group: None,
                passed_over: Vec::new(),
                branch: Branch::Unicast,
                state: CallState::Admitted,
                current_attempt: AttemptNumber::FIRST,
                retries: 0,
                redeliveries: 0,
                pending_outcome: None,
                outcome: None,
                attempts: Vec::new(),
            }],
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: None,
            span_id: call.span_id,
        })
    );
}

#[test]
fn an_unknown_call_has_no_record() {
    assert_eq!(
        CallsState::default().record(&CallId::generate(), BEFORE_EXPIRY),
        None
    );
}

#[test]
fn admitting_the_same_call_again_is_a_replay_that_changes_nothing() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let before = calls.record(&call.call_id, BEFORE_EXPIRY);

    let replayed = admit_in(&mut calls, call.clone(), ts(20)).unwrap();

    assert_eq!(replayed, Admitted::Replayed);
    assert_eq!(calls.record(&call.call_id, BEFORE_EXPIRY), before);
}

#[test]
fn admitting_another_call_under_an_admitted_call_id_is_rejected_naming_it() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let other = NewCall {
        timeout: Duration::from_micros(600),
        ..call.clone()
    };

    let error = admit_in(&mut calls, other, ts(20)).unwrap_err();

    assert_eq!(
        error,
        AdmitCallError::Reused {
            call_id: call.call_id
        }
    );
    assert_eq!(
        error.to_string(),
        format!("call {} is already admitted as another call", call.call_id)
    );
    assert_eq!(
        calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.deadline),
        Some(ts(500))
    );
}

#[test]
fn a_call_whose_record_does_not_parse_is_rejected_and_not_stored() {
    let mut calls = CallsState::default();
    let mut call = new_call(&create(), ts(500));
    call.record.revision = 0;

    let error = admit_in(&mut calls, call.clone(), ts(0)).unwrap_err();

    assert_eq!(
        error,
        AdmitCallError::Snapshot(CallSnapshotError::RevisionZero {
            call_id: call.call_id
        })
    );
    assert_eq!(calls.record(&call.call_id, BEFORE_EXPIRY), None);
}

#[test]
fn a_reused_call_id_is_a_conflict_and_a_bad_record_is_invalid() {
    let call_id = CallId::generate();

    let reused = BackendError::from(AdmitCallError::Reused { call_id });
    let bad = BackendError::from(AdmitCallError::Snapshot(CallSnapshotError::RevisionZero {
        call_id,
    }));

    assert!(
        matches!(&reused, BackendError::Conflict { detail } if *detail == format!("call {call_id} is already admitted as another call")),
        "{reused:?}"
    );
    assert!(
        matches!(&bad, BackendError::Invalid { detail } if *detail == format!("the record of call {call_id} names revision 0")),
        "{bad:?}"
    );
}

#[test]
fn queueing_an_admitted_call_makes_it_and_its_branch_queued_at_the_dispatched_attempt() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let spec = DispatchSpec {
        attempt: AttemptNumber::try_from(2).unwrap(),
        ..dispatch_to("default", ts(300))
    };

    let queued = calls.queue(&call.call_id, &spec, ts(0)).unwrap();

    assert_eq!(
        queued,
        Some(vec![QueuedInvocation {
            op: create(),
            group: QueueGroup::Group(group("default")),
            attempt_ref: attempt(call.call_id, 2),
        }])
    );
    let record = calls.record(&call.call_id, BEFORE_EXPIRY).unwrap();
    assert_eq!(record.state, CallState::Queued);
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| (branch.state, branch.current_attempt.get()))
            .collect::<Vec<_>>(),
        vec![(CallState::Queued, 2)]
    );
}

#[test]
fn only_an_admitted_call_is_queued() {
    let mut calls = CallsState::default();
    let call = queued(&mut calls, ts(500));

    assert_eq!(
        calls.queue(&call.call_id, &dispatch_to("default", ts(300)), ts(0)),
        Ok(None)
    );
    assert_eq!(
        calls.queue(&CallId::generate(), &dispatch_to("default", ts(300)), ts(0)),
        Ok(None)
    );
}

#[test]
fn a_dispatch_a_unicast_call_cannot_take_is_rejected_before_anything_changes() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let call_id = call.call_id;
    let to_default = dispatch_to("default", ts(300));
    let rejected = [
        (
            DispatchSpec {
                target: Target::Broadcast {
                    branches: vec![BranchTarget {
                        group: group("default"),
                        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    }],
                },
                ..to_default.clone()
            },
            QueueCallError::BroadcastTarget { call_id },
            format!("call {call_id} is unicast: it has no Broadcast target"),
        ),
        (
            DispatchSpec {
                target: Target::Group {
                    span_id: crate::state::test_support::span(),
                    branch: Branch::Group(group("default")),
                    group: group("default"),
                },
                ..to_default.clone()
            },
            QueueCallError::BroadcastBranch {
                call_id,
                branch: Branch::Group(group("default")),
            },
            format!("call {call_id} is unicast: it has no branch default"),
        ),
        (
            DispatchSpec {
                collect: Some(CollectRule::FirstOk),
                ..to_default
            },
            QueueCallError::Collect { call_id },
            format!("call {call_id} is unicast: it takes no Collect Policy"),
        ),
    ];

    for (spec, expected, message) in rejected {
        let error = calls.queue(&call_id, &spec, ts(0)).unwrap_err();

        assert_eq!(error, expected);
        assert_eq!(error.to_string(), message);
        assert!(
            matches!(BackendError::from(error), BackendError::Invalid { detail } if detail == message)
        );
    }
    assert_eq!(
        state_of(&calls, &call_id),
        Some((CallState::Admitted, vec![CallState::Admitted]))
    );
}

#[test]
fn a_dispatch_to_the_unassigned_queue_queues_the_call_there() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let spec = DispatchSpec {
        target: Target::Unassigned {
            span_id: crate::state::test_support::span(),
            allowed_groups: None,
        },
        ..dispatch_to("default", ts(300))
    };

    assert_eq!(
        calls.queue(&call.call_id, &spec, ts(0)),
        Ok(Some(vec![QueuedInvocation {
            op: create(),
            group: QueueGroup::Unassigned,
            attempt_ref: attempt(call.call_id, 1),
        }]))
    );
    assert_eq!(
        state_of(&calls, &call.call_id),
        Some((CallState::Queued, vec![CallState::Queued]))
    );
}

#[test]
fn a_queue_expiry_beyond_the_time_range_is_invalid_and_leaves_the_call_admitted() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let call_id = call.call_id;
    let beyond = ts(MAX_BACKEND_TIME_MICROS + 1);
    let spec = dispatch_to("default", beyond);

    let error = calls.queue(&call_id, &spec, ts(0)).unwrap_err();

    assert_eq!(
        error,
        QueueCallError::QueueExpiryBeyondRange {
            call_id,
            queue_expires_at: beyond
        }
    );
    assert_eq!(
        error.to_string(),
        format!("the queue expiry {beyond} of call {call_id} is beyond the backend time range")
    );
    assert!(matches!(
        BackendError::from(error),
        BackendError::Invalid { .. }
    ));
    let unknown = CallId::generate();
    assert_eq!(
        calls.queue(&unknown, &spec, ts(0)),
        Err(QueueCallError::QueueExpiryBeyondRange {
            call_id: unknown,
            queue_expires_at: beyond
        }),
        "the dispatch is checked before the call is looked up"
    );
    assert_eq!(
        state_of(&calls, &call_id),
        Some((CallState::Admitted, vec![CallState::Admitted]))
    );
}

#[test]
fn starting_the_queued_attempt_runs_the_call_and_builds_its_invocation() {
    let mut calls = CallsState::default();
    let mut call = new_call(&create(), ts(500));
    call.record.idempotency_key = "order-42".to_owned();
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(20);
        policy.progress_interval_ms = Some(10);
    }
    admit_in(&mut calls, call.clone(), ts(0)).unwrap();
    calls
        .queue(&call.call_id, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();
    let running = assigned(1, ts(40), crate::state::test_support::span());

    let started = calls
        .start_attempt(&attempt(call.call_id, 1), |_| running.clone())
        .unwrap();

    assert_eq!(
        started,
        StartedAttempt {
            invocation: Invocation {
                forwarded_token: None,
                attempt_ref: attempt(call.call_id, 1),
                op: create(),
                revision: RevisionNumber::try_from(3).unwrap(),
                exchange_pattern: ExchangePattern::RequestResponse,
                deadline: ts(500),
                idempotency_key: Some("order-42".to_owned()),
                payload: Bytes::from_static(b"request"),
                metadata: Bytes::from_static(b"metadata"),
                forward: Bytes::from_static(b"forward"),
                trace: call.record.trace.clone().unwrap(),
                lease_expires_at: ts(140),
                tenant: call.record.tenant.clone(),
                declared_errors: Vec::new(),
                progress_interval: Some(Duration::from_millis(10)),
                attempt_deadline: Some(ts(20_040)),
                attempt_span_id: crate::state::test_support::span(),
                encrypt_payloads: false,
            },
            attempt_timeout: Some(Duration::from_millis(20)),
            progress_interval: Some(Duration::from_millis(10)),
            stream_idle_timeout: None,
        }
    );
    let record = calls.record(&call.call_id, BEFORE_EXPIRY).unwrap();
    assert_eq!(record.state, CallState::Running);
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| (branch.state, branch.attempts.clone()))
            .collect::<Vec<_>>(),
        vec![(CallState::Running, vec![running])]
    );
}

#[test]
fn a_call_without_a_trace_is_delivered_with_an_empty_trace_context() {
    let mut calls = CallsState::default();
    let mut call = new_call(&create(), ts(500));
    call.record.trace = None;
    admit_in(&mut calls, call.clone(), ts(0)).unwrap();
    calls
        .queue(&call.call_id, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();

    let started = calls
        .start_attempt(&attempt(call.call_id, 1), assignment(1, ts(40)))
        .unwrap();

    assert_eq!(started.invocation.trace, TraceContext::default());
}

#[test]
fn only_the_current_attempt_of_a_queued_call_starts() {
    let mut calls = CallsState::default();
    let admitted_only = admitted(&mut calls, ts(500));
    let queued_call = queued(&mut calls, ts(500));

    assert_eq!(
        calls.start_attempt(&attempt(admitted_only.call_id, 1), assignment(1, ts(40))),
        None,
        "an undispatched call has no invocation to start"
    );
    assert_eq!(
        calls.start_attempt(&attempt(queued_call.call_id, 2), assignment(2, ts(40))),
        None,
        "an attempt that is not the current one does not start"
    );
    assert_eq!(
        calls.start_attempt(&attempt(CallId::generate(), 1), assignment(1, ts(40))),
        None,
        "an unknown call has nothing to start"
    );
    assert_eq!(
        state_of(&calls, &queued_call.call_id),
        Some((CallState::Queued, vec![CallState::Queued]))
    );
}

#[test]
fn a_call_is_in_flight_by_its_op_from_admission_until_it_is_terminal_or_expired() {
    let mut calls = CallsState::default();
    let first = admitted(&mut calls, ts(500));
    admitted(&mut calls, ts(500));
    let other = new_call(&op("acme.orders.v1.Orders/Ship"), ts(500));
    admit_in(&mut calls, other, ts(0)).unwrap();
    calls.complete_at_deadline(&first.call_id, ts(500));

    assert_eq!(
        calls.in_flight_by_op(ts(500)),
        BTreeMap::from([(create(), 1), (op("acme.orders.v1.Orders/Ship"), 1)])
    );
}

#[test]
fn a_call_of_the_op_that_has_not_ended_is_found_by_the_look_for_a_live_call_and_nothing_else_is() {
    let mut calls = CallsState::default();
    let ended = admitted(&mut calls, ts(500));
    calls.complete_at_deadline(&ended.call_id, ts(500));
    let other = new_call(&op("acme.orders.v1.Orders/Ship"), ts(500));
    admit_in(&mut calls, other, ts(0)).unwrap();

    assert_eq!(
        calls.look_for_live_call(&create(), ts(500)),
        LiveCallLook::Clear,
        "the only call of the op ended, and a call of another op is no call of this one"
    );

    admitted(&mut calls, ts(500));

    assert_eq!(
        calls.look_for_live_call(&create(), ts(500)),
        LiveCallLook::Found
    );
}

#[test]
fn the_deadline_completes_an_admitted_call_after_no_attempt() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));

    let completion = calls.complete_at_deadline(&call.call_id, ts(500));

    let outcome = Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::No.into(),
        attempts: 0,
        call_id: call.call_id.to_string(),
        ..Outcome::default()
    };
    assert!(
        matches!(&completion, DeadlineCompletion::Completed { effects } if effects.dequeued.is_none()),
        "{completion:?}"
    );
    let record = calls.record(&call.call_id, BEFORE_EXPIRY).unwrap();
    assert_eq!(
        (record.state, record.outcome.clone()),
        (CallState::Completed, Some(outcome.clone()))
    );
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| (branch.state, branch.outcome.clone()))
            .collect::<Vec<_>>(),
        vec![(CallState::Completed, Some(outcome))]
    );
}

#[test]
fn the_deadline_completes_a_queued_call_after_its_unclaimed_attempt_and_hands_back_its_invocation()
{
    let mut calls = CallsState::default();
    let call = queued(&mut calls, ts(500));

    let completion = calls.complete_at_deadline(&call.call_id, ts(600));

    let DeadlineCompletion::Completed { effects } = completion else {
        panic!("the deadline completes the queued call: {completion:?}");
    };
    assert_eq!(
        effects.dequeued,
        Some(QueuedInvocation {
            op: create(),
            group: QueueGroup::Group(group("default")),
            attempt_ref: attempt(call.call_id, 1),
        })
    );
    assert_eq!(
        calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .and_then(|record| record.outcome)
            .map(|outcome| (outcome.code(), outcome.executed(), outcome.attempts)),
        Some((OutcomeCode::DeadlineExceeded, Executed::No, 1))
    );
}

#[test]
fn the_deadline_is_stale_before_it_has_come_for_an_unknown_call_and_for_a_completed_one() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));

    assert_eq!(
        calls.complete_at_deadline(&call.call_id, ts(499)),
        DeadlineCompletion::Stale
    );
    assert_eq!(
        state_of(&calls, &call.call_id),
        Some((CallState::Admitted, vec![CallState::Admitted]))
    );
    assert_eq!(
        calls.complete_at_deadline(&CallId::generate(), ts(500)),
        DeadlineCompletion::Stale
    );
    calls.complete_at_deadline(&call.call_id, ts(500));
    assert_eq!(
        calls.complete_at_deadline(&call.call_id, ts(501)),
        DeadlineCompletion::Stale
    );
}

#[test]
fn the_deadline_of_a_running_call_is_left_to_the_stopping_transition() {
    let mut calls = CallsState::default();
    let call = queued(&mut calls, ts(500));
    calls.start_attempt(&attempt(call.call_id, 1), assignment(1, ts(40)));

    assert_eq!(
        calls.complete_at_deadline(&call.call_id, ts(500)),
        DeadlineCompletion::AttemptRunning
    );
    assert_eq!(
        state_of(&calls, &call.call_id),
        Some((CallState::Running, vec![CallState::Running]))
    );
}

/// A call admitted at 0 that its deadline completed at `completed_at`, so it expires
/// [`crate::state::test_support::RESULT_RETENTION_MS`] later.
fn completed(calls: &mut CallsState, completed_at: i64) -> NewCall {
    let call = admitted(calls, ts(completed_at));
    calls.complete_at_deadline(&call.call_id, ts(completed_at));
    call
}

fn expiry_of(calls: &CallsState, call_id: &CallId) -> Ts {
    calls
        .record(call_id, BEFORE_EXPIRY)
        .and_then(|record| record.expires_at)
        .unwrap()
}

fn before(at: Ts) -> Ts {
    ts(at.unix_micros() - 1)
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

#[test]
fn a_call_and_its_result_are_absent_from_its_expiry_on() {
    let mut calls = CallsState::default();
    let call = completed(&mut calls, 500);
    let expires_at = expiry_of(&calls, &call.call_id);

    assert_eq!(
        calls
            .record(&call.call_id, before(expires_at))
            .map(|record| (record.init.call_id, record.state)),
        Some((call.call_id.to_string(), CallState::Completed))
    );
    assert_eq!(
        calls
            .result(&call.call_id, before(expires_at))
            .map(|result| result.outcome.map(|outcome| outcome.code)),
        Some(Some(OutcomeCode::DeadlineExceeded.into()))
    );
    assert_eq!(
        calls
            .get_mut(&call.call_id, before(expires_at))
            .map(|stored| stored.snapshot().revision),
        Some(RevisionNumber::try_from(3).unwrap())
    );
    assert_eq!(calls.record(&call.call_id, expires_at), None);
    assert_eq!(calls.result(&call.call_id, expires_at), None);
    assert!(calls.get_mut(&call.call_id, expires_at).is_none());
}

#[test]
fn an_unknown_or_unfinished_call_has_no_result() {
    let mut calls = CallsState::default();
    let call = queued(&mut calls, ts(500));

    assert_eq!(calls.result(&call.call_id, ts(0)), None);
    assert_eq!(calls.result(&CallId::generate(), ts(0)), None);
}

#[test]
fn the_call_id_of_an_expired_call_is_admitted_as_a_new_call() {
    let mut calls = CallsState::default();
    let call = completed(&mut calls, 500);
    let expires_at = expiry_of(&calls, &call.call_id);

    assert_eq!(
        admit_in(&mut calls, call.clone(), expires_at),
        Ok(Admitted::New)
    );
    assert_eq!(
        state_of(&calls, &call.call_id),
        Some((CallState::Admitted, vec![CallState::Admitted]))
    );
}

#[test]
fn a_calls_sweep_removes_the_expired_calls_up_to_its_batch() {
    let mut calls = CallsState::default();
    let first = completed(&mut calls, 500);
    let second = completed(&mut calls, 500);
    let later_one = completed(&mut calls, 600);
    let unfinished = queued(&mut calls, ts(500));
    let expires_at = expiry_of(&calls, &first.call_id);

    assert_eq!(calls.sweep(before(expires_at), batch(10)), 0);
    assert_eq!(calls.sweep(expires_at, batch(1)), 1);
    assert_eq!(calls.sweep(expires_at, batch(10)), 1);
    assert_eq!(calls.sweep(expires_at, batch(10)), 0);
    assert_eq!(
        [&first, &second, &later_one, &unfinished]
            .map(|call| calls.calls.contains_key(&call.call_id)),
        [false, false, true, true]
    );
}

#[test]
fn a_results_sweep_drops_the_results_of_expired_calls_up_to_its_batch_and_keeps_the_calls() {
    let mut calls = CallsState::default();
    let first = completed(&mut calls, 500);
    let second = completed(&mut calls, 500);
    let later_one = completed(&mut calls, 600);
    let expires_at = expiry_of(&calls, &first.call_id);

    assert_eq!(calls.sweep_results(before(expires_at), batch(10)), 0);
    assert_eq!(calls.sweep_results(expires_at, batch(1)), 1);
    assert_eq!(calls.sweep_results(expires_at, batch(10)), 1);
    assert_eq!(calls.sweep_results(expires_at, batch(10)), 0);
    assert_eq!(
        [&first, &second, &later_one].map(|call| calls.calls.contains_key(&call.call_id)),
        [true, true, true]
    );
    assert_eq!(
        calls
            .result(&later_one.call_id, expires_at)
            .map(|result| result.outcome.map(|outcome| outcome.code)),
        Some(Some(OutcomeCode::DeadlineExceeded.into()))
    );
    assert_eq!(calls.sweep(expires_at, batch(10)), 2);
}

fn page(after: Option<&str>, items: u32) -> Page {
    Page {
        after: after.map(|text| Cursor::try_from(text).unwrap()),
        limit: batch(items),
    }
}

fn listed(calls: &CallsState, filter: &CallFilter, page: &Page, now: Ts) -> Vec<CallId> {
    calls
        .list(filter, page, now)
        .unwrap()
        .items
        .iter()
        .map(|summary| summary.call_id)
        .collect()
}

fn sorted(mut call_ids: Vec<CallId>) -> Vec<CallId> {
    call_ids.sort();
    call_ids
}

#[test]
fn a_listing_matches_every_field_of_its_filter() {
    let mut calls = CallsState::default();
    let admitted_call = admitted(&mut calls, ts(500));
    let queued_call = queued(&mut calls, ts(500));
    let mut other = new_call(&op("acme.billing.v1.Billing/Refund"), ts(500));
    other.record.client_id = "client-b".to_owned();
    other.record.tenant = "tenant-b".to_owned();
    admit_in(&mut calls, other.clone(), ts(0)).unwrap();
    let all = page(None, 100);
    let of_create = |state| CallFilter {
        op: Some(create()),
        state,
        ..CallFilter::default()
    };

    assert_eq!(
        listed(&calls, &CallFilter::default(), &all, ts(0)),
        sorted(vec![
            admitted_call.call_id,
            queued_call.call_id,
            other.call_id
        ])
    );
    assert_eq!(
        listed(&calls, &of_create(None), &all, ts(0)),
        sorted(vec![admitted_call.call_id, queued_call.call_id])
    );
    assert_eq!(
        listed(
            &calls,
            &of_create(Some(StateFilter::Is(CallState::Queued))),
            &all,
            ts(0)
        ),
        vec![queued_call.call_id]
    );
    for (filter, expected) in [
        (
            CallFilter {
                client_id: Some("client-b".to_owned()),
                ..CallFilter::default()
            },
            vec![other.call_id],
        ),
        (
            CallFilter {
                tenant: Some("tenant-b".to_owned()),
                ..CallFilter::default()
            },
            vec![other.call_id],
        ),
        (
            CallFilter {
                client_id: Some("client-b".to_owned()),
                tenant: Some("tenant-a".to_owned()),
                ..CallFilter::default()
            },
            Vec::new(),
        ),
    ] {
        assert_eq!(listed(&calls, &filter, &all, ts(0)), expected, "{filter:?}");
    }
}

#[test]
fn a_non_terminal_listing_skips_completed_calls() {
    let mut calls = CallsState::default();
    let finished = completed(&mut calls, 500);
    let live = admitted(&mut calls, ts(5_000));
    let filter = CallFilter {
        state: Some(StateFilter::NonTerminal),
        ..CallFilter::default()
    };

    assert_eq!(
        listed(&calls, &filter, &page(None, 1), ts(500)),
        vec![live.call_id]
    );
    assert!(
        listed(&calls, &CallFilter::default(), &page(None, 10), ts(500))
            .contains(&finished.call_id)
    );
}

#[test]
fn an_expired_call_is_not_listed() {
    let mut calls = CallsState::default();
    let call = completed(&mut calls, 500);
    let expires_at = expiry_of(&calls, &call.call_id);

    assert_eq!(
        listed(
            &calls,
            &CallFilter::default(),
            &page(None, 10),
            before(expires_at)
        ),
        vec![call.call_id]
    );
    assert_eq!(
        listed(&calls, &CallFilter::default(), &page(None, 10), expires_at),
        Vec::new()
    );
}

#[test]
fn a_listing_pages_by_the_call_id_of_the_last_item() {
    let mut calls = CallsState::default();
    let expected = sorted(
        (0..3)
            .map(|_| admitted(&mut calls, ts(500)).call_id)
            .collect(),
    );
    let [first, second, third] = expected.as_slice() else {
        unreachable!("three calls were admitted");
    };

    let first_page = calls
        .list(&CallFilter::default(), &page(None, 2), ts(0))
        .unwrap();
    let after = first_page.next.clone().unwrap();
    let last_page = calls
        .list(
            &CallFilter::default(),
            &page(Some(after.as_str()), 2),
            ts(0),
        )
        .unwrap();

    assert_eq!(
        first_page
            .items
            .iter()
            .map(|summary| summary.call_id)
            .collect::<Vec<_>>(),
        vec![*first, *second]
    );
    assert_eq!(after.as_str(), second.to_string());
    assert_eq!(
        last_page
            .items
            .iter()
            .map(|summary| summary.call_id)
            .collect::<Vec<_>>(),
        vec![*third]
    );
    assert_eq!(last_page.next, None);
}

#[test]
fn a_cursor_that_is_no_call_id_is_rejected_as_an_invalid_argument() {
    let calls = CallsState::default();
    let cursor = Cursor::try_from("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f").unwrap();

    let error = calls
        .list(
            &CallFilter::default(),
            &Page {
                after: Some(cursor.clone()),
                limit: batch(10),
            },
            ts(0),
        )
        .unwrap_err();

    assert_eq!(error, ListCallsError::ForeignCursor { cursor });
    assert!(matches!(
        BackendError::from(error),
        BackendError::Invalid { detail }
            if detail == "the calls listing did not hand out cursor r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
    ));
}

#[test]
fn a_call_not_admitted_yet_is_no_replay() {
    let calls = CallsState::default();

    assert_eq!(
        calls.replayed_times(&new_call(&create(), ts(500)), ts(0)),
        Ok(None)
    );
}

#[test]
fn a_call_admitted_with_the_same_values_is_a_replay() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));

    assert_eq!(
        calls
            .replayed_times(&call, ts(20))
            .map(|times| times.is_some()),
        Ok(true)
    );
}

#[test]
fn a_call_id_admitted_with_other_values_is_reused() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    let other = NewCall {
        timeout: Duration::from_micros(600),
        ..call.clone()
    };

    assert_eq!(
        calls.replayed_times(&other, ts(20)),
        Err(AdmitCallError::Reused {
            call_id: call.call_id
        })
    );
}

#[test]
fn an_expired_call_is_no_replay() {
    let mut calls = CallsState::default();
    let call = admitted(&mut calls, ts(500));
    calls.get_mut(&call.call_id, ts(20)).unwrap().cancel(
        CancelMark {
            requested_at: ts(30),
            reason: "stop".to_owned(),
            by: "client-a".to_owned(),
        },
        ts(30),
    );
    let expired = calls
        .record(&call.call_id, BEFORE_EXPIRY)
        .unwrap()
        .expires_at
        .unwrap();

    assert_eq!(calls.replayed_times(&call, expired), Ok(None));
}

#[test]
fn the_settlement_of_a_call_is_read_whether_or_not_it_expired() {
    let mut calls = CallsState::default();
    let call = idempotent_call(&create(), ts(500), 1);
    admit_in(&mut calls, call.clone(), ts(0)).unwrap();
    calls.get_mut(&call.call_id, ts(20)).unwrap().cancel(
        CancelMark {
            requested_at: ts(30),
            reason: "stop".to_owned(),
            by: "client-a".to_owned(),
        },
        ts(30),
    );

    assert!(calls.dedup_settlement(&call.call_id).is_some());
    assert_eq!(calls.dedup_settlement(&CallId::generate()), None);
}

#[test]
fn a_call_holds_a_slot_while_it_is_not_terminal_and_not_expired() {
    let mut calls = CallsState::default();
    let running = queued(&mut calls, ts(500));
    let finished = completed(&mut calls, 500);
    let expires_at = expiry_of(&calls, &finished.call_id);

    assert!(calls.holds_slot(&running.call_id, ts(600)));
    assert!(!calls.holds_slot(&finished.call_id, ts(600)));
    assert!(!calls.holds_slot(&finished.call_id, expires_at));
    assert!(!calls.holds_slot(&CallId::generate(), ts(0)));
}
