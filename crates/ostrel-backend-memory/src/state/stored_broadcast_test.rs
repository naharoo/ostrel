use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_backend::types::{
    AttemptRecord, AttemptResult, CallState, CancelMark, CancelResult, CollectRule, Completion,
    Made, Next,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, RegId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::NodeId;

use super::*;
use crate::state::stored::Seen;
use crate::state::test_support::{
    app_error_result, create, deadline_after, group, new_call, reported, session, ts,
};

const QUEUE_EXPIRES_AT: i64 = 5_000;
const DEADLINE: i64 = 10_000;

fn broadcast() -> StoredBroadcast {
    let mut call = new_call(&create(), ts(DEADLINE));
    call.record.policy.as_mut().unwrap().dispatch = Dispatch::Broadcast.into();
    let snapshot = CallSnapshot::parse(&call).unwrap();
    StoredBroadcast::new(call.clone(), snapshot, deadline_after(&call, ts(0)), ts(0))
}

fn dispatched(rule: CollectRule, names: &[&str]) -> StoredBroadcast {
    let mut stored = broadcast();
    let groups = targets(names);
    let invocations = stored.dispatch(
        &groups,
        rule,
        AttemptNumber::FIRST,
        ts(QUEUE_EXPIRES_AT),
        ts(0),
    );
    assert_eq!(invocations.len(), names.len());
    stored
}

fn claimed(name: &str) -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: AttemptNumber::FIRST,
        group: group(name),
        reg_id: RegId::generate(),
        session_id: session("s1"),
        node_id: NodeId::generate(),
        labels: BTreeMap::new(),
        claimed_at: ts(100),
        lease_expires_at: ts(200),
        stopping: None,
        outcome: None,
        ended_at: None,
        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
    }
}

fn run(stored: &mut StoredBroadcast, name: &str) -> AttemptRef {
    let branch = Branch::Group(group(name));
    let engine = stored.branch_mut(&branch).unwrap();
    engine.start(claimed(name));
    AttemptRef {
        call_id: stored.admitted().call_id,
        branch,
        attempt: AttemptNumber::FIRST,
    }
}

fn quorum(votes: u32) -> CollectRule {
    CollectRule::Quorum(NonZeroU32::new(votes).unwrap())
}

fn finish(stored: &mut StoredBroadcast, attempt: &AttemptRef, result: AttemptResult, now: i64) {
    let (completion, _) = stored.complete_result(attempt, reported(result), &Next::Final, ts(now));
    assert!(
        matches!(completion, Completion::Accepted { .. }),
        "{completion:?}"
    );
}

fn ok(text: &str) -> AttemptResult {
    AttemptResult::Ok {
        result: bytes::Bytes::copy_from_slice(text.as_bytes()),
    }
}

fn mark() -> CancelMark {
    CancelMark {
        requested_at: ts(300),
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

fn code_of(stored: &StoredBroadcast) -> Option<OutcomeCode> {
    stored.record().outcome.map(|outcome| outcome.code())
}

#[test]
fn a_broadcast_before_its_dispatch_is_one_call_whose_one_branch_is_the_unicast_one() {
    let stored = broadcast();

    assert_eq!(stored.state(), CallState::Admitted);
    assert_eq!(
        stored
            .record()
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.state))
            .collect::<Vec<_>>(),
        vec![(Branch::Unicast, CallState::Admitted)]
    );
    assert!(!stored.has_branch(&Branch::Group(group("eu"))));
    assert!(stored.accepts_dispatch_of(AttemptNumber::FIRST));
}

#[test]
fn a_dispatch_makes_one_queued_branch_per_group_and_is_made_once() {
    let mut stored = dispatched(CollectRule::All, &["eu", "us"]);

    let record = stored.record();
    assert_eq!(record.state, CallState::Queued);
    assert_eq!(record.collect, Some(CollectRule::All));
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.state))
            .collect::<Vec<_>>(),
        vec![
            (Branch::Group(group("eu")), CallState::Queued),
            (Branch::Group(group("us")), CallState::Queued),
        ]
    );
    assert!(!stored.accepts_dispatch_of(AttemptNumber::FIRST));
    assert_eq!(
        stored.dispatch(
            &targets(&["ap"]),
            CollectRule::All,
            AttemptNumber::FIRST,
            ts(QUEUE_EXPIRES_AT),
            ts(0)
        ),
        Vec::new()
    );
}

#[test]
fn all_decides_when_every_branch_is_terminal() {
    let mut stored = dispatched(CollectRule::All, &["eu", "us"]);
    let eu = run(&mut stored, "eu");
    let us = run(&mut stored, "us");

    finish(&mut stored, &eu, ok("e"), 300);
    assert_eq!(stored.record().decided_outcome, None);
    finish(&mut stored, &us, app_error_result(false), 310);

    assert_eq!(code_of(&stored), Some(OutcomeCode::Incomplete));
    assert_eq!(stored.state(), CallState::Completed);
    let decided = stored.record().decided_outcome.unwrap();
    assert_eq!(decided.outcome.executed(), Executed::Yes);
    assert_eq!(decided.branches.len(), 2);
}

#[test]
fn first_ok_cancels_the_branches_left_and_the_call_completes_when_they_end() {
    let mut stored = dispatched(CollectRule::FirstOk, &["eu", "us", "ap"]);
    let eu = run(&mut stored, "eu");
    let us = run(&mut stored, "us");

    finish(&mut stored, &eu, ok("e"), 300);

    let record = stored.record();
    assert_eq!(
        record.decided_outcome.unwrap().outcome.code(),
        OutcomeCode::Ok
    );
    assert_eq!(record.outcome, None, "a branch is still stopping");
    let queued = record
        .branches
        .iter()
        .find(|branch| branch.branch == Branch::Group(group("ap")))
        .unwrap();
    assert_eq!(queued.state, CallState::Completed);
    assert_eq!(
        queued.outcome.as_ref().unwrap().detail_code,
        "COLLECT_SATISFIED"
    );
    finish(&mut stored, &us, AttemptResult::Cancelled, 310);
    assert_eq!(code_of(&stored), Some(OutcomeCode::Ok));
    assert_eq!(stored.state(), CallState::Completed);
}

#[test]
fn a_quorum_that_can_no_longer_be_reached_decides_incomplete_at_once() {
    let mut stored = dispatched(quorum(2), &["eu", "us", "ap"]);
    let eu = run(&mut stored, "eu");
    let us = run(&mut stored, "us");

    finish(&mut stored, &eu, app_error_result(false), 300);
    assert_eq!(stored.record().decided_outcome, None);
    finish(&mut stored, &us, app_error_result(false), 310);

    assert_eq!(
        stored.record().decided_outcome.unwrap().outcome.code(),
        OutcomeCode::Incomplete
    );
    assert_eq!(stored.state(), CallState::Completed);
}

#[test]
fn a_result_sent_again_is_a_replay_that_counts_nothing_twice() {
    let mut stored = dispatched(quorum(1), &["eu", "us"]);
    let eu = run(&mut stored, "eu");
    run(&mut stored, "us");
    finish(&mut stored, &eu, ok("e"), 300);
    let before = stored.record();

    let (completion, effects) =
        stored.complete_result(&eu, reported(ok("e")), &Next::Final, ts(310));

    let Completion::Accepted { is_final, moved } = completion else {
        panic!("a replay is accepted: {completion:?}");
    };
    assert!(is_final);
    assert_eq!(moved.made, Made::Replay);
    assert_eq!(effects, CallEffects::default());
    assert_eq!(stored.record(), before);
}

#[test]
fn a_cancel_decides_cancelled_and_a_second_cancel_returns_it() {
    let mut stored = dispatched(CollectRule::All, &["eu", "us"]);
    let eu = run(&mut stored, "eu");

    let (first, _) = stored.cancel(mark(), ts(300));
    let CancelResult::Stopping { moved, .. } = first else {
        panic!("a cancel stops the running branch: {first:?}");
    };
    assert_eq!(moved.made, Made::New);
    let (second, effects) = stored.cancel(mark(), ts(310));
    let CancelResult::Finished { outcome, moved, .. } = second else {
        panic!("a decided Broadcast is finished: {second:?}");
    };
    assert_eq!(outcome.code(), OutcomeCode::Cancelled);
    assert_eq!(moved.made, Made::Replay);
    assert_eq!(effects, CallEffects::default());
    finish(&mut stored, &eu, AttemptResult::Cancelled, 320);
    assert_eq!(code_of(&stored), Some(OutcomeCode::Cancelled));
}

#[test]
fn the_deadline_decides_incomplete_before_and_after_the_dispatch() {
    let mut undispatched = broadcast();
    assert!(undispatched.at_deadline(ts(DEADLINE)).is_some());
    assert_eq!(code_of(&undispatched), Some(OutcomeCode::Incomplete));
    assert_eq!(undispatched.at_deadline(ts(DEADLINE)), None);

    let mut stored = dispatched(CollectRule::FirstOk, &["eu", "us"]);
    let eu = run(&mut stored, "eu");
    let effects = stored.at_deadline(ts(DEADLINE)).unwrap();
    assert!(effects.deadline_handled);
    assert_eq!(stored.state(), CallState::Running);
    assert_eq!(
        stored.record().decided_outcome.unwrap().outcome.code(),
        OutcomeCode::Incomplete
    );
    assert_eq!(stored.at_deadline(ts(DEADLINE)), None, "applied once");
    finish(&mut stored, &eu, AttemptResult::Cancelled, DEADLINE + 10);
    assert_eq!(code_of(&stored), Some(OutcomeCode::Incomplete));
}

#[test]
fn the_decided_results_count_together_against_the_cache_limit() {
    let mut stored = dispatched(CollectRule::All, &["eu", "us"]);
    let eu = run(&mut stored, "eu");
    let us = run(&mut stored, "us");
    finish(&mut stored, &eu, ok("12345"), 300);
    finish(&mut stored, &us, ok("123"), 310);

    let decided = stored.dispatched().decided.clone().unwrap();

    assert_eq!(decided.size, 8);
}

#[test]
fn what_a_unicast_branch_does_not_have_is_not_found() {
    let stored = dispatched(CollectRule::All, &["eu"]);

    assert!(stored.branch(&Branch::Unicast).is_none());
    assert!(stored.branch(&Branch::Group(group("us"))).is_none());
    assert!(matches!(stored.observe(), Seen::Many { .. }));
}

impl StoredBroadcast {
    fn dispatched(&self) -> &Dispatched {
        match &self.phase {
            Phase::Dispatched(dispatched) => dispatched,
            Phase::Head(_) => panic!("the call was dispatched"),
        }
    }
}

fn targets(names: &[&str]) -> Vec<BranchTarget> {
    names
        .iter()
        .map(|name| BranchTarget {
            group: group(name),
            span_id: crate::state::test_support::span(),
        })
        .collect()
}
