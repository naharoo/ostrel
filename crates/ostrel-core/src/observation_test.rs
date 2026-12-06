use std::collections::BTreeMap;

use ostrel_backend::types::{AttemptRecord, BranchRecord, CallRecord, CallState, SessionId};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, NodeId, RegId};
use ostrel_proto::ostrel::gateway::v1::Outcome;
use ostrel_proto::ostrel::internal::v1::CallRecordInit;

use super::*;

const ADMITTED_MICROS: i64 = 1_800_000_000_000_000;
const OP: &str = "acme.orders.v1.Orders/Create";

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn group() -> GroupName {
    GroupName::try_from("payments").expect("a group name")
}

fn attempt_record(ended: Option<OutcomeCode>) -> AttemptRecord {
    AttemptRecord {
        client_id: "client-a".to_owned(),
        attempt: AttemptNumber::FIRST,
        group: group(),
        reg_id: RegId::generate(),
        session_id: SessionId::try_from("session-1").expect("a session id"),
        node_id: NodeId::generate(),
        labels: BTreeMap::new(),
        claimed_at: ts(ADMITTED_MICROS),
        lease_expires_at: ts(ADMITTED_MICROS + 10_000_000),
        stopping: None,
        outcome: ended.map(outcome),
        ended_at: ended.map(|_| ts(ADMITTED_MICROS + 100_000)),
    }
}

fn record(
    call_id: CallId,
    state: CallState,
    final_outcome: Option<Outcome>,
    attempts: Vec<AttemptRecord>,
) -> CallRecord {
    CallRecord {
        init: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: OP.to_owned(),
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            ..CallRecordInit::default()
        },
        dedup: None,
        admitted_at: ts(ADMITTED_MICROS),
        deadline: ts(ADMITTED_MICROS + 30_000_000),
        wait_until: None,
        state,
        cancel: None,
        collect: None,
        branches: vec![BranchRecord {
            queued_group: None,
            branch: Branch::Unicast,
            state,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: final_outcome.clone(),
            attempts,
        }],
        decided_outcome: None,
        progress: None,
        outcome: final_outcome,
        expires_at: None,
    }
}

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn attempt_ref(call_id: CallId) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    }
}

#[test]
fn a_completed_call_is_finished_with_its_outcome_pattern_and_duration() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        Vec::new(),
    );

    let finished = call_finished(&record, ts(ADMITTED_MICROS + 250_000));

    assert_eq!(
        finished,
        Ok(Some(CallFinished {
            op: op(),
            exchange_pattern: ExchangePattern::RequestResponse,
            outcome: OutcomeCode::Ok,
            duration: Duration::from_millis(250),
        }))
    );
}

#[test]
fn a_call_that_has_not_completed_is_not_finished() {
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
    ] {
        let record = record(CallId::generate(), state, None, Vec::new());

        assert_eq!(
            call_finished(&record, ts(ADMITTED_MICROS + 1)),
            Ok(None),
            "a call that is {state:?}"
        );
    }
}

#[test]
fn a_call_finished_before_its_admission_by_the_nodes_estimate_has_no_duration() {
    let record = record(
        CallId::generate(),
        CallState::Completed,
        Some(outcome(OutcomeCode::Cancelled)),
        Vec::new(),
    );

    let finished = call_finished(&record, ts(ADMITTED_MICROS - 5_000)).expect("a readable record");

    assert_eq!(
        finished.map(|finished| finished.duration),
        Some(Duration::ZERO)
    );
}

#[test]
fn a_completed_call_without_an_outcome_is_refused() {
    let call_id = CallId::generate();
    let record = record(call_id, CallState::Completed, None, Vec::new());

    assert_eq!(
        call_finished(&record, ts(ADMITTED_MICROS)),
        Err(Unobservable::CompletedWithoutOutcome {
            call_id: call_id.to_string()
        })
    );
}

#[test]
fn a_completed_call_whose_outcome_has_no_code_is_refused() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Unspecified)),
        Vec::new(),
    );

    assert_eq!(
        call_finished(&record, ts(ADMITTED_MICROS)),
        Err(Unobservable::UnreadableOutcome {
            call_id: call_id.to_string(),
            code: 0
        })
    );
}

#[test]
fn a_completed_call_whose_outcome_code_is_unknown_is_refused() {
    let call_id = CallId::generate();
    let mut unknown = outcome(OutcomeCode::Ok);
    unknown.code = 99;
    let record = record(call_id, CallState::Completed, Some(unknown), Vec::new());

    assert_eq!(
        call_finished(&record, ts(ADMITTED_MICROS)),
        Err(Unobservable::UnreadableOutcome {
            call_id: call_id.to_string(),
            code: 99
        })
    );
}

#[test]
fn a_record_whose_op_is_not_an_op_id_is_refused() {
    let call_id = CallId::generate();
    let mut record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        Vec::new(),
    );
    record.init.op_id = "not an op".to_owned();

    assert_eq!(
        call_finished(&record, ts(ADMITTED_MICROS)),
        Err(Unobservable::OpNotAnOpId {
            call_id: call_id.to_string(),
            named: "not an op".to_owned(),
            error: "not an op".parse::<OpId>().expect_err("not an op id"),
        })
    );
}

#[test]
fn a_record_whose_exchange_pattern_is_unspecified_is_refused() {
    let call_id = CallId::generate();
    let mut record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        Vec::new(),
    );
    record.init.exchange_pattern = ExchangePattern::Unspecified.into();

    assert_eq!(
        call_finished(&record, ts(ADMITTED_MICROS)),
        Err(Unobservable::UnreadableExchangePattern {
            call_id: call_id.to_string(),
            code: 0
        })
    );
}

#[test]
fn an_attempt_that_ended_is_reported_with_its_group_and_outcome() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::ResponderLost)),
        vec![attempt_record(Some(OutcomeCode::ResponderLost))],
    );

    assert_eq!(
        attempt_ended(&record, &attempt_ref(call_id)),
        Ok(Some(AttemptEnded {
            op: op(),
            group: group(),
            outcome: OutcomeCode::ResponderLost,
        }))
    );
}

#[test]
fn an_attempt_that_is_still_live_has_not_ended() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Running,
        None,
        vec![attempt_record(None)],
    );

    assert_eq!(attempt_ended(&record, &attempt_ref(call_id)), Ok(None));
}

#[test]
fn an_attempt_the_record_does_not_hold_has_not_ended() {
    let call_id = CallId::generate();
    let record = record(call_id, CallState::Queued, None, Vec::new());

    assert_eq!(attempt_ended(&record, &attempt_ref(call_id)), Ok(None));
}

#[test]
fn an_attempt_that_ended_without_an_outcome_is_refused() {
    let call_id = CallId::generate();
    let mut attempt = attempt_record(Some(OutcomeCode::Ok));
    attempt.outcome = None;
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        vec![attempt],
    );

    assert_eq!(
        attempt_ended(&record, &attempt_ref(call_id)),
        Err(Unobservable::AttemptEndedWithoutOutcome {
            call_id: call_id.to_string(),
            attempt: 1
        })
    );
}

fn time_out_of_range() -> BackendTimeOutOfRange {
    BackendTimeOutOfRange {
        local: ts(ADMITTED_MICROS),
        offset_micros: i64::MAX,
    }
}

fn unreadable() -> BackendError {
    BackendError::Ambiguous {
        source: "the connection was lost".into(),
    }
}

fn reasons(measured: &Measured) -> Vec<String> {
    measured
        .unmeasured
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn the_end_of_an_attempt_and_of_its_call_are_both_measured() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        vec![attempt_record(Some(OutcomeCode::Ok))],
    );

    let measured = measure_end(
        Ok(Some(record)),
        Ok(ts(ADMITTED_MICROS + 250_000)),
        Some(&attempt_ref(call_id)),
    );

    assert_eq!(
        measured.attempt,
        Some(AttemptEnded {
            op: op(),
            group: group(),
            outcome: OutcomeCode::Ok
        })
    );
    assert_eq!(
        measured.call,
        Some(CallFinished {
            op: op(),
            exchange_pattern: ExchangePattern::RequestResponse,
            outcome: OutcomeCode::Ok,
            duration: Duration::from_millis(250),
        })
    );
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_transition_that_left_the_call_running_measures_only_the_attempt_it_ended() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Backoff,
        None,
        vec![attempt_record(Some(OutcomeCode::ResponderLost))],
    );

    let measured = measure_end(
        Ok(Some(record)),
        Err(time_out_of_range()),
        Some(&attempt_ref(call_id)),
    );

    assert_eq!(
        measured.attempt.as_ref().map(|ended| ended.outcome),
        Some(OutcomeCode::ResponderLost)
    );
    assert_eq!(measured.call, None);
    assert_eq!(
        reasons(&measured),
        Vec::<String>::new(),
        "a call that did not finish needs no time, so a clock that cannot give one is not at fault"
    );
}

#[test]
fn a_transition_that_ended_no_attempt_measures_only_the_call() {
    let record = record(
        CallId::generate(),
        CallState::Completed,
        Some(outcome(OutcomeCode::Cancelled)),
        Vec::new(),
    );

    let measured = measure_end(Ok(Some(record)), Ok(ts(ADMITTED_MICROS + 1_000)), None);

    assert_eq!(measured.attempt, None);
    assert_eq!(
        measured.call.as_ref().map(|finished| finished.outcome),
        Some(OutcomeCode::Cancelled)
    );
}

#[test]
fn a_call_that_is_no_longer_there_has_nothing_to_measure() {
    let measured = measure_end(Ok(None), Ok(ts(ADMITTED_MICROS)), None);

    assert_eq!(measured.attempt, None);
    assert_eq!(measured.call, None);
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_call_that_could_not_be_read_measures_nothing_and_says_why() {
    let measured = measure_end(Err(unreadable()), Ok(ts(ADMITTED_MICROS)), None);

    assert_eq!(measured.attempt, None);
    assert_eq!(measured.call, None);
    assert_eq!(
        reasons(&measured),
        vec!["the call could not be read: backend operation outcome unknown".to_owned()]
    );
}

#[test]
fn a_finish_the_node_cannot_date_is_not_measured_but_the_attempt_it_ended_is() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        vec![attempt_record(Some(OutcomeCode::Ok))],
    );

    let measured = measure_end(
        Ok(Some(record)),
        Err(time_out_of_range()),
        Some(&attempt_ref(call_id)),
    );

    assert_eq!(
        measured.attempt.as_ref().map(|ended| ended.outcome),
        Some(OutcomeCode::Ok)
    );
    assert_eq!(measured.call, None);
    assert_eq!(
        reasons(&measured),
        vec!["backend time is beyond the largest representable instant".to_owned()]
    );
}

#[test]
fn a_record_that_cannot_be_measured_is_reported_without_losing_the_part_that_can() {
    let call_id = CallId::generate();
    let record = record(
        call_id,
        CallState::Completed,
        None,
        vec![attempt_record(Some(OutcomeCode::Ok))],
    );

    let measured = measure_end(
        Ok(Some(record)),
        Ok(ts(ADMITTED_MICROS)),
        Some(&attempt_ref(call_id)),
    );

    assert_eq!(
        measured.attempt.as_ref().map(|ended| ended.outcome),
        Some(OutcomeCode::Ok)
    );
    assert_eq!(measured.call, None);
    assert_eq!(
        reasons(&measured),
        vec![format!("call {call_id} is completed and has no outcome")]
    );
}

#[test]
fn an_attempt_that_cannot_be_measured_is_reported_without_losing_the_call() {
    let call_id = CallId::generate();
    let mut attempt = attempt_record(Some(OutcomeCode::Ok));
    attempt.outcome = None;
    let record = record(
        call_id,
        CallState::Completed,
        Some(outcome(OutcomeCode::Ok)),
        vec![attempt],
    );

    let measured = measure_end(
        Ok(Some(record)),
        Ok(ts(ADMITTED_MICROS)),
        Some(&attempt_ref(call_id)),
    );

    assert_eq!(measured.attempt, None);
    assert_eq!(
        measured.call.as_ref().map(|finished| finished.outcome),
        Some(OutcomeCode::Ok)
    );
    assert_eq!(
        reasons(&measured),
        vec![format!(
            "attempt 1 of call {call_id} ended and has no outcome"
        )]
    );
}
